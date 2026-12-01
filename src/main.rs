// No console window on Windows release builds.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod audio;
mod gfx;
mod overlays;
mod playing;
mod results;
mod select;
mod ui;

use audio::Audio;
use gfx::*;
use miniquad::*;
use osu_offline::library::{self, ImportReport, Library};
use osu_offline::play::mods;
use osu_offline::scores::ScoreDb;
use osu_offline::settings::{self, Settings};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use ui::Input;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Select,
    Play,
    Results,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    Mods,
    Settings,
    Skin,
}

pub struct Toast {
    text: String,
    until: f64,
    color: Color,
}

struct ImportJob {
    rx: Receiver<ImportReport>,
}

struct BgState {
    path: Option<PathBuf>,
    size: (f32, f32),
    rx: Option<Receiver<(PathBuf, Option<(u32, u32, Vec<u8>)>)>>,
}

#[derive(Default, Clone)]
pub struct Cli {
    pub paths: Vec<PathBuf>,
    pub play: bool,
    pub auto: bool,
}

struct Fps {
    acc: f32,
    frames: u32,
    fps: f32,
    worst: f32,
    worst_shown: f32,
}

pub struct App {
    gfx: Gfx,
    audio: Audio,
    lib: Library,
    scores: ScoreDb,
    settings: Settings,
    data_dir: PathBuf,
    screen: Screen,
    overlay: Overlay,
    input: Input,
    sel: select::SelectState,
    play: Option<Box<playing::PlayState>>,
    result: Option<Box<results::ResultState>>,
    mods: u32,
    toasts: Vec<Toast>,
    import: Option<ImportJob>,
    import_queue: Vec<PathBuf>,
    bg: BgState,
    rebind: Option<u8>,
    now: f64,
    dt: f32,
    fps: Fps,
    mouse_hidden: bool,
    /// Settings dialog page.
    settings_tab: u8,
    /// Skin dialog: which colour is being edited (0.. combo, 100 outline, 101 cursor).
    skin_sel: usize,
    /// When the frame limiter wants the next frame to start.
    next_frame: Option<std::time::Instant>,
    /// Copy of the data folder to the game folder running in the background.
    move_job: Option<Receiver<Result<(PathBuf, u64), String>>>,
    cli: Cli,
    osu_songs: Option<PathBuf>,
    lib_dirty: bool,
}

pub fn key_name(k: KeyCode) -> String {
    format!("{k:?}")
}

