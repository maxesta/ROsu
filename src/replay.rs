//! Recording of the player's input and export to osu!'s `.osr` replay format.
//!
//! Replays can only be *exported* (to watch them in another program); this client has no replay player.

use lzma_rust2::{LzmaOptions, LzmaWriter};
use std::io::Write;

/// Key bits of a replay frame, as in the osu! format. Keyboard keys also set the matching mouse bit.
pub const M1: u8 = 1;
pub const M2: u8 = 2;
pub const K1: u8 = 4;
pub const K2: u8 = 8;

/// One input sample in beatmap time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Milliseconds on the beatmap's clock (not scaled by DT/HT).
    pub t: i32,
    /// Cursor position in playfield units, as the game used it (HR-flipped when HR is on).
    pub x: f32,
    pub y: f32,
    pub keys: u8,
}

/// Collects the frames of one play. Cheap enough to run on every input event.
#[derive(Clone, Debug, Default)]
pub struct Recorder {
    frames: Vec<Frame>,
    x: f32,
    y: f32,
    keys: u8,
    /// A cursor move that was not stored yet because it came right after the previous frame.
    pending: Option<i32>,
}

/// Cursor moves closer together than this are merged (the latest position wins).
const MIN_MOVE_GAP_MS: i32 = 2;

impl Recorder {
    pub fn new() -> Recorder {
        Recorder::default()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    fn push(&mut self, t: i32) {
        self.pending = None;
        let f = Frame { t, x: self.x, y: self.y, keys: self.keys };
        match self.frames.last_mut() {
            Some(last) if last.t >= t => {
                // same millisecond: the newest state replaces it, but time never runs backwards
                last.x = f.x;
                last.y = f.y;
                last.keys = f.keys;
            }
            _ => self.frames.push(f),
        }
    }

    /// The cursor moved to (x, y) at beatmap time `t` (ms).
    pub fn mouse(&mut self, t: f64, x: f32, y: f32) {
        let t = t.round() as i32;
        self.x = x;
        self.y = y;
        match self.frames.last() {
            Some(last) if t - last.t < MIN_MOVE_GAP_MS => self.pending = Some(t),
            _ => self.push(t),
        }
    }

    /// The set of pressed keys changed to `keys` at time `t` (ms). Always stored.
    pub fn keys(&mut self, t: f64, keys: u8) {
        if keys == self.keys && !self.frames.is_empty() {
            return;
        }
        self.keys = keys;
        self.push(t.round() as i32);
    }

    /// The finished list of frames (a cursor move that was still waiting is stored as the last frame).
    pub fn finish(mut self) -> Vec<Frame> {
        if let Some(t) = self.pending.take() {
            let t = t.max(self.frames.last().map_or(t, |f| f.t + 1));
            self.push(t);
        }
        self.frames
    }
}

fn fmt_coord(v: f32) -> String {
    let mut s = format!("{:.2}", if v.is_finite() { v } else { 0.0 });
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// The text form of the replay data: `delta|x|y|keys,` per frame, with osu!'s two leading marker frames and
/// the trailing RNG-seed frame. With HR the stored y is mirrored back, as the official client stores it.
pub fn replay_text(frames: &[Frame], flip_y: bool, seed: i32) -> String {
    let mut s = String::with_capacity(frames.len() * 18 + 64);
    s.push_str("0|256|-500|0,-1|256|-500|0,");
    let mut prev: i64 = -1;
    for f in frames {
        let w = f.t as i64 - prev;
        prev = f.t as i64;
        let y = if flip_y { 384.0 - f.y } else { f.y };
        s.push_str(&w.to_string());
        s.push('|');
        s.push_str(&fmt_coord(f.x));
        s.push('|');
        s.push_str(&fmt_coord(y));
        s.push('|');
        s.push_str(&f.keys.to_string());
        s.push(',');
    }
    s.push_str(&format!("-12345|0|0|{seed},"));
    s
}

/// The inverse of [`replay_text`] (for tests and tools): frames in game coordinates, without the marker and seed frames.
pub fn parse_text(text: &str, flip_y: bool) -> Vec<Frame> {
    let mut out = Vec::new();
    let (mut t, mut n) = (0i64, 0);
    for f in text.split(',').filter(|f| !f.is_empty()) {
        let p: Vec<&str> = f.split('|').collect();
        if p.len() != 4 {
            continue;
        }
        let w: i64 = p[0].parse().unwrap_or(0);
        if w == -12345 {
            break;
        }
        t += w;
        n += 1;
        if n <= 2 {
            continue;
        }
        let (x, y): (f32, f32) = (p[1].parse().unwrap_or(0.0), p[2].parse().unwrap_or(0.0));
        out.push(Frame { t: t as i32, x, y: if flip_y { 384.0 - y } else { y }, keys: p[3].parse().unwrap_or(0) });
    }
    out
}

/// Everything the `.osr` header needs besides the frames.
#[derive(Clone, Debug)]
pub struct ReplayMeta {
    pub beatmap_md5: String,
    pub player: String,
    pub mods: u32,
    pub n300: u32,
    pub n100: u32,
    pub n50: u32,
    pub miss: u32,
    pub score: u32,
    pub max_combo: u32,
    /// Full combo without a single miss.
    pub perfect: bool,
    /// Unix time in seconds.
    pub timestamp: u64,
    /// True with HR: the game mirrors the playfield, the file stores the unmirrored cursor.
    pub flip_y: bool,
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    if s.is_empty() {
        out.push(0);
        return;
    }
    out.push(0x0b);
    let mut n = s.len() as u64;
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
    out.extend_from_slice(s.as_bytes());
}

fn compress(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let opts = LzmaOptions::with_preset(6);
    let mut w = LzmaWriter::new_use_header(Vec::new(), &opts, Some(data.len() as u64)).map_err(std::io::Error::other)?;
    w.write_all(data)?;
    w.finish().map_err(std::io::Error::other)
}

/// Builds the complete `.osr` file (osu!standard, format version 20210520).
pub fn write_osr(meta: &ReplayMeta, frames: &[Frame]) -> std::io::Result<Vec<u8>> {
    let seed = (meta.timestamp & 0x7fff_ffff) as i32;
    let text = replay_text(frames, meta.flip_y, seed);
    let packed = compress(text.as_bytes())?;
    let replay_md5 = format!("{:x}", md5::compute(text.as_bytes()));

    let mut o: Vec<u8> = Vec::with_capacity(packed.len() + 256);
    o.push(0); // game mode: osu!standard
    o.extend_from_slice(&20210520i32.to_le_bytes());
    put_str(&mut o, &meta.beatmap_md5);
    put_str(&mut o, &meta.player);
    put_str(&mut o, &replay_md5);
    let short = |v: u32| v.min(u16::MAX as u32) as u16;
    for v in [short(meta.n300), short(meta.n100), short(meta.n50), 0, 0, short(meta.miss)] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.extend_from_slice(&meta.score.to_le_bytes());
    o.extend_from_slice(&short(meta.max_combo).to_le_bytes());
    o.push(meta.perfect as u8);
    o.extend_from_slice(&meta.mods.to_le_bytes());
    put_str(&mut o, ""); // life bar graph: not recorded
    let ticks = (meta.timestamp as i64) * 10_000_000 + 621_355_968_000_000_000;
    o.extend_from_slice(&ticks.to_le_bytes());
    o.extend_from_slice(&(packed.len() as i32).to_le_bytes());
    o.extend_from_slice(&packed);
    o.extend_from_slice(&0i64.to_le_bytes()); // online score id: there is no server
    Ok(o)
}

/// (year, month, day, hour, minute, second) in UTC.
fn civil(ts: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (ts / 86_400) as i64;
    let secs = (ts % 86_400) as u32;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, secs / 3600, secs / 60 % 60, secs % 60)
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect::<String>().trim().to_string()
}

/// A file name like the official client's: `Player - Artist - Title [Diff] (2026-11-25_08-08-31) Osu.osr`.
/// The time is UTC. Characters Windows does not allow in file names are replaced.
pub fn file_name(player: &str, artist: &str, title: &str, version: &str, timestamp: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(timestamp);
    let mut base = format!("{} - {} - {} [{}]", clean(player), clean(artist), clean(title), clean(version));
    if base.chars().count() > 150 {
        base = base.chars().take(150).collect::<String>().trim_end().to_string();
    }
    format!("{base} ({y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}) Osu.osr")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lzma_rust2::LzmaReader;
    use std::io::Read;

    struct Rd<'a>(&'a [u8], usize);
    impl<'a> Rd<'a> {
        fn take(&mut self, n: usize) -> &'a [u8] {
            let s = &self.0[self.1..self.1 + n];
            self.1 += n;
            s
        }
        fn u8(&mut self) -> u8 {
            self.take(1)[0]
        }
        fn u16(&mut self) -> u16 {
            u16::from_le_bytes(self.take(2).try_into().unwrap())
        }
        fn i32(&mut self) -> i32 {
            i32::from_le_bytes(self.take(4).try_into().unwrap())
        }
        fn i64(&mut self) -> i64 {
            i64::from_le_bytes(self.take(8).try_into().unwrap())
        }
        fn string(&mut self) -> String {
            match self.u8() {
                0 => String::new(),
                0x0b => {
                    let (mut n, mut shift) = (0usize, 0);
                    loop {
                        let b = self.u8();
                        n |= ((b & 0x7f) as usize) << shift;
                        shift += 7;
                        if b & 0x80 == 0 {
                            break;
                        }
                    }
                    String::from_utf8(self.take(n).to_vec()).unwrap()
                }
                b => panic!("bad string marker {b}"),
            }
        }
    }

    fn meta() -> ReplayMeta {
        ReplayMeta {
            beatmap_md5: "e29011d0f0ad8d70f92a1c776843995c".into(),
            player: "Maxesta".into(),
            mods: 24,
            n300: 120,
            n100: 7,
            n50: 2,
            miss: 1,
            score: 1_234_567,
            max_combo: 99,
            perfect: false,
            timestamp: 1_795_461_486,
            flip_y: false,
        }
    }

    fn frames() -> Vec<Frame> {
        vec![
            Frame { t: -50, x: 100.0, y: 100.0, keys: 0 },
            Frame { t: 10, x: 120.5, y: 90.25, keys: 5 },
            Frame { t: 70, x: 130.0, y: 80.0, keys: 0 },
        ]
    }

    #[test]
    fn text_has_marker_frames_deltas_and_seed() {
        let t = replay_text(&frames(), false, 42);
        assert_eq!(t, "0|256|-500|0,-1|256|-500|0,-49|100|100|0,60|120.5|90.25|5,60|130|80|0,-12345|0|0|42,");
    }

    #[test]
    fn hard_rock_mirrors_y_back() {
        let t = replay_text(&frames(), true, 1);
        assert!(t.contains(",-49|100|284|0,"), "{t}");
        assert!(t.contains("|120.5|293.75|5,"), "{t}");
    }

    #[test]
    fn coordinates_are_short_and_never_negative_zero() {
        assert_eq!(fmt_coord(256.0), "256");
        assert_eq!(fmt_coord(-0.001), "0");
        assert_eq!(fmt_coord(12.3456), "12.35");
        assert_eq!(fmt_coord(f32::NAN), "0");
    }

    #[test]
    fn recorder_merges_close_moves_and_keeps_key_frames() {
        let mut r = Recorder::new();
        r.mouse(100.0, 10.0, 10.0);
        r.mouse(100.4, 11.0, 11.0); // < 2 ms after the frame: waits
        r.mouse(101.0, 12.0, 12.0); // still waiting; only the newest position survives
        r.keys(101.2, K1 | M1); // key frame carries the newest position
        r.mouse(150.0, 20.0, 20.0);
        r.mouse(150.5, 21.0, 21.0); // waits, flushed by finish()
        let f = r.finish();
        assert_eq!(
            f,
            vec![
                Frame { t: 100, x: 10.0, y: 10.0, keys: 0 },
                Frame { t: 101, x: 12.0, y: 12.0, keys: 5 },
                Frame { t: 150, x: 20.0, y: 20.0, keys: 5 },
                Frame { t: 151, x: 21.0, y: 21.0, keys: 5 },
            ]
        );
    }

    #[test]
    fn recorder_ignores_unchanged_keys_and_never_goes_backwards() {
        let mut r = Recorder::new();
        r.mouse(10.0, 1.0, 1.0);
        r.keys(12.0, 0); // nothing changed
        r.keys(12.0, 1);
        r.keys(11.0, 2); // late event: merged into the last frame instead of going back in time
        let f = r.finish();
        assert_eq!(f.len(), 2);
        assert!(f.windows(2).all(|w| w[0].t < w[1].t));
        assert_eq!(f[1].keys, 2);
    }

    #[test]
    fn osr_round_trip() {
        let m = meta();
        let fr = frames();
        let bytes = write_osr(&m, &fr).unwrap();
        let mut r = Rd(&bytes, 0);
        assert_eq!(r.u8(), 0);
        assert_eq!(r.i32(), 20210520);
        assert_eq!(r.string(), m.beatmap_md5);
        assert_eq!(r.string(), "Maxesta");
        let replay_md5 = r.string();
        assert_eq!(replay_md5.len(), 32);
        let counts: Vec<u16> = (0..6).map(|_| r.u16()).collect();
        assert_eq!(counts, vec![120, 7, 2, 0, 0, 1]);
        assert_eq!(r.i32(), 1_234_567);
        assert_eq!(r.u16(), 99);
        assert_eq!(r.u8(), 0);
        assert_eq!(r.i32(), 24);
        assert_eq!(r.string(), "");
        assert_eq!(r.i64(), 1_795_461_486 * 10_000_000 + 621_355_968_000_000_000);
        let n = r.i32() as usize;
        let packed = r.take(n);
        assert_eq!(r.i64(), 0, "online score id");
        assert_eq!(r.1, bytes.len(), "no trailing bytes");

        let mut rd = LzmaReader::new_mem_limit(packed, u32::MAX, None).unwrap();
        let mut text = String::new();
        rd.read_to_string(&mut text).unwrap();
        assert_eq!(text, replay_text(&fr, false, (m.timestamp & 0x7fff_ffff) as i32));
        assert_eq!(replay_md5, format!("{:x}", md5::compute(text.as_bytes())));
    }

    #[test]
    fn text_parses_back_to_the_same_frames() {
        for flip in [false, true] {
            let fr = frames();
            assert_eq!(parse_text(&replay_text(&fr, flip, 7), flip), fr);
        }
    }

    /// Plays a few circles with hard rock, records the input like the game does, exports it, reads it back
    /// and feeds it to a fresh game: the score must be identical.
    #[test]
    fn exported_replay_reproduces_the_play() {
        use crate::beatmap::{Beatmap, Vec2};
        use crate::play::{mods, Game, PlayMap};
        use std::sync::Arc;
        let osu = "osu file format v14\n[General]\nStackLeniency: 0.7\n[Difficulty]\nHPDrainRate:5\nCircleSize:4\nOverallDifficulty:7\nApproachRate:8\nSliderMultiplier:1.4\nSliderTickRate:1\n[TimingPoints]\n0,500,4,1,0,100,1,0\n[HitObjects]\n60,60,1000,1,0\n400,100,1500,1,0\n300,300,2000,1,0\n100,250,2500,1,0\n";
        let bm = Beatmap::parse_bytes(osu.as_bytes()).unwrap();
        let pm = Arc::new(PlayMap::new(&bm, mods::HR));
        let mut game = Game::new(pm.clone());
        let mut rec = Recorder::new();
        let late = [0.0, 25.0, -40.0, 90.0]; // a mix of 300s and worse
        for (o, d) in pm.objs.iter().zip(late) {
            let (t0, t1) = (o.time - 120.0, o.time + d);
            game.cursor_move(t0, Vec2::new(o.pos.x + 3.0, o.pos.y - 2.0));
            rec.mouse(t0, o.pos.x + 3.0, o.pos.y - 2.0);
            game.cursor_move(t1 - 1.0, o.pos);
            rec.mouse(t1 - 1.0, o.pos.x, o.pos.y);
            game.key_press(t1, 0);
            rec.keys(t1, K1 | M1);
            game.key_release(t1 + 40.0, 0);
            rec.keys(t1 + 40.0, 0);
        }
        game.advance(5000.0);
        let want = game.stats.clone();
        assert_eq!(want.n300 + want.n100 + want.n50 + want.miss, 4);

        let meta = ReplayMeta { mods: mods::HR, flip_y: true, ..meta() };
        let bytes = write_osr(&meta, &rec.finish()).unwrap();
        let mut r = Rd(&bytes, 0);
        r.take(5);
        for _ in 0..3 {
            r.string();
        }
        r.take(12 + 4 + 2 + 1 + 4);
        r.string();
        r.take(8);
        let n = r.i32() as usize;
        let mut text = String::new();
        LzmaReader::new_mem_limit(r.take(n), u32::MAX, None).unwrap().read_to_string(&mut text).unwrap();

        let mut again = Game::new(pm.clone());
        let mut down = false;
        for f in parse_text(&text, true) {
            again.cursor_move(f.t as f64, Vec2::new(f.x, f.y));
            let now = f.keys & K1 != 0;
            if now && !down {
                again.key_press(f.t as f64, 0);
            } else if !now && down {
                again.key_release(f.t as f64, 0);
            }
            down = now;
        }
        again.advance(5000.0);
        assert_eq!(again.stats.score, want.score);
        assert_eq!((again.stats.n300, again.stats.n100, again.stats.n50, again.stats.miss), (want.n300, want.n100, want.n50, want.miss));
    }

    #[test]
    fn long_replays_compress_well() {
        let fr: Vec<Frame> = (0..60_000)
            .map(|i| Frame {
                t: i * 3,
                x: 256.0 + 200.0 * (i as f32 * 0.003).sin(),
                y: 192.0 + 150.0 * (i as f32 * 0.002).cos(),
                keys: if i % 40 < 6 { 5 } else { 0 },
            })
            .collect();
        let raw = replay_text(&fr, false, 0).len();
        let bytes = write_osr(&meta(), &fr).unwrap();
        assert!(bytes.len() * 2 < raw, "{} vs {}", bytes.len(), raw);
    }

    #[test]
    fn file_names_are_safe_and_dated() {
        let n = file_name("Max", "AC/DC", "Who Made Who?", "Hard: [x]", 1_795_461_486);
        assert_eq!(n, "Max - AC_DC - Who Made Who_ [Hard_ [x]] (2026-11-23_19-18-06) Osu.osr");
        assert!(!n.contains('/') && !n.contains('?') && !n.contains(':'));
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
        let long = file_name("p", &"a".repeat(400), "t", "v", 0);
        assert!(long.chars().count() < 200);
    }
}
