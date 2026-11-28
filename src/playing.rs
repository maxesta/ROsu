//! The gameplay screen: clock and audio sync, input timestamps, rendering and the pause/fail menus.

use crate::audio::Fx;
use crate::gfx::*;
use crate::results::{ReplayData, ResultState};
use crate::ui::{self, BtnKind};
use crate::{key_name, App, Screen};
use miniquad::{date, KeyCode};
use osu_offline::beatmap::{Beatmap, Vec2};
use osu_offline::library::MapEntry;
use osu_offline::play::{mods, rate_of, Autoplay, Game, GameEvent, Head, Judge, PKind, PObj, PlayMap, SKind, FOLLOW_SCALE};
use osu_offline::pp::PpCalc;
use osu_offline::replay::{self, Recorder};
use osu_offline::scores::ScoreRec;
use std::collections::VecDeque;
use std::sync::Arc;

const FADE_OUT_MS: f64 = 260.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Playing,
    Paused,
    Resuming,
    Failed,
}

#[derive(Clone, Copy)]
enum EffKind {
    Burst(f32),
    Flash(f32),
    Pop(&'static str),
}

struct Effect {
    kind: EffKind,
    pos: Vec2,
    born: f64,
    life: f64,
    color: Color,
}

pub struct PlayState {
    pub entry: MapEntry,
    pub pm: Arc<PlayMap>,
    pub game: Game,
    auto: Option<Autoplay>,
    rate: f64,
    /// Map time in ms at `wall_last`.
    clock: f64,
    wall_last: f64,
    phase: Phase,
    /// True while a menu is up (the system cursor is shown then).
    pub paused: bool,
    pub finished: bool,
    has_audio: bool,
    music_started: bool,
    music_done: bool,
    synced: bool,
    music_t0: f64,
    resume_at: f64,
    fail_wall: f64,
    end_wall: Option<f64>,
    born: f64,
    effects: Vec<Effect>,
    trail: VecDeque<(f32, f32, f64)>,
    pub errors: Vec<f32>,
    err_marks: VecDeque<(f64, f32)>,
    render_first: usize,
    slider_pts: Vec<Option<Vec<(f32, f32)>>>,
    vis: Vec<usize>,
    tmp: Vec<(f32, f32)>,
    keys_down: [bool; 4],
    key_counts: [u32; 4],
    score_shown: f64,
    health_shown: f32,
    combo_pop: f64,
    last_combo: u32,
    follow_anim: f32,
    /// Input for the replay export (nothing is recorded while autoplay drives).
    rec: Recorder,
}

impl PlayState {
    fn clock_at(&self, wall: f64) -> f64 {
        if self.phase == Phase::Playing {
            self.clock + (wall - self.wall_last).max(0.0) * 1000.0 * self.rate
        } else {
            self.clock
        }
    }

    fn can_skip(&self) -> bool {
        self.phase == Phase::Playing && self.pm.first_time - self.clock > 5000.0
    }
}

/// The replay key bits for the four input slots (keyboard keys also set the mouse bit, as in osu!).
fn key_mask(down: &[bool; 4]) -> u8 {
    let bits = [replay::K1 | replay::M1, replay::K2 | replay::M2, replay::M1, replay::M2];
    (0..4).filter(|&i| down[i]).fold(0, |m, i| m | bits[i])
}

enum Act {
    None,
    Quit,
    Retry,
}

#[derive(Clone, Copy)]
struct View {
    ox: f32,
    oy: f32,
    s: f32,
}

impl View {
    fn new(vw: f32, vh: f32) -> View {
        let s = (vh * 0.8 / 384.0).min(vw * 0.86 / 512.0);
        View { ox: (vw - 512.0 * s) / 2.0, oy: (vh - 384.0 * s) / 2.0 + vh * 0.025, s }
    }
    fn p(&self, v: Vec2) -> (f32, f32) {
        (self.ox + v.x * self.s, self.oy + v.y * self.s)
    }
    fn p2(&self, v: (f32, f32)) -> (f32, f32) {
        (self.ox + v.0 * self.s, self.oy + v.1 * self.s)
    }
    fn to_map(&self, x: f32, y: f32) -> Vec2 {
        Vec2::new((x - self.ox) / self.s, (y - self.oy) / self.s)
    }
}

fn combo_color(pm: &PlayMap, o: &PObj) -> Color {
    let c = pm.colors[o.color % pm.colors.len().max(1)];
    rgba(c[0], c[1], c[2], 255)
}

/// Digits drawn in fixed-width cells so a changing score does not wobble.
fn text_mono(g: &mut Gfx, right: f32, yc: f32, size: f32, c: Color, s: &str) {
    let cell = size * 0.6;
    let mut x = right;
    for ch in s.chars().rev() {
        x -= cell;
        g.text_center(x + cell / 2.0, yc, size, c, &ch.to_string());
    }
}

pub(crate) fn draw_hitcircle(g: &mut Gfx, c: (f32, f32), r: f32, col: Color, num: Option<u32>, a: f32, outline: Color) {
    if a <= 0.01 {
        return;
    }
    let body = alpha(mix(col, BLACK, 0.12), a);
    g.disc(c.0, c.1, r, body, 0.5);
    let t = (r * 0.1).max(2.0);
    g.ring(c.0, c.1, r, t, alpha(outline, a));
    if let Some(n) = num {
        g.text_center(c.0, c.1, r * 0.95, alpha(WHITE, a), &n.to_string());
    }
}

fn draw_arrow(g: &mut Gfx, c: (f32, f32), dir: (f32, f32), r: f32, a: f32) {
    g.disc(c.0, c.1, r * 0.9, alpha(rgba(20, 16, 36, 255), a * 0.75), 0.0);
    g.ring(c.0, c.1, r * 0.9, (r * 0.07).max(1.5), alpha(WHITE, a));
    let s = r * 0.42;
    let tip = (c.0 + dir.0 * s, c.1 + dir.1 * s);
    let back = (c.0 - dir.0 * s * 0.6, c.1 - dir.1 * s * 0.6);
    let n = (-dir.1, dir.0);
    let w = s * 0.85;
    let th = (r * 0.12).max(2.0);
    let col = alpha(WHITE, a);
    g.line((back.0 + n.0 * w, back.1 + n.1 * w), tip, th, col);
    g.line((back.0 - n.0 * w, back.1 - n.1 * w), tip, th, col);
}

fn hit_error_color(err: f32, pm: &PlayMap) -> Color {
    let e = err.abs() as f64;
    if e <= pm.w300 {
        rgba(110, 200, 255, 255)
    } else if e <= pm.w100 {
        rgba(136, 218, 94, 255)
    } else {
        rgba(255, 190, 70, 255)
    }
}

impl App {
    // ------------------------------------------------------------------ start / stop

