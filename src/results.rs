//! Results screen shown after a finished play.

use crate::gfx::*;
use crate::select::open_folder;
use crate::ui::{self, BtnKind};
use crate::App;
use miniquad::KeyCode;
use osu_offline::library::MapEntry;
use osu_offline::play::{mods, Rank, Stats};
use osu_offline::replay::{self, Frame, ReplayMeta};
use osu_offline::settings::write_atomic;
use std::path::PathBuf;

/// The input of the play that just ended, kept so it can be exported as an `.osr` file.
pub struct ReplayData {
    pub frames: Vec<Frame>,
    pub flip_y: bool,
    pub timestamp: u64,
    /// Where the file was written, once it was.
    pub exported: Option<PathBuf>,
}

pub struct ResultState {
    pub entry: MapEntry,
    pub stats: Stats,
    pub mods: u32,
    pub rank: Rank,
    pub pp: f64,
    pub max_pp: f64,
    pub stars: f64,
    pub saved: bool,
    pub new_best: bool,
    pub auto: bool,
    /// Hit errors in ms (negative = early).
    pub errors: Vec<f32>,
    pub w300: f64,
    pub w100: f64,
    pub w50: f64,
    pub map_combo: u32,
    pub total_before: f64,
    pub total_after: f64,
    pub born: f64,
    /// None for autoplay (nothing to export).
    pub replay: Option<ReplayData>,
}

impl ResultState {
    /// (mean error, unstable rate)
    fn error_stats(&self) -> Option<(f32, f32)> {
        if self.errors.is_empty() {
            return None;
        }
        let n = self.errors.len() as f32;
        let mean = self.errors.iter().sum::<f32>() / n;
        let var = self.errors.iter().map(|e| (e - mean) * (e - mean)).sum::<f32>() / n;
        Some((mean, var.sqrt() * 10.0))
    }
}

enum Next {
    None,
    Retry,
    Back,
}

impl App {
    pub fn draw_results(&mut self) {
        let Some(rs) = self.result.take() else {
            self.enter_select();
            return;
        };
        let mut rs = rs;
        let next = self.render_results(&mut rs);
        match next {
            Next::None => self.result = Some(rs),
            Next::Back => {
                self.enter_select();
            }
            Next::Retry => {
                let entry = rs.entry.clone();
                self.begin_play(entry);
            }
        }
    }

    /// Writes the replay of this play to `<data>/replays/`. Does nothing when it was written already.
    /// Returns whether the file exists afterwards; `loud` also reports the outcome in a toast.
    pub fn export_replay(&mut self, rs: &mut ResultState, loud: bool) -> bool {
        let Some(rd) = rs.replay.as_mut() else { return false };
        if rd.exported.is_some() {
            return true;
        }
        let meta = ReplayMeta {
            beatmap_md5: rs.entry.md5.clone(),
            player: self.settings.player_name.clone(),
            mods: rs.mods & !mods::AUTO,
            n300: rs.stats.n300,
            n100: rs.stats.n100,
            n50: rs.stats.n50,
            miss: rs.stats.miss,
            score: rs.stats.score.round().clamp(0.0, u32::MAX as f64) as u32,
            max_combo: rs.stats.max_combo,
            perfect: rs.stats.miss == 0 && rs.stats.max_combo >= rs.map_combo,
            timestamp: rd.timestamp,
            flip_y: rd.flip_y,
        };
        let name = replay::file_name(&meta.player, &rs.entry.artist, &rs.entry.title, &rs.entry.version, rd.timestamp);
        let path = self.data_dir.join("replays").join(name);
        let res = replay::write_osr(&meta, &rd.frames).and_then(|bytes| write_atomic(&path, &bytes));
        match res {
            Ok(()) => {
                rd.exported = Some(path);
                if loud {
                    self.toast("Replay exported", ui::GREEN);
                }
                true
            }
            Err(e) => {
                self.toast(format!("Could not write the replay: {e}"), ui::RED);
                false
            }
        }
    }

