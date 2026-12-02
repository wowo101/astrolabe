// SPDX-License-Identifier: MPL-2.0
//! Devices for the favourites rail: removable drives, phones and network mounts,
//! from GIO's volume monitor (the same source GNOME Files uses). A mounted device
//! is a place to jump to; an unmounted one mounts on click. Mounting, unmounting
//! and ejecting go through GIO directly (with a `GtkMountOperation` for passwords
//! and "device busy" questions): they change what is reachable, not what is stored,
//! so they aren't recorded file actions (P3).

use std::path::{Path, PathBuf};

use relm4::gtk::{gio, glib, prelude::*};

/// One entry in the rail's device section.
#[derive(Debug, Clone)]
pub enum Device {
    /// Mounted, with a local root to navigate to.
    Mounted {
        name: String,
        icon: gio::Icon,
        root: PathBuf,
        mount: gio::Mount,
    },
    /// Present but not mounted; clicking mounts it. `key` finds it again later
    /// (`find_volume`), since GIO objects can't travel in app messages.
    Unmounted {
        name: String,
        icon: gio::Icon,
        key: String,
    },
}

/// A stable key for a volume: its UUID, else its device node, else its name.
fn volume_key(volume: &gio::Volume) -> String {
    volume
        .uuid()
        .or_else(|| volume.identifier("unix-device"))
        .unwrap_or_else(|| volume.name())
        .to_string()
}

/// The unmounted volume with this key, if it's still there.
pub fn find_volume(monitor: &gio::VolumeMonitor, key: &str) -> Option<gio::Volume> {
    monitor.volumes().into_iter().find(|v| volume_key(v) == key)
}

/// The mount whose root is `root`, if it's still mounted.
pub fn find_mount(monitor: &gio::VolumeMonitor, root: &Path) -> Option<gio::Mount> {
    monitor
        .mounts()
        .into_iter()
        .find(|m| m.root().path().as_deref() == Some(root))
}

impl Device {
    pub fn icon(&self) -> &gio::Icon {
        match self {
            Device::Mounted { icon, .. } | Device::Unmounted { icon, .. } => icon,
        }
    }
}

/// Whether a drive is the kind a user plugs in (USB sticks, card readers, optical).
fn removable(drive: Option<gio::Drive>) -> bool {
    drive.is_some_and(|d| d.is_removable() || d.is_media_removable())
}

/// Whether a mount root sits where user-facing mounts live: udisks' `/run/media`
/// and `/media`, `/mnt`, or gvfs' FUSE tree (phones over MTP, SMB/SFTP shares).
fn user_mount_root(root: &Path) -> bool {
    let gvfs = glib::user_runtime_dir().join("gvfs");
    ["/run/media", "/media", "/mnt"]
        .iter()
        .any(|p| root.starts_with(p))
        || root.starts_with(&gvfs)
}

/// The devices to show, mounted ones first, each group in GIO's sort order.
pub fn list(monitor: &gio::VolumeMonitor) -> Vec<Device> {
    let mut out = Vec::new();
    for mount in monitor.mounts() {
        if mount.is_shadowed() {
            continue;
        }
        let Some(root) = mount.root().path() else {
            continue; // no local path (gvfs without its FUSE bridge)
        };
        // A network mount has no volume; a drive mount counts if the drive is
        // removable or it's mounted where user-facing mounts go.
        let wanted = mount.volume().is_none()
            || removable(mount.drive())
            || user_mount_root(&root);
        if !wanted || root == Path::new("/") {
            continue;
        }
        out.push(Device::Mounted {
            name: mount.name().to_string(),
            icon: mount.symbolic_icon(),
            root,
            mount,
        });
    }
    for volume in monitor.volumes() {
        if volume.get_mount().is_some() || !volume.can_mount() {
            continue;
        }
        let network = volume.identifier("class").as_deref() == Some("network");
        if !(removable(volume.drive()) || network || volume.drive().is_none()) {
            continue;
        }
        out.push(Device::Unmounted {
            name: volume.name().to_string(),
            icon: volume.symbolic_icon(),
            key: volume_key(&volume),
        });
    }
    out
}

/// Call `changed` whenever a drive, volume or mount appears, changes or goes away.
/// The monitor is process-wide, so the caller disconnects the returned handlers when
/// its window closes.
pub fn watch(
    monitor: &gio::VolumeMonitor,
    changed: impl Fn() + Clone + 'static,
) -> Vec<glib::SignalHandlerId> {
    let c = changed.clone();
    let mut ids = vec![monitor.connect_mount_added(move |_, _| c())];
    let c = changed.clone();
    ids.push(monitor.connect_mount_removed(move |_, _| c()));
    let c = changed.clone();
    ids.push(monitor.connect_mount_changed(move |_, _| c()));
    let c = changed.clone();
    ids.push(monitor.connect_volume_added(move |_, _| c()));
    let c = changed.clone();
    ids.push(monitor.connect_volume_removed(move |_, _| c()));
    ids.push(monitor.connect_volume_changed(move |_, _| changed()));
    ids
}

/// Call `leaving` with a mount's root when it is about to be unmounted (by any
/// window, or another app), so open folders on it can be left in time — a watched
/// folder would keep the filesystem busy.
pub fn watch_unmounts(
    monitor: &gio::VolumeMonitor,
    leaving: impl Fn(PathBuf) + 'static,
) -> glib::SignalHandlerId {
    monitor.connect_mount_pre_unmount(move |_, mount| {
        if let Some(root) = mount.root().path() {
            leaving(root);
        }
    })
}

/// Mount `volume`, asking for passwords in a dialog over `parent`; `done` gets the
/// new root on success or an error message.
pub fn mount(
    volume: &gio::Volume,
    parent: &impl IsA<relm4::gtk::Window>,
    done: impl FnOnce(Result<PathBuf, String>) + 'static,
) {
    let op = relm4::gtk::MountOperation::new(Some(parent));
    let v = volume.clone();
    volume.mount(
        gio::MountMountFlags::NONE,
        Some(&op),
        gio::Cancellable::NONE,
        move |res| {
            done(res.map_err(|e| e.message().to_string()).and_then(|()| {
                v.get_mount()
                    .and_then(|m| m.root().path())
                    .ok_or_else(|| "mounted, but it has no local path".to_string())
            }))
        },
    );
}

/// Eject `mount` if its drive can be ejected, else unmount it. `done` gets an
/// error message on failure (e.g. a file still open on it).
pub fn eject(
    mount: &gio::Mount,
    parent: &impl IsA<relm4::gtk::Window>,
    done: impl FnOnce(Result<(), String>) + 'static,
) {
    let op = relm4::gtk::MountOperation::new(Some(parent));
    let finish = move |res: Result<(), glib::Error>| done(res.map_err(|e| e.message().to_string()));
    if mount.can_eject() {
        mount.eject_with_operation(
            gio::MountUnmountFlags::NONE,
            Some(&op),
            gio::Cancellable::NONE,
            finish,
        );
    } else {
        mount.unmount_with_operation(
            gio::MountUnmountFlags::NONE,
            Some(&op),
            gio::Cancellable::NONE,
            finish,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::user_mount_root;
    use std::path::Path;

    #[test]
    fn user_mount_roots() {
        assert!(user_mount_root(Path::new("/run/media/me/USB")));
        assert!(user_mount_root(Path::new("/mnt/backup")));
        assert!(!user_mount_root(Path::new("/home")));
        assert!(!user_mount_root(Path::new("/boot")));
    }
}