    pub fn start_play(&mut self) {
        let Some(ei) = self.cur_entry_idx() else { return };
        let entry = self.lib.maps[ei].clone();
        self.begin_play(entry);
    }

    pub fn begin_play(&mut self, entry: MapEntry) {
        let bytes = match std::fs::read(entry.osu_path()) {
            Ok(b) => b,
            Err(e) => {
                self.toast(format!("Cannot open the beatmap file: {e}"), ui::RED);
                return;
            }
        };
        let bm = match Beatmap::parse_bytes(&bytes) {
            Ok(b) => b,
            Err(e) => {
                self.toast(format!("Cannot read this beatmap: {e}"), ui::RED);
                return;
            }
        };
        let mods_bits = self.mods;
        let mut pm = PlayMap::new(&bm, mods_bits);
        if let Some(colors) = self.settings.combo_override() {
            pm.colors = colors;
        }
        let pm = Arc::new(pm);
        if pm.objs.is_empty() {
            self.toast("This beatmap has no hit objects", ui::RED);
            return;
        }
        let rate = rate_of(mods_bits);
        let mut has_audio = false;
        self.audio.stop_music();
        match entry.audio_path() {
            Some(p) => match self.audio.play_music(&p, 0.0, rate as f32, true, 1.0, 0) {
                Ok(()) => has_audio = true,
                Err(e) => {
                    if self.audio.available() {
                        self.toast(format!("No music: {e}"), ui::YELLOW);
                    }
                }
            },
            None => self.toast("Audio file not found — playing without music", ui::YELLOW),
        }
        let bg = if self.settings.show_background { entry.background_path() } else { None };
        self.request_bg(bg);

        let game = Game::new(pm.clone());
        let auto = if mods_bits & mods::AUTO != 0 { Some(Autoplay::new(&pm)) } else { None };
        let n = pm.objs.len();
        let now = date::now();
        let mut rec = Recorder::new();
        if auto.is_none() {
            let p = View::new(self.gfx.vw, self.gfx.vh).to_map(self.input.mx, self.input.my);
            rec.mouse(pm.start_time, p.x, p.y);
        }
        self.settings.last_map = entry.md5.clone();
        if std::env::var_os("OSU_OFFLINE_TRACE").is_some() {
            eprintln!("[trace] play_start wall={:.4} start_time={:.1} rate={:.3}", now, pm.start_time, rate);
        }
        self.play = Some(Box::new(PlayState {
            entry,
            clock: pm.start_time,
            pm,
            game,
            auto,
            rate,
            wall_last: now,
            phase: Phase::Playing,
            paused: false,
            finished: false,
            has_audio,
            music_started: false,
            music_done: false,
            synced: false,
            music_t0: 0.0,
            resume_at: 0.0,
            fail_wall: 0.0,
            end_wall: None,
            born: now,
            effects: Vec::new(),
            trail: VecDeque::new(),
            errors: Vec::new(),
            err_marks: VecDeque::new(),
            render_first: 0,
            slider_pts: vec![None; n],
            vis: Vec::new(),
            tmp: Vec::new(),
            keys_down: [false; 4],
            key_counts: [0; 4],
            score_shown: 0.0,
            health_shown: 1.0,
            combo_pop: 0.0,
            last_combo: 0,
            follow_anim: 0.0,
            rec,
        }));
        self.screen = Screen::Play;
        self.overlay = crate::Overlay::None;
        self.sel.preview_key.clear();
        self.result = None;
    }

    fn leave_play(&mut self) {
        self.audio.stop_music();
        self.play = None;
        self.enter_select();
    }

    // ------------------------------------------------------------------ frame update

    pub fn update_play(&mut self) {
        let Some(mut ps) = self.play.take() else {
            self.enter_select();
            return;
        };
        self.step_play(&mut ps);
        if ps.finished {
            self.finish_play(*ps);
        } else {
            self.play = Some(ps);
        }
    }

    fn step_play(&mut self, ps: &mut PlayState) {
        let wall = date::now();
        match ps.phase {
            Phase::Playing => {
                let dt = (wall - ps.wall_last).max(0.0);
                ps.wall_last = wall;
                ps.clock += dt * 1000.0 * ps.rate;

                if ps.has_audio {
                    if !ps.music_started && ps.clock >= 0.0 {
                        self.audio.set_paused(false);
                        ps.music_started = true;
                        ps.music_t0 = ps.clock;
                    }
                    if ps.music_started && !ps.music_done {
                        if self.audio.music_ended() {
                            ps.music_done = true;
                        } else if let Some(mp) = self.audio.music_pos_ms() {
                            let err = mp - ps.clock;
                            if !ps.synced {
                                // the player reports 0 until it has really started pulling samples
                                if mp > 1.0 && ps.clock - ps.music_t0 > 40.0 {
                                    if err.abs() < 600.0 {
                                        ps.clock = mp;
                                    }
                                    ps.synced = true;
                                }
                            } else if err.abs() > 90.0 {
                                ps.clock = mp;
                            } else {
                                ps.clock += err * 0.06;
                            }
                        }
                    }
                }

                let t = ps.clock - self.settings.offset_ms as f64;
                match &mut ps.auto {
                    Some(a) => a.drive(&mut ps.game, t),
                    None => ps.game.advance(t),
                }
                self.process_events(ps);

                if ps.game.failed {
                    ps.phase = Phase::Failed;
                    ps.paused = true;
                    ps.fail_wall = wall;
                    self.audio.stop_music();
                    self.audio.fx(Fx::Fail, 1.0);
                } else if ps.game.finished() {
                    let ended = *ps.end_wall.get_or_insert(wall);
                    if wall - ended >= 1.3 {
                        ps.finished = true;
                    }
                }
            }
            Phase::Resuming => {
                if wall >= ps.resume_at {
                    ps.phase = Phase::Playing;
                    ps.paused = false;
                    ps.wall_last = wall;
                    if ps.music_started {
                        self.audio.set_paused(false);
                    }
                }
            }
            Phase::Paused | Phase::Failed => {}
        }
    }