    fn render_results(&mut self, rs: &mut ResultState) -> Next {
        let (vw, vh) = (self.gfx.vw, self.gfx.vh);
        let t = ((self.now - rs.born) as f32).max(0.0);

        if self.settings.show_background && self.gfx.has_background() {
            self.gfx.background(self.bg.size.0, self.bg.size.1, rgba(100, 100, 100, 255));
            self.gfx.rect(0.0, 0.0, vw, vh, rgba(8, 6, 18, 90));
        } else {
            self.gfx.rect_grad(0.0, 0.0, vw, vh, rgba(32, 26, 60, 255), rgba(12, 10, 24, 255));
        }

        let g = &mut self.gfx;
        // header
        g.rect_grad(0.0, 0.0, vw, 96.0, rgba(10, 8, 22, 235), rgba(10, 8, 22, 190));
        g.rect(0.0, 96.0, vw, 2.0, rgba(255, 102, 170, 120));
        let title = g.fit(&format!("{} - {}", rs.entry.artist, rs.entry.title), 28.0, vw - 60.0);
        g.text(30.0, 12.0, 28.0, WHITE, &title);
        let sub = g.fit(&format!("[{}]  mapped by {}", rs.entry.version, rs.entry.creator), 18.0, vw - 60.0);
        g.text(30.0, 50.0, 18.0, rgba(222, 220, 240, 255), &sub);

        // rank
        let pop = (t / 0.35).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - pop) * (1.0 - pop);
        let rc = ui::rank_color(rs.rank);
        let cx = (vw * 0.5 - 20.0).min(vw * 0.5);
        let _ = cx;
        let left_w = 330.0;
        let rank_size = if pop < 1.0 { 190.0 } else { 220.0 };
        g.text_center(left_w / 2.0 + 40.0, 290.0, rank_size, alpha(rc, ease), rs.rank.label());
        if rs.rank.silver() {
            g.text_center(left_w / 2.0 + 40.0, 410.0, 15.0, ui::MUTED, "Hidden bonus");
        }

        // numbers
        let px = left_w + 90.0;
        let pw = vw - px - 40.0;
        let shown = (rs.stats.score * ((t / 0.9).clamp(0.0, 1.0) as f64)).round() as u64;
        g.text(px, 120.0, 14.0, ui::DIM, "Score");
        g.text(px, 138.0, 66.0, WHITE, &ui::fmt_int(shown));

        let cols = [
            ("Accuracy", format!("{:.2}%", rs.stats.accuracy() * 100.0), WHITE),
            (
                "Max combo",
                format!("{}x / {}x", rs.stats.max_combo, rs.map_combo),
                if rs.stats.max_combo >= rs.map_combo { ui::GREEN } else { WHITE },
            ),
            ("Performance", format!("{:.0}pp", rs.pp), ui::PINK),
        ];
        let cw = pw / 3.0;
        for (i, (k, v, c)) in cols.iter().enumerate() {
            let x = px + cw * i as f32;
            g.rrect(x, 232.0, cw - 14.0, 84.0, 12.0, ui::PANEL);
            g.text(x + 16.0, 242.0, 13.0, ui::DIM, k);
            g.text(x + 16.0, 262.0, 30.0, *c, v);
        }

        // judgement counts
        let judgements = [
            ("300", rs.stats.n300, rgba(110, 200, 255, 255)),
            ("100", rs.stats.n100, ui::GREEN),
            ("50", rs.stats.n50, ui::YELLOW),
            ("Miss", rs.stats.miss, ui::RED),
        ];
        let jw = pw / 4.0;
        for (i, (k, v, c)) in judgements.iter().enumerate() {
            let x = px + jw * i as f32;
            g.rrect(x, 330.0, jw - 14.0, 74.0, 12.0, ui::PANEL);
            g.text(x + 16.0, 338.0, 14.0, *c, k);
            g.text(x + 16.0, 358.0, 30.0, WHITE, &ui::fmt_int(*v as u64));
        }

        // info line
        let mut y = 424.0;
        let ml = ui::mods_label(rs.mods);
        let mod_txt = if ml.is_empty() { "No mods".to_string() } else { ml };
        g.text(px, y, 17.0, ui::YELLOW, &mod_txt);
        g.text(px + 170.0, y, 17.0, rgba(222, 220, 240, 255), &format!("★ {:.2}", rs.stars));
        g.text(px + 300.0, y, 17.0, ui::MUTED, &format!("SS would be {:.0}pp", rs.max_pp));
        y += 32.0;
        if rs.auto {
            g.text(px, y, 17.0, ui::BLUE, "Autoplay — this score is not saved.");
        } else if rs.saved {
            let delta = rs.total_after - rs.total_before;
            let txt = format!(
                "Saved locally.  Total pp {:.1} → {:.1}  ({}{:.1})",
                rs.total_before,
                rs.total_after,
                if delta >= 0.0 { "+" } else { "" },
                delta
            );
            g.text(px, y, 17.0, ui::GREEN, &txt);
            if rs.new_best {
                g.text(px, y + 26.0, 17.0, ui::YELLOW, "New personal best on this map!");
            }
        } else {
            g.text(px, y, 17.0, ui::YELLOW, "The score could not be written to disk.");
        }

