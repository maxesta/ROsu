//! `.osu` file parser (osu!standard subset used by the game).

use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Vec2 { x, y }
    }
    pub fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    pub fn dist(self, o: Vec2) -> f32 {
        (self - o).len()
    }
    pub fn lerp(self, o: Vec2, t: f32) -> Vec2 {
        self + (o - self) * t
    }
}

impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        Vec2::new(self.x * k, self.y * k)
    }
}

#[derive(Clone, Debug)]
pub struct TimingPoint {
    pub time: f64,
    /// Milliseconds per beat (uninherited) or negative SV percentage (inherited).
    pub beat_length: f64,
    pub uninherited: bool,
}

#[derive(Clone, Debug)]
pub struct SliderData {
    pub curve_type: char,
    /// Control points *excluding* the head position.
    pub points: Vec<Vec2>,
    pub slides: u32,
    pub length: f64,
}

#[derive(Clone, Debug)]
pub enum ObjKind {
    Circle,
    Slider(SliderData),
    Spinner { end_time: f64 },
}

#[derive(Clone, Debug)]
pub struct HitObject {
    pub pos: Vec2,
    pub time: f64,
    pub new_combo: bool,
    pub combo_skip: u32,
    pub kind: ObjKind,
}

#[derive(Clone, Debug, Default)]
pub struct Beatmap {
    pub format_version: i32,
    pub audio_file: String,
    pub audio_lead_in: f64,
    pub preview_time: f64,
    pub mode: u8,
    pub stack_leniency: f32,

    pub title: String,
    pub title_unicode: String,
    pub artist: String,
    pub artist_unicode: String,
    pub creator: String,
    pub version: String,
    pub source: String,
    pub tags: String,

    pub hp: f32,
    pub cs: f32,
    pub ar: f32,
    pub od: f32,
    pub slider_multiplier: f64,
    pub slider_tick_rate: f64,

    pub background: Option<String>,
    pub breaks: Vec<(f64, f64)>,
    pub timing: Vec<TimingPoint>,
    pub combo_colors: Vec<[u8; 3]>,
    pub objects: Vec<HitObject>,
}

fn pf(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok()
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').to_string()
}