    fn process_events(&mut self, ps: &mut PlayState) {
        let wall = date::now();
        let n = ps.game.events.len();
        if n == 0 {
            return;
        }
        let pm = ps.pm.clone();
        for k in 0..n {
            let ev = ps.game.events[k];
            match ev {
                GameEvent::Hit { obj, judge, pos, time } => {
                    let o = &pm.objs[obj];
                    let col = combo_color(&pm, o);
                    match &o.kind {
                        PKind::Circle => {
                            if judge != Judge::Miss {
                                self.audio.fx(Fx::Hit, 1.0);
                                let err = (time - o.time) as f32;
                                ps.errors.push(err);
                                ps.err_marks.push_back((wall, err));
                                ps.effects.push(Effect { kind: EffKind::Burst(1.0), pos, born: wall, life: 0.35, color: col });
                            }
                        }
                        PKind::Spinner { .. } => {
                            if judge != Judge::Miss {
                                self.audio.fx(Fx::Bonus, 1.0);
                            }
                        }
                        PKind::Slider(_) => {}
                    }
                    let pop = match judge {
                        Judge::Great => None,
                        Judge::Ok => Some(("100", ui::GREEN)),
                        Judge::Meh => Some(("50", ui::BLUE)),
                        Judge::Miss => {
                            self.audio.fx(Fx::Miss, 1.0);
                            Some(("X", ui::RED))
                        }
                    };
                    if let Some((text, color)) = pop {
                        if !matches!(o.kind, PKind::Spinner { .. }) || judge != Judge::Miss {
                            ps.effects.push(Effect { kind: EffKind::Pop(text), pos, born: wall, life: 0.7, color });
                        }
                    }
                }
                GameEvent::SliderHead { obj, pos, time } => {
                    let o = &pm.objs[obj];
                    self.audio.fx(Fx::Hit, 1.0);
                    let err = (time - o.time) as f32;
                    ps.errors.push(err);
                    ps.err_marks.push_back((wall, err));
                    let col = combo_color(&pm, o);
                    ps.effects.push(Effect { kind: EffKind::Burst(1.0), pos, born: wall, life: 0.35, color: col });
                }
                GameEvent::SliderTick { pos, .. } => {
                    self.audio.fx(Fx::Tick, 1.0);
                    ps.effects.push(Effect { kind: EffKind::Flash(0.4), pos, born: wall, life: 0.22, color: WHITE });
                }
                GameEvent::SliderRepeat { pos, .. } => {
                    self.audio.fx(Fx::Hit, 0.55);
                    ps.effects.push(Effect { kind: EffKind::Flash(0.9), pos, born: wall, life: 0.3, color: WHITE });
                }
                GameEvent::SliderTail { pos, .. } => {
                    self.audio.fx(Fx::Tick, 1.0);
                    ps.effects.push(Effect { kind: EffKind::Flash(0.7), pos, born: wall, life: 0.3, color: WHITE });
                }
                GameEvent::SliderBreak { .. } => self.audio.fx(Fx::Miss, 0.5),
                GameEvent::SpinnerBonus { .. } => self.audio.fx(Fx::Bonus, 0.8),
                GameEvent::ComboBreak { .. } | GameEvent::Fail { .. } => {}
            }
        }
        ps.game.events.clear();
        while ps.err_marks.len() > 40 {
            ps.err_marks.pop_front();
        }
        if ps.effects.len() > 96 {
            let drop = ps.effects.len() - 96;
            ps.effects.drain(..drop);
        }
    }

    // ------------------------------------------------------------------ input

    pub fn play_mouse_move(&mut self) {
        let Some(mut ps) = self.play.take() else { return };
        if ps.phase == Phase::Playing && ps.auto.is_none() {
            let v = View::new(self.gfx.vw, self.gfx.vh);
            let pos = v.to_map(self.input.mx, self.input.my);
            let wall = date::now();
            let t = (ps.clock_at(wall) - self.settings.offset_ms as f64).max(ps.game.now);
            ps.game.cursor_move(t, pos);
            ps.rec.mouse(t, pos.x, pos.y);
            self.process_events(&mut ps);
        }
        self.play = Some(ps);
    }

    /// slot: 0/1 keyboard keys, 2/3 mouse buttons
    pub fn play_key(&mut self, slot: u8, down: bool) {
        let Some(mut ps) = self.play.take() else { return };
        if ps.phase == Phase::Playing && ps.auto.is_none() {
            let wall = date::now();
            let t = (ps.clock_at(wall) - self.settings.offset_ms as f64).max(ps.game.now);
            let i = slot as usize & 3;
            if down {
                if !ps.keys_down[i] {
                    ps.keys_down[i] = true;
                    ps.key_counts[i] += 1;
                    ps.game.key_press(t, slot);
                }
            } else if ps.keys_down[i] {
                ps.keys_down[i] = false;
                ps.game.key_release(t, slot);
            }
            ps.rec.keys(t, key_mask(&ps.keys_down));
            // sounds right away, not on the next frame
            self.process_events(&mut ps);
        }
        self.play = Some(ps);
    }

