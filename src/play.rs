//! Gameplay engine for osu!standard: judgement, scoring, health, mods and a deterministic autoplay.
//!
//! All times are beatmap time in milliseconds (so rate mods only change how fast the clock runs).

use crate::beatmap::{Beatmap, ObjKind, Vec2};
use crate::curve::{build_path, SliderPath};
use std::sync::Arc;

// ---------------------------------------------------------------- mods

pub mod mods {
    pub const NF: u32 = 1;
    pub const EZ: u32 = 2;
    pub const HD: u32 = 8;
    pub const HR: u32 = 16;
    pub const SD: u32 = 32;
    pub const DT: u32 = 64;
    pub const HT: u32 = 256;
    pub const AUTO: u32 = 2048;
    /// Perfect implies sudden death (same bit layout as the official client).
    pub const PF: u32 = 16384 | 32;

    pub const ALL: [(u32, &str); 8] = [(NF, "NF"), (EZ, "EZ"), (HD, "HD"), (HR, "HR"), (SD, "SD"), (DT, "DT"), (HT, "HT"), (AUTO, "AT")];
}

pub fn rate_of(m: u32) -> f64 {
    if m & mods::DT != 0 {
        1.5
    } else if m & mods::HT != 0 {
        0.75
    } else {
        1.0
    }
}

pub fn mods_string(m: u32) -> String {
    let order =
        [(mods::EZ, "EZ"), (mods::NF, "NF"), (mods::HT, "HT"), (mods::HD, "HD"), (mods::HR, "HR"), (mods::DT, "DT"), (mods::AUTO, "AT")];
    let mut s = String::new();
    for (bit, name) in order {
        if m & bit != 0 {
            s.push_str(name);
        }
    }
    if m & 16384 != 0 {
        s.push_str("PF");
    } else if m & mods::SD != 0 {
        s.push_str("SD");
    }
    s
}

pub fn score_multiplier(m: u32) -> f64 {
    let mut x = 1.0;
    if m & mods::NF != 0 {
        x *= 0.5;
    }
    if m & mods::EZ != 0 {
        x *= 0.5;
    }
    if m & mods::HT != 0 {
        x *= 0.3;
    }
    if m & mods::HR != 0 {
        x *= 1.06;
    }
    if m & mods::HD != 0 {
        x *= 1.06;
    }
    if m & mods::DT != 0 {
        x *= 1.12;
    }
    x
}

// ---------------------------------------------------------------- difficulty maths

#[derive(Clone, Copy, Debug)]
pub struct Diff {
    pub cs: f32,
    pub ar: f32,
    pub od: f32,
    pub hp: f32,
}

pub fn apply_mods(bm: &Beatmap, m: u32) -> Diff {
    let (mut cs, mut ar, mut od, mut hp) = (bm.cs, bm.ar, bm.od, bm.hp);
    if m & mods::EZ != 0 {
        cs *= 0.5;
        ar *= 0.5;
        od *= 0.5;
        hp *= 0.5;
    }
    if m & mods::HR != 0 {
        cs = (cs * 1.3).min(10.0);
        ar = (ar * 1.4).min(10.0);
        od = (od * 1.4).min(10.0);
        hp = (hp * 1.4).min(10.0);
    }
    Diff { cs, ar, od, hp }
}

/// Approach time in ms.
pub fn preempt(ar: f32) -> f64 {
    let ar = ar as f64;
    if ar < 5.0 {
        1200.0 + 600.0 * (5.0 - ar) / 5.0
    } else {
        1200.0 - 750.0 * (ar - 5.0) / 5.0
    }
}

pub fn fade_in(ar: f32) -> f64 {
    let ar = ar as f64;
    if ar < 5.0 {
        800.0 + 400.0 * (5.0 - ar) / 5.0
    } else {
        800.0 - 500.0 * (ar - 5.0) / 5.0
    }
}

/// Circle radius in osu!pixels (512x384 playfield).
pub fn radius(cs: f32) -> f32 {
    54.4 - 4.48 * cs
}

/// Half hit windows (300, 100, 50) in ms.
pub fn hit_windows(od: f32) -> (f64, f64, f64) {
    let od = od as f64;
    (80.0 - 6.0 * od, 140.0 - 8.0 * od, 200.0 - 10.0 * od)
}

fn difficulty_range(d: f64, min: f64, mid: f64, max: f64) -> f64 {
    if d > 5.0 {
        mid + (max - mid) * (d - 5.0) / 5.0
    } else if d < 5.0 {
        mid - (mid - min) * (5.0 - d) / 5.0
    } else {
        mid
    }
}

/// Early clicks inside this window (but outside the 50 window) count as a miss.
pub const MISS_WINDOW: f64 = 400.0;
/// The slider tail is judged this long before the visual end.
pub const TAIL_LENIENCY: f64 = 36.0;
pub const FOLLOW_SCALE: f32 = 2.4;
pub const SPINNER_CENTER: Vec2 = Vec2::new(256.0, 192.0);

// ---------------------------------------------------------------- play map

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SKind {
    Tick,
    Repeat,
    Tail,
}

#[derive(Clone, Debug)]
pub struct SEvent {
    pub time: f64,
    pub kind: SKind,
    pub pos: Vec2,
}

#[derive(Clone, Debug)]
pub struct PSlider {
    pub path: SliderPath,
    pub path_len: f32,
    pub slides: u32,
    pub span_dur: f64,
    pub events: Vec<SEvent>,
}

impl PSlider {
    /// Ball position at `t` ms after the slider start.
    pub fn ball_pos(&self, rel: f64) -> Vec2 {
        let span = rel / self.span_dur.max(1e-6);
        let span = span.clamp(0.0, self.slides as f64);
        let idx = (span.floor() as u32).min(self.slides - 1);
        let mut p = (span - idx as f64) as f32;
        if idx % 2 == 1 {
            p = 1.0 - p;
        }
        self.path.pos_at(p * self.path_len)
    }
}

#[derive(Clone, Debug)]
pub enum PKind {
    Circle,
    Slider(PSlider),
    Spinner { required_rotations: u32 },
}

#[derive(Clone, Debug)]
pub struct PObj {
    pub pos: Vec2,
    pub time: f64,
    pub end_time: f64,
    pub num: u32,
    pub color: usize,
    pub kind: PKind,
}