impl Beatmap {
    pub fn parse(text: &str) -> Result<Beatmap, String> {
        let text = text.trim_start_matches('\u{feff}');
        let mut bm = Beatmap {
            format_version: 14,
            slider_multiplier: 1.4,
            slider_tick_rate: 1.0,
            stack_leniency: 0.7,
            hp: 5.0,
            cs: 5.0,
            od: 5.0,
            ar: f32::NAN,
            ..Default::default()
        };
        let mut section = String::new();

        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            if let Some(rest) = line.strip_prefix("osu file format v") {
                bm.format_version = rest.trim().parse().unwrap_or(14);
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].to_string();
                continue;
            }
            match section.as_str() {
                "General" | "Metadata" | "Difficulty" | "Colours" => {
                    if let Some((k, v)) = line.split_once(':') {
                        bm.kv(&section, k.trim(), v.trim());
                    }
                }
                "Events" => bm.event(line),
                "TimingPoints" => bm.timing_point(line),
                "HitObjects" => {
                    if let Some(o) = parse_object(line) {
                        bm.objects.push(o);
                    }
                }
                _ => {}
            }
        }

        if bm.ar.is_nan() {
            bm.ar = bm.od;
        }
        // Timing points must be ordered by time (stable sort keeps file order for ties).
        bm.timing.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
        bm.objects.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));

        if bm.objects.is_empty() {
            return Err("beatmap has no hit objects".into());
        }
        Ok(bm)
    }

    pub fn parse_bytes(bytes: &[u8]) -> Result<Beatmap, String> {
        Self::parse(&String::from_utf8_lossy(bytes))
    }

    fn kv(&mut self, section: &str, k: &str, v: &str) {
        match (section, k) {
            ("General", "AudioFilename") => self.audio_file = v.to_string(),
            ("General", "AudioLeadIn") => self.audio_lead_in = pf(v).unwrap_or(0.0),
            ("General", "PreviewTime") => self.preview_time = pf(v).unwrap_or(-1.0),
            ("General", "Mode") => self.mode = v.parse().unwrap_or(0),
            ("General", "StackLeniency") => self.stack_leniency = pf(v).unwrap_or(0.7) as f32,
            ("Metadata", "Title") => self.title = v.to_string(),
            ("Metadata", "TitleUnicode") => self.title_unicode = v.to_string(),
            ("Metadata", "Artist") => self.artist = v.to_string(),
            ("Metadata", "ArtistUnicode") => self.artist_unicode = v.to_string(),
            ("Metadata", "Creator") => self.creator = v.to_string(),
            ("Metadata", "Version") => self.version = v.to_string(),
            ("Metadata", "Source") => self.source = v.to_string(),
            ("Metadata", "Tags") => self.tags = v.to_string(),
            ("Difficulty", "HPDrainRate") => self.hp = pf(v).unwrap_or(5.0) as f32,
            ("Difficulty", "CircleSize") => self.cs = pf(v).unwrap_or(5.0) as f32,
            ("Difficulty", "OverallDifficulty") => self.od = pf(v).unwrap_or(5.0) as f32,
            ("Difficulty", "ApproachRate") => self.ar = pf(v).unwrap_or(5.0) as f32,
            ("Difficulty", "SliderMultiplier") => self.slider_multiplier = pf(v).unwrap_or(1.4),
            ("Difficulty", "SliderTickRate") => self.slider_tick_rate = pf(v).unwrap_or(1.0),
            ("Colours", key) if key.starts_with("Combo") => {
                let c: Vec<u8> = v.split(',').filter_map(|p| p.trim().parse::<u8>().ok()).collect();
                if c.len() >= 3 {
                    self.combo_colors.push([c[0], c[1], c[2]]);
                }
            }
            _ => {}
        }
    }

    fn event(&mut self, line: &str) {
        let p: Vec<&str> = line.split(',').collect();
        if p.len() < 3 {
            return;
        }
        match p[0].trim() {
            "0" | "Background" => {
                if self.background.is_none() {
                    let name = unquote(p[2]);
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png") {
                        self.background = Some(name);
                    }
                }
            }
            "2" | "Break" => {
                if let (Some(a), Some(b)) = (pf(p[1]), pf(p[2])) {
                    if b > a {
                        self.breaks.push((a, b));
                    }
                }
            }
            _ => {}
        }
    }

    fn timing_point(&mut self, line: &str) {
        let p: Vec<&str> = line.split(',').collect();
        if p.len() < 2 {
            return;
        }
        let (Some(time), Some(bl)) = (pf(p[0]), pf(p[1])) else { return };
        let uninherited = match p.get(6) {
            Some(f) => f.trim() != "0",
            None => bl > 0.0,
        };
        self.timing.push(TimingPoint { time, beat_length: bl, uninherited });
    }

    /// (beat length of the red line in effect, slider velocity multiplier) at `time`.
    pub fn timing_at(&self, time: f64) -> (f64, f64) {
        let first_red = self.timing.iter().find(|t| t.uninherited && t.beat_length > 0.0).map(|t| t.beat_length).unwrap_or(500.0);
        let mut beat = first_red;
        let mut sv = 1.0;
        for t in &self.timing {
            if t.time > time {
                break;
            }
            if t.uninherited {
                if t.beat_length > 0.0 {
                    beat = t.beat_length;
                }
                sv = 1.0;
            } else if t.beat_length < 0.0 {
                sv = (100.0 / -t.beat_length).clamp(0.1, 10.0);
            }
        }
        (beat, sv)
    }

    /// Most commonly used beat length (ms) — used for BPM display.
    pub fn main_beat_length(&self) -> f64 {
        let reds: Vec<&TimingPoint> = self.timing.iter().filter(|t| t.uninherited && t.beat_length > 0.0).collect();
        if reds.is_empty() {
            return 500.0;
        }
        let end = self.objects.last().map(|o| o.end_time()).unwrap_or(0.0);
        let mut best = (reds[0].beat_length, -1.0f64);
        let mut acc: Vec<(f64, f64)> = Vec::new();
        for (i, r) in reds.iter().enumerate() {
            let next = reds.get(i + 1).map(|n| n.time).unwrap_or(end.max(r.time));
            let dur = (next - r.time).max(0.0);
            if let Some(e) = acc.iter_mut().find(|(b, _)| (*b - r.beat_length).abs() < 1e-6) {
                e.1 += dur;
            } else {
                acc.push((r.beat_length, dur));
            }
        }
        for (b, d) in acc {
            if d > best.1 {
                best = (b, d);
            }
        }
        best.0
    }

    pub fn bpm(&self) -> f64 {
        60000.0 / self.main_beat_length()
    }

    pub fn first_time(&self) -> f64 {
        self.objects.first().map(|o| o.time).unwrap_or(0.0)
    }

    pub fn last_time(&self) -> f64 {
        self.objects.iter().map(|o| self.object_end_time(o)).fold(0.0, f64::max)
    }

    /// End time of an object, resolving slider durations through the timing points.
    pub fn object_end_time(&self, o: &HitObject) -> f64 {
        match &o.kind {
            ObjKind::Circle => o.time,
            ObjKind::Spinner { end_time } => *end_time,
            ObjKind::Slider(s) => {
                let (beat, sv) = self.timing_at(o.time);
                let span = s.length / (self.slider_multiplier * 100.0 * sv) * beat;
                o.time + span * s.slides as f64
            }
        }
    }

    pub fn display_title(&self) -> &str {
        &self.title
    }
}