    pub fn play_key_event(&mut self, k: KeyCode, repeat: bool, down: bool) {
        let name = key_name(k);
        let slot = if name == self.settings.key1 {
            Some(0)
        } else if name == self.settings.key2 {
            Some(1)
        } else {
            None
        };
        if let Some(s) = slot {
            if !repeat {
                self.play_key(s, down);
            }
            return;
        }
        if !down || repeat {
            return;
        }
        if name == self.settings.key_restart {
            self.restart_play();
            return;
        }
        match k {
            KeyCode::Escape => self.toggle_pause(),
            KeyCode::Space => self.try_skip(),
            _ => {}
        }
    }

    /// Instant restart of the map that is being played (nothing is saved for the abandoned attempt).
    fn restart_play(&mut self) {
        let Some(ps) = self.play.take() else { return };
        let entry = ps.entry.clone();
        drop(ps);
        self.begin_play(entry);
    }

    fn toggle_pause(&mut self) {
        let Some(mut ps) = self.play.take() else { return };
        let wall = date::now();
        match ps.phase {
            Phase::Playing => {
                if !ps.game.finished() {
                    ps.clock = ps.clock_at(wall);
                    ps.phase = Phase::Paused;
                    ps.paused = true;
                    self.audio.set_paused(true);
                    let t = ps.clock.max(ps.game.now);
                    for i in 0..4 {
                        if ps.keys_down[i] {
                            ps.keys_down[i] = false;
                            ps.game.key_release(t, i as u8);
                        }
                    }
                    ps.rec.keys(t, 0);
                }
            }
            Phase::Paused => {
                ps.phase = Phase::Resuming;
                ps.resume_at = wall + 1.2;
            }
            Phase::Resuming => {
                ps.phase = Phase::Paused;
            }
            Phase::Failed => {
                self.play = Some(ps);
                self.leave_play();
                return;
            }
        }
        self.play = Some(ps);
    }

    fn try_skip(&mut self) {
        let Some(mut ps) = self.play.take() else { return };
        if ps.can_skip() {
            let target = ps.pm.first_time - 2500.0;
            ps.clock = target;
            ps.wall_last = date::now();
            if ps.has_audio {
                let rate = ps.rate as f32;
                if let Some(path) = ps.entry.audio_path() {
                    match self.audio.play_music(&path, target.max(0.0), rate, false, 1.0, 0) {
                        Ok(()) => {
                            ps.music_started = true;
                            ps.music_done = false;
                            ps.synced = false;
                            ps.music_t0 = target;
                        }
                        Err(_) => ps.has_audio = false,
                    }
                }
            }
        }
        self.play = Some(ps);
    }

    // ------------------------------------------------------------------ finishing

    fn finish_play(&mut self, ps: PlayState) {
        self.audio.stop_music();
        let stats = ps.game.stats.clone();
        let mods_bits = ps.pm.mods;
        let auto = ps.game.is_auto();
        let entry = ps.entry.clone();
        let calc = std::fs::read(entry.osu_path()).ok().and_then(|b| PpCalc::new(&b, mods_bits).ok());
        let (pp, max_pp, stars) = match &calc {
            Some(c) => (c.pp(&stats), c.max_pp(), c.stars()),
            None => (0.0, 0.0, entry.stars),
        };
        let rank = ps.game.result_rank();
        let total_before = self.scores.total_pp();
        let mut saved = false;
        let mut new_best = false;
        if !auto {
            let prev = self.scores.best_score(&entry.md5);
            new_best = prev.map_or(true, |p| (stats.score as u64) > p);
            let rec = ScoreRec::new(&entry.md5, mods_bits, &stats, ps.pm.max_combo, pp, stars);
            saved = self.scores.add(rec);
            if !saved {
                self.toast("Could not write scores.jsonl — the score was kept in memory only", ui::YELLOW);
            }
        }
        let total_after = self.scores.total_pp();
        let replay = if auto {
            None
        } else {
            let frames = ps.rec.finish();
            let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            (!frames.is_empty()).then_some(ReplayData { frames, timestamp, exported: None })
        };
        let mut rs = Box::new(ResultState {
            entry,
            stats,
            mods: mods_bits,
            rank,
            pp,
            max_pp,
            stars,
            saved,
            new_best,
            auto,
            errors: ps.errors,
            w300: ps.pm.w300,
            w100: ps.pm.w100,
            w50: ps.pm.w50,
            map_combo: ps.pm.max_combo,
            total_before,
            total_after,
            born: date::now(),
            replay,
        });
        if self.settings.save_replays {
            self.export_replay(&mut rs, false);
        }
        self.result = Some(rs);
        self.play = None;
        self.screen = Screen::Results;
    }

    // ------------------------------------------------------------------ drawing

    pub fn draw_play(&mut self) {
        let Some(mut ps) = self.play.take() else {
            self.enter_select();
            return;
        };
        let act = self.render_play(&mut ps);
        match act {
            Act::None => self.play = Some(ps),
            Act::Quit => {
                self.play = None;
                self.leave_play();
            }
            Act::Retry => {
                let entry = ps.entry.clone();
                drop(ps);
                self.begin_play(entry);
            }
        }
    }

