//! Local score storage. Scores live in one JSON-lines file: appending a score never rewrites old ones,
//! so a crash or power loss can at worst lose the line being written.

use crate::play::{rank_for, Rank, Stats};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ScoreRec {
    pub md5: String,
    /// Unix time in seconds.
    pub ts: u64,
    pub mods: u32,
    pub score: u64,
    pub combo: u32,
    pub map_combo: u32,
    pub n300: u32,
    pub n100: u32,
    pub n50: u32,
    pub miss: u32,
    pub acc: f64,
    pub rank: String,
    pub pp: f64,
    pub stars: f64,
}

pub fn rank_code(r: Rank) -> &'static str {
    match r {
        Rank::SS => "SS",
        Rank::SSH => "SSH",
        Rank::S => "S",
        Rank::SH => "SH",
        Rank::A => "A",
        Rank::B => "B",
        Rank::C => "C",
        Rank::D => "D",
    }
}

pub fn rank_from_code(s: &str) -> Rank {
    match s {
        "SS" => Rank::SS,
        "SSH" => Rank::SSH,
        "S" => Rank::S,
        "SH" => Rank::SH,
        "A" => Rank::A,
        "B" => Rank::B,
        "C" => Rank::C,
        _ => Rank::D,
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl ScoreRec {
    pub fn new(md5: &str, mods: u32, stats: &Stats, map_combo: u32, pp: f64, stars: f64) -> ScoreRec {
        ScoreRec {
            md5: md5.to_string(),
            ts: now_secs(),
            mods,
            score: stats.score.max(0.0).round() as u64,
            combo: stats.max_combo,
            map_combo,
            n300: stats.n300,
            n100: stats.n100,
            n50: stats.n50,
            miss: stats.miss,
            acc: stats.accuracy(),
            rank: rank_code(rank_for(stats, mods)).to_string(),
            pp,
            stars,
        }
    }

    pub fn full_combo(&self) -> bool {
        self.miss == 0 && self.combo >= self.map_combo
    }
}

/// Weighted total pp, the way the official profile computes it: every best score counts 95% of the
/// previous one, plus a bonus for the number of scored maps.
pub fn weighted_total(pps_desc: &[f64]) -> f64 {
    let weighted: f64 = pps_desc.iter().enumerate().map(|(i, pp)| pp * 0.95f64.powi(i as i32)).sum();
    let bonus = 416.6667 * (1.0 - 0.9994f64.powi(pps_desc.len() as i32));
    weighted + bonus
}

pub struct ScoreDb {
    path: PathBuf,
    pub all: Vec<ScoreRec>,
}

impl ScoreDb {
    pub fn load(path: &Path) -> ScoreDb {
        let mut all = Vec::new();
        if let Ok(text) = fs::read_to_string(path) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Ok(r) = serde_json::from_str::<ScoreRec>(line) {
                    all.push(r);
                }
            }
        }
        ScoreDb { path: path.to_path_buf(), all }
    }

    /// Appends the score to disk and keeps it in memory. Returns false if it could not be written.
    pub fn add(&mut self, rec: ScoreRec) -> bool {
        let ok = (|| -> std::io::Result<()> {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
            let line = serde_json::to_string(&rec).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
            writeln!(f, "{line}")?;
            f.flush()
        })()
        .is_ok();
        self.all.push(rec);
        ok
    }

    /// Scores of one map, highest score first.
    pub fn for_map(&self, md5: &str) -> Vec<&ScoreRec> {
        let mut v: Vec<&ScoreRec> = self.all.iter().filter(|s| s.md5 == md5).collect();
        v.sort_by(|a, b| b.score.cmp(&a.score).then(b.ts.cmp(&a.ts)));
        v
    }

    pub fn best_score(&self, md5: &str) -> Option<u64> {
        self.all.iter().filter(|s| s.md5 == md5).map(|s| s.score).max()
    }

    /// Best (by pp) score of every map, highest pp first.
    pub fn best_pp_per_map(&self) -> Vec<&ScoreRec> {
        let mut best: HashMap<&str, &ScoreRec> = HashMap::new();
        for s in &self.all {
            let e = best.entry(s.md5.as_str()).or_insert(s);
            if s.pp > e.pp {
                *e = s;
            }
        }
        let mut v: Vec<&ScoreRec> = best.into_values().collect();
        v.sort_by(|a, b| b.pp.partial_cmp(&a.pp).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    pub fn total_pp(&self) -> f64 {
        let pps: Vec<f64> = self.best_pp_per_map().iter().map(|s| s.pp).collect();
        weighted_total(&pps)
    }

    pub fn play_count(&self) -> usize {
        self.all.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::temp_dir;

    fn stats(n300: u32, n100: u32, miss: u32, score: f64) -> Stats {
        Stats { score, combo: 0, max_combo: n300 + n100, n300, n100, n50: 0, miss }
    }

    #[test]
    fn append_reload_and_rank_codes() {
        let d = temp_dir("scores");
        let p = d.join("scores.jsonl");
        let mut db = ScoreDb::load(&p);
        assert!(db.all.is_empty());
        let a = ScoreRec::new("aaa", 0, &stats(100, 0, 0, 123_456.0), 100, 150.5, 5.2);
        assert_eq!(a.rank, "SS");
        assert!(a.full_combo());
        assert!(db.add(a.clone()));
        assert!(db.add(ScoreRec::new("aaa", 8, &stats(90, 10, 0, 90_000.0), 100, 120.0, 5.2)));
        assert!(db.add(ScoreRec::new("bbb", 0, &stats(50, 0, 3, 40_000.0), 53, 20.0, 3.0)));

        let db2 = ScoreDb::load(&p);
        assert_eq!(db2.all.len(), 3);
        assert_eq!(db2.all[0], a);
        let list = db2.for_map("aaa");
        assert_eq!(list.len(), 2);
        assert!(list[0].score >= list[1].score);
        assert_eq!(db2.best_score("aaa"), Some(123_456));
        assert_eq!(db2.best_score("zzz"), None);
        assert_eq!(db2.play_count(), 3);
        assert!(!db2.all[2].full_combo());
        assert_eq!(rank_from_code(rank_code(Rank::SSH)), Rank::SSH);
        assert_eq!(rank_from_code("garbage"), Rank::D);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn total_pp_uses_best_per_map_with_weights() {
        let d = temp_dir("scores2");
        let mut db = ScoreDb::load(&d.join("s.jsonl"));
        db.add(ScoreRec::new("a", 0, &stats(10, 0, 0, 1.0), 10, 100.0, 4.0));
        db.add(ScoreRec::new("a", 0, &stats(10, 0, 0, 1.0), 10, 40.0, 4.0)); // worse retry of the same map
        db.add(ScoreRec::new("b", 0, &stats(10, 0, 0, 1.0), 10, 200.0, 4.0));
        let best = db.best_pp_per_map();
        assert_eq!(best.len(), 2);
        assert_eq!(best[0].pp, 200.0);
        let expect = 200.0 + 100.0 * 0.95 + 416.6667 * (1.0 - 0.9994f64.powi(2));
        assert!((db.total_pp() - expect).abs() < 1e-9, "{} vs {}", db.total_pp(), expect);
        assert_eq!(weighted_total(&[]), 0.0);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn damaged_lines_are_skipped() {
        let d = temp_dir("scores3");
        let p = d.join("s.jsonl");
        let good = serde_json::to_string(&ScoreRec::new("a", 0, &stats(5, 0, 0, 10.0), 5, 1.0, 1.0)).unwrap();
        fs::write(&p, format!("{good}\n{{\"md5\": truncated\n\n{good}\n")).unwrap();
        assert_eq!(ScoreDb::load(&p).all.len(), 2);
        let _ = fs::remove_dir_all(d);
    }
}
