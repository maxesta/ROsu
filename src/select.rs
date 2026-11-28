//! Song select: beatmap list, search, map info and the local score list.

use crate::gfx::*;
use crate::ui::{self, BtnKind};
use crate::{App, Overlay};
use miniquad::KeyCode;
use osu_offline::beatmap::Beatmap;
use osu_offline::library::{MapSet, SortBy};
use osu_offline::play::{self, mods};
use osu_offline::pp::PpCalc;
use osu_offline::scores::{self, rank_from_code};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

const SET_H: f32 = 78.0;
const DIFF_H: f32 = 46.0;
const GAP: f32 = 6.0;

/// Difficulty numbers shown in the info panel (they depend on the active mods).
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub stars: f64,
    pub max_pp: f64,
    pub max_combo: u32,
    pub cs: f32,
    pub ar: f32,
    pub od: f32,
    pub hp: f32,
}

fn compute_info(path: PathBuf, m: u32) -> Info {
    let mut info = Info::default();
    let Ok(bytes) = std::fs::read(&path) else { return info };
    if let Ok(bm) = Beatmap::parse_bytes(&bytes) {
        let d = play::apply_mods(&bm, m);
        let rate = play::rate_of(m);
        // AR and OD are displayed the way the official client shows them under rate mods
        let pre = play::preempt(d.ar) / rate;
        let ar = if pre > 1200.0 { 5.0 - (pre - 1200.0) * 5.0 / 600.0 } else { 5.0 + (1200.0 - pre) * 5.0 / 750.0 };
        let (w300, _, _) = play::hit_windows(d.od);
        let od = (80.0 - w300 / rate) / 6.0;
        info.cs = d.cs;
        info.ar = ar as f32;
        info.od = od as f32;
        info.hp = d.hp;
    }
    if let Ok(calc) = PpCalc::new(&bytes, m) {
        info.stars = calc.stars();
        info.max_pp = calc.max_pp();
        info.max_combo = calc.max_combo();
    }
    info
}

pub struct SelectState {
    pub sort: SortBy,
    pub query: String,
    pub sets: Vec<MapSet>,
    pub dirty: bool,
    pub want_md5: String,
    pub sel_set: usize,
    pub sel_map: usize,
    pub scroll: f32,
    pub scroll_to: f32,
    pub follow: bool,
    pub preview_key: String,
    pub preview_due: f64,
    pub info: Info,
    pub info_for: (String, u32),
    info_seen: (String, u32),
    info_seen_at: f64,
    info_rx: Option<((String, u32), Receiver<Info>)>,
    pub rng: u64,
    list_h: f32,
    content_h: f32,
    /// Dragging the list itself: (mouse y at press, scroll at press, moved far enough to be a drag).
    drag: Option<(f32, f32, bool)>,
    /// Dragging the scroll bar thumb: offset of the grab point inside the thumb.
    bar_drag: Option<f32>,
}

impl Default for SelectState {
    fn default() -> Self {
        SelectState {
            sort: SortBy::Artist,
            query: String::new(),
            sets: Vec::new(),
            dirty: true,
            want_md5: String::new(),
            sel_set: 0,
            sel_map: 0,
            scroll: 0.0,
            scroll_to: 0.0,
            follow: true,
            preview_key: String::new(),
            preview_due: 0.0,
            info: Info::default(),
            info_for: (String::new(), 0),
            info_seen: (String::new(), 0),
            info_seen_at: 0.0,
            info_rx: None,
            rng: 0x9E37_79B9_7F4A_7C15,
            list_h: 600.0,
            content_h: 0.0,
            drag: None,
            bar_drag: None,
        }
    }
}

impl SelectState {
    fn next_rand(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }
}

pub fn open_folder(p: &Path) {
    let _ = std::fs::create_dir_all(p);
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(p).spawn();
}

fn stat_bar(g: &mut Gfx, x: f32, y: f32, w: f32, label: &str, v: f32) {
    g.text_vc(x, y + 8.0, 14.0, ui::MUTED, label);
    let bx = x + 40.0;
    let bw = w - 40.0 - 44.0;
    g.rrect(bx, y + 5.0, bw, 7.0, 3.5, rgba(255, 255, 255, 36));
    let t = (v / 10.0).clamp(0.0, 1.0);
    g.rrect(bx, y + 5.0, (bw * t).max(7.0), 7.0, 3.5, ui::BLUE);
    g.text_right(x + w, y + 8.0, 14.0, WHITE, &format!("{v:.1}"));
}