    fn render_play(&mut self, ps: &mut PlayState) -> Act {
        let wall = date::now();
        let (vw, vh) = (self.gfx.vw, self.gfx.vh);
        let v = View::new(vw, vh);
        let vt = ps.clock_at(wall);
        let pm = ps.pm.clone();
        let hd = pm.mods & mods::HD != 0;
        let dt = self.dt;

        // ---- background
        let dim = self.settings.dim;
        let in_break = pm.breaks.iter().any(|&(a, b)| vt >= a && vt <= b);
        if self.settings.show_background && self.gfx.has_background() {
            let k = (255.0 * (1.0 - dim * if in_break { 0.6 } else { 1.0 })) as u8;
            self.gfx.background(self.bg.size.0, self.bg.size.1, rgba(k, k, k, 255));
        } else {
            let k = (40.0 * (1.0 - dim * 0.5)) as u8;
            self.gfx.rect_grad(0.0, 0.0, vw, vh, rgba(k, k - k / 5, k + k / 3, 255), rgba(8, 7, 16, 255));
        }

        // ---- which objects are on screen
        while ps.render_first < pm.objs.len() {
            let i = ps.render_first;
            let o = &pm.objs[i];
            let st = &ps.game.st[i];
            if st.done && vt > o.end_time.max(st.hit_time) + FADE_OUT_MS + 80.0 {
                ps.slider_pts[i] = None;
                ps.render_first += 1;
            } else {
                break;
            }
        }
        ps.vis.clear();
        let mut i = ps.render_first;
        while i < pm.objs.len() && pm.objs[i].time - pm.preempt <= vt {
            let o = &pm.objs[i];
            let st = &ps.game.st[i];
            if !(st.done && vt > o.end_time.max(st.hit_time) + FADE_OUT_MS + 80.0) {
                ps.vis.push(i);
            }
            i += 1;
        }

        let r = pm.radius * v.s;
        let ol = self.settings.outline_rgb();
        let outline = rgba(ol[0], ol[1], ol[2], 255);
        let failing = ps.phase == Phase::Failed;
        let dark = if failing { 0.45 } else { 1.0 };
        let nvis = ps.vis.len().max(1) as f32;

        // follow circle animation target
        let mut want_follow = 0.0f32;
        for &i in &ps.vis {
            if let PKind::Slider(_) = &pm.objs[i].kind {
                let o = &pm.objs[i];
                if vt >= o.time && vt < o.end_time && ps.game.st[i].tracking {
                    want_follow = 1.0;
                }
            }
        }
        ps.follow_anim += (want_follow - ps.follow_anim) * (1.0 - (-dt * 18.0).exp());

        // ---- pass A: slider bodies (layer 1; depth keeps the nearest one)
        for (k, &i) in ps.vis.iter().enumerate() {
            let o = &pm.objs[i];
            let PKind::Slider(s) = &o.kind else { continue };
            let st = &ps.game.st[i];
            let a = slider_alpha(&pm, o, st.done, vt, hd) * dark;
            if a <= 0.01 {
                continue;
            }
            let pts = ps.slider_pts[i].get_or_insert_with(|| s.path.sub_polyline(0.0, s.path_len).iter().map(|p| (p.x, p.y)).collect());
            ps.tmp.clear();
            ps.tmp.extend(pts.iter().map(|p| v.p2(*p)));
            let col = mix(combo_color(&pm, o), rgba(8, 6, 18, 255), 0.55);
            let z = 0.04 + 0.7 * (k as f32 / nvis);
            self.gfx.slider_body(&ps.tmp, r, alpha(col, a), z, 0.78);
        }

        // ---- pass B: everything else, earlier objects on top
        for k in (0..ps.vis.len()).rev() {
            let i = ps.vis[k];
            let o = &pm.objs[i];
            let st = ps.game.st[i].clone();
            let col = combo_color(&pm, o);
            let g = &mut self.gfx;
            match &o.kind {
                PKind::Circle => {
                    if !st.done {
                        let a = circle_alpha(&pm, o, vt, hd) * dark;
                        let c = v.p(o.pos);
                        draw_hitcircle(g, c, r, col, Some(o.num), a, outline);
                        if !hd {
                            let p = ((vt - (o.time - pm.preempt)) / pm.preempt).clamp(0.0, 1.0) as f32;
                            let ar = r * (1.0 + 3.0 * (1.0 - p));
                            if ar > r * 1.02 {
                                g.ring(c.0, c.1, ar, (r * 0.07).max(2.0), alpha(mix(col, WHITE, 0.35), a));
                            }
                        }
                    } else {
                        let age = vt - st.hit_time;
                        let c = v.p(o.pos);
                        if st.judge == Some(Judge::Miss) {
                            let p = (age / 160.0).clamp(0.0, 1.0) as f32;
                            draw_hitcircle(g, c, r, col, Some(o.num), (1.0 - p) * 0.6 * dark, outline);
                        } else if !hd {
                            let p = (age / FADE_OUT_MS).clamp(0.0, 1.0) as f32;
                            let e = 1.0 - (1.0 - p) * (1.0 - p);
                            draw_hitcircle(g, c, r * (1.0 + 0.35 * e), col, None, (1.0 - p) * 0.9 * dark, outline);
                        }
                    }
                }
                PKind::Slider(s) => {
                    let a = slider_alpha(&pm, o, st.done, vt, hd) * dark;
                    if a > 0.01 {
                        // reverse arrows
                        let mut rep_n = 0u32;
                        for (ei, ev) in s.events.iter().enumerate() {
                            match ev.kind {
                                SKind::Repeat => {
                                    rep_n += 1;
                                    if ei >= st.next_ev && !st.done {
                                        let at_end = rep_n % 2 == 1;
                                        let q = s.path.pos_at(if at_end { (s.path_len - 14.0).max(0.0) } else { 14.0f32.min(s.path_len) });
                                        let (dx, dy) = (q.x - ev.pos.x, q.y - ev.pos.y);
                                        let l = dx.hypot(dy).max(1e-4);
                                        draw_arrow(g, v.p(ev.pos), (dx / l, dy / l), r, a);
                                    }
                                }
                                SKind::Tick => {
                                    if ei >= st.next_ev && !st.done {
                                        let c = v.p(ev.pos);
                                        g.disc(c.0, c.1, r * 0.15, alpha(WHITE, a * 0.95), 0.0);
                                    }
                                }
                                SKind::Tail => {}
                            }
                        }
                        // head
                        if !st.done && st.head == Head::Pending {
                            let ha = circle_alpha(&pm, o, vt, hd).max(if vt > o.time { a } else { 0.0 }) * dark;
                            let c = v.p(o.pos);
                            draw_hitcircle(g, c, r, col, Some(o.num), ha, outline);
                            if !hd && vt < o.time {
                                let p = ((vt - (o.time - pm.preempt)) / pm.preempt).clamp(0.0, 1.0) as f32;
                                let ar = r * (1.0 + 3.0 * (1.0 - p));
                                if ar > r * 1.02 {
                                    g.ring(c.0, c.1, ar, (r * 0.07).max(2.0), alpha(mix(col, WHITE, 0.35), ha));
                                }
                            }
                        }
                        // ball and follow circle
                        if vt >= o.time && vt < o.end_time && !st.done {
                            let bp = v.p(s.ball_pos(vt - o.time));
                            let fr = r * (1.0 + (FOLLOW_SCALE - 1.0) * ps.follow_anim);
                            g.disc(bp.0, bp.1, fr, rgba(255, 255, 255, (20.0 * ps.follow_anim) as u8), 0.0);
                            g.ring(bp.0, bp.1, fr, (r * 0.07).max(2.0), rgba(255, 255, 255, (110.0 + 120.0 * ps.follow_anim) as u8));
                            g.disc(bp.0, bp.1, r * 0.92, mix(col, BLACK, 0.2), 0.45);
                            g.ring(bp.0, bp.1, r * 0.92, (r * 0.09).max(2.0), outline);
                        }
                    }
                }
                PKind::Spinner { required_rotations } => {
                    draw_spinner(g, &v, vt, o, &st, *required_rotations, vw, vh, dark);
                }
            }
        }

        // ---- effects
        ps.effects.retain(|e| wall - e.born < e.life);
        for e in &ps.effects {
            let p = ((wall - e.born) / e.life).clamp(0.0, 1.0) as f32;
            let c = v.p(e.pos);
            match e.kind {
                EffKind::Burst(sz) => {
                    let rr = r * sz * (1.0 + 0.5 * p);
                    self.gfx.ring(c.0, c.1, rr, (r * 0.14).max(2.0), alpha(mix(e.color, WHITE, 0.4), (1.0 - p) * 0.85));
                }
                EffKind::Flash(sz) => {
                    self.gfx.disc(c.0, c.1, r * sz * (0.6 + 0.8 * p), alpha(e.color, (1.0 - p) * 0.5), 0.0);
                }
                EffKind::Pop(text) => {
                    let a = if p < 0.15 { p / 0.15 } else { 1.0 - (p - 0.15) / 0.85 };
                    self.gfx.text_center(c.0, c.1 + r * 0.2 - 18.0 * p, 28.0, alpha(e.color, a.clamp(0.0, 1.0)), text);
                }
            }
        }

        // ---- cursor trail and cursor
        let (cx, cy) = if ps.auto.is_some() { v.p(ps.game.cursor) } else { (self.input.mx, self.input.my) };
        if ps.phase == Phase::Playing {
            ps.trail.push_back((cx, cy, wall));
        }
        while ps.trail.front().map_or(false, |t| wall - t.2 > 0.2) || ps.trail.len() > 40 {
            ps.trail.pop_front();
        }
        let cr = 12.0 * self.settings.cursor_scale;
        let cc = self.settings.cursor_rgb();
        if ps.phase == Phase::Playing || ps.phase == Phase::Resuming {
            for &(tx, ty, tw) in ps.trail.iter() {
                let age = ((wall - tw) / 0.2) as f32;
                let a = (1.0 - age).clamp(0.0, 1.0);
                self.gfx.disc(tx, ty, cr * (0.55 + 0.35 * (1.0 - age)), rgba(cc[0], cc[1], cc[2], (a * a * 90.0) as u8), 0.0);
            }
            let pressed = ps.keys_down.iter().any(|&d| d) || (ps.auto.is_some() && ps.game.any_key());
            let rr = if pressed { cr * 1.18 } else { cr };
            self.gfx.disc(cx, cy, rr, rgba(cc[0], cc[1], cc[2], 150), 0.0);
            self.gfx.ring(cx, cy, rr, (rr * 0.16).max(2.0), WHITE);
            self.gfx.disc(cx, cy, rr * 0.14, WHITE, 0.0);
        }

        // ---- HUD
        self.draw_hud(ps, vt, wall, vw, vh);

        // ---- start fade and fail tint
        let since = (wall - ps.born) as f32;
        if since < 0.5 {
            self.gfx.rect(0.0, 0.0, vw, vh, rgba(0, 0, 0, ((1.0 - since / 0.5) * 255.0) as u8));
        }
        if failing {
            let p = ((wall - ps.fail_wall) / 0.8).clamp(0.0, 1.0) as f32;
            self.gfx.rect(0.0, 0.0, vw, vh, rgba(120, 0, 0, (p * 110.0) as u8));
        }

        // ---- menus
        let mut act = Act::None;
        match ps.phase {
            Phase::Paused => match self.pause_menu("Paused", true) {
                MenuAct::Continue => {
                    ps.phase = Phase::Resuming;
                    ps.resume_at = wall + 1.2;
                }
                MenuAct::Retry => act = Act::Retry,
                MenuAct::Quit => act = Act::Quit,
                MenuAct::None => {}
            },
            Phase::Failed => {
                if wall - ps.fail_wall > 0.6 {
                    match self.pause_menu("You failed", false) {
                        MenuAct::Retry => act = Act::Retry,
                        MenuAct::Quit => act = Act::Quit,
                        _ => {}
                    }
                }
            }
            Phase::Resuming => {
                let left = (ps.resume_at - wall).max(0.0);
                self.gfx.rect(0.0, 0.0, vw, vh, rgba(0, 0, 0, 70));
                self.gfx.text_center(vw / 2.0, vh / 2.0, 64.0, WHITE, &format!("{}", left.ceil() as i32));
            }
            Phase::Playing => {}
        }
        act
    }

