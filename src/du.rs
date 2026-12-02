// SPDX-License-Identifier: MPL-2.0
//! Disk usage: the one rule behind every size total Astrolabe shows – the map, a
//! selection's summary, a column's header and Properties.
//!
//! - **Space on disk**: allocated blocks (`st_blocks × 512`), so sparse files and
//!   `/proc`'s fake sizes don't count for what they claim. A single file still shows
//!   its length where it is shown alone (the preview, the map header on a file).
//! - **A hard-linked file once** (by device and inode) within one count: a map cell,
//!   a selection, a Properties dialog. Map cells are counted separately, so a file
//!   linked into two cells is in both. Symlinks inside a count are not followed.
//! - **One filesystem**: a total stays on the filesystem it starts on, decided by the
//!   mount table (see [`Mounts::crossing`]). btrfs gives every subvolume its own
//!   device number, so the device number alone would split one disk into pieces.
//! - **What is left out is counted** ([`LeftOut`]): mounts of other storage, and
//!   folders that couldn't be read, so a total can say what it doesn't cover.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A mounted filesystem, as the mount table names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountFs {
    pub fstype: String,
    /// The device or share mounted (`/dev/…`, `server:/path`, `rpool/home`), or a
    /// kernel filesystem's placeholder name (`proc`, `tmpfs`).
    pub source: String,
    /// The folder of the filesystem that is mounted here (mountinfo's `root`):
    /// `/` for a whole filesystem, `/@home` for a btrfs subvolume, a subfolder for
    /// a bind mount.
    pub root: String,
    /// For btrfs, the subvolume mounted (`subvol=` in the super options).
    pub subvol: Option<String>,
}

impl MountFs {
    /// Whether it stores files – a disk partition, a network share, a ZFS dataset,
    /// a FUSE store – as opposed to a kernel or memory filesystem (`proc`, `tmpfs`,
    /// `cgroup2`) or a read-only image whose file is counted where it lies
    /// (`squashfs` snaps).
    fn is_storage(&self) -> bool {
        let t = self.fstype.as_str();
        if matches!(t, "squashfs" | "iso9660" | "fuse.lxcfs" | "fuse.portal" | "fuse.gvfsd-fuse") {
            return false;
        }
        self.source.starts_with('/')
            || t.starts_with("nfs")
            || t.starts_with("fuse.")
            || matches!(
                t,
                "cifs" | "smb3" | "9p" | "virtiofs" | "zfs" | "ceph" | "lustre" | "gfs2" | "glusterfs"
                    | "ocfs2" | "beegfs"
            )
    }

    /// Whether this mount shows a whole btrfs subvolume of the same device as
    /// `other` whose files `other` doesn't also show: neither mount's folder holds
    /// the other's. The top level (`/`), a second mount of the same subvolume, or a
    /// bind mount of a subfolder would show files counted elsewhere.
    fn is_sibling_subvolume(&self, other: &MountFs) -> bool {
        let nested = |a: &str, b: &str| Path::new(a).starts_with(b) || Path::new(b).starts_with(a);
        self.fstype == "btrfs"
            && other.fstype == "btrfs"
            && self.source == other.source
            && self.source.starts_with('/')
            && self.subvol.as_deref() == Some(self.root.as_str())
            && !nested(&self.root, &other.root)
    }
}

/// What entering a directory on another device number means for a total.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crossing {
    /// Still the same filesystem (a btrfs subvolume of the same disk): count it.
    Same,
    /// Another mount – other storage, or a second view of files counted
    /// elsewhere: not counted, and reported as left out.
    Storage,
    /// btrfs snapshots: not counted, since they share their data with the live
    /// files, and reported as left out.
    Snapshots,
    /// A kernel or memory filesystem: not counted, and not worth mentioning.
    Virtual,
}

/// The mount table (`/proc/self/mountinfo`): mount point → filesystem. Paths
/// given to it must be real (symlinks resolved, see [`real_path`]), as the table's
/// are.
#[derive(Debug, Default)]
pub struct Mounts {
    points: HashMap<PathBuf, MountFs>,
    /// A digest of the table, so a cache built under another table can be dropped.
    #[cfg_attr(not(feature = "treemap"), allow(dead_code))] // the map's cache
    pub signature: u64,
}