#[derive(Clone, Debug)]
pub struct PlayMap {
    pub objs: Vec<PObj>,
    pub diff: Diff,
    pub radius: f32,
    pub preempt: f64,
    pub fade_in: f64,
    pub w300: f64,
    pub w100: f64,
    pub w50: f64,
    pub mods: u32,
    pub max_combo: u32,
    pub colors: Vec<[u8; 3]>,
    pub breaks: Vec<(f64, f64)>,
    /// Clock value at which gameplay starts (<= 0: leaves room for the lead-in).
    pub start_time: f64,
    pub first_time: f64,
    pub last_time: f64,
    pub score_diff_mult: f64,
    pub drain_rate: f64,
}

const STACK_DISTANCE: f32 = 3.0;

/// Where a stacking object currently ends (a slider with an even number of slides ends where it started).
fn end_pos(o: &PObj) -> Vec2 {
    match &o.kind {
        PKind::Slider(s) if s.slides % 2 == 1 => s.path.pos_at(s.path_len),
        _ => o.pos,
    }
}

/// Moves objects that sit on top of each other up-left so the pile stays readable
/// (the "stacking" of the original game, lazer's `applyStacking` for modern beatmaps).
fn apply_stacking(objs: &mut [PObj], leniency: f64, preempt: f64, radius: f32) {
    let n = objs.len();
    if n < 2 {
        return;
    }
    let threshold = preempt * leniency;
    let mut h = vec![0i32; n];
    let is_spinner = |o: &PObj| matches!(o.kind, PKind::Spinner { .. });
    for i in (1..n).rev() {
        if h[i] != 0 || is_spinner(&objs[i]) {
            continue;
        }
        let mut cur = i;
        let mut k = i;
        if matches!(objs[i].kind, PKind::Circle) {
            while k > 0 {
                k -= 1;
                if is_spinner(&objs[k]) {
                    continue;
                }
                if objs[i].time - objs[k].end_time > threshold {
                    break;
                }
                if matches!(objs[k].kind, PKind::Slider(_)) && end_pos(&objs[k]).dist(objs[i].pos) < STACK_DISTANCE {
                    // circles under the end of a slider are moved down-right instead
                    let offset = h[cur] - h[k] + 1;
                    for j in k + 1..=i {
                        if end_pos(&objs[k]).dist(objs[j].pos) < STACK_DISTANCE {
                            h[j] -= offset;
                        }
                    }
                    break;
                }
                if objs[k].pos.dist(objs[i].pos) < STACK_DISTANCE {
                    h[k] = h[cur] + 1;
                    cur = k;
                }
            }
        } else if matches!(objs[i].kind, PKind::Slider(_)) {
            while k > 0 {
                k -= 1;
                if is_spinner(&objs[k]) {
                    continue;
                }
                if objs[i].time - objs[k].time > threshold {
                    break;
                }
                if end_pos(&objs[k]).dist(objs[cur].pos) < STACK_DISTANCE {
                    h[k] = h[cur] + 1;
                    cur = k;
                }
            }
        }
    }
    let step = radius * 0.1; // 6.4 px at the default size
    for (o, &hh) in objs.iter_mut().zip(&h) {
        if hh == 0 {
            continue;
        }
        let d = Vec2::new(-(hh as f32) * step, -(hh as f32) * step);
        o.pos = Vec2::new(o.pos.x + d.x, o.pos.y + d.y);
        if let PKind::Slider(s) = &mut o.kind {
            for p in &mut s.path.pts {
                *p = Vec2::new(p.x + d.x, p.y + d.y);
            }
            for e in &mut s.events {
                e.pos = Vec2::new(e.pos.x + d.x, e.pos.y + d.y);
            }
        }
    }
}

impl PlayMap {
    pub fn new(bm: &Beatmap, m: u32) -> PlayMap {
        let diff = apply_mods(bm, m);
        let hr = m & mods::HR != 0;
        let flip = |p: Vec2| if hr { Vec2::new(p.x, 384.0 - p.y) } else { p };
        let pre = preempt(diff.ar);
        let (w300, w100, w50) = hit_windows(diff.od);

        let default_colors = vec![[255, 192, 0], [0, 202, 0], [18, 124, 255], [242, 24, 57]];
        let colors = if bm.combo_colors.is_empty() { default_colors } else { bm.combo_colors.clone() };

        let mut objs = Vec::with_capacity(bm.objects.len());
        let (mut num, mut color) = (0u32, 0usize);
        let mut max_combo = 0u32;

        for (i, o) in bm.objects.iter().enumerate() {
            if i == 0 {
                num = 1;
            } else if o.new_combo {
                num = 1;
                color = (color + 1 + o.combo_skip as usize) % colors.len();
            } else {
                num += 1;
            }
            let pos = flip(o.pos);
            match &o.kind {
                ObjKind::Circle => {
                    max_combo += 1;
                    objs.push(PObj { pos, time: o.time, end_time: o.time, num, color, kind: PKind::Circle });
                }
                ObjKind::Spinner { end_time } => {
                    let dur_s = (end_time - o.time) / 1000.0;
                    let rps = difficulty_range(diff.od as f64, 1.5, 2.5, 3.75);
                    let required = (rps * dur_s) as u32;
                    objs.push(PObj {
                        pos: SPINNER_CENTER,
                        time: o.time,
                        end_time: *end_time,
                        num,
                        color,
                        kind: PKind::Spinner { required_rotations: required },
                    });
                }
                ObjKind::Slider(s) => {
                    let (beat, sv) = bm.timing_at(o.time);
                    let scoring_dist = 100.0 * bm.slider_multiplier * sv;
                    let velocity = scoring_dist / beat; // px per ms
                    let tick_dist = scoring_dist / bm.slider_tick_rate.max(0.01);
                    let length = s.length.max(0.0);
                    let span_dur = if velocity > 0.0 { length / velocity } else { 0.0 }.max(1.0);
                    let total = span_dur * s.slides as f64;

                    let mut ctrl = Vec::with_capacity(s.points.len() + 1);
                    ctrl.push(pos);
                    ctrl.extend(s.points.iter().map(|p| flip(*p)));
                    let path = build_path(s.curve_type, &ctrl, length);
                    let path_len = path.length();

                    let mut events: Vec<SEvent> = Vec::new();
                    let min_from_end = velocity * 10.0;
                    for span in 0..s.slides {
                        let reversed = span % 2 == 1;
                        let span_start = o.time + span as f64 * span_dur;
                        let mut d = tick_dist;
                        while length > 0.0 && d < length - min_from_end && d <= length {
                            let progress = d / length;
                            let tp = if reversed { 1.0 - progress } else { progress };
                            events.push(SEvent {
                                time: span_start + tp * span_dur,
                                kind: SKind::Tick,
                                pos: path.pos_at((progress * path_len as f64) as f32),
                            });
                            d += tick_dist;
                        }
                        if span > 0 {
                            let at_end = span % 2 == 1;
                            events.push(SEvent {
                                time: span_start,
                                kind: SKind::Repeat,
                                pos: path.pos_at(if at_end { path_len } else { 0.0 }),
                            });
                        }
                    }
                    let end = o.time + total;
                    let tail_time = (o.time + total / 2.0).max(end - TAIL_LENIENCY);
                    let tail_at_end = s.slides % 2 == 1;
                    events.push(SEvent { time: tail_time, kind: SKind::Tail, pos: path.pos_at(if tail_at_end { path_len } else { 0.0 }) });
                    events.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());

                    max_combo += 1 + events.len() as u32;
                    objs.push(PObj {
                        pos,
                        time: o.time,
                        end_time: end,
                        num,
                        color,
                        kind: PKind::Slider(PSlider { path, path_len, slides: s.slides, span_dur, events }),
                    });
                }
            }
        }