fn decode_background(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h) = image::image_dimensions(path).ok()?;
    if (w as u64) * (h as u64) > 40_000_000 {
        return None;
    }
    let img = image::open(path).ok()?;
    let img = if img.width() > 1600 || img.height() > 1200 { img.resize(1600, 1200, image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

impl App {
    fn new(cli: Cli, settings: Settings, data_dir: PathBuf) -> App {
        let mut audio = Audio::new();
        audio.set_volumes(settings.volume_master, settings.volume_music, settings.volume_effects);
        let lib = Library::load(&data_dir);
        let scores = ScoreDb::load(&data_dir.join("scores.jsonl"));
        let gfx = Gfx::new();
        let mut app = App {
            gfx,
            audio,
            lib,
            scores,
            mods: settings.last_mods & !mods::AUTO,
            settings,
            data_dir,
            screen: Screen::Select,
            overlay: Overlay::None,
            input: Input::default(),
            sel: select::SelectState::default(),
            play: None,
            result: None,
            toasts: Vec::new(),
            import: None,
            import_queue: Vec::new(),
            bg: BgState { path: None, size: (1.0, 1.0), rx: None },
            rebind: None,
            now: date::now(),
            dt: 0.016,
            fps: Fps { acc: 0.0, frames: 0, fps: 0.0, worst: 0.0, worst_shown: 0.0 },
            mouse_hidden: false,
            settings_tab: 0,
            skin_sel: 0,
            next_frame: None,
            move_job: None,
            osu_songs: settings::detect_osu_songs(),
            lib_dirty: false,
            cli,
        };
        app.sel.sort = library::SortBy::from_name(&app.settings.sort_by);
        app.sel.want_md5 = app.settings.last_map.clone();
        app.sel.dirty = true;

        // Files given on the command line ("Open with") and the drop-in folder <data>/import.
        let mut paths = app.cli.paths.clone();
        let drop_dir = app.data_dir.join("import");
        let _ = std::fs::create_dir_all(&drop_dir);
        if let Ok(rd) = std::fs::read_dir(&drop_dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().map(|x| x.eq_ignore_ascii_case("osz")).unwrap_or(false) {
                    paths.push(p);
                }
            }
        }
        if !paths.is_empty() {
            app.start_import(paths);
        }
        app
    }

    // ------------------------------------------------------------------ helpers

    pub fn toast(&mut self, text: impl Into<String>, color: Color) {
        let text = text.into();
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { text, until: self.now + 4.5, color });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn save_all(&mut self) {
        self.settings.last_mods = self.mods & !mods::AUTO;
        self.settings.sort_by = self.sel.sort.name().to_string();
        self.settings.save(&self.data_dir.join("settings.json"));
        if self.lib_dirty {
            self.lib.save();
            self.lib_dirty = false;
        }
    }

    pub fn start_import(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if self.import.is_some() {
            self.import_queue.extend(paths);
            return;
        }
        let songs = self.lib.songs_dir.clone();
        let mut known = self.lib.known();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut total = ImportReport::default();
            for p in paths {
                let rep = library::import_path(&p, &songs, &known);
                for m in &rep.added {
                    known.md5.insert(m.md5.clone());
                    known.keys.insert(m.key(), m.size);
                }
                total.skipped_known += rep.skipped_known;
                total.errors.extend(rep.errors);
                total.added.extend(rep.added);
            }
            let dirs: HashSet<&str> = total.added.iter().map(|m| m.dir.as_str()).collect();
            total.sets = dirs.len();
            let _ = tx.send(total);
        });
        self.import = Some(ImportJob { rx });
    }

    fn poll_import(&mut self) {
        let Some(job) = &self.import else { return };
        let rep = match job.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.import = None;
                self.toast("Import failed unexpectedly", ui::RED);
                return;
            }
        };
        self.import = None;
        let summary = rep.summary();
        let ok = !rep.added.is_empty() || (rep.errors.is_empty() && rep.skipped_known > 0);
        let first_new = rep.added.first().map(|m| m.md5.clone());
        if !rep.added.is_empty() {
            self.lib.merge(rep.added);
            self.lib_dirty = true;
            self.lib.save();
            self.lib_dirty = false;
            self.sel.dirty = true;
            if let Some(md5) = first_new {
                self.sel.want_md5 = md5;
            }
        }
        self.toast(summary, if ok { ui::GREEN } else { ui::YELLOW });
        if !self.import_queue.is_empty() {
            let q = std::mem::take(&mut self.import_queue);
            self.start_import(q);
        }
    }

    pub fn request_bg(&mut self, path: Option<PathBuf>) {
        if self.bg.path == path {
            return;
        }
        self.bg.path = path.clone();
        self.bg.rx = None;
        match path {
            None => self.gfx.set_background(None),
            Some(p) => {
                let (tx, rx) = channel();
                self.bg.rx = Some(rx);
                std::thread::spawn(move || {
                    let data = decode_background(&p);
                    let _ = tx.send((p, data));
                });
            }
        }
    }

    fn poll_bg(&mut self) {
        let Some(rx) = &self.bg.rx else { return };
        if let Ok((p, data)) = rx.try_recv() {
            if Some(&p) == self.bg.path.as_ref() {
                match data {
                    Some((w, h, bytes)) => {
                        let tex = self.gfx.make_texture(w, h, &bytes);
                        self.gfx.set_background(Some(tex));
                        self.bg.size = (w as f32, h as f32);
                    }
                    None => self.gfx.set_background(None),
                }
            }
            self.bg.rx = None;
        }
    }

    // ------------------------------------------------------------------ frame

    fn on_update(&mut self) {
        let t = date::now();
        self.dt = ((t - self.now) as f32).clamp(0.0, 0.1);
        self.now = t;
        self.fps.acc += self.dt;
        self.fps.frames += 1;
        self.fps.worst = self.fps.worst.max(self.dt);
        if self.fps.acc >= 0.5 {
            self.fps.fps = self.fps.frames as f32 / self.fps.acc;
            self.fps.worst_shown = self.fps.worst;
            self.fps.acc = 0.0;
            self.fps.frames = 0;
            self.fps.worst = 0.0;
        }
        self.poll_import();
        self.poll_bg();
        self.poll_move_job();
        match self.screen {
            Screen::Select => self.update_select(),
            Screen::Play => self.update_play(),
            Screen::Results => {}
        }
        let now = self.now;
        self.toasts.retain(|t| t.until > now);

        let hide = self.screen == Screen::Play && self.play.as_ref().map_or(false, |p| !p.paused && !p.finished);
        if hide != self.mouse_hidden {
            window::show_mouse(!hide);
            self.mouse_hidden = hide;
        }
    }

    fn on_draw(&mut self) {
        self.gfx.begin_frame();

        // Esc closes an overlay before anything else sees it.
        if self.overlay != Overlay::None && self.rebind.is_none() && self.input.key(KeyCode::Escape) {
            self.close_overlay();
            self.input.keys.retain(|(k, _)| *k != KeyCode::Escape);
        }
        self.input.block = self.overlay != Overlay::None;
        let overlay_before = self.overlay;
        match self.screen {
            Screen::Select => self.draw_select(),
            Screen::Play => self.draw_play(),
            Screen::Results => self.draw_results(),
        }
        self.input.block = false;
        if overlay_before == Overlay::None && self.overlay != Overlay::None {
            // the click that opened a dialog must not count inside it as well
            self.input.pressed = false;
            self.input.rpressed = false;
        }
        match self.overlay {
            Overlay::Mods => self.draw_mods(),
            Overlay::Settings => self.draw_settings(),
            Overlay::Skin => self.draw_skin(),
            Overlay::None => {}
        }
        self.draw_toasts();
        if self.settings.show_fps {
            self.draw_fps();
        }
        self.gfx.end_frame();
        self.input.end_frame();
    }

    fn draw_toasts(&mut self) {
        let (vw, vh) = (self.gfx.vw, self.gfx.vh);
        let mut y = vh - 96.0;
        let now = self.now;
        let toasts: Vec<(String, f64, Color)> = self.toasts.iter().map(|t| (t.text.clone(), t.until, t.color)).collect();
        for (text, until, color) in toasts.into_iter().rev() {
            let a = ((until - now) / 0.4).clamp(0.0, 1.0) as f32;
            let w = self.gfx.text_width(&text, 17.0) + 36.0;
            let x = (vw - w) / 2.0;
            self.gfx.rrect(x, y - 20.0, w, 40.0, 12.0, alpha(rgba(18, 16, 34, 240), a));
            self.gfx.rrect(x, y - 20.0, 5.0, 40.0, 2.5, alpha(color, a));
            self.gfx.text_vc(x + 20.0, y, 17.0, alpha(WHITE, a), &text);
            y -= 48.0;
        }
        if self.import.is_some() {
            let msg = "Importing beatmaps…";
            let w = self.gfx.text_width(msg, 17.0) + 36.0;
            let x = (vw - w) / 2.0;
            let pulse = 0.65 + 0.35 * ((self.now * 4.0).sin() as f32);
            self.gfx.rrect(x, y - 20.0, w, 40.0, 12.0, rgba(18, 16, 34, 240));
            self.gfx.rrect(x, y - 20.0, 5.0, 40.0, 2.5, alpha(ui::BLUE, pulse));
            self.gfx.text_vc(x + 20.0, y, 17.0, WHITE, msg);
        }
    }

    fn draw_fps(&mut self) {
        let txt = format!("{:.0} fps   worst frame {:.1} ms", self.fps.fps, self.fps.worst_shown * 1000.0);
        let w = self.gfx.text_width(&txt, 14.0);
        let (vw, vh) = (self.gfx.vw, self.gfx.vh);
        self.gfx.text(vw - w - 12.0, vh - 24.0, 14.0, rgba(255, 255, 255, 150), &txt);
    }

    /// Frame limiter: sleep (and spin for the last stretch) until the next frame is due.
    fn limit_fps(&mut self) {
        use std::time::{Duration, Instant};
        let limit = self.settings.fps_limit;
        if limit == 0 {
            self.next_frame = None;
            return;
        }
        let step = Duration::from_secs_f64(1.0 / limit as f64);
        let now = Instant::now();
        let mut due = self.next_frame.map_or(now, |d| d + step);
        if due + step < now {
            due = now; // far behind (a hitch or a changed limit): do not try to catch up
        }
        let spin = Duration::from_micros(1500);
        while let Some(left) = due.checked_duration_since(Instant::now()) {
            if left > spin {
                std::thread::sleep(left - spin);
            } else {
                std::hint::spin_loop();
            }
        }
        self.next_frame = Some(due);
    }

    fn poll_move_job(&mut self) {
        let Some(rx) = &self.move_job else { return };
        match rx.try_recv() {
            Ok(Ok((to, n))) => {
                self.move_job = None;
                self.toast(format!("Copied {n} files to {}. Restart the game to use that folder.", to.display()), ui::GREEN);
            }
            Ok(Err(e)) => {
                self.move_job = None;
                self.toast(format!("Could not copy the data: {e}"), ui::RED);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.move_job = None,
        }
    }

    fn close_overlay(&mut self) {
        self.overlay = Overlay::None;
        self.rebind = None;
        self.save_all();
    }
}