impl App {
    pub fn cur_entry_idx(&self) -> Option<usize> {
        self.sel.sets.get(self.sel.sel_set).and_then(|s| s.maps.get(self.sel.sel_map)).copied()
    }

    pub fn cur_md5(&self) -> Option<String> {
        self.cur_entry_idx().map(|i| self.lib.maps[i].md5.clone())
    }

    fn rebuild_sets(&mut self) {
        let want = if !self.sel.want_md5.is_empty() { std::mem::take(&mut self.sel.want_md5) } else { self.cur_md5().unwrap_or_default() };
        self.sel.sets = self.lib.sets(self.sel.sort, &self.sel.query);
        let mut found = None;
        if !want.is_empty() {
            'outer: for (si, s) in self.sel.sets.iter().enumerate() {
                for (mi, &idx) in s.maps.iter().enumerate() {
                    if self.lib.maps[idx].md5 == want {
                        found = Some((si, mi));
                        break 'outer;
                    }
                }
            }
        }
        let (si, mi) = found.unwrap_or((0, 0));
        self.sel.sel_set = si;
        self.sel.sel_map = mi;
        self.sel.dirty = false;
        self.sel.follow = true;
        self.selection_changed();
    }

    /// Call after the selected map changed: updates background, preview and remembered map.
    fn selection_changed(&mut self) {
        match self.cur_entry_idx() {
            Some(i) => {
                let bg = if self.settings.show_background { self.lib.maps[i].background_path() } else { None };
                self.settings.last_map = self.lib.maps[i].md5.clone();
                self.request_bg(bg);
                self.sel.preview_due = self.now + 0.28;
            }
            None => {
                self.request_bg(None);
                self.audio.stop_music();
                self.sel.preview_key.clear();
            }
        }
    }

    pub fn select_map(&mut self, si: usize, mi: usize) {
        if si >= self.sel.sets.len() {
            return;
        }
        let mi = mi.min(self.sel.sets[si].maps.len().saturating_sub(1));
        let changed = (si, mi) != (self.sel.sel_set, self.sel.sel_map);
        self.sel.sel_set = si;
        self.sel.sel_map = mi;
        self.sel.follow = true;
        if changed {
            self.selection_changed();
            self.audio.fx(crate::audio::Fx::Click, 0.6);
        }
    }

    pub fn enter_select(&mut self) {
        self.screen = crate::Screen::Select;
        self.overlay = Overlay::None;
        self.sel.preview_key.clear();
        self.sel.preview_due = self.now + 0.05;
        self.sel.follow = true;
        let bg = match self.cur_entry_idx() {
            Some(i) if self.settings.show_background => self.lib.maps[i].background_path(),
            _ => None,
        };
        self.request_bg(bg);
        self.save_all();
    }

    fn start_preview(&mut self) {
        let Some(ei) = self.cur_entry_idx() else { return };
        let e = &self.lib.maps[ei];
        let Some(path) = e.audio_path() else { return };
        let key = path.to_string_lossy().into_owned();
        if key == self.sel.preview_key && self.audio.has_music() {
            return;
        }
        let len = e.length_ms as f64;
        let mut start = if e.preview_ms > 0 { e.preview_ms as f64 } else { len * 0.4 };
        if len > 0.0 && start > len - 6000.0 {
            start = 0.0;
        }
        let _ = self.audio.play_music(&path, start, 1.0, false, 0.9, 700);
        self.sel.preview_key = key;
    }

    pub fn update_select(&mut self) {
        if self.sel.dirty {
            self.rebuild_sets();
        }

        // `--play`: start the selected map as soon as the library is ready
        if self.cli.play && self.import.is_none() && self.import_queue.is_empty() && !self.sel.sets.is_empty() {
            self.cli.play = false;
            if self.cli.auto {
                self.mods |= mods::AUTO;
            }
            self.start_play();
            return;
        }

        // difficulty info of the selected map, computed off the UI thread once the selection settles
        if let Some(md5) = self.cur_md5() {
            let key = (md5, self.mods & !mods::AUTO);
            if key != self.sel.info_seen {
                self.sel.info_seen = key.clone();
                self.sel.info_seen_at = self.now;
            }
            let pending = self.sel.info_rx.as_ref().map(|(k, _)| k == &key).unwrap_or(false);
            if key != self.sel.info_for && !pending && self.now - self.sel.info_seen_at > 0.12 {
                if let Some(i) = self.lib.find_md5(&key.0) {
                    let path = self.lib.maps[i].osu_path();
                    let m = key.1;
                    let (tx, rx) = channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(compute_info(path, m));
                    });
                    self.sel.info_rx = Some((key.clone(), rx));
                }
            }
        }
        if let Some((k, rx)) = &self.sel.info_rx {
            if let Ok(info) = rx.try_recv() {
                let k = k.clone();
                self.sel.info = info;
                self.sel.info_for = k;
                self.sel.info_rx = None;
            }
        }

        // music preview
        if self.sel.preview_due > 0.0 && self.now >= self.sel.preview_due {
            self.sel.preview_due = 0.0;
            self.start_preview();
        }
        if !self.sel.preview_key.is_empty() && self.audio.has_music() && self.audio.music_ended() {
            self.sel.preview_key.clear();
            self.sel.preview_due = self.now;
        }

        // smooth scrolling
        let k = 1.0 - (-self.dt * 16.0).exp();
        let d = self.sel.scroll_to - self.sel.scroll;
        self.sel.scroll = if d.abs() < 0.3 { self.sel.scroll_to } else { self.sel.scroll + d * k };
    }

    fn handle_select_keys(&mut self) {
        // typing goes straight into the search box
        if !self.input.typed.is_empty() {
            let t: String = self.input.typed.chars().filter(|c| !c.is_control()).collect();
            if self.sel.query.chars().count() < 60 {
                self.sel.query.push_str(&t);
                self.sel.dirty = true;
                self.sel.scroll_to = 0.0;
            }
        }
        let keys: Vec<(KeyCode, miniquad::KeyMods)> = self.input.keys.clone();
        for (k, m) in keys {
            let n_sets = self.sel.sets.len();
            match k {
                KeyCode::Backspace => {
                    if self.sel.query.pop().is_some() {
                        self.sel.dirty = true;
                    }
                }
                KeyCode::Escape => {
                    if !self.sel.query.is_empty() {
                        self.sel.query.clear();
                        self.sel.dirty = true;
                    }
                }
                KeyCode::Enter | KeyCode::KpEnter => {
                    if m.ctrl {
                        self.mods |= mods::AUTO;
                    }
                    self.start_play();
                    return;
                }
                KeyCode::Down if n_sets > 0 => self.select_map((self.sel.sel_set + 1).min(n_sets - 1), self.sel.sel_map),
                KeyCode::Up if n_sets > 0 => self.select_map(self.sel.sel_set.saturating_sub(1), self.sel.sel_map),
                KeyCode::PageDown if n_sets > 0 => self.select_map((self.sel.sel_set + 7).min(n_sets - 1), self.sel.sel_map),
                KeyCode::PageUp if n_sets > 0 => self.select_map(self.sel.sel_set.saturating_sub(7), self.sel.sel_map),
                KeyCode::Home if n_sets > 0 => self.select_map(0, 0),
                KeyCode::End if n_sets > 0 => self.select_map(n_sets - 1, 0),
                KeyCode::Right if n_sets > 0 => {
                    let len = self.sel.sets[self.sel.sel_set].maps.len();
                    if self.sel.sel_map + 1 < len {
                        self.select_map(self.sel.sel_set, self.sel.sel_map + 1);
                    } else if self.sel.sel_set + 1 < n_sets {
                        self.select_map(self.sel.sel_set + 1, 0);
                    }
                }
                KeyCode::Left if n_sets > 0 => {
                    if self.sel.sel_map > 0 {
                        self.select_map(self.sel.sel_set, self.sel.sel_map - 1);
                    } else if self.sel.sel_set > 0 {
                        let last = self.sel.sets[self.sel.sel_set - 1].maps.len().saturating_sub(1);
                        self.select_map(self.sel.sel_set - 1, last);
                    }
                }
                KeyCode::F1 => self.overlay = Overlay::Mods,
                KeyCode::F2 => self.random_map(),
                KeyCode::F3 => self.overlay = Overlay::Settings,
                KeyCode::F5 => self.rescan_import_folder(),
                _ => {}
            }
        }
    }

    pub fn random_map(&mut self) {
        let n = self.sel.sets.len();
        if n == 0 {
            return;
        }
        let r = (self.sel.next_rand() % n as u64) as usize;
        let mi = self.sel.sel_map;
        self.select_map(r, mi);
    }

    pub fn rescan_import_folder(&mut self) {
        let dir = self.data_dir.join("import");
        let _ = std::fs::create_dir_all(&dir);
        let mut paths = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                let ext_ok = p.extension().map(|x| x.eq_ignore_ascii_case("osz")).unwrap_or(false);
                if ext_ok || p.is_dir() {
                    paths.push(p);
                }
            }
        }
        if paths.is_empty() {
            let msg = format!("Nothing to import. Put .osz files into {}", dir.display());
            self.toast(msg, ui::YELLOW);
        } else {
            self.start_import(paths);
        }
    }

    // ------------------------------------------------------------------ drawing

    pub fn draw_select(&mut self) {
        let (vw, vh) = (self.gfx.vw, self.gfx.vh);
        let has_bg = self.settings.show_background && self.gfx.has_background();
        if has_bg {
            self.gfx.background(self.bg.size.0, self.bg.size.1, rgba(120, 120, 120, 255));
            self.gfx.rect(0.0, 0.0, vw, vh, rgba(10, 8, 22, 70));
        } else {
            self.gfx.rect_grad(0.0, 0.0, vw, vh, rgba(32, 26, 60, 255), rgba(12, 10, 24, 255));
        }

        if self.overlay == Overlay::None {
            self.handle_select_keys();
        }

        let list_x = 500.0f32.min(vw * 0.42);
        let list_top = 86.0;
        let list_bottom = vh - 80.0;
        let list_w = vw - list_x - 18.0;
        self.sel.list_h = list_bottom - list_top;

        if self.lib.maps.is_empty() {
            self.draw_welcome(vw, vh);
        } else if self.sel.sets.is_empty() {
            let msg = format!("No maps match “{}”", self.sel.query);
            self.gfx.text_center(list_x + list_w / 2.0, vh / 2.0, 22.0, ui::MUTED, &msg);
            self.gfx.text_center(list_x + list_w / 2.0, vh / 2.0 + 32.0, 15.0, ui::DIM, "Backspace or Esc clears the search");
        } else {
            self.draw_list(list_x, list_top, list_w, list_bottom);
            self.draw_info(24.0, 92.0, list_x - 48.0, vh - 92.0 - 86.0);
        }

        self.draw_top_bar(vw);
        self.draw_bottom_bar(vw, vh);
    }

    fn draw_list(&mut self, x: f32, top: f32, w: f32, bottom: f32) {
        let n_sets = self.sel.sets.len();
        let sel_set = self.sel.sel_set.min(n_sets.saturating_sub(1));
        let n_diffs_sel = self.sel.sets[sel_set].maps.len() as f32;
        let sel_extra = n_diffs_sel * (DIFF_H + GAP);

        // wheel scrolling over the list
        let view_h = bottom - top;
        if self.input.wheel != 0.0 && self.input.mx >= x - 20.0 && !self.input.block {
            self.sel.scroll_to -= self.input.wheel * 70.0;
        }
        let total = n_sets as f32 * (SET_H + GAP) + sel_extra;
        let max_scroll = (total - view_h + 20.0).max(0.0);
        if self.sel.follow {
            let sel_y = sel_set as f32 * (SET_H + GAP);
            let block_h = SET_H + sel_extra;
            let target = if block_h > view_h { sel_y } else { sel_y - (view_h - block_h) * 0.35 };
            self.sel.scroll_to = target - 8.0;
            self.sel.follow = false;
        }
        self.sel.scroll_to = self.sel.scroll_to.clamp(0.0, max_scroll);
        self.sel.scroll = self.sel.scroll.clamp(0.0, max_scroll + 1.0);
        self.sel.content_h = total;

        // Scrolling with the cursor: drag the scroll bar, or drag the list itself (pen/touch friendly).
        // A press that does not move is a click and is handed to the rows on release.
        let bar_x = x + w + 2.0;
        let bar_w = 16.0;
        let th = (view_h / total * view_h).clamp(30.0, view_h);
        let track = (view_h - th).max(1.0);
        let thumb_y = top + (self.sel.scroll / max_scroll.max(1.0)).clamp(0.0, 1.0) * track;
        let mut click_now = false;
        if !self.input.block {
            let (mx, my) = (self.input.mx, self.input.my);
            if self.input.pressed && max_scroll > 0.0 && mx >= bar_x && mx < bar_x + bar_w && my >= top && my < bottom {
                let grab = if my >= thumb_y && my <= thumb_y + th { my - thumb_y } else { th / 2.0 };
                self.sel.bar_drag = Some(grab);
                self.sel.drag = None;
            } else if self.input.pressed && mx >= x - 20.0 && mx < bar_x && my >= top && my < bottom {
                self.sel.drag = Some((my, self.sel.scroll, false));
            }
        }
        if let Some(grab) = self.sel.bar_drag {
            if self.input.down {
                let f = ((self.input.my - grab - top) / track).clamp(0.0, 1.0);
                self.sel.scroll_to = f * max_scroll;
                self.sel.scroll = self.sel.scroll_to;
            } else {
                self.sel.bar_drag = None;
            }
        }
        if let Some((y0, s0, mut moved)) = self.sel.drag {
            if self.input.down && !self.input.released {
                if (self.input.my - y0).abs() > 8.0 {
                    moved = true;
                }
                if moved {
                    self.sel.scroll_to = (s0 - (self.input.my - y0)).clamp(0.0, max_scroll);
                    self.sel.scroll = self.sel.scroll_to;
                }
                self.sel.drag = Some((y0, s0, moved));
            } else {
                click_now = !moved;
                self.sel.drag = None;
            }
        }
        let dragging = self.sel.drag.map_or(false, |d| d.2) || self.sel.bar_drag.is_some();

        let scroll = self.sel.scroll;
        let mut click: Option<(usize, Option<usize>)> = None;
        let mut y = top - scroll;
        let in_list = |my: f32| my >= top && my < bottom;

        for si in 0..n_sets {
            let is_sel = si == sel_set;
            if y + SET_H > top && y < bottom {
                let hov = !dragging && self.input.hover(x, y, w, SET_H) && in_list(self.input.my);
                let first = self.sel.sets[si].maps[0];
                let (title, artist, creator, dots): (String, String, String, Vec<f64>) = {
                    let e = &self.lib.maps[first];
                    (
                        e.title.clone(),
                        e.artist.clone(),
                        e.creator.clone(),
                        self.sel.sets[si].maps.iter().map(|&i| self.lib.maps[i].stars).collect(),
                    )
                };
                let off = if is_sel { 0.0 } else { 26.0 };
                let (top_c, bot_c) = if is_sel {
                    (rgba(84, 66, 150, 235), rgba(58, 46, 112, 235))
                } else if hov {
                    (rgba(56, 52, 96, 225), rgba(40, 36, 72, 225))
                } else {
                    (rgba(30, 27, 54, 205), rgba(22, 20, 40, 205))
                };
                let g = &mut self.gfx;
                g.rrect_grad(x + off, y, w - off, SET_H, 12.0, top_c, bot_c);
                if is_sel {
                    g.rrect(x + off, y + 10.0, 5.0, SET_H - 20.0, 2.5, ui::PINK);
                }
                let tw = w - off - 40.0 - (dots.len().min(10) as f32) * 14.0;
                let t = g.fit(&title, 20.0, tw.max(80.0));
                g.text(x + off + 20.0, y + 8.0, 20.0, WHITE, &t);
                let a = g.fit(&artist, 15.0, tw.max(80.0));
                g.text(x + off + 20.0, y + 34.0, 15.0, rgba(222, 220, 240, 255), &a);
                let c = g.fit(&format!("mapped by {creator}"), 13.0, tw.max(80.0));
                g.text(x + off + 20.0, y + 55.0, 13.0, ui::DIM, &c);
                // one dot per difficulty, coloured by star rating
                let mut dx = x + w - 20.0;
                for s in dots.iter().rev().take(10) {
                    g.disc(dx, y + SET_H - 18.0, 5.0, ui::star_color(*s), 0.0);
                    dx -= 14.0;
                }
                if hov && click_now {
                    click = Some((si, None));
                }
            }
            y += SET_H + GAP;
            if is_sel {
                let maps = self.sel.sets[si].maps.clone();
                for (mi, &idx) in maps.iter().enumerate() {
                    if y + DIFF_H > top && y < bottom {
                        let cur = mi == self.sel.sel_map;
                        let hov = !dragging && self.input.hover(x + 30.0, y, w - 30.0, DIFF_H) && in_list(self.input.my);
                        let (version, stars) = (self.lib.maps[idx].version.clone(), self.lib.maps[idx].stars);
                        let g = &mut self.gfx;
                        let (tc, bc) = if cur {
                            (rgba(255, 112, 176, 240), rgba(214, 70, 140, 240))
                        } else if hov {
                            (rgba(56, 52, 96, 225), rgba(40, 36, 72, 225))
                        } else {
                            (rgba(26, 24, 48, 205), rgba(20, 18, 38, 205))
                        };
                        g.rrect_grad(x + 30.0, y, w - 30.0, DIFF_H, 10.0, tc, bc);
                        let sc = ui::star_color(stars);
                        g.disc(x + 56.0, y + DIFF_H / 2.0, 11.0, sc, 0.35);
                        g.ring(x + 56.0, y + DIFF_H / 2.0, 11.0, 2.0, rgba(255, 255, 255, 200));
                        let v = g.fit(&version, 18.0, w - 190.0);
                        g.text_vc(x + 80.0, y + DIFF_H / 2.0, 18.0, WHITE, &v);
                        g.text_right(x + w - 16.0, y + DIFF_H / 2.0, 16.0, if cur { WHITE } else { sc }, &format!("★ {stars:.2}"));
                        if hov && click_now {
                            click = Some((si, Some(mi)));
                        }
                    }
                    y += DIFF_H + GAP;
                }
            }
        }

        // scroll bar
        if total > view_h {
            let ty = top + (self.sel.scroll / max_scroll.max(1.0)).clamp(0.0, 1.0) * track;
            let hot = self.sel.bar_drag.is_some() || self.input.hover(bar_x, top, bar_w, view_h);
            let (bw, a) = if hot { (9.0, 150) } else { (5.0, 70) };
            self.gfx.rrect(bar_x + 4.0 + (9.0 - bw) / 2.0, ty, bw, th, bw / 2.0, rgba(255, 255, 255, a));
        }

        if let Some((si, mi)) = click {
            let already = si == self.sel.sel_set && mi.map_or(true, |m| m == self.sel.sel_map);
            match mi {
                Some(m) => {
                    if already {
                        self.start_play();
                    } else {
                        self.select_map(si, m);
                    }
                }
                None => {
                    if already {
                        self.start_play();
                    } else {
                        let keep = self.sel.sel_map;
                        self.select_map(si, keep);
                    }
                }
            }
        }
    }

    fn draw_info(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let Some(ei) = self.cur_entry_idx() else { return };
        let m_bits = self.mods & !mods::AUTO;
        let ready = self.sel.info_for == (self.lib.maps[ei].md5.clone(), m_bits);
        let info = self.sel.info.clone();
        let rate = play::rate_of(self.mods);
        let e = &self.lib.maps[ei];
        let g = &mut self.gfx;
        g.rrect(x, y, w, h, 14.0, ui::PANEL);

        let px = x + 20.0;
        let pw = w - 40.0;
        let mut cy = y + 16.0;
        let t = g.fit(&e.title, 24.0, pw);
        g.text(px, cy, 24.0, WHITE, &t);
        cy += 30.0;
        let a = g.fit(&e.artist, 17.0, pw);
        g.text(px, cy, 17.0, rgba(222, 220, 240, 255), &a);
        cy += 24.0;
        let c = g.fit(&format!("mapped by {}", e.creator), 14.0, pw);
        g.text(px, cy, 14.0, ui::DIM, &c);
        cy += 26.0;

        let stars = if ready { info.stars } else { e.stars };
        let sc = ui::star_color(stars);
        let v = g.fit(&e.version, 19.0, pw - 110.0);
        g.text_vc(px, cy + 10.0, 19.0, ui::PINK, &v);
        g.rrect(x + w - 20.0 - 96.0, cy - 2.0, 96.0, 28.0, 14.0, sc);
        let dark = rgba(24, 20, 40, 255);
        g.text_center(x + w - 20.0 - 48.0, cy + 12.0, 16.0, dark, &format!("★ {stars:.2}"));
        cy += 38.0;

        // stats bars
        let (cs, ar, od, hp) = if ready { (info.cs, info.ar, info.od, info.hp) } else { (e.cs, e.ar, e.od, e.hp) };
        for (label, v) in [("CS", cs), ("AR", ar), ("OD", od), ("HP", hp)] {
            stat_bar(g, px, cy, pw, label, v);
            cy += 22.0;
        }
        cy += 10.0;

        let len = (e.length_ms as f64 / rate) as u64;
        let bpm = e.bpm * rate;
        let cols = [("BPM", format!("{bpm:.0}")), ("Length", ui::fmt_time(len)), ("Objects", ui::fmt_int(e.object_count() as u64))];
        let cw = pw / 3.0;
        for (i, (k, v)) in cols.iter().enumerate() {
            let cx = px + cw * i as f32;
            g.text(cx, cy, 13.0, ui::DIM, k);
            g.text(cx, cy + 16.0, 18.0, WHITE, v);
        }
        cy += 46.0;
        let combo_txt = if ready { format!("{}x", ui::fmt_int(info.max_combo as u64)) } else { "…".into() };
        let pp_txt = if ready { format!("{:.0}pp", info.max_pp) } else { "…".into() };
        let cols2 = [
            ("Circles", ui::fmt_int(e.circles as u64)),
            ("Sliders", ui::fmt_int(e.sliders as u64)),
            ("Spinners", ui::fmt_int(e.spinners as u64)),
        ];
        for (i, (k, v)) in cols2.iter().enumerate() {
            let cx = px + cw * i as f32;
            g.text(cx, cy, 13.0, ui::DIM, k);
            g.text(cx, cy + 16.0, 18.0, WHITE, v);
        }
        cy += 46.0;
        g.text(px, cy, 13.0, ui::DIM, "Max combo");
        g.text(px, cy + 16.0, 18.0, WHITE, &combo_txt);
        g.text(px + cw, cy, 13.0, ui::DIM, "SS pp");
        g.text(px + cw, cy + 16.0, 18.0, ui::PINK, &pp_txt);
        if self.mods != 0 {
            let label = ui::mods_label(self.mods);
            let mult = play::score_multiplier(self.mods);
            g.text(px + cw * 2.0, cy, 13.0, ui::DIM, "Mods");
            g.text(px + cw * 2.0, cy + 16.0, 18.0, ui::YELLOW, &format!("{label} ×{mult:.2}"));
        }
        cy += 52.0;

        // local scores
        g.rect(px, cy, pw, 1.0, rgba(255, 255, 255, 30));
        cy += 10.0;
        g.text(px, cy, 15.0, ui::MUTED, "Your scores (local)");
        cy += 26.0;
        let list = self.scores.for_map(&e.md5);
        if list.is_empty() {
            g.text(px, cy + 4.0, 15.0, ui::DIM, "No scores yet — go set one!");
        }
        let now = scores::now_secs();
        for s in list.iter().take(((y + h - cy - 8.0) / 44.0).max(0.0) as usize).take(5) {
            let rank = rank_from_code(&s.rank);
            g.rrect(px, cy, pw, 40.0, 8.0, rgba(255, 255, 255, 14));
            g.text_center(px + 20.0, cy + 20.0, 22.0, ui::rank_color(rank), rank.label());
            g.text(px + 44.0, cy + 3.0, 16.0, WHITE, &ui::fmt_int(s.score));
            let ml = ui::mods_label(s.mods);
            let line = format!("{:.2}%  ·  {}x  ·  {:.0}pp  {}", s.acc * 100.0, s.combo, s.pp, ml);
            g.text(px + 44.0, cy + 22.0, 12.5, ui::MUTED, &line);
            g.text_right(px + pw - 10.0, cy + 12.0, 12.5, ui::DIM, &ui::fmt_ago(s.ts, now));
            cy += 44.0;
        }
    }

    fn draw_top_bar(&mut self, vw: f32) {
        let g = &mut self.gfx;
        g.rect_grad(0.0, 0.0, vw, 72.0, rgba(12, 10, 26, 240), rgba(16, 14, 32, 215));
        g.rect(0.0, 72.0, vw, 2.0, rgba(255, 102, 170, 120));
        let w = g.text(24.0, 10.0, 30.0, WHITE, "osu!");
        g.text(24.0 + w + 3.0, 10.0, 30.0, ui::PINK, "offline");
        g.text(25.0, 46.0, 13.0, ui::DIM, "no servers · no account · local pp");

        let sx = 300.0;
        let sw = (vw * 0.30).clamp(260.0, 420.0);
        g.rrect(sx, 15.0, sw, 42.0, 21.0, rgba(0, 0, 0, 120));
        g.rrect(sx, 15.0, sw, 42.0, 21.0, rgba(255, 255, 255, 14));
        if self.sel.query.is_empty() {
            g.text_vc(sx + 20.0, 36.0, 17.0, ui::DIM, "Type to search…");
        } else {
            let t = g.fit(&self.sel.query, 17.0, sw - 60.0);
            let tw = g.text_vc(sx + 20.0, 36.0, 17.0, WHITE, &t);
            if ((self.now * 1.6) as i64) % 2 == 0 {
                g.rect(sx + 22.0 + tw, 26.0, 2.0, 20.0, ui::PINK);
            }
        }
        let n_maps = self.sel.sets.iter().map(|s| s.maps.len()).sum::<usize>();
        let counter = format!("{} maps · {} sets", n_maps, self.sel.sets.len());
        g.text_vc(sx + sw + 16.0, 36.0, 14.0, ui::MUTED, &counter);

        // right-hand buttons
        let by = 15.0;
        let sort_label = format!(
            "Sort: {}",
            match self.sel.sort {
                SortBy::Artist => "Artist",
                SortBy::Title => "Title",
                SortBy::Creator => "Mapper",
                SortBy::Difficulty => "Stars",
            }
        );
        let bw = 140.0;
        if ui::button(g, &self.input, vw - 20.0 - bw, by, bw, 42.0, &sort_label, BtnKind::Normal) {
            self.sel.sort = self.sel.sort.next();
            self.sel.dirty = true;
            self.sel.want_md5.clear();
        }
        let iw = 116.0;
        if ui::button(g, &self.input, vw - 20.0 - bw - 10.0 - iw, by, iw, 42.0, "Import…", BtnKind::Normal) {
            let dir = self.data_dir.join("import");
            open_folder(&dir);
            let msg = "Drop .osz files onto this window, or copy them into the opened folder and press F5".to_string();
            self.toast(msg, ui::BLUE);
        }
    }

    fn draw_bottom_bar(&mut self, vw: f32, vh: f32) {
        let total_pp = self.scores.total_pp();
        let plays = self.scores.play_count();
        let mods_on = self.mods != 0;
        let mods_label = if mods_on { format!("Mods {}", ui::mods_label(self.mods)) } else { "Mods".to_string() };
        let have = self.cur_entry_idx().is_some();
        let g = &mut self.gfx;
        g.rect_grad(0.0, vh - 72.0, vw, 72.0, rgba(16, 14, 32, 215), rgba(12, 10, 26, 245));
        g.rect(0.0, vh - 74.0, vw, 2.0, rgba(255, 102, 170, 120));
        g.text(24.0, vh - 58.0, 13.0, ui::DIM, "Total performance");
        g.text(24.0, vh - 40.0, 22.0, WHITE, &format!("{:.1}pp", total_pp));
        g.text(150.0, vh - 38.0, 14.0, ui::MUTED, &format!("{plays} plays"));

        let by = vh - 62.0;
        let play_w = 200.0;
        let mut act = 0u8;
        if have && ui::button(g, &self.input, vw - 24.0 - play_w, by - 2.0, play_w, 52.0, "Play  »", BtnKind::Primary) {
            act = 1;
        }
        let mut x = vw - 24.0 - play_w - 14.0 - 130.0;
        if ui::button(g, &self.input, x, by, 130.0, 48.0, "Settings", BtnKind::Normal) {
            act = 2;
        }
        x -= 140.0;
        if ui::button(g, &self.input, x, by, 130.0, 48.0, "Random", BtnKind::Normal) {
            act = 3;
        }
        x -= 170.0;
        let kind = if mods_on { BtnKind::On } else { BtnKind::Normal };
        if ui::button(g, &self.input, x, by, 160.0, 48.0, &mods_label, kind) {
            act = 4;
        }
        match act {
            1 => self.start_play(),
            2 => self.overlay = Overlay::Settings,
            3 => self.random_map(),
            4 => self.overlay = Overlay::Mods,
            _ => {}
        }
    }

    fn draw_welcome(&mut self, vw: f32, vh: f32) {
        let songs = self.osu_songs.clone();
        let w = 620.0;
        let h = if songs.is_some() { 330.0 } else { 288.0 };
        let x = (vw - w) / 2.0;
        let y = (vh - h) / 2.0 - 10.0;
        let import_dir = self.data_dir.join("import");
        let g = &mut self.gfx;
        g.rrect(x, y, w, h, 18.0, rgba(22, 20, 42, 235));
        g.text_center(x + w / 2.0, y + 46.0, 30.0, WHITE, "Welcome to osu!offline");
        g.text_center(x + w / 2.0, y + 88.0, 17.0, ui::MUTED, "Drag & drop .osz beatmaps (or whole folders) onto this window.");
        g.text_center(x + w / 2.0, y + 114.0, 17.0, ui::MUTED, "Download them from osu.ppy.sh/beatmapsets or any mirror site.");
        let p = g.fit(&format!("Or copy them to: {}", import_dir.display()), 14.0, w - 40.0);
        g.text_center(x + w / 2.0, y + 150.0, 14.0, ui::DIM, &p);
        g.text_center(x + w / 2.0, y + 172.0, 14.0, ui::DIM, "and press F5.");
        let mut act = 0;
        let bx = if songs.is_some() { x + 40.0 } else { x + (w - 250.0) / 2.0 };
        if ui::button(g, &self.input, bx, y + 214.0, 250.0, 50.0, "Open import folder", BtnKind::Primary) {
            act = 1;
        }
        if songs.is_some()
            && ui::button(g, &self.input, x + w - 40.0 - 290.0, y + 214.0, 290.0, 50.0, "Index my osu! Songs folder", BtnKind::Normal)
        {
            act = 2;
        }
        if songs.is_some() {
            g.text_center(x + w / 2.0, y + 292.0, 13.0, ui::DIM, "Songs are indexed in place — nothing is copied or modified.");
        }
        match act {
            1 => open_folder(&import_dir),
            2 => {
                if let Some(s) = songs {
                    self.start_import(vec![s]);
                }
            }
            _ => {}
        }
    }
}
