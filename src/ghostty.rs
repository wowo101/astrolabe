//! Minimal reader for the user's Ghostty config + referenced theme, so the
//! embedded terminal matches their real terminal's look. Best-effort: anything
//! missing falls back to a sensible default. Read at runtime so it tracks
//! changes (e.g. matugen regenerating the theme).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct GhosttyLook {
    pub font: String,
    pub cell_height_scale: f64,
    pub padding: i32,
    pub background: String,
    pub foreground: String,
    pub cursor: String,
    pub selection_background: String,
    pub selection_foreground: String,
    pub palette: [String; 16],
}

impl Default for GhosttyLook {
    fn default() -> Self {
        GhosttyLook {
            font: "monospace 11".into(),
            cell_height_scale: 1.0,
            padding: 8,
            background: "#1e1e1e".into(),
            foreground: "#ffffff".into(),
            cursor: "#ffffff".into(),
            selection_background: "#444444".into(),
            selection_foreground: "#ffffff".into(),
            palette: std::array::from_fn(|_| "#000000".into()),
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|p| p.join("ghostty"))
}

type Parsed = (HashMap<String, String>, HashMap<usize, String>);

fn parse(path: &Path) -> Parsed {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_str(&text),
        Err(_) => (HashMap::new(), HashMap::new()),
    }
}

/// Parse Ghostty-format text into (scalar keys, palette index → hex).
/// Lines starting with `#` are comments; values may themselves contain `#`
/// (hex colors), so we only split on the first `=`.
fn parse_str(text: &str) -> Parsed {
    let mut scalars = HashMap::new();
    let mut palette = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key == "palette" {
            // value like "0=#1d1d20"
            if let Some((idx, hex)) = value.split_once('=') {
                if let Ok(i) = idx.trim().parse::<usize>() {
                    palette.insert(i, hex.trim().to_string());
                }
            }
        } else {
            scalars.insert(key.to_string(), value.to_string());
        }
    }
    (scalars, palette)
}

pub fn load() -> GhosttyLook {
    let Some(dir) = config_dir() else {
        return GhosttyLook::default();
    };
    let cfg = parse(&dir.join("config"));
    // Seed colors/palette from the referenced theme, then let the config win.
    let theme = match cfg.0.get("theme") {
        Some(name) => parse(&dir.join("themes").join(name)),
        None => (HashMap::new(), HashMap::new()),
    };
    resolve(cfg, theme)
}

/// Merge config over theme and build the look. Pure, so it's unit-testable.
fn resolve(cfg: Parsed, theme: Parsed) -> GhosttyLook {
    let mut look = GhosttyLook::default();
    let (cfg_scalars, cfg_palette) = cfg;
    let (mut colors, mut palette) = theme;
    colors.extend(cfg_scalars);
    palette.extend(cfg_palette);

    if let Some(family) = colors.get("font-family") {
        let size = colors.get("font-size").map(String::as_str).unwrap_or("11");
        look.font = format!("{family} {size}");
    }
    if let Some(raw) = colors.get("adjust-cell-height") {
        if let Some(pct) = raw.strip_suffix('%') {
            if let Ok(v) = pct.trim().parse::<f64>() {
                look.cell_height_scale = 1.0 + v / 100.0;
            }
        } else if let Ok(v) = raw.parse::<f64>() {
            look.cell_height_scale = 1.0 + v;
        }
    }
    if let Some(p) = colors
        .get("window-padding-y")
        .or_else(|| colors.get("window-padding-x"))
    {
        if let Ok(v) = p.parse::<i32>() {
            look.padding = v;
        }
    }
    if let Some(c) = colors.get("background") {
        look.background = c.clone();
    }
    if let Some(c) = colors.get("foreground") {
        look.foreground = c.clone();
    }
    if let Some(c) = colors.get("cursor-color") {
        look.cursor = c.clone();
    }
    if let Some(c) = colors.get("selection-background") {
        look.selection_background = c.clone();
    }
    if let Some(c) = colors.get("selection-foreground") {
        look.selection_foreground = c.clone();
    }
    for (i, slot) in look.palette.iter_mut().enumerate() {
        if let Some(hex) = palette.get(&i) {
            *slot = hex.clone();
        }
    }

    look
}

#[cfg(test)]
mod tests {
    use super::{parse_str, resolve};
    use std::collections::HashMap;

    #[test]
    fn parse_keeps_hash_values_skips_comments_and_indexes_palette() {
        let text = "\
# a comment
font-family = JetBrainsMono Nerd Font
background = #222226
palette = 1=#ff2767

  font-size = 11  ";
        let (scalars, palette) = parse_str(text);
        assert_eq!(scalars["font-family"], "JetBrainsMono Nerd Font");
        assert_eq!(scalars["background"], "#222226"); // '#' in value preserved
        assert_eq!(scalars["font-size"], "11"); // trimmed
        assert_eq!(palette[&1], "#ff2767");
        assert!(!scalars.contains_key("# a comment"));
    }

    #[test]
    fn config_overrides_theme() {
        let theme = (
            HashMap::from([
                ("background".into(), "#000000".into()),
                ("cursor-color".into(), "#3584e4".into()),
            ]),
            HashMap::from([(0usize, "#111111".to_string())]),
        );
        let cfg = (
            HashMap::from([
                ("cursor-color".into(), "#ffffff".into()),
                ("font-family".into(), "Mono".into()),
                ("font-size".into(), "12".into()),
                ("adjust-cell-height".into(), "15%".into()),
            ]),
            HashMap::new(),
        );
        let look = resolve(cfg, theme);
        assert_eq!(look.background, "#000000"); // only in theme
        assert_eq!(look.cursor, "#ffffff"); // config wins over theme
        assert_eq!(look.font, "Mono 12");
        assert!((look.cell_height_scale - 1.15).abs() < 1e-9);
        assert_eq!(look.palette[0], "#111111");
    }
}
