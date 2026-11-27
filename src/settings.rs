//! Where data lives, and the user settings file.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Directory for the library, scores and settings.
///
/// Order: `OSU_OFFLINE_DATA` env var, a `data` folder next to the executable (portable mode),
/// then the per-user application data folder of the OS.
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("OSU_OFFLINE_DATA") {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("data");
            if portable.is_dir() {
                return portable;
            }
        }
    }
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