        apply_stacking(&mut objs, bm.stack_leniency as f64, pre, radius(diff.cs));

        let first_time = objs.first().map(|o| o.time).unwrap_or(0.0);
        let last_time = objs.iter().map(|o| o.end_time).fold(0.0, f64::max);
        // The clock starts early enough that the first approach circle is visible and the
        // beatmap's lead-in fits; audio time zero is clock time zero.
        let lead = bm.audio_lead_in.max(0.0);
        let start_time = (first_time - pre - 1000.0).min(0.0).min(-lead);

        let drain_secs = ((last_time - first_time) - bm.breaks.iter().map(|(a, b)| (b - a).max(0.0)).sum::<f64>()).max(1.0) / 1000.0;
        let obj_density = (objs.len() as f64 / drain_secs * 8.0).clamp(0.0, 16.0);
        let base = bm; // unmodded values define the multiplier like the official client
        let score_diff_mult = ((base.hp as f64 + base.cs as f64 + base.od as f64 + obj_density) / 38.0 * 5.0).round().max(1.0);

        let mut pm = PlayMap {
            objs,
            diff,
            radius: radius(diff.cs),
            preempt: pre,
            fade_in: fade_in(diff.ar),
            w300,
            w100,
            w50,
            mods: m,
            max_combo,
            colors,
            breaks: bm.breaks.clone(),
            start_time,
            first_time,
            last_time,
            score_diff_mult,
            drain_rate: 0.0,
        };
        pm.drain_rate = pm.solve_drain_rate();
        pm
    }

    pub fn total_hits(&self) -> u32 {
        self.objs.len() as u32
    }

    /// Time in ms that does not count as "drain time" between `a` and `b` (breaks).
    fn drain_dt(&self, a: f64, b: f64) -> f64 {
        let mut dt = (b - a).max(0.0);
        for &(s, e) in &self.breaks {
            let lo = a.max(s);
            let hi = b.min(e);
            if hi > lo {
                dt -= hi - lo;
            }
        }
        dt.max(0.0)
    }

    /// Finds the drain rate (health per ms) so that a play that only ever lands "OK" level hits
    /// bottoms out at the HP-dependent target (same idea as the lazer drain processor).
    fn solve_drain_rate(&self) -> f64 {
        let mut gains: Vec<(f64, f32)> = Vec::new();
        for o in &self.objs {
            match &o.kind {
                PKind::Circle | PKind::Spinner { .. } => gains.push((o.end_time, HP_OK)),
                PKind::Slider(s) => {
                    gains.push((o.time, HP_HEAD * 0.5));
                    for e in &s.events {
                        gains.push((
                            e.time,
                            match e.kind {
                                SKind::Tick => HP_TICK * 0.5,
                                _ => HP_REPEAT * 0.5,
                            },
                        ));
                    }
                }
            }
        }
        gains.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let target = difficulty_range(self.diff.hp as f64, 0.95, 0.70, 0.30) as f32;
        let simulate = |rate: f64| -> f32 {
            let mut h = 1.0f32;
            let mut min_h = 1.0f32;
            let mut t = self.first_time;
            for &(et, g) in &gains {
                h -= (rate * self.drain_dt(t, et)) as f32;
                t = t.max(et);
                min_h = min_h.min(h);
                h = (h + g).min(1.0);
            }
            min_h
        };
        let (mut lo, mut hi) = (0.0f64, 0.01f64);
        for _ in 0..40 {
            let mid = (lo + hi) / 2.0;
            if simulate(mid) > target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo + hi) / 2.0
    }
}

// health constants
const HP_GREAT: f32 = 0.030;
const HP_OK: f32 = 0.015;
const HP_MEH: f32 = 0.004;
const HP_HEAD: f32 = 0.010;
const HP_TICK: f32 = 0.004;
const HP_REPEAT: f32 = 0.012;

// ---------------------------------------------------------------- game state

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judge {
    Miss,
    Meh,
    Ok,
    Great,
}

