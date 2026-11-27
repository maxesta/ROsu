//! Star rating and performance points (pp) via `rosu-pp`, a port of the osu!lazer calculators.
//! Everything runs locally; nothing is ever uploaded anywhere.

use crate::play::{mods, Stats};
use rosu_pp::{any::DifficultyAttributes, Beatmap as RBeatmap, Difficulty, Performance};

/// Difficulty attributes of one map with one mod combination, reusable for many scores.
pub struct PpCalc {
    attrs: DifficultyAttributes,
    mods: u32,
    max_combo: u32,
}

/// The autoplay bit is not a "real" mod as far as pp is concerned.
fn pp_mods(m: u32) -> u32 {
    m & !mods::AUTO
}

impl PpCalc {
    pub fn new(osu_bytes: &[u8], mod_bits: u32) -> Result<PpCalc, String> {
        let map = RBeatmap::from_bytes(osu_bytes).map_err(|e| format!("cannot parse beatmap: {e}"))?;
        // Protects against maps built to hang the calculator.
        map.check_suspicion().map_err(|s| format!("beatmap rejected: {s:?}"))?;
        let m = pp_mods(mod_bits);
        let attrs = Difficulty::new().mods(m).calculate(&map);
        let max_combo = attrs.max_combo();
        if max_combo == 0 {
            return Err("beatmap has no scoreable objects".into());
        }
        Ok(PpCalc { attrs, mods: m, max_combo })
    }

    pub fn stars(&self) -> f64 {
        self.attrs.stars()
    }

    pub fn max_combo(&self) -> u32 {
        self.max_combo
    }

    /// pp of a finished play. `stats` must describe a complete play (every object judged).
    pub fn pp(&self, s: &Stats) -> f64 {
        let v = Performance::new(self.attrs.clone())
            .mods(self.mods)
            // Our judgement model is the classic (stable-like) one: sliders are a single hit.
            .lazer(false)
            .n300(s.n300)
            .n100(s.n100)
            .n50(s.n50)
            .misses(s.miss)
            .combo(s.max_combo.min(self.max_combo.max(1)))
            .calculate()
            .pp();
        if v.is_finite() {
            v
        } else {
            0.0
        }
    }

    /// pp of a perfect (SS) play with these mods.
    pub fn max_pp(&self) -> f64 {
        let v = Performance::new(self.attrs.clone()).mods(self.mods).lazer(false).calculate().pp();
        if v.is_finite() {
            v
        } else {
            0.0
        }
    }
}

/// Star rating only, without keeping anything around (used when indexing the library).
pub fn star_rating(osu_bytes: &[u8]) -> Result<f64, String> {
    PpCalc::new(osu_bytes, 0).map(|c| c.stars())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A demanding synthetic map: 300 circles with 150ms spacing and large jumps.
    pub fn synthetic_map(n: usize) -> String {
        let mut s = String::from(
            "osu file format v14\n[General]\nMode:0\n[Difficulty]\nHPDrainRate:5\nCircleSize:4\nOverallDifficulty:8\nApproachRate:9\nSliderMultiplier:1.4\nSliderTickRate:1\n[TimingPoints]\n0,500,4,1,0,100,1,0\n[HitObjects]\n",
        );
        for i in 0..n {
            let x = if i % 2 == 0 { 80 } else { 430 } + (i % 7) as i32 * 5;
            let y = 60 + ((i * 37) % 260) as i32;
            let nc = if i % 8 == 0 { 5 } else { 1 };
            s.push_str(&format!("{x},{y},{},{nc},0\n", 1000 + i * 150));
        }
        s
    }

    fn full(n: usize) -> Stats {
        Stats { n300: n as u32, max_combo: n as u32, combo: n as u32, ..Default::default() }
    }

    #[test]
    fn stars_and_pp_are_sane_and_monotonic() {
        let text = synthetic_map(300);
        let calc = PpCalc::new(text.as_bytes(), 0).unwrap();
        assert!(calc.stars() > 2.0, "stars {}", calc.stars());
        assert_eq!(calc.max_combo(), 300);

        let ss = calc.pp(&full(300));
        assert!(ss > 50.0, "ss pp {ss}");
        assert!((ss - calc.max_pp()).abs() < 1e-6);

        let mut with_misses = full(300);
        with_misses.n300 = 290;
        with_misses.miss = 10;
        with_misses.max_combo = 120;
        let p_miss = calc.pp(&with_misses);
        assert!(p_miss > 0.0 && p_miss < ss, "{p_miss} < {ss}");

        let mut with_100s = full(300);
        with_100s.n300 = 250;
        with_100s.n100 = 50;
        let p100 = calc.pp(&with_100s);
        assert!(p100 < ss && p100 > p_miss, "{p100}");
    }

    #[test]
    fn mods_change_stars_and_pp() {
        let text = synthetic_map(300);
        let nomod = PpCalc::new(text.as_bytes(), 0).unwrap();
        let dt = PpCalc::new(text.as_bytes(), mods::DT).unwrap();
        let ht = PpCalc::new(text.as_bytes(), mods::HT).unwrap();
        assert!(dt.stars() > nomod.stars() && ht.stars() < nomod.stars());
        assert!(dt.max_pp() > nomod.max_pp());
        // autoplay bit must not alter anything
        let at = PpCalc::new(text.as_bytes(), mods::AUTO).unwrap();
        assert!((at.stars() - nomod.stars()).abs() < 1e-9);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(PpCalc::new(b"not a beatmap", 0).is_err());
        assert!(PpCalc::new(b"", 0).is_err());
    }
}