    fn pause_menu(&mut self, title: &str, can_continue: bool) -> MenuAct {
        let (vw, vh) = (self.gfx.vw, self.gfx.vh);
        self.gfx.rect(0.0, 0.0, vw, vh, rgba(0, 0, 0, 165));
        self.gfx.text_center(vw / 2.0, vh * 0.27, 44.0, WHITE, title);
        let (bw, bh, gap) = (360.0, 58.0, 16.0);
        let x = (vw - bw) / 2.0;
        let mut y = vh * 0.38;
        let mut act = MenuAct::None;
        if can_continue {
            if ui::button(&mut self.gfx, &self.input, x, y, bw, bh, "Continue", BtnKind::Primary) {
                act = MenuAct::Continue;
            }
            y += bh + gap;
        }
        if ui::button(&mut self.gfx, &self.input, x, y, bw, bh, "Retry", if can_continue { BtnKind::Normal } else { BtnKind::Primary }) {
            act = MenuAct::Retry;
        }
        y += bh + gap;
        if ui::button(&mut self.gfx, &self.input, x, y, bw, bh, "Back to song select", BtnKind::Normal) {
            act = MenuAct::Quit;
        }
        let hint = if can_continue { "Esc to continue" } else { "Esc to leave" };
        self.gfx.text_center(vw / 2.0, y + bh + 36.0, 14.0, ui::DIM, hint);
        // Esc is handled by `toggle_pause` (key events are delivered straight to the play screen)
        act
    }

