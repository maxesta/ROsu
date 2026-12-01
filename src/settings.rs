//! Where data lives, and the user settings file.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// The `data` folder next to the executable (portable mode: the whole game, maps included, can sit on a USB stick).
pub fn portable_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|d| d.join("data"))
}

/// True when files can be created inside `dir` (creating it if needed).
fn writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    let ok = fs::write(&probe, b"x").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

/// The per-user application data folder of the OS.
pub fn appdata_dir() -> PathBuf {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.map(|b| b.join("osu-offline")).unwrap_or_else(|| PathBuf::from("osu-offline-data"))
}

/// Directory for the library, scores and settings.
///
/// Order: `OSU_OFFLINE_DATA` env var; the `data` folder next to the executable if it exists, or if nothing is
/// stored in the user's application data folder yet and the executable's folder is writable (so by default
/// everything lives next to the game); otherwise the per-user application data folder of the OS.
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("OSU_OFFLINE_DATA") {
        return PathBuf::from(p);
    }
    let app = appdata_dir();
    if let Some(portable) = portable_dir() {
        if portable.is_dir() {
            return portable;
        }
        // An older install already keeps its maps in the application data folder: leave them there
        // (the settings dialog can move them next to the game).
        let legacy = app.join("library.json").exists() || app.join("settings.json").exists();
        if !legacy && writable(&portable) {
            return portable;
        }
    }
    app
}

/// Copies a data folder (maps, scores, replays, settings) to `to`. Existing files are kept.
pub fn copy_dir(from: &Path, to: &Path) -> std::io::Result<u64> {
    fs::create_dir_all(to)?;
    let mut n = 0;
    for e in fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type()?.is_dir() {
            n += copy_dir(&src, &dst)?;
        } else if !dst.exists() {
            fs::copy(&src, &dst)?;
            n += 1;
        }
    }
    Ok(n)
}

/// `#rrggbb` (the `#` is optional) to bytes.
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// The Songs folder of a regular osu! (stable) installation, if it exists on this machine.
pub fn detect_osu_songs() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Some(l) = std::env::var_os("LOCALAPPDATA") {
        cands.push(PathBuf::from(l).join("osu!").join("Songs"));
    }
    if let Some(h) = std::env::var_os("HOME") {
        let h = PathBuf::from(h);
        cands.push(h.join(".local/share/osu-wine/osu!/Songs"));
        cands.push(h.join("Library/Application Support/osu!/Songs"));
    }
    cands.into_iter().find(|p| p.is_dir())
}

/// Atomic-ish write: write a sibling temp file then rename over the target.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub volume_master: f32,
    pub volume_music: f32,
    pub volume_effects: f32,
    /// Positive values mean the audio is heard later than it is played, so hit times shift.
    pub offset_ms: i32,
    /// Background dim during play, 0..1.
    pub dim: f32,
    pub cursor_scale: f32,
    pub show_background: bool,
    pub mouse_buttons: bool,
    pub fullscreen: bool,
    pub vsync: bool,
    /// `miniquad::KeyCode` debug names.
    pub key1: String,
    pub key2: String,
    pub last_map: String,
    pub last_mods: u32,
    pub sort_by: String,
    /// Write every finished play to `replays/` as an `.osr` file without asking (off: use the Export button).
    pub save_replays: bool,
    /// Name stored in exported replays. There are no accounts; edit it in settings.json.
    pub player_name: String,
    /// Show the frame rate in a corner (F10 toggles it too).
    pub show_fps: bool,
    /// Frame limiter in frames per second; 0 = no limit (VSync, if on, still applies).
    pub fps_limit: u32,
    /// `miniquad::KeyCode` name of the "restart the map" key.
    pub key_restart: String,
    /// Use `skin_combo` instead of the colours stored in the beatmap.
    pub skin_use_combo: bool,
    /// Combo colours as `#rrggbb` (1..=8).
    pub skin_combo: Vec<String>,
    /// Outline of hit circles and the slider ball.
    pub skin_outline: String,
    /// Cursor colour.
    pub skin_cursor: String,
}

pub const DEFAULT_COMBO: [&str; 4] = ["#ff7ab8", "#6cc8ff", "#9be36b", "#ffd166"];
pub const DEFAULT_OUTLINE: &str = "#ffffff";
pub const DEFAULT_CURSOR: &str = "#ff6eb4";
pub const FPS_LIMITS: [u32; 10] = [0, 30, 60, 90, 120, 144, 165, 240, 360, 1000];