impl Mounts {
    /// Read the current mount table. Unreadable → empty, and then every change of
    /// device number counts as another mount (the cautious reading).
    pub fn load() -> Self {
        std::fs::read_to_string("/proc/self/mountinfo")
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Parse mountinfo lines: `id parent major:minor root mount-point options
    /// [optional fields…] - fstype source super-options`. A later mount on the same
    /// point hides an earlier one, so the last line for a point wins.
    pub fn parse(text: &str) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let mut points = HashMap::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let Some(dash) = fields.iter().position(|f| *f == "-") else {
                continue;
            };
            let (Some(root), Some(point), Some(fstype), Some(source)) =
                (fields.get(3), fields.get(4), fields.get(dash + 1), fields.get(dash + 2))
            else {
                continue;
            };
            let subvol = fields
                .get(dash + 3)
                .and_then(|opts| opts.split(',').find_map(|o| o.strip_prefix("subvol=")))
                .map(unescape);
            points.insert(
                PathBuf::from(unescape(point)),
                MountFs { fstype: fstype.to_string(), source: unescape(source), root: unescape(root), subvol },
            );
        }
        Mounts { points, signature: hasher.finish() }
    }

    /// The filesystem the real `path` lies on: the mount at its nearest mount-point
    /// ancestor.
    pub fn fs_of(&self, path: &Path) -> Option<&MountFs> {
        path.ancestors().find_map(|a| self.points.get(a))
    }

    /// Whether `path` is the root of a storage mount – where the disk's own used
    /// space is worth showing next to a total.
    #[cfg_attr(not(feature = "treemap"), allow(dead_code))] // the map's header
    pub fn is_storage_mount(&self, path: &Path) -> bool {
        self.points.get(path).is_some_and(MountFs::is_storage)
    }

    /// Entering the real directory `dir` in a total that started on `root_fs`, when
    /// `dir`'s device number differs from its parent's or it is a mount point
    /// ([`Mounts::needs_check`]):
    /// - a pseudo-filesystem path (`/proc`, `/sys`, `/dev`, `/run`) → virtual;
    /// - a snapshot folder ([`is_snapshot_dir`]) → snapshots, left out: they
    ///   share their data with the live files and would count it again;
    /// - not a mount point → the same filesystem (a nested btrfs subvolume);
    /// - a whole btrfs subvolume of the same disk that the start doesn't already
    ///   show (`/home` from `/`) → the same filesystem;
    /// - any other mount → left out (another disk, a share, a dataset, or a second
    ///   view of files counted elsewhere such as a mounted top level or a bind
    ///   mount), or silent if it isn't storage.
    ///
    /// With no mount table every crossing counts as another mount.
    pub fn crossing(&self, root_fs: Option<&MountFs>, dir: &Path) -> Crossing {
        if is_pseudo_fs(dir) {
            return Crossing::Virtual;
        }
        if is_snapshot_dir(dir) {
            return Crossing::Snapshots;
        }
        if self.points.is_empty() {
            return Crossing::Storage;
        }
        match self.points.get(dir) {
            None => Crossing::Same,
            Some(m) if root_fs.is_some_and(|r| m.is_sibling_subvolume(r)) => Crossing::Same,
            Some(m) if m.is_storage() => Crossing::Storage,
            Some(_) => Crossing::Virtual,
        }
    }

    /// Whether entering the real directory `dir` (device `dev`, its parent's
    /// `parent_dev`) needs [`Mounts::crossing`]: a change of device, or a mount point
    /// (a bind mount keeps the device).
    pub fn needs_check(&self, dir: &Path, dev: u64, parent_dev: u64) -> bool {
        dev != parent_dev || self.points.contains_key(dir) || is_pseudo_fs(dir)
    }
}

/// `path` with symlinks resolved – the form the mount table uses – or `path` itself
/// if it can't be resolved.
pub fn real_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether the real directory `dir` holds or is a btrfs snapshot: snapper's
/// `.snapshots`, btrbk's `_btrbk_snap`, Timeshift's `timeshift-btrfs`, or any
/// read-only subvolume (how btrfs tools make snapshots). The read-only flag is read
/// with an ioctl that needs no privileges; a folder that isn't a subvolume, or can't
/// be opened, isn't one.
fn is_snapshot_dir(dir: &Path) -> bool {
    if dir
        .file_name()
        .is_some_and(|n| n == ".snapshots" || n == "_btrbk_snap" || n == "timeshift-btrfs")
    {
        return true;
    }
    subvolume_flags(dir).is_some_and(|flags| flags & BTRFS_SUBVOL_RDONLY != 0)
}