        // replay status
        if let Some(rd) = &rs.replay {
            let ry = if rs.auto || !rs.saved {
                y
            } else if rs.new_best {
                y + 52.0
            } else {
                y + 26.0
            };
            match &rd.exported {
                Some(p) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let txt = g.fit(&format!("Replay exported: replays/{name}"), 14.0, pw);
                    g.text(px, ry, 14.0, ui::MUTED, &txt);
                }
                None => {
                    g.text(px, ry, 14.0, ui::DIM, "Replay recorded — export it as an .osr file to watch it in osu! or a replay viewer.");
                }
            }
        }

        // hit error histogram
        let hx = px;
        let hw = pw.min(640.0);
        let hy = vh - 190.0;
        g.text(hx, hy - 26.0, 14.0, ui::DIM, "Hit errors");
        g.rrect(hx, hy, hw, 84.0, 12.0, ui::PANEL);
        if let Some((mean, ur)) = rs.error_stats() {
            let bins = 41usize;
            let range = rs.w50 as f32;
            let mut h = vec![0u32; bins];
            for e in &rs.errors {
                let u = ((e / range) * 0.5 + 0.5).clamp(0.0, 0.9999);
                h[(u * bins as f32) as usize] += 1;
            }
            let maxh = *h.iter().max().unwrap_or(&1).max(&1) as f32;
            let bw = (hw - 24.0) / bins as f32;
            for (i, c) in h.iter().enumerate() {
                if *c == 0 {
                    continue;
                }
                let e = ((i as f32 + 0.5) / bins as f32 - 0.5) * 2.0 * range;
                let col = if (e.abs() as f64) <= rs.w300 {
                    rgba(110, 200, 255, 255)
                } else if (e.abs() as f64) <= rs.w100 {
                    ui::GREEN
                } else {
                    ui::YELLOW
                };
                let bh = (c.to_owned() as f32 / maxh * 60.0).max(2.0);
                g.rect(hx + 12.0 + i as f32 * bw + 1.0, hy + 74.0 - bh, (bw - 2.0).max(1.0), bh, col);
            }
            g.rect(hx + hw / 2.0 - 1.0, hy + 8.0, 2.0, 68.0, rgba(255, 255, 255, 120));
            g.text_right(hx + hw, hy - 17.0, 14.0, ui::MUTED, &format!("mean {:+.1} ms    UR {:.0}", mean, ur));
        } else {
            g.text_center(hx + hw / 2.0, hy + 42.0, 15.0, ui::DIM, "No data");
        }

        // buttons
        let mut next = Next::None;
        let mut want_export = false;
        let by = vh - 78.0;
        if ui::button(g, &self.input, vw - 40.0 - 200.0, by, 200.0, 54.0, "Back", BtnKind::Primary) {
            next = Next::Back;
        }
        if ui::button(g, &self.input, vw - 40.0 - 200.0 - 14.0 - 200.0, by, 200.0, 54.0, "Retry", BtnKind::Normal) {
            next = Next::Retry;
        }
        if let Some(rd) = &rs.replay {
            let bx = vw - 40.0 - 200.0 * 2.0 - 14.0 * 2.0 - 220.0;
            if rd.exported.is_some() {
                if ui::button(g, &self.input, bx, by, 220.0, 54.0, "Open replays folder", BtnKind::Normal) {
                    open_folder(&self.data_dir.join("replays"));
                }
            } else if ui::button(g, &self.input, bx, by, 220.0, 54.0, "Export replay", BtnKind::Normal) {
                want_export = true;
            }
        }
        g.text(40.0, vh - 54.0, 14.0, ui::DIM, "Esc — back    Enter — retry");

        if self.overlay == crate::Overlay::None {
            for (k, _) in self.input.keys.iter() {
                match k {
                    KeyCode::Escape | KeyCode::Backspace => next = Next::Back,
                    KeyCode::Enter | KeyCode::KpEnter => next = Next::Retry,
                    _ => {}
                }
            }
        }
        if want_export {
            self.export_replay(rs, true);
        }
        next
    }
}