impl Settings {
    /// Combo colours chosen in the skin settings, if they replace the beatmap's own.
    pub fn combo_override(&self) -> Option<Vec<[u8; 3]>> {
        if !self.skin_use_combo {
            return None;
        }
        let v: Vec<[u8; 3]> = self.skin_combo.iter().filter_map(|c| parse_hex(c)).collect();
        (!v.is_empty()).then_some(v)
    }
    pub fn outline_rgb(&self) -> [u8; 3] {
        parse_hex(&self.skin_outline).unwrap_or([255, 255, 255])
    }
    pub fn cursor_rgb(&self) -> [u8; 3] {
        parse_hex(&self.skin_cursor).unwrap_or([255, 110, 180])
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume_master: 0.6,
            volume_music: 0.8,
            volume_effects: 0.8,
            offset_ms: 0,
            dim: 0.7,
            cursor_scale: 1.0,
            show_background: true,
            mouse_buttons: true,
            fullscreen: false,
            vsync: true,
            key1: "Z".into(),
            key2: "X".into(),
            last_map: String::new(),
            last_mods: 0,
            sort_by: "artist".into(),
            save_replays: false,
            player_name: "Player".into(),
            show_fps: false,
            fps_limit: 0,
            key_restart: "R".into(),
            skin_use_combo: false,
            skin_combo: DEFAULT_COMBO.iter().map(|c| c.to_string()).collect(),
            skin_outline: DEFAULT_OUTLINE.into(),
            skin_cursor: DEFAULT_CURSOR.into(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        match fs::read(path) {
            Ok(b) => serde_json::from_slice::<Settings>(&b).map(|s| s.sanitized()).unwrap_or_default(),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self, path: &Path) {
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = write_atomic(path, &b);
        }
    }

    /// Clamp everything so a hand-edited file cannot break the game.
    pub fn sanitized(mut self) -> Settings {
        let d = Settings::default();
        let c01 = |v: f32, def: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { def };
        self.volume_master = c01(self.volume_master, d.volume_master);
        self.volume_music = c01(self.volume_music, d.volume_music);
        self.volume_effects = c01(self.volume_effects, d.volume_effects);
        self.dim = c01(self.dim, d.dim);
        self.cursor_scale = if self.cursor_scale.is_finite() { self.cursor_scale.clamp(0.3, 3.0) } else { 1.0 };
        self.offset_ms = self.offset_ms.clamp(-300, 300);
        if self.key1.is_empty() {
            self.key1 = d.key1.clone();
        }
        if self.key2.is_empty() {
            self.key2 = d.key2.clone();
        }
        if self.key_restart.is_empty() {
            self.key_restart = d.key_restart.clone();
        }
        if self.fps_limit != 0 {
            self.fps_limit = self.fps_limit.clamp(20, 1000);
        }
        self.skin_combo.retain(|c| parse_hex(c).is_some());
        self.skin_combo.truncate(8);
        if self.skin_combo.is_empty() {
            self.skin_combo = d.skin_combo.clone();
        }
        if parse_hex(&self.skin_outline).is_none() {
            self.skin_outline = d.skin_outline.clone();
        }
        if parse_hex(&self.skin_cursor).is_none() {
            self.skin_cursor = d.skin_cursor.clone();
        }
        let name: String = self.player_name.chars().filter(|c| !c.is_control()).take(32).collect();
        self.player_name = if name.trim().is_empty() { d.player_name } else { name.trim().to_string() };
        self
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("osu-offline-test-{}-{}-{}", std::process::id(), tag, N.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn roundtrip_and_defaults() {
        let d = temp_dir("settings");
        let p = d.join("settings.json");
        assert_eq!(Settings::load(&p), Settings::default());
        let mut s = Settings::default();
        s.offset_ms = -12;
        s.key1 = "A".into();
        s.save(&p);
        assert_eq!(Settings::load(&p), s);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn hex_colours_roundtrip_and_bad_skin_values_are_repaired() {
        assert_eq!(parse_hex("#ff8000"), Some([255, 128, 0]));
        assert_eq!(parse_hex("00ff7f"), Some([0, 255, 127]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#gggggg"), None);
        assert_eq!(to_hex([1, 2, 255]), "#0102ff");
        let mut s = Settings::default();
        s.skin_combo = vec!["nope".into(), "#00ff00".into()];
        s.skin_cursor = "?".into();
        s.fps_limit = 5;
        let s = s.sanitized();
        assert_eq!(s.skin_combo, vec!["#00ff00".to_string()]);
        assert_eq!(s.skin_cursor, DEFAULT_CURSOR);
        assert_eq!(s.fps_limit, 20);
        assert!(s.combo_override().is_none());
    }

    #[test]
    fn data_folder_copy_keeps_existing_files() {
        let a = temp_dir("copy-a");
        let b = temp_dir("copy-b");
        fs::create_dir_all(a.join("songs/1")).unwrap();
        fs::write(a.join("songs/1/x.osu"), b"new").unwrap();
        fs::write(a.join("library.json"), b"{}").unwrap();
        fs::write(b.join("library.json"), b"mine").unwrap();
        assert_eq!(copy_dir(&a, &b).unwrap(), 1);
        assert_eq!(fs::read(b.join("songs/1/x.osu")).unwrap(), b"new");
        assert_eq!(fs::read(b.join("library.json")).unwrap(), b"mine");
        let _ = fs::remove_dir_all(a);
        let _ = fs::remove_dir_all(b);
    }

    #[test]
    fn partial_and_corrupt_files_are_handled() {
        let d = temp_dir("settings2");
        let p = d.join("settings.json");
        fs::write(&p, br#"{"dim": 5.0, "offset_ms": 9999, "volume_master": -3}"#).unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.dim, 1.0);
        assert_eq!(s.offset_ms, 300);
        assert_eq!(s.volume_master, 0.0);
        assert_eq!(s.key1, "Z");
        fs::write(&p, b"{ definitely not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        let _ = fs::remove_dir_all(d);
    }
}