/// `BTRFS_IOC_SUBVOL_GETFLAGS` = `_IOR(0x94, 25, u64)`.
const BTRFS_IOC_SUBVOL_GETFLAGS: libc::c_ulong = 0x8008_9419;
const BTRFS_SUBVOL_RDONLY: u64 = 1 << 1;

/// A btrfs subvolume's flags, or `None` for any other folder (the ioctl fails).
fn subvolume_flags(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` is a valid NUL-terminated path; the fd is closed below.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let mut flags: u64 = 0;
    // SAFETY: the ioctl writes one u64 into `flags`.
    let rc = unsafe { libc::ioctl(fd, BTRFS_IOC_SUBVOL_GETFLAGS as _, &mut flags as *mut u64) };
    // SAFETY: `fd` is ours and open.
    unsafe { libc::close(fd) };
    (rc == 0).then_some(flags)
}

/// Undo mountinfo's octal escapes (`\040` for a space, `\011`, `\012`, `\134`).
fn unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b)) {
            let n = (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            out.push(n);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The standard Linux pseudo-filesystem mount points – never real storage, slow to
/// walk (`/proc`, `/sys` are huge), and `/proc` reports fake sizes. Treated as
/// virtual even where the mount table is missing.
pub fn is_pseudo_fs(path: &Path) -> bool {
    matches!(path.to_str(), Some("/proc" | "/sys" | "/dev" | "/run"))
}

/// What a total doesn't cover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Other mounts: other storage (a USB disk, a network share), or second views
    /// of files counted elsewhere.
    pub mounts: u32,
    /// btrfs snapshots (see [`is_snapshot_dir`]).
    pub snapshots: u32,
    /// Folders that couldn't be read (permission denied, vanished).
    pub unreadable: u32,
}

impl LeftOut {
    #[cfg_attr(not(feature = "treemap"), allow(dead_code))] // the map's header
    pub fn add(&mut self, other: LeftOut) {
        self.mounts += other.mounts;
        self.snapshots += other.snapshots;
        self.unreadable += other.unreadable;
    }

    /// "not counted: snapshots, 1 other mount, 36 unreadable folders", or `None`.
    pub fn describe(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.snapshots > 0 {
            parts.push("snapshots".to_string());
        }
        if self.mounts > 0 {
            parts.push(count_of(self.mounts, "other mount", "other mounts"));
        }
        if self.unreadable > 0 {
            parts.push(count_of(self.unreadable, "unreadable folder", "unreadable folders"));
        }
        (!parts.is_empty()).then(|| format!("not counted: {}", parts.join(", ")))
    }
}

fn count_of(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A total as shown: `~` while still counting (a lower bound so far, "…" before
/// anything is counted), `≥` when unreadable folders are missing from it.
pub fn total_text(bytes: u64, left_out: LeftOut, counting: bool) -> String {
    if counting && bytes == 0 {
        return "…".into();
    }
    let prefix = if counting {
        "~"
    } else if left_out.unreadable > 0 {
        "≥ "
    } else {
        ""
    };
    format!("{prefix}{}", crate::util::format_size(bytes))
}

/// The used space of the filesystem holding `path`, as `df` reports it.
#[cfg_attr(not(feature = "treemap"), allow(dead_code))] // the map's header
pub fn disk_used(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some((st.f_blocks as u64).saturating_sub(st.f_bfree as u64) * st.f_frsize as u64)
}

/// A running count, shared with a walker thread.
#[derive(Default)]
pub struct Tally {
    /// Space on disk.
    pub disk: AtomicU64,
    /// Content: the files' lengths.
    pub bytes: AtomicU64,
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub unreadable: AtomicU64,
    /// Folders on other storage, not entered.
    pub other_fs: AtomicU64,
    /// btrfs snapshot folders, not entered.
    pub snapshots: AtomicU64,
    pub done: AtomicBool,
}

impl Tally {
    pub fn left_out(&self) -> LeftOut {
        LeftOut {
            mounts: self.other_fs.load(Ordering::Relaxed) as u32,
            snapshots: self.snapshots.load(Ordering::Relaxed) as u32,
            unreadable: self.unreadable.load(Ordering::Relaxed) as u32,
        }
    }
}

/// Count everything under `roots`: a root directory's contents (not itself), a root
/// file as one file, by the rules at the top of this module. A root that is a
/// symlink is followed (Properties on `~/Dropbox -> …` sizes the folder); links
/// inside are not. Stops early when `cancel` is set.
pub fn walk(roots: &[PathBuf], tally: &Tally, cancel: &AtomicBool) {
    let mounts = Mounts::load();
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut count = |meta: &std::fs::Metadata| {
        if meta.nlink() > 1 && !seen.insert((meta.dev(), meta.ino())) {
            return;
        }
        tally.files.fetch_add(1, Ordering::Relaxed);
        tally.bytes.fetch_add(meta.len(), Ordering::Relaxed);
        tally.disk.fetch_add(meta.blocks() * 512, Ordering::Relaxed);
    };
    for root in roots {
        let Ok(meta) = std::fs::metadata(root) else {
            continue;
        };
        if !meta.is_dir() {
            count(&meta);
            continue;
        }
        // Real paths from here on, as the mount table has them.
        let root = real_path(root);
        if is_pseudo_fs(&root) {
            continue; // a selected `/proc` holds no storage
        }
        let root_fs = mounts.fs_of(&root).cloned();
        let mut stack = vec![(root, meta.dev())];
        while let Some((dir, dev)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                tally.unreadable.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            for entry in entries.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if !meta.is_dir() {
                    count(&meta);
                    continue;
                }
                tally.dirs.fetch_add(1, Ordering::Relaxed);
                let path = entry.path();
                let crossing = if mounts.needs_check(&path, meta.dev(), dev) {
                    mounts.crossing(root_fs.as_ref(), &path)
                } else {
                    Crossing::Same
                };
                match crossing {
                    Crossing::Same => stack.push((path, meta.dev())),
                    Crossing::Storage => {
                        tally.other_fs.fetch_add(1, Ordering::Relaxed);
                    }
                    Crossing::Snapshots => {
                        tally.snapshots.fetch_add(1, Ordering::Relaxed);
                    }
                    Crossing::Virtual => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTINFO: &str = "\
22 1 0:40 /@ / rw,noatime shared:1 - btrfs /dev/mapper/luks-x rw,subvol=/@
23 22 0:22 / /proc rw,nosuid shared:5 - proc proc rw
24 22 0:56 /@home /home rw,noatime shared:2 - btrfs /dev/mapper/luks-x rw,subvol=/@home
25 22 0:60 /@snapshots /.snapshots rw shared:3 - btrfs /dev/mapper/luks-x rw,subvol=/@snapshots
26 22 0:62 / /tmp rw shared:4 - tmpfs tmpfs rw
27 22 259:1 / /boot rw shared:6 - vfat /dev/nvme0n1p1 rw
28 24 8:17 / /home/u/USB\\040Disk rw - exfat /dev/sdb1 rw
29 22 0:70 / /mnt/nas rw - nfs4 nas:/share rw
30 22 0:40 / /mnt/btrfs rw - btrfs /dev/mapper/luks-x rw,subvolid=5,subvol=/
31 22 0:56 /@home/u/x /srv/x rw - btrfs /dev/mapper/luks-x rw,subvol=/@home
32 22 0:56 /@home /home2 rw - btrfs /dev/mapper/luks-x rw,subvol=/@home
33 22 0:80 / /tank rw - zfs tank/data rw
34 22 7:0 / /snap/core/1 ro - squashfs /dev/loop0 ro
35 22 0:81 / /var/lib/lxcfs rw - fuse.lxcfs lxcfs rw
";

    #[test]
    fn subvolumes_of_one_disk_are_one_filesystem() {
        let m = Mounts::parse(MOUNTINFO);
        let root = m.fs_of(Path::new("/")).cloned();
        let at = |p: &str| m.crossing(root.as_ref(), Path::new(p));
        let home = m.fs_of(Path::new("/home/u")).cloned();
        assert_eq!(at("/home"), Crossing::Same, "another subvolume of the same disk");
        assert_eq!(at("/var/lib/machines"), Crossing::Same, "a nested subvolume, not mounted");
        assert_eq!(at("/.snapshots"), Crossing::Snapshots, "snapshots would count the data again");
        assert_eq!(at("/boot"), Crossing::Storage);
        assert_eq!(at("/mnt/nas"), Crossing::Storage);
        assert_eq!(at("/tmp"), Crossing::Virtual);
        // Second views of files counted elsewhere: the top level holds every
        // subvolume, a bind mount shows a folder of /home, and /home2 is /home again.
        assert_eq!(at("/mnt/btrfs"), Crossing::Storage);
        assert_eq!(at("/srv/x"), Crossing::Storage);
        assert_eq!(m.crossing(home.as_ref().or(None), Path::new("/home2")), Crossing::Storage);
        // A ZFS dataset is storage; a snap image and lxcfs are not.
        assert_eq!(at("/tank"), Crossing::Storage);
        assert_eq!(at("/snap/core/1"), Crossing::Virtual);
        assert_eq!(at("/var/lib/lxcfs"), Crossing::Virtual);
        assert_eq!(at("/proc"), Crossing::Virtual);
        // An escaped space in a mount point, and the home subvolume as the start.
        assert_eq!(m.crossing(home.as_ref(), Path::new("/home/u/USB Disk")), Crossing::Storage);
        assert_eq!(m.crossing(home.as_ref(), Path::new("/")), Crossing::Same);
        // Two tmpfs mounts share a source name, yet are separate filesystems.
        let tmp = m.fs_of(Path::new("/tmp/x")).cloned();
        assert_eq!(m.crossing(tmp.as_ref(), Path::new("/tmp")), Crossing::Virtual);
        assert!(m.is_storage_mount(Path::new("/")) && m.is_storage_mount(Path::new("/home")));
        assert!(!m.is_storage_mount(Path::new("/tmp")) && !m.is_storage_mount(Path::new("/home/u")));
        // No mount table: every crossing is another mount.
        assert_eq!(Mounts::default().crossing(None, Path::new("/home")), Crossing::Storage);
    }

    #[test]
    fn a_writable_subvolume_is_not_a_snapshot() {
        // On btrfs `/` is a subvolume the ioctl can read without privileges; a plain
        // folder answers with an error. Elsewhere both read as no subvolume.
        if let Some(flags) = subvolume_flags(Path::new("/")) {
            assert_eq!(flags & BTRFS_SUBVOL_RDONLY, 0);
            assert!(!is_snapshot_dir(Path::new("/")));
        }
        let plain = std::env::temp_dir().join(format!("astrolabe_du_plain_{}", std::process::id()));
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(subvolume_flags(&plain), None);
        let _ = std::fs::remove_dir(&plain);
    }

    #[test]
    fn totals_say_what_they_are() {
        let none = LeftOut::default();
        let unreadable = LeftOut { unreadable: 36, ..LeftOut::default() };
        assert_eq!(total_text(0, none, true), "…");
        assert_eq!(total_text(2048, none, true), "~2.0 KB");
        assert_eq!(total_text(2048, none, false), "2.0 KB");
        assert_eq!(total_text(2048, unreadable, false), "≥ 2.0 KB");
        assert_eq!(none.describe(), None);
        assert_eq!(
            LeftOut { mounts: 1, snapshots: 1, unreadable: 36 }.describe().as_deref(),
            Some("not counted: snapshots, 1 other mount, 36 unreadable folders")
        );
    }

    #[test]
    fn walk_counts_contents_once_and_stops_on_cancel() {
        let dir = std::env::temp_dir().join(format!("astrolabe_du_walk_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a"), [0u8; 100]).unwrap();
        std::fs::write(dir.join("sub/b"), [0u8; 50]).unwrap();
        std::fs::hard_link(dir.join("a"), dir.join("sub/a-link")).unwrap();
        std::os::unix::fs::symlink(dir.join("a"), dir.join("link")).unwrap();
        std::fs::create_dir(dir.join("locked")).unwrap();
        std::fs::set_permissions(dir.join("locked"), std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let tally = Tally::default();
        walk(std::slice::from_ref(&dir), &tally, &AtomicBool::new(false));
        // a (with its hard link, once), sub/b and the symlink are files; sub and
        // locked are folders. The symlink counts its own (short) length.
        assert_eq!(tally.files.load(Ordering::Relaxed), 3);
        assert_eq!(tally.dirs.load(Ordering::Relaxed), 2);
        let link = std::fs::symlink_metadata(dir.join("link")).unwrap();
        assert_eq!(tally.bytes.load(Ordering::Relaxed), 150 + link.len());
        let blocks = |p: &str| std::fs::symlink_metadata(dir.join(p)).unwrap().blocks() * 512;
        assert_eq!(tally.disk.load(Ordering::Relaxed), blocks("a") + blocks("sub/b") + blocks("link"));
        // Root can read anything, so the unreadable count is only checked as a user.
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(tally.left_out(), LeftOut { unreadable: 1, ..LeftOut::default() });
        }
        let cancelled = Tally::default();
        walk(std::slice::from_ref(&dir), &cancelled, &AtomicBool::new(true));
        assert_eq!(cancelled.files.load(Ordering::Relaxed), 0);
        std::fs::set_permissions(dir.join("locked"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