impl EventHandler for App {
    fn update(&mut self) {
        self.on_update();
    }

    fn draw(&mut self) {
        self.on_draw();
        self.limit_fps();
    }

    fn resize_event(&mut self, w: f32, h: f32) {
        self.gfx.resize(w, h);
    }

    fn mouse_motion_event(&mut self, x: f32, y: f32) {
        let s = self.gfx.scale;
        self.input.mx = x / s;
        self.input.my = y / s;
        if self.screen == Screen::Play {
            self.play_mouse_move();
        }
    }

    fn mouse_wheel_event(&mut self, _x: f32, y: f32) {
        self.input.wheel += y;
    }

    fn mouse_button_down_event(&mut self, button: MouseButton, x: f32, y: f32) {
        let s = self.gfx.scale;
        self.input.mx = x / s;
        self.input.my = y / s;
        match button {
            MouseButton::Left => {
                self.input.down = true;
                self.input.pressed = true;
                if self.screen == Screen::Play && self.settings.mouse_buttons {
                    self.play_key(2, true);
                }
            }
            MouseButton::Right => {
                self.input.rpressed = true;
                if self.screen == Screen::Play && self.settings.mouse_buttons {
                    self.play_key(3, true);
                }
            }
            _ => {}
        }
    }

    fn mouse_button_up_event(&mut self, button: MouseButton, x: f32, y: f32) {
        let s = self.gfx.scale;
        self.input.mx = x / s;
        self.input.my = y / s;
        match button {
            MouseButton::Left => {
                self.input.down = false;
                self.input.released = true;
                if self.screen == Screen::Play && self.settings.mouse_buttons {
                    self.play_key(2, false);
                }
            }
            MouseButton::Right => {
                if self.screen == Screen::Play && self.settings.mouse_buttons {
                    self.play_key(3, false);
                }
            }
            _ => {}
        }
    }