impl HitObject {
    /// Cheap end time that does not need timing information (spinners only).
    pub fn end_time(&self) -> f64 {
        match &self.kind {
            ObjKind::Spinner { end_time } => *end_time,
            _ => self.time,
        }
    }
}

fn parse_object(line: &str) -> Option<HitObject> {
    let p: Vec<&str> = line.split(',').collect();
    if p.len() < 4 {
        return None;
    }
    let x = pf(p[0])? as f32;
    let y = pf(p[1])? as f32;
    let time = pf(p[2])?;
    let typ: i32 = p[3].trim().parse().ok()?;
    let new_combo = typ & 4 != 0;
    let combo_skip = ((typ >> 4) & 7) as u32;
    let pos = Vec2::new(x, y);

    let kind = if typ & 1 != 0 {
        ObjKind::Circle
    } else if typ & 2 != 0 {
        let def = p.get(5)?;
        let mut it = def.split('|');
        let curve_type = it.next()?.trim().chars().next().unwrap_or('B');
        let mut points = Vec::new();
        for pt in it {
            let (a, b) = pt.split_once(':')?;
            points.push(Vec2::new(pf(a)? as f32, pf(b)? as f32));
        }
        let slides: u32 = p.get(6)?.trim().parse().ok()?;
        let length = pf(p.get(7)?)?;
        if slides == 0 {
            return None;
        }
        ObjKind::Slider(SliderData { curve_type, points, slides, length: length.max(0.0) })
    } else if typ & 8 != 0 {
        let end_time = pf(p.get(5)?)?;
        ObjKind::Spinner { end_time: end_time.max(time) }
    } else {
        return None; // mania holds etc.
    };

    Some(HitObject { pos, time, new_combo, combo_skip, kind })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}osu file format v14\n\n[General]\nAudioFilename: song.mp3\nAudioLeadIn: 0\nPreviewTime: 1000\nMode: 0\n\n[Metadata]\nTitle:Test Song\nArtist:Someone\nCreator:me\nVersion:Hard\n\n[Difficulty]\nHPDrainRate:5\nCircleSize:4\nOverallDifficulty:8\nApproachRate:9\nSliderMultiplier:1.4\nSliderTickRate:1\n\n[Events]\n0,0,\"bg.jpg\",0,0\n2,5000,6000\n\n[TimingPoints]\n0,500,4,1,0,100,1,0\n2000,-50,4,1,0,100,0,0\n\n[Colours]\nCombo1 : 255,0,0\n\n[HitObjects]\n256,192,1000,5,0\n100,100,2000,2,0,L|200:100,2,100\n256,192,4000,12,0,5000\n";

    #[test]
    fn parses_sections() {
        let b = Beatmap::parse(SAMPLE).unwrap();
        assert_eq!(b.title, "Test Song");
        assert_eq!(b.cs, 4.0);
        assert_eq!(b.ar, 9.0);
        assert_eq!(b.objects.len(), 3);
        assert_eq!(b.background.as_deref(), Some("bg.jpg"));
        assert_eq!(b.breaks, vec![(5000.0, 6000.0)]);
        assert!(b.objects[0].new_combo);
        assert!((b.bpm() - 120.0).abs() < 1e-9);
        assert_eq!(b.combo_colors.len(), 1);
    }

    #[test]
    fn slider_duration_uses_sv() {
        let b = Beatmap::parse(SAMPLE).unwrap();
        // 100px, SV x2 (inherited -50), multiplier 1.4, beat 500ms, 2 slides:
        // 100 / (1.4*100*2) * 500 = 178.57ms per slide.
        let end = b.object_end_time(&b.objects[1]);
        assert!((end - (2000.0 + 2.0 * 178.5714285714)).abs() < 1e-3, "{end}");
    }

    #[test]
    fn missing_ar_defaults_to_od() {
        let b = Beatmap::parse("[Difficulty]\nOverallDifficulty:7\n[HitObjects]\n0,0,0,1,0\n").unwrap();
        assert_eq!(b.ar, 7.0);
    }
}