impl Judge {
    pub fn value(self) -> u32 {
        match self {
            Judge::Great => 300,
            Judge::Ok => 100,
            Judge::Meh => 50,
            Judge::Miss => 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum GameEvent {
    /// Final judgement of an object (circle, slider or spinner).
    Hit {
        obj: usize,
        judge: Judge,
        pos: Vec2,
        time: f64,
    },
    SliderHead {
        obj: usize,
        pos: Vec2,
        time: f64,
    },
    SliderTick {
        pos: Vec2,
        time: f64,
    },
    SliderRepeat {
        pos: Vec2,
        time: f64,
    },
    SliderTail {
        pos: Vec2,
        time: f64,
    },
    SliderBreak {
        pos: Vec2,
        time: f64,
    },
    SpinnerBonus {
        time: f64,
    },
    ComboBreak {
        time: f64,
    },
    Fail {
        time: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Head {
    #[default]
    Pending,
    Hit,
    Missed,
}

#[derive(Clone, Debug, Default)]
pub struct ObjState {
    pub done: bool,
    pub judge: Option<Judge>,
    pub hit_time: f64,
    pub head: Head,
    pub next_ev: usize,
    pub elems_hit: u32,
    pub elems_total: u32,
    pub tracking: bool,
    pub rotation: f64,
    pub last_angle: Option<f32>,
    pub rot_scored: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rank {
    SS,
    SSH,
    S,
    SH,
    A,
    B,
    C,
    D,
}

impl Rank {
    pub fn label(self) -> &'static str {
        match self {
            Rank::SS => "SS",
            Rank::SSH => "SS",
            Rank::S => "S",
            Rank::SH => "S",
            Rank::A => "A",
            Rank::B => "B",
            Rank::C => "C",
            Rank::D => "D",
        }
    }
    pub fn silver(self) -> bool {
        matches!(self, Rank::SSH | Rank::SH)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub score: f64,
    pub combo: u32,
    pub max_combo: u32,
    pub n300: u32,
    pub n100: u32,
    pub n50: u32,
    pub miss: u32,
}

impl Stats {
    pub fn judged(&self) -> u32 {
        self.n300 + self.n100 + self.n50 + self.miss
    }
    pub fn accuracy(&self) -> f64 {
        let total = self.judged();
        if total == 0 {
            return 1.0;
        }
        (300 * self.n300 + 100 * self.n100 + 50 * self.n50) as f64 / (300 * total) as f64
    }
}

pub fn rank_for(s: &Stats, mods_bits: u32) -> Rank {
    let total = s.judged().max(1) as f64;
    let r300 = s.n300 as f64 / total;
    let r50 = s.n50 as f64 / total;
    let hidden = mods_bits & mods::HD != 0;
    let base = if s.n100 == 0 && s.n50 == 0 && s.miss == 0 {
        Rank::SS
    } else if r300 > 0.9 && r50 <= 0.01 && s.miss == 0 {
        Rank::S
    } else if (r300 > 0.8 && s.miss == 0) || r300 > 0.9 {
        Rank::A
    } else if (r300 > 0.7 && s.miss == 0) || r300 > 0.8 {
        Rank::B
    } else if r300 > 0.6 {
        Rank::C
    } else {
        Rank::D
    };
    match (base, hidden) {
        (Rank::SS, true) => Rank::SSH,
        (Rank::S, true) => Rank::SH,
        (r, _) => r,
    }
}

pub struct Game {
    pub pm: Arc<PlayMap>,
    pub st: Vec<ObjState>,
    pub stats: Stats,
    pub health: f32,
    pub failed: bool,
    pub now: f64,
    pub cursor: Vec2,
    pub events: Vec<GameEvent>,
    keys: u8,
    first_active: usize,
    last_drain: f64,
    mod_mult: f64,
    no_fail: bool,
    auto: bool,
}

impl Game {
    pub fn new(pm: Arc<PlayMap>) -> Game {
        let n = pm.objs.len();
        let m = pm.mods;
        Game {
            st: vec![ObjState::default(); n],
            stats: Stats::default(),
            health: 1.0,
            failed: false,
            now: pm.start_time,
            cursor: SPINNER_CENTER,
            events: Vec::new(),
            keys: 0,
            first_active: 0,
            last_drain: pm.first_time,
            mod_mult: score_multiplier(m),
            no_fail: m & mods::NF != 0 || m & mods::AUTO != 0,
            auto: m & mods::AUTO != 0,
            pm,
        }
    }

    pub fn is_auto(&self) -> bool {
        self.auto
    }

    pub fn any_key(&self) -> bool {
        self.keys != 0
    }

    /// True once every object has been judged.
    pub fn finished(&self) -> bool {
        self.first_active >= self.pm.objs.len()
    }

    // ---- scoring helpers

    fn combo_bonus(&self, value: f64) -> f64 {
        let c = self.stats.combo.saturating_sub(1) as f64;
        value * (c * self.pm.score_diff_mult * self.mod_mult / 25.0)
    }

    fn add_health(&mut self, delta: f32, t: f64) {
        self.health = (self.health + delta).clamp(0.0, 1.0);
        if self.health <= 0.0 && !self.no_fail && !self.failed {
            self.failed = true;
            self.events.push(GameEvent::Fail { time: t });
        }
    }

    fn break_combo(&mut self, t: f64) {
        if self.stats.combo > 0 {
            self.events.push(GameEvent::ComboBreak { time: t });
        }
        self.stats.combo = 0;
    }

    fn element_hit(&mut self, points: f64, hp: f32, t: f64) {
        self.stats.combo += 1;
        self.stats.max_combo = self.stats.max_combo.max(self.stats.combo);
        self.stats.score += points;
        self.add_health(hp, t);
    }

    fn element_miss(&mut self, hp_loss: f32, t: f64) {
        self.break_combo(t);
        self.add_health(-hp_loss, t);
        self.check_strict_fail(t);
    }

    fn miss_loss(&self) -> f32 {
        0.04 + 0.006 * self.pm.diff.hp
    }

    fn check_strict_fail(&mut self, t: f64) {
        if self.pm.mods & mods::SD != 0 && !self.failed && !self.auto {
            self.failed = true;
            self.events.push(GameEvent::Fail { time: t });
        }
    }

    /// Records the final judgement of a circle, slider (its result) or spinner.
    fn judge(&mut self, idx: usize, j: Judge, pos: Vec2, t: f64, count_as_element: bool) {
        match j {
            Judge::Miss => {
                self.stats.miss += 1;
                if count_as_element {
                    let loss = self.miss_loss();
                    self.element_miss(loss, t);
                }
                self.check_strict_fail(t);
            }
            _ => {
                let v = j.value() as f64;
                let bonus = self.combo_bonus(v);
                self.stats.score += v + bonus;
                match j {
                    Judge::Great => self.stats.n300 += 1,
                    Judge::Ok => self.stats.n100 += 1,
                    _ => self.stats.n50 += 1,
                }
                if count_as_element {
                    self.stats.combo += 1;
                    self.stats.max_combo = self.stats.max_combo.max(self.stats.combo);
                    let hp = match j {
                        Judge::Great => HP_GREAT,
                        Judge::Ok => HP_OK,
                        _ => HP_MEH,
                    };
                    self.add_health(hp, t);
                }
                if self.pm.mods & mods::PF == mods::PF && j != Judge::Great && !self.failed && !self.auto {
                    self.failed = true;
                    self.events.push(GameEvent::Fail { time: t });
                }
            }
        }
        self.st[idx].judge = Some(j);
        self.st[idx].done = true;
        self.st[idx].hit_time = t;
        self.events.push(GameEvent::Hit { obj: idx, judge: j, pos, time: t });
    }

    fn judge_for_delta(&self, delta: f64) -> Option<Judge> {
        let d = delta.abs();
        if d <= self.pm.w300 {
            Some(Judge::Great)
        } else if d <= self.pm.w100 {
            Some(Judge::Ok)
        } else if d <= self.pm.w50 {
            Some(Judge::Meh)
        } else {
            None
        }
    }

    // ---- time advance

    /// Processes everything that happens purely because time passes. Must be called with
    /// non-decreasing times.
    pub fn advance(&mut self, t: f64) {
        if t < self.now || self.failed && !self.no_fail {
            self.now = self.now.max(t);
            return;
        }
        self.now = t;

        // health drain
        if t > self.pm.first_time {
            let from = self.last_drain.max(self.pm.first_time);
            let to = t.min(self.pm.last_time);
            if to > from {
                let dt = {
                    let mut dt = to - from;
                    for &(s, e) in &self.pm.breaks {
                        let lo = from.max(s);
                        let hi = to.min(e);
                        if hi > lo {
                            dt -= hi - lo;
                        }
                    }
                    dt.max(0.0)
                };
                let d = (self.pm.drain_rate * dt) as f32;
                self.add_health(-d, t);
            }
            self.last_drain = t.min(self.pm.last_time).max(self.last_drain);
        }

        let pm = self.pm.clone();
        let mut i = self.first_active;
        while i < pm.objs.len() {
            let o = &pm.objs[i];
            if o.time > t {
                break;
            }
            if !self.st[i].done {
                match &o.kind {
                    PKind::Circle => {
                        if t > o.time + pm.w50 {
                            self.judge(i, Judge::Miss, o.pos, o.time + pm.w50, true);
                        }
                    }
                    PKind::Slider(s) => self.advance_slider(i, o, s, t),
                    PKind::Spinner { required_rotations } => {
                        if t >= o.end_time {
                            let st = &self.st[i];
                            let progress = if *required_rotations == 0 {
                                1.0
                            } else {
                                st.rotation / (std::f64::consts::TAU * *required_rotations as f64)
                            };
                            let j = if progress >= 1.0 {
                                Judge::Great
                            } else if progress > 0.9 {
                                Judge::Ok
                            } else if progress > 0.75 {
                                Judge::Meh
                            } else {
                                Judge::Miss
                            };
                            self.judge(i, j, o.pos, o.end_time, false);
                            if j == Judge::Miss {
                                self.break_combo(o.end_time);
                                let loss = self.miss_loss();
                                self.add_health(-loss, t);
                            }
                        }
                    }
                }
            }
            i += 1;
        }
        while self.first_active < pm.objs.len() && self.st[self.first_active].done {
            self.first_active += 1;
        }
    }

    fn advance_slider(&mut self, i: usize, o: &PObj, s: &PSlider, t: f64) {
        let pm = self.pm.clone();
        if self.st[i].elems_total == 0 {
            self.st[i].elems_total = 1 + s.events.len() as u32; // head + ticks/repeats/tail
        }
        // head window expired
        if self.st[i].head == Head::Pending && t > o.time + pm.w50 {
            self.st[i].head = Head::Missed;
            self.element_miss(0.03, o.time + pm.w50);
            self.events.push(GameEvent::SliderBreak { pos: o.pos, time: o.time + pm.w50 });
        }
        // tracking state
        let rel = (t - o.time).max(0.0);
        let tracking = if t >= o.time {
            let ball = s.ball_pos(rel);
            self.keys != 0 && ball.dist(self.cursor) <= pm.radius * FOLLOW_SCALE
        } else {
            false
        };
        self.st[i].tracking = tracking;

        while self.st[i].next_ev < s.events.len() && s.events[self.st[i].next_ev].time <= t {
            let ev = s.events[self.st[i].next_ev].clone();
            self.st[i].next_ev += 1;
            if tracking {
                self.st[i].elems_hit += 1;
                match ev.kind {
                    SKind::Tick => {
                        self.element_hit(10.0, HP_TICK, ev.time);
                        self.events.push(GameEvent::SliderTick { pos: ev.pos, time: ev.time });
                    }
                    SKind::Repeat => {
                        self.element_hit(30.0, HP_REPEAT, ev.time);
                        self.events.push(GameEvent::SliderRepeat { pos: ev.pos, time: ev.time });
                    }
                    SKind::Tail => {
                        self.element_hit(30.0, HP_REPEAT, ev.time);
                        self.events.push(GameEvent::SliderTail { pos: ev.pos, time: ev.time });
                    }
                }
            } else {
                self.element_miss(if ev.kind == SKind::Tick { 0.015 } else { 0.02 }, ev.time);
                self.events.push(GameEvent::SliderBreak { pos: ev.pos, time: ev.time });
            }
        }

        if t >= o.end_time {
            let st = &self.st[i];
            let head_hit = (st.head == Head::Hit) as u32;
            let hit = st.elems_hit + head_hit;
            let total = st.elems_total.max(1);
            let j = if hit >= total {
                Judge::Great
            } else if hit * 2 >= total {
                Judge::Ok
            } else if hit > 0 {
                Judge::Meh
            } else {
                Judge::Miss
            };
            let end_pos = s.path.pos_at(if s.slides % 2 == 1 { s.path_len } else { 0.0 });
            self.judge(i, j, end_pos, o.end_time, false);
        }
    }

    // ---- input

    pub fn cursor_move(&mut self, t: f64, pos: Vec2) {
        self.advance(t);
        self.cursor = pos;
        // spinners
        let pm = self.pm.clone();
        let mut i = self.first_active;
        while i < pm.objs.len() && pm.objs[i].time <= t {
            let o = &pm.objs[i];
            if let PKind::Spinner { required_rotations } = &o.kind {
                if !self.st[i].done && t < o.end_time {
                    let a = (pos.y - SPINNER_CENTER.y).atan2(pos.x - SPINNER_CENTER.x);
                    if let Some(last) = self.st[i].last_angle {
                        let mut d = a - last;
                        while d > std::f32::consts::PI {
                            d -= std::f32::consts::TAU;
                        }
                        while d < -std::f32::consts::PI {
                            d += std::f32::consts::TAU;
                        }
                        self.st[i].rotation += d.abs() as f64;
                    }
                    self.st[i].last_angle = Some(a);
                    let rots = (self.st[i].rotation / std::f64::consts::TAU) as u32;
                    while self.st[i].rot_scored < rots {
                        self.st[i].rot_scored += 1;
                        let bonus = self.st[i].rot_scored > *required_rotations;
                        self.stats.score += if bonus { 1000.0 } else { 100.0 };
                        if bonus {
                            self.events.push(GameEvent::SpinnerBonus { time: t });
                        }
                    }
                }
            }
            i += 1;
        }
    }

    pub fn key_press(&mut self, t: f64, key: u8) {
        self.advance(t);
        let bit = 1u8 << (key & 7);
        let was = self.keys;
        self.keys |= bit;
        if was & bit == 0 && !(self.failed && !self.no_fail) {
            self.click(t);
        }
    }

    pub fn key_release(&mut self, t: f64, key: u8) {
        self.advance(t);
        self.keys &= !(1u8 << (key & 7));
    }

    fn click(&mut self, t: f64) {
        let pm = self.pm.clone();
        // note lock: only the first object whose head is still unresolved can be hit
        let mut cand = None;
        let mut i = self.first_active;
        while i < pm.objs.len() {
            let o = &pm.objs[i];
            if o.time - MISS_WINDOW > t {
                break;
            }
            let unresolved = match &o.kind {
                PKind::Circle => !self.st[i].done,
                PKind::Slider(_) => !self.st[i].done && self.st[i].head == Head::Pending,
                PKind::Spinner { .. } => false,
            };
            if unresolved {
                cand = Some(i);
                break;
            }
            i += 1;
        }
        let Some(i) = cand else { return };
        let o = &pm.objs[i];
        if self.cursor.dist(o.pos) > pm.radius {
            return;
        }
        let delta = t - o.time;
        let j = self.judge_for_delta(delta);
        match (&o.kind, j) {
            (PKind::Circle, Some(j)) => self.judge(i, j, o.pos, t, true),
            (PKind::Circle, None) => {
                if delta < 0.0 && -delta <= MISS_WINDOW {
                    self.judge(i, Judge::Miss, o.pos, t, true);
                }
            }
            (PKind::Slider(_), Some(_)) => {
                self.st[i].head = Head::Hit;
                self.element_hit(30.0, HP_HEAD, t);
                self.events.push(GameEvent::SliderHead { obj: i, pos: o.pos, time: t });
            }
            (PKind::Slider(_), None) => {
                if delta < 0.0 && -delta <= MISS_WINDOW {
                    self.st[i].head = Head::Missed;
                    self.element_miss(0.03, t);
                    self.events.push(GameEvent::SliderBreak { pos: o.pos, time: t });
                }
            }
            _ => {}
        }
    }

    pub fn result_rank(&self) -> Rank {
        rank_for(&self.stats, self.pm.mods)
    }
}

// ---------------------------------------------------------------- autoplay

/// Deterministic perfect player.
pub struct Autoplay {
    /// (time, key, down) sorted by time.
    pub key_events: Vec<(f64, u8, bool)>,
    next_key: usize,
}

impl Autoplay {
    pub fn new(pm: &PlayMap) -> Autoplay {
        let mut ev: Vec<(f64, u8, bool)> = Vec::new();
        let mut key_free_at = [f64::NEG_INFINITY; 4];
        for o in &pm.objs {
            let hold_until = match o.kind {
                PKind::Circle => o.time + 20.0,
                PKind::Slider(_) => o.end_time,
                PKind::Spinner { .. } => continue,
            };
            let k = (0..4).find(|&k| key_free_at[k] < o.time).unwrap_or(0);
            key_free_at[k] = hold_until + 5.0;
            ev.push((o.time, k as u8, true));
            ev.push((hold_until, k as u8, false));
        }
        ev.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.2.cmp(&b.2)));
        Autoplay { key_events: ev, next_key: 0 }
    }

    pub fn cursor_at(pm: &PlayMap, t: f64) -> Vec2 {
        let objs = &pm.objs;
        // first object that starts after t
        let next = objs.partition_point(|o| o.time <= t);
        if next > 0 {
            let cur = &objs[next - 1];
            if t <= cur.end_time {
                match &cur.kind {
                    PKind::Slider(s) => return s.ball_pos(t - cur.time),
                    PKind::Spinner { .. } => {
                        let a = (t - cur.time) * 0.03;
                        return SPINNER_CENTER + Vec2::new((a.cos() * 60.0) as f32, (a.sin() * 60.0) as f32);
                    }
                    PKind::Circle => return cur.pos,
                }
            }
        }
        let (from_pos, from_t) = if next > 0 {
            let prev = &objs[next - 1];
            let end = match &prev.kind {
                PKind::Slider(s) => s.path.pos_at(if s.slides % 2 == 1 { s.path_len } else { 0.0 }),
                PKind::Spinner { .. } => SPINNER_CENTER + Vec2::new(60.0, 0.0),
                PKind::Circle => prev.pos,
            };
            (end, prev.end_time)
        } else {
            (SPINNER_CENTER, t - 1.0e6)
        };
        match objs.get(next) {
            Some(n) => {
                let span = (n.time - from_t).max(1.0);
                let x = ((t - from_t) / span).clamp(0.0, 1.0) as f32;
                let e = x * x * (3.0 - 2.0 * x);
                from_pos.lerp(n.pos, e)
            }
            None => from_pos,
        }
    }

    /// Drives `game` from its current time up to `to_ms` in 1ms steps.
    pub fn drive(&mut self, game: &mut Game, to_ms: f64) {
        let mut t = game.now.max(game.pm.start_time).floor();
        while t <= to_ms {
            let pos = Self::cursor_at(&game.pm, t);
            game.cursor_move(t, pos);
            while self.next_key < self.key_events.len() && self.key_events[self.next_key].0 <= t {
                let (kt, k, down) = self.key_events[self.next_key];
                self.next_key += 1;
                if down {
                    game.key_press(kt, k);
                } else {
                    game.key_release(kt, k);
                }
            }
            t += 1.0;
        }
        game.advance(to_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bm(objects: &str, extra_diff: &str) -> Beatmap {
        Beatmap::parse(&format!(
            "osu file format v14\n[General]\nMode:0\n[Difficulty]\nHPDrainRate:5\nCircleSize:4\nOverallDifficulty:8\nApproachRate:9\nSliderMultiplier:1.4\nSliderTickRate:1\n{extra_diff}\n[TimingPoints]\n0,500,4,1,0,100,1,0\n[HitObjects]\n{objects}\n"
        ))
        .unwrap()
    }

    fn game(b: &Beatmap, m: u32) -> Game {
        Game::new(Arc::new(PlayMap::new(b, m)))
    }

    #[test]
    fn stacking_shifts_earlier_objects_up_left() {
        let b = bm("100,100,1000,1,0\n100,100,1100,1,0\n100,100,1200,1,0\n300,300,1300,1,0\n100,100,9000,1,0", "");
        let pm = PlayMap::new(&b, 0);
        let st = pm.radius * 0.1;
        let at =
            |i: usize, k: f32| (pm.objs[i].pos.x - (100.0 - k * st)).abs() < 1e-3 && (pm.objs[i].pos.y - (100.0 - k * st)).abs() < 1e-3;
        assert!(at(0, 2.0), "{:?}", pm.objs[0].pos);
        assert!(at(1, 1.0), "{:?}", pm.objs[1].pos);
        assert!(at(2, 0.0), "{:?}", pm.objs[2].pos);
        assert_eq!(pm.objs[3].pos, Vec2::new(300.0, 300.0));
        assert!(at(4, 0.0), "far away in time: no stack");
    }

    #[test]
    fn stacking_moves_slider_path_with_it() {
        // a circle followed by a slider starting at the same spot: the earlier circle moves
        let b = bm("100,100,1000,1,0\n100,100,1100,2,0,L|200:100,1,100", "");
        let pm = PlayMap::new(&b, 0);
        let st = pm.radius * 0.1;
        assert!((pm.objs[0].pos.x - (100.0 - st)).abs() < 1e-3);
        let PKind::Slider(sl) = &pm.objs[1].kind else { panic!() };
        assert_eq!(pm.objs[1].pos, Vec2::new(100.0, 100.0));
        assert!((sl.path.pos_at(0.0).x - 100.0).abs() < 1e-3);
        // two sliders on top of each other: the earlier slider's whole path shifts
        let b = bm("100,100,1000,2,0,L|200:100,2,100\n100,100,1300,2,0,L|100:200,1,100", "");
        let pm = PlayMap::new(&b, 0);
        let PKind::Slider(sl) = &pm.objs[0].kind else { panic!() };
        let p0 = sl.path.pos_at(0.0);
        let p1 = sl.path.pos_at(sl.path_len);
        assert!((p0.x - (100.0 - st)).abs() < 1e-3 && (p1.x - (200.0 - st)).abs() < 1e-3, "{p0:?} {p1:?}");
        assert!((sl.events.last().unwrap().pos.x - (100.0 - st)).abs() < 1e-3, "tail of a 2-slide slider is at the start");
    }

    #[test]
    fn stacked_map_still_autoplays_to_ss() {
        let b = bm(
            "100,100,1000,5,0\n100,100,1150,1,0\n100,100,1300,1,0\n100,100,1450,2,0,L|200:100,1,100\n200,100,2300,1,0\n200,100,2450,1,0",
            "",
        );
        let pm = Arc::new(PlayMap::new(&b, 0));
        let mut g = Game::new(pm.clone());
        let mut ap = Autoplay::new(&pm);
        ap.drive(&mut g, pm.last_time + 500.0);
        assert!(g.finished());
        assert_eq!(g.stats.miss, 0, "{:?}", g.stats);
        assert_eq!(g.stats.n100 + g.stats.n50, 0, "{:?}", g.stats);
    }

    #[test]
    fn autoplay_gets_ss_on_mixed_map() {
        let b = bm(
            "100,100,1000,5,0\n200,100,1500,1,0\n300,150,2000,2,0,L|400:150,1,100\n100,300,3000,6,0,B|200:300|250:350|300:300,2,150\n256,192,5000,12,0,6500\n300,300,7000,1,0",
            "",
        );
        let pm = Arc::new(PlayMap::new(&b, 0));
        let mut g = Game::new(pm.clone());
        let mut ap = Autoplay::new(&pm);
        ap.drive(&mut g, pm.last_time + 500.0);
        assert!(g.finished());
        assert_eq!(g.stats.miss, 0, "{:?}", g.stats);
        assert_eq!(g.stats.n100 + g.stats.n50, 0, "{:?}", g.stats);
        assert_eq!(g.stats.n300, 6);
        assert_eq!(g.stats.max_combo, pm.max_combo);
        assert_eq!(g.result_rank(), Rank::SS);
        assert!(!g.failed);
        assert!(g.stats.score > 1000.0);
    }

    #[test]
    fn no_input_misses_everything_and_fails() {
        let objs: String = (0..40).map(|i| format!("{},{},{},1,0\n", 100 + i, 100, 1000 + i * 300)).collect();
        let b = bm(&objs, "");
        let mut g = game(&b, 0);
        g.advance(20000.0);
        assert!(g.failed, "health {}", g.health);
        let mut nf = game(&b, mods::NF);
        nf.advance(20000.0);
        assert!(!nf.failed);
        assert_eq!(nf.stats.miss, 40);
        assert_eq!(nf.result_rank(), Rank::D);
    }

    #[test]
    fn hit_window_boundaries_for_circles() {
        let b = bm("100,100,1000,1,0", "");
        let (w300, w100, w50) = hit_windows(8.0);
        assert_eq!((w300, w100, w50), (32.0, 76.0, 120.0));
        let cases: [(f64, Option<Judge>); 8] = [
            (0.0, Some(Judge::Great)),
            (32.0, Some(Judge::Great)),
            (-32.0, Some(Judge::Great)),
            (33.0, Some(Judge::Ok)),
            (-76.0, Some(Judge::Ok)),
            (77.0, Some(Judge::Meh)),
            (120.0, Some(Judge::Meh)),
            (-200.0, Some(Judge::Miss)), // too early: counts as a miss
        ];
        for (d, want) in cases {
            let mut g = game(&b, 0);
            g.cursor_move(500.0, Vec2::new(100.0, 100.0));
            g.key_press(1000.0 + d, 0);
            assert_eq!(g.st[0].judge, want, "delta {d}");
        }
        // after the 50 window nothing can be hit anymore
        let mut g = game(&b, 0);
        g.cursor_move(500.0, Vec2::new(100.0, 100.0));
        g.key_press(1000.0 + 121.0, 0);
        assert_eq!(g.st[0].judge, Some(Judge::Miss));
        // clicking outside of the circle does nothing
        let mut g = game(&b, 0);
        g.cursor_move(900.0, Vec2::new(300.0, 300.0));
        g.key_press(1000.0, 0);
        assert_eq!(g.st[0].judge, None);
        // far too early: ignored
        let mut g = game(&b, 0);
        g.cursor_move(0.0, Vec2::new(100.0, 100.0));
        g.key_press(100.0, 0);
        assert_eq!(g.st[0].judge, None);
    }

    #[test]
    fn note_lock_blocks_later_objects() {
        // two stacked circles 50ms apart; a single click hits only the first
        let b = bm("100,100,1000,1,0\n100,100,1050,1,0", "");
        let mut g = game(&b, 0);
        g.cursor_move(900.0, Vec2::new(100.0, 100.0));
        g.key_press(1050.0, 0);
        assert_eq!(g.st[0].judge, Some(Judge::Ok));
        assert!(g.st[0].done);
        assert!(!g.st[1].done);
    }

    #[test]
    fn slider_fully_tracked_is_great_with_full_combo() {
        let b = bm("100,100,1000,2,0,L|300:100,2,200", "");
        let pm = Arc::new(PlayMap::new(&b, 0));
        let mut g = Game::new(pm.clone());
        let mut ap = Autoplay::new(&pm);
        ap.drive(&mut g, pm.last_time + 100.0);
        assert_eq!(g.stats.n300, 1);
        assert_eq!(g.stats.max_combo, pm.max_combo);
        // head + ticks + 1 repeat + tail
        let PKind::Slider(s) = &pm.objs[0].kind else { panic!() };
        assert_eq!(pm.max_combo as usize, 1 + s.events.len());
    }

    #[test]
    fn slider_with_only_the_head_clicked_is_a_50() {
        let b = bm("100,100,1000,2,0,L|300:100,1,200", "");
        let pm = Arc::new(PlayMap::new(&b, 0));
        let mut g = Game::new(pm.clone());
        g.cursor_move(900.0, Vec2::new(100.0, 100.0));
        g.key_press(1000.0, 0);
        g.key_release(1010.0, 0);
        g.cursor_move(1020.0, Vec2::new(400.0, 400.0));
        g.advance(pm.last_time + 100.0);
        assert_eq!(g.stats.n50 + g.stats.n100, 1, "{:?}", g.stats);
        assert!(g.stats.max_combo <= 1);
    }

    #[test]
    fn spinner_needs_rotation() {
        let b = bm("256,192,1000,12,0,3000", "");
        let mut g = game(&b, 0);
        g.advance(4000.0);
        assert_eq!(g.stats.miss, 1);
        let mut g = game(&b, 0);
        let mut a = 0.0f32;
        let mut t = 1000.0;
        while t < 3000.0 {
            a += 0.04;
            g.cursor_move(t, SPINNER_CENTER + Vec2::new(a.cos() * 50.0, a.sin() * 50.0));
            t += 1.0;
        }
        g.advance(3100.0);
        assert_eq!(g.stats.n300, 1, "{:?}", g.stats);
    }

    #[test]
    fn hard_rock_flips_and_scales_difficulty() {
        let b = bm("100,100,1000,1,0", "");
        let pm = PlayMap::new(&b, mods::HR);
        assert_eq!(pm.objs[0].pos, Vec2::new(100.0, 284.0));
        assert!((pm.diff.cs - 5.2).abs() < 1e-5);
        assert!((pm.diff.od - 10.0).abs() < 1e-5);
        let ez = PlayMap::new(&b, mods::EZ);
        assert!((ez.diff.ar - 4.5).abs() < 1e-5);
    }

    #[test]
    fn rank_thresholds() {
        let mut s = Stats { n300: 100, ..Default::default() };
        assert_eq!(rank_for(&s, 0), Rank::SS);
        assert_eq!(rank_for(&s, mods::HD), Rank::SSH);
        s.n300 = 95;
        s.n100 = 5;
        assert_eq!(rank_for(&s, 0), Rank::S);
        s.miss = 1;
        assert_eq!(rank_for(&s, 0), Rank::A);
    }

    #[test]
    fn drain_rate_is_positive_and_hp_sensitive() {
        let objs: String = (0..60).map(|i| format!("{},{},{},1,0\n", 100, 100, 1000 + i * 400)).collect();
        let low = bm(&objs, "").hp;
        assert_eq!(low, 5.0);
        let a = PlayMap::new(&bm(&objs, ""), 0).drain_rate;
        let b2 = Beatmap::parse(&format!(
            "[Difficulty]\nHPDrainRate:9\nOverallDifficulty:8\n[TimingPoints]\n0,500,4,1,0,100,1,0\n[HitObjects]\n{objs}"
        ))
        .unwrap();
        let b = PlayMap::new(&b2, 0).drain_rate;
        assert!(a > 0.0 && b > a, "{a} {b}");
    }
}