    fn char_event(&mut self, c: char, m: KeyMods, _repeat: bool) {
        if !c.is_control() && !m.ctrl && !m.logo {
            self.input.typed.push(c);
        }
    }

    fn key_down_event(&mut self, k: KeyCode, m: KeyMods, repeat: bool) {
        // global keys
        if !repeat {
            match k {
                KeyCode::F11 => {
                    self.settings.fullscreen = !self.settings.fullscreen;
                    window::set_fullscreen(self.settings.fullscreen);
                    return;
                }
                KeyCode::F10 => {
                    self.settings.show_fps = !self.settings.show_fps;
                    return;
                }
                KeyCode::F8 => {
                    self.settings.mouse_buttons = !self.settings.mouse_buttons;
                    let msg = if self.settings.mouse_buttons { "Mouse buttons hit: on" } else { "Mouse buttons hit: off (keyboard only)" };
                    self.toast(msg, ui::BLUE);
                    return;
                }
                _ => {}
            }
        }
        if let Some(slot) = self.rebind {
            if !repeat {
                if k != KeyCode::Escape {
                    match slot {
                        0 => self.settings.key1 = key_name(k),
                        1 => self.settings.key2 = key_name(k),
                        _ => self.settings.key_restart = key_name(k),
                    }
                }
                self.rebind = None;
            }
            return;
        }
        if self.screen == Screen::Play {
            self.play_key_event(k, repeat, true);
        } else {
            self.input.keys.push((k, m));
        }
    }

    fn key_up_event(&mut self, k: KeyCode, _m: KeyMods) {
        if self.screen == Screen::Play {
            self.play_key_event(k, false, false);
        }
    }

    fn files_dropped_event(&mut self) {
        let n = window::dropped_file_count();
        let paths: Vec<PathBuf> = (0..n).filter_map(window::dropped_file_path).collect();
        if paths.is_empty() {
            return;
        }
        self.start_import(paths);
    }

    fn quit_requested_event(&mut self) {
        self.save_all();
    }
}

fn parse_cli() -> Cli {
    let mut cli = Cli::default();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--play" => cli.play = true,
            "--auto" => cli.auto = true,
            "-h" | "--help" => {
                println!(
                    "osu-offline [FILES...]\n\n  FILES      .osz / .osu files or folders to import\n  --play     start the selected beatmap right away\n  --auto     with --play: let the autoplay bot play it\n\nData folder: set OSU_OFFLINE_DATA to change it, or create a 'data' folder next to the executable."
                );
                std::process::exit(0);
            }
            _ => cli.paths.push(PathBuf::from(a)),
        }
    }
    cli
}

fn main() {
    let cli = parse_cli();
    let data_dir = settings::data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let settings = Settings::load(&data_dir.join("settings.json"));

    // A crash log next to the data helps when the console window is hidden.
    let log_path = data_dir.join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::write(&log_path, format!("{info}\n"));
        eprintln!("{info}");
    }));

    let conf = conf::Conf {
        window_title: "osu-offline".to_string(),
        window_width: 1280,
        window_height: 720,
        high_dpi: true,
        fullscreen: settings.fullscreen,
        sample_count: std::env::var("OSU_OFFLINE_MSAA").ok().and_then(|v| v.parse().ok()).unwrap_or(4),
        window_resizable: true,
        platform: conf::Platform { swap_interval: Some(if settings.vsync { 1 } else { 0 }), ..Default::default() },
        ..Default::default()
    };
    start(conf, move || Box::new(App::new(cli, settings, data_dir)));
}