    fn draw_hud(&mut self, ps: &mut PlayState, vt: f64, wall: f64, vw: f32, vh: f32) {
        let pm = ps.pm.clone();
        let st = &ps.game.stats;
        let dt = self.dt;

        // smoothed score / health
        ps.score_shown += (st.score - ps.score_shown) * (1.0 - (-dt * 14.0).exp()) as f64;
        if (st.score - ps.score_shown).abs() < 1.0 {
            ps.score_shown = st.score;
        }
        ps.health_shown += (ps.game.health - ps.health_shown) * (1.0 - (-dt * 12.0).exp());
        if st.combo > ps.last_combo {
            ps.combo_pop = wall;
        }
        ps.last_combo = st.combo;

        let g = &mut self.gfx;

        // song progress
        let prog = ((vt - pm.first_time) / (pm.last_time - pm.first_time).max(1.0)).clamp(0.0, 1.0) as f32;
        g.rect(0.0, 0.0, vw, 4.0, rgba(255, 255, 255, 26));
        g.rect(0.0, 0.0, vw * prog, 4.0, rgba(255, 102, 170, 210));

        // health
        let hw = (vw * 0.36).min(520.0);
        let h = ps.health_shown.clamp(0.0, 1.0);
        g.rrect(22.0, 18.0, hw + 4.0, 16.0, 8.0, rgba(0, 0, 0, 120));
        let hc = if h > 0.5 {
            ui::GREEN
        } else if h > 0.25 {
            ui::YELLOW
        } else {
            let pulse = 0.65 + 0.35 * ((wall * 9.0).sin() as f32);
            alpha(ui::RED, pulse)
        };
        if h > 0.0 {
            g.rrect(24.0, 20.0, (hw * h).max(12.0), 12.0, 6.0, hc);
        }

        // score + accuracy
        let score_txt = format!("{:08}", ps.score_shown as u64);
        text_mono(g, vw - 24.0, 40.0, 38.0, WHITE, &score_txt);
        g.text_right(vw - 24.0, 78.0, 20.0, rgba(230, 228, 250, 255), &format!("{:.2}%", st.accuracy() * 100.0));
        let ml = ui::mods_label(pm.mods);
        if !ml.is_empty() {
            g.text_right(vw - 24.0, 104.0, 16.0, ui::YELLOW, &ml);
        }
        if ps.game.is_auto() {
            g.text_center(vw / 2.0, 30.0, 18.0, rgba(255, 255, 255, 150), "AUTOPLAY");
        }

        // combo
        if st.combo > 0 {
            let pop = (1.0 - (wall - ps.combo_pop) / 0.16).clamp(0.0, 1.0);
            let size = if pop > 0.66 {
                54.0
            } else if pop > 0.33 {
                50.0
            } else {
                46.0
            };
            g.text_vc(26.0, vh - 54.0, size, WHITE, &format!("{}x", st.combo));
        }

        // map title during the intro
        if vt < pm.first_time {
            let a = (((pm.first_time - vt) / 800.0).clamp(0.0, 1.0)) as f32;
            let title = g.fit(&format!("{} - {}", ps.entry.artist, ps.entry.title), 20.0, vw * 0.7);
            g.text(26.0, 52.0, 20.0, alpha(WHITE, a), &title);
            g.text(26.0, 78.0, 16.0, alpha(ui::PINK, a), &ps.entry.version);
        }

        // hit-error bar
        let bx = vw / 2.0;
        let by = vh - 34.0;
        let half = 200.0f32;
        let ms = half / pm.w50 as f32;
        let zone = |g: &mut Gfx, w: f64, c: Color| {
            let ww = w as f32 * ms;
            g.rect(bx - ww, by - 3.0, ww * 2.0, 6.0, c);
        };
        zone(g, pm.w50, rgba(255, 190, 70, 60));
        zone(g, pm.w100, rgba(136, 218, 94, 90));
        zone(g, pm.w300, rgba(110, 200, 255, 120));
        while ps.err_marks.front().map_or(false, |m| wall - m.0 > 4.0) {
            ps.err_marks.pop_front();
        }
        for &(w, e) in ps.err_marks.iter() {
            let a = (1.0 - ((wall - w) / 4.0) as f32).clamp(0.0, 1.0);
            let x = bx + e.clamp(-(pm.w50 as f32), pm.w50 as f32) * ms;
            g.rect(x - 1.0, by - 9.0, 2.0, 18.0, alpha(hit_error_color(e, &pm), a));
        }
        g.rect(bx - 1.0, by - 11.0, 2.0, 22.0, rgba(255, 255, 255, 220));

        // key counters
        let labels = [self.settings.key1.clone(), self.settings.key2.clone(), "M1".to_string(), "M2".to_string()];
        let n = if self.settings.mouse_buttons { 4 } else { 2 };
        let ky = vh * 0.5 - 90.0;
        for i in 0..n {
            let y = ky + i as f32 * 52.0;
            let down = ps.keys_down[i];
            let bg = if down { rgba(255, 102, 170, 235) } else { rgba(0, 0, 0, 120) };
            g.rrect(vw - 66.0, y, 46.0, 46.0, 9.0, bg);
            let lab = if labels[i].chars().count() > 3 { labels[i].chars().take(3).collect::<String>() } else { labels[i].clone() };
            g.text_center(vw - 43.0, y + 15.0, 12.0, rgba(255, 255, 255, 200), &lab);
            g.text_center(vw - 43.0, y + 32.0, 17.0, WHITE, &ps.key_counts[i].to_string());
        }

        // skip hint
        if ps.can_skip() {
            let msg = "Press Space to skip";
            let w = g.text_width(msg, 18.0) + 40.0;
            g.rrect(vw - 24.0 - w, vh - 110.0, w, 40.0, 20.0, rgba(0, 0, 0, 150));
            g.text_center(vw - 24.0 - w / 2.0, vh - 90.0, 18.0, WHITE, msg);
        }
    }
}

enum MenuAct {
    None,
    Continue,
    Retry,
    Quit,
}

fn circle_alpha(pm: &PlayMap, o: &PObj, vt: f64, hd: bool) -> f32 {
    let appear = o.time - pm.preempt;
    if hd {
        let fin = (pm.preempt * 0.4).max(1.0);
        let a_in = ((vt - appear) / fin).clamp(0.0, 1.0);
        let fade_start = appear + fin;
        let a_out = 1.0 - ((vt - fade_start) / (pm.preempt * 0.3).max(1.0)).clamp(0.0, 1.0);
        (a_in * a_out) as f32
    } else {
        ((vt - appear) / pm.fade_in.max(1.0)).clamp(0.0, 1.0) as f32
    }
}

fn slider_alpha(pm: &PlayMap, o: &PObj, done: bool, vt: f64, hd: bool) -> f32 {
    let appear = o.time - pm.preempt;
    let fin = if hd { (pm.preempt * 0.4).max(1.0) } else { pm.fade_in.max(1.0) };
    let mut a = ((vt - appear) / fin).clamp(0.0, 1.0);
    if hd && vt > o.time {
        a *= 1.0 - ((vt - o.time) / (o.end_time - o.time).max(1.0)).clamp(0.0, 1.0);
    }
    if vt > o.end_time && done {
        a *= 1.0 - ((vt - o.end_time) / 200.0).clamp(0.0, 1.0);
    }
    a as f32
}

#[allow(clippy::too_many_arguments)]
fn draw_spinner(g: &mut Gfx, v: &View, vt: f64, o: &PObj, st: &osu_offline::play::ObjState, required: u32, vw: f32, vh: f32, dark: f32) {
    let appear = o.time - 250.0;
    if vt < appear || vt > o.end_time + 220.0 {
        return;
    }
    let fade_in = ((vt - appear) / 250.0).clamp(0.0, 1.0) as f32;
    let fade_out = if vt > o.end_time { 1.0 - ((vt - o.end_time) / 220.0).clamp(0.0, 1.0) as f32 } else { 1.0 };
    let a = fade_in * fade_out * dark;
    let c = v.p(SPINNER_CENTER_VEC);
    let big = 150.0 * v.s;
    // shrinking timing ring
    let p = ((vt - o.time) / (o.end_time - o.time).max(1.0)).clamp(0.0, 1.0) as f32;
    g.ring(c.0, c.1, big * (1.0 - 0.9 * p).max(0.1), 3.0, alpha(rgba(255, 255, 255, 255), a * 0.55));
    g.ring(c.0, c.1, big, 5.0, alpha(rgba(255, 102, 170, 255), a * 0.8));
    let ang = st.rotation as f32;
    for k in 0..8 {
        let t = ang + k as f32 * std::f32::consts::TAU / 8.0;
        let (s, co) = t.sin_cos();
        g.line((c.0 + co * big * 0.25, c.1 + s * big * 0.25), (c.0 + co * big * 0.8, c.1 + s * big * 0.8), 4.0, alpha(WHITE, a * 0.45));
    }
    g.disc(c.0, c.1, big * 0.12, alpha(WHITE, a * 0.8), 0.0);
    if vt < o.time + 1500.0 {
        g.text_center(c.0, c.1 + big + 44.0, 34.0, alpha(WHITE, a), "SPIN!");
    }
    // progress
    let need = std::f64::consts::TAU * required.max(1) as f64;
    let prog = (st.rotation / need).clamp(0.0, 1.0) as f32;
    let bw = 360.0f32.min(vw * 0.5);
    let by = vh - 120.0;
    g.rrect((vw - bw) / 2.0, by, bw, 12.0, 6.0, alpha(rgba(255, 255, 255, 255), a * 0.2));
    g.rrect((vw - bw) / 2.0, by, (bw * prog).max(12.0), 12.0, 6.0, alpha(ui::PINK, a));
    if st.rot_scored > 0 {
        g.text_center(c.0, c.1 - big - 36.0, 30.0, alpha(WHITE, a * 0.8), &st.rot_scored.to_string());
    }
}

const SPINNER_CENTER_VEC: Vec2 = osu_offline::play::SPINNER_CENTER;
