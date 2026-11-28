//! Mods and settings dialogs (drawn on top of the song select screen).

use crate::gfx::*;
use crate::select::open_folder;
use crate::ui::{self, BtnKind};
use crate::App;
use miniquad::window;
use osu_offline::play::{mods, score_multiplier};

impl App {
    pub fn draw_mods(&mut self) {
        let (px, py, pw, ph) = ui::modal(&mut self.gfx, 660.0, 510.0, "Mods");
        if self.input.pressed && !self.input.hover(px, py, pw, ph) {
            self.overlay = crate::Overlay::None;
            self.save_all();
            return;
        }
        let items: [(u32, &str, &str); 9] = [
            (mods::NF, "NF", "No Fail"),
            (mods::EZ, "EZ", "Easy"),
            (mods::HD, "HD", "Hidden"),
            (mods::HR, "HR", "Hard Rock"),
            (mods::SD, "SD", "Sudden Death"),
            (mods::PF, "PF", "Perfect"),
            (mods::DT, "DT", "Double Time"),
            (mods::HT, "HT", "Half Time"),
            (mods::AUTO, "AT", "Autoplay"),
        ];
        let (bw, bh, gap) = (190.0, 82.0, 14.0);
        let gx = px + (pw - (bw * 3.0 + gap * 2.0)) / 2.0;
        let gy = py + 76.0;
        let mut toggled: Option<u32> = None;
        for (i, (bit, short, long)) in items.iter().enumerate() {
            let x = gx + (i % 3) as f32 * (bw + gap);
            let y = gy + (i / 3) as f32 * (bh + gap);
            let on = if *bit == mods::PF {
                self.mods & 16384 != 0
            } else if *bit == mods::SD {
                self.mods & mods::SD != 0 && self.mods & 16384 == 0
            } else {
                self.mods & bit != 0
            };
            let hov = self.input.hover(x, y, bw, bh);
            let g = &mut self.gfx;
            let (top, bot) = if on {
                (rgba(255, 112, 176, 255), rgba(214, 70, 140, 255))
            } else if hov {
                (rgba(64, 60, 104, 245), rgba(46, 42, 80, 245))
            } else {
                (rgba(40, 36, 70, 235), rgba(30, 27, 54, 235))
            };
            g.rrect_grad(x, y, bw, bh, 12.0, top, bot);
            g.text_center(x + bw / 2.0, y + 30.0, 30.0, WHITE, short);
            g.text_center(x + bw / 2.0, y + 62.0, 14.0, if on { WHITE } else { ui::MUTED }, long);
            if self.input.clicked(x, y, bw, bh) {
                toggled = Some(*bit);
            }
        }
        if let Some(bit) = toggled {
            self.mods = ui::toggle_mod(self.mods, bit);
            self.audio.fx(crate::audio::Fx::Click, 0.6);
        }

        let mult = score_multiplier(self.mods);
        let y = gy + 3.0 * (bh + gap) + 4.0;
        let g = &mut self.gfx;
        g.text(px + 36.0, y, 18.0, WHITE, &format!("Score multiplier  ×{mult:.2}"));
        let note = if self.mods & mods::AUTO != 0 {
            "Autoplay plays the map for you; the score is not saved."
        } else if self.mods & (mods::DT | mods::HT) != 0 {
            "Speed mods change the pitch of the music (like nightcore)."
        } else {
            "Mods affect scoring and pp. Local pp is calculated with the same mods."
        };
        g.text(px + 36.0, y + 28.0, 14.0, ui::DIM, note);
        if ui::button(g, &self.input, px + pw - 36.0 - 130.0 - 12.0 - 110.0, py + ph - 70.0, 110.0, 46.0, "Reset", BtnKind::Normal) {
            self.mods = 0;
        }
        if ui::button(g, &self.input, px + pw - 36.0 - 130.0, py + ph - 70.0, 130.0, 46.0, "Done", BtnKind::Primary) {
            self.overlay = crate::Overlay::None;
            self.save_all();
        }
    }

    pub fn draw_settings(&mut self) {
        let (px, py, pw, ph) = ui::modal(&mut self.gfx, 740.0, 690.0, "Settings");
        if self.input.pressed && !self.input.hover(px, py, pw, ph) {
            self.close_overlay_public();
            return;
        }
        // page tabs next to the title
        let tabs = ["Audio & game", "Controls & video"];
        for (i, name) in tabs.iter().enumerate() {
            let kind = if self.settings_tab as usize == i { BtnKind::On } else { BtnKind::Normal };
            if ui::button(&mut self.gfx, &self.input, px + 250.0 + i as f32 * 200.0, py + 14.0, 190.0, 38.0, name, kind) {
                self.settings_tab = i as u8;
                self.rebind = None;
            }
        }
        let lx = px + 36.0;
        let sx = px + 250.0;
        let sw = 290.0;
        let mut y = py + 72.0;
        let label = rgba(226, 224, 244, 255);

        if self.settings_tab == 0 {
            // ---- sliders
            let rows_f: [(&str, u32, f32, f32, f32); 5] = [
                ("Master volume", 1, self.settings.volume_master, 0.0, 1.0),
                ("Music volume", 2, self.settings.volume_music, 0.0, 1.0),
                ("Effects volume", 3, self.settings.volume_effects, 0.0, 1.0),
                ("Background dim", 4, self.settings.dim, 0.0, 1.0),
                ("Cursor size", 5, self.settings.cursor_scale, 0.5, 2.0),
            ];
            let mut out = [0.0f32; 5];
            for (i, (name, id, val, lo, hi)) in rows_f.iter().enumerate() {
                self.gfx.text_vc(lx, y + 13.0, 17.0, label, name);
                out[i] = ui::slider(&mut self.gfx, &mut self.input, *id, sx, y, sw, *val, *lo, *hi);
                let txt = if i == 4 { format!("{:.1}×", out[i]) } else { format!("{:.0}%", out[i] * 100.0) };
                self.gfx.text_right(px + pw - 36.0, y + 13.0, 16.0, ui::MUTED, &txt);
                y += 42.0;
            }
            self.settings.volume_master = out[0];
            self.settings.volume_music = out[1];
            self.settings.volume_effects = out[2];
            self.settings.dim = out[3];
            self.settings.cursor_scale = out[4];
            self.audio.set_volumes(out[0], out[1], out[2]);

            // audio offset
            self.gfx.text_vc(lx, y + 13.0, 17.0, label, "Audio offset");
            let off = ui::slider(&mut self.gfx, &mut self.input, 6, sx, y, sw, self.settings.offset_ms as f32, -150.0, 150.0);
            self.settings.offset_ms = off.round() as i32;
            let rx = px + pw - 36.0;
            if ui::button(&mut self.gfx, &self.input, rx - 64.0, y - 1.0, 28.0, 28.0, "-", BtnKind::Normal) {
                self.settings.offset_ms = (self.settings.offset_ms - 1).max(-300);
            }
            if ui::button(&mut self.gfx, &self.input, rx - 30.0, y - 1.0, 28.0, 28.0, "+", BtnKind::Normal) {
                self.settings.offset_ms = (self.settings.offset_ms + 1).min(300);
            }
            self.gfx.text_right(rx - 72.0, y + 13.0, 16.0, ui::MUTED, &format!("{:+} ms", self.settings.offset_ms));
            y += 34.0;
            self.gfx.text(lx, y, 13.0, ui::DIM, "If you hit late/early on average, change this: higher = hits count earlier.");
            y += 40.0;

            // ---- toggles
            let tw = (pw - 72.0 - 30.0) / 2.0;
            let bg_before = self.settings.show_background;
            self.settings.show_background =
                ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Show background", self.settings.show_background);
            self.settings.save_replays =
                ui::toggle(&mut self.gfx, &self.input, lx + tw + 30.0, y, tw, "Save replays (.osr)", self.settings.save_replays);
            y += 42.0;
            if self.settings.show_background != bg_before {
                let bg = match self.cur_entry_idx() {
                    Some(i) if self.settings.show_background => self.lib.maps[i].background_path(),
                    _ => None,
                };
                self.request_bg(bg);
            }
            let rdir = self.data_dir.join("replays");
            if ui::button(&mut self.gfx, &self.input, lx, y, tw, 34.0, "Open replays folder", BtnKind::Normal) {
                let _ = std::fs::create_dir_all(&rdir);
                open_folder(&rdir);
            }
            if ui::button(&mut self.gfx, &self.input, lx + tw + 30.0, y, tw, 34.0, "Skin colours…", BtnKind::Normal) {
                self.overlay = crate::Overlay::Skin;
                self.skin_sel = 0;
                return;
            }
            y += 52.0;
            self.draw_data_folder(lx, y, pw, 0);
        } else {
            let tw = (pw - 72.0 - 30.0) / 2.0;
            // ---- input
            self.gfx.text_vc(lx, y + 18.0, 17.0, label, "Hit keys");
            let k1 = if self.rebind == Some(0) { "Press a key…".to_string() } else { self.settings.key1.clone() };
            let k2 = if self.rebind == Some(1) { "Press a key…".to_string() } else { self.settings.key2.clone() };
            let kind1 = if self.rebind == Some(0) { BtnKind::On } else { BtnKind::Normal };
            let kind2 = if self.rebind == Some(1) { BtnKind::On } else { BtnKind::Normal };
            if ui::button(&mut self.gfx, &self.input, sx, y, 140.0, 36.0, &k1, kind1) {
                self.rebind = Some(0);
            }
            if ui::button(&mut self.gfx, &self.input, sx + 150.0, y, 140.0, 36.0, &k2, kind2) {
                self.rebind = Some(1);
            }
            self.gfx.text_vc(sx + 310.0, y + 18.0, 13.0, ui::DIM, "click, then press a key");
            y += 48.0;
            self.gfx.text_vc(lx, y + 18.0, 17.0, label, "Restart map");
            let kr = if self.rebind == Some(2) { "Press a key…".to_string() } else { self.settings.key_restart.clone() };
            let kindr = if self.rebind == Some(2) { BtnKind::On } else { BtnKind::Normal };
            if ui::button(&mut self.gfx, &self.input, sx, y, 140.0, 36.0, &kr, kindr) {
                self.rebind = Some(2);
            }
            self.gfx.text_vc(sx + 160.0, y + 18.0, 13.0, ui::DIM, "instant restart while playing");
            y += 50.0;
            self.settings.mouse_buttons =
                ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Mouse buttons hit (F8)", self.settings.mouse_buttons);
            self.gfx.text_vc(lx + tw + 30.0, y + 15.0, 13.0, ui::DIM, "turn off to play with a pen: only keys hit");
            y += 46.0;

            // ---- video
            let fs_before = self.settings.fullscreen;
            self.settings.fullscreen = ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Fullscreen (F11)", self.settings.fullscreen);
            self.settings.vsync = ui::toggle(&mut self.gfx, &self.input, lx + tw + 30.0, y, tw, "VSync (on restart)", self.settings.vsync);
            y += 42.0;
            if self.settings.fullscreen != fs_before {
                window::set_fullscreen(self.settings.fullscreen);
            }
            self.settings.show_fps = ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Show FPS (F10)", self.settings.show_fps);
            y += 44.0;
            self.gfx.text_vc(lx, y + 17.0, 17.0, label, "FPS limit");
            let limits = osu_offline::settings::FPS_LIMITS;
            let cur = limits.iter().position(|&l| l == self.settings.fps_limit);
            let shown = if self.settings.fps_limit == 0 { "Unlimited".to_string() } else { format!("{} fps", self.settings.fps_limit) };
            if ui::button(&mut self.gfx, &self.input, sx, y, 40.0, 34.0, "<", BtnKind::Normal) {
                let i = cur.unwrap_or(0);
                self.settings.fps_limit = limits[(i + limits.len() - 1) % limits.len()];
            }
            self.gfx.text_center(sx + 40.0 + 55.0, y + 17.0, 17.0, WHITE, &shown);
            if ui::button(&mut self.gfx, &self.input, sx + 150.0, y, 40.0, 34.0, ">", BtnKind::Normal) {
                let i = cur.map_or(limits.len() - 1, |i| i);
                self.settings.fps_limit = limits[(i + 1) % limits.len()];
            }
            self.gfx.text_vc(sx + 210.0, y + 17.0, 13.0, ui::DIM, "applies at once; VSync may cap lower");
            y += 56.0;
            self.draw_data_folder(lx, y, pw, 1);
        }

        if ui::button(&mut self.gfx, &self.input, px + pw - 36.0 - 130.0, py + ph - 66.0, 130.0, 46.0, "Done", BtnKind::Primary) {
            self.close_overlay_public();
        }
    }

    /// Folder buttons, the data path (with "make portable") and the library statistics.
    fn draw_data_folder(&mut self, lx: f32, mut y: f32, pw: f32, page: u8) {
        let data = self.data_dir.clone();
        let import = self.data_dir.join("import");
        let w3 = (pw - 72.0 - 24.0) / 3.0;
        if page == 1 {
            if ui::button(&mut self.gfx, &self.input, lx, y, w3, 44.0, "Open data folder", BtnKind::Normal) {
                open_folder(&data);
            }
            if ui::button(&mut self.gfx, &self.input, lx + w3 + 12.0, y, w3, 44.0, "Open import folder", BtnKind::Normal) {
                open_folder(&import);
            }
            if let Some(songs) = self.osu_songs.clone() {
                if ui::button(&mut self.gfx, &self.input, lx + (w3 + 12.0) * 2.0, y, w3, 44.0, "Index osu! Songs", BtnKind::Normal) {
                    self.start_import(vec![songs]);
                    self.toast("Indexing your osu! Songs folder in the background…", ui::BLUE);
                }
            } else if ui::button(&mut self.gfx, &self.input, lx + (w3 + 12.0) * 2.0, y, w3, 44.0, "Re-scan imports (F5)", BtnKind::Normal) {
                self.rescan_import_folder();
            }
            y += 58.0;
        }
        let portable = osu_offline::settings::portable_dir();
        let is_portable = portable.as_ref().map_or(false, |p| *p == data);
        let path_txt = self.gfx.fit(&format!("Data: {}", data.display()), 13.0, pw - 72.0);
        self.gfx.text(lx, y, 13.0, ui::DIM, &path_txt);
        let stats = format!(
            "{} maps · {} plays · {:.1}pp total — everything stays on this computer",
            self.lib.maps.len(),
            self.scores.play_count(),
            self.scores.total_pp()
        );
        self.gfx.text(lx, y + 20.0, 13.0, ui::DIM, &stats);
        y += 44.0;
        if is_portable {
            self.gfx.text(
                lx,
                y,
                13.0,
                ui::GREEN,
                "Portable: maps, scores and settings sit in the 'data' folder next to the game (USB stick friendly).",
            );
        } else if let Some(target) = portable {
            let busy = self.move_job.is_some();
            let lbl = if busy { "Copying…" } else { "Copy data next to the game" };
            if ui::button(&mut self.gfx, &self.input, lx, y - 4.0, 250.0, 34.0, lbl, BtnKind::Normal) && !busy {
                let from = data.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let r = osu_offline::settings::copy_dir(&from, &target).map(|n| (target.clone(), n)).map_err(|e| e.to_string());
                    let _ = tx.send(r);
                });
                self.move_job = Some(rx);
            }
            self.gfx.text(lx + 262.0, y + 4.0, 13.0, ui::DIM, "then restart: the game uses the 'data' folder beside it");
        }
    }

    pub fn draw_skin(&mut self) {
        let (px, py, pw, ph) = ui::modal(&mut self.gfx, 740.0, 640.0, "Skin colours");
        if self.input.pressed && !self.input.hover(px, py, pw, ph) {
            self.overlay = crate::Overlay::Settings;
            return;
        }
        let lx = px + 36.0;
        let mut y = py + 72.0;
        let tw = pw - 72.0;
        self.settings.skin_use_combo = ui::toggle(
            &mut self.gfx,
            &self.input,
            lx,
            y,
            tw,
            "Use my combo colours instead of the beatmap's",
            self.settings.skin_use_combo,
        );
        y += 50.0;

        // swatches: combo colours, then outline and cursor
        self.gfx.text(lx, y, 14.0, ui::DIM, "Click a colour to edit it");
        y += 26.0;
        let sw = 46.0;
        let n = self.settings.skin_combo.len();
        let mut targets: Vec<usize> = (0..n).collect();
        targets.push(100);
        targets.push(101);
        let mut x = lx;
        for (k, &t) in targets.iter().enumerate() {
            if t == 100 {
                x += 22.0;
            }
            let hex = match t {
                100 => self.settings.skin_outline.clone(),
                101 => self.settings.skin_cursor.clone(),
                i => self.settings.skin_combo[i].clone(),
            };
            let c = osu_offline::settings::parse_hex(&hex).unwrap_or([255, 255, 255]);
            let sel = self.skin_sel == t || (t < 100 && self.skin_sel >= n && self.skin_sel < 100 && false);
            let hov = self.input.hover(x, y, sw, sw);
            if sel {
                self.gfx.rrect(x - 4.0, y - 4.0, sw + 8.0, sw + 8.0, 13.0, rgba(255, 255, 255, 230));
            } else if hov {
                self.gfx.rrect(x - 3.0, y - 3.0, sw + 6.0, sw + 6.0, 12.0, rgba(255, 255, 255, 90));
            }
            self.gfx.rrect(x, y, sw, sw, 10.0, rgba(c[0], c[1], c[2], 255));
            if self.input.clicked(x, y, sw, sw) {
                self.skin_sel = t;
            }
            let cap = match t {
                100 => "outline".to_string(),
                101 => "cursor".to_string(),
                i => format!("{}", i + 1),
            };
            self.gfx.text_center(x + sw / 2.0, y + sw + 16.0, 12.0, ui::DIM, &cap);
            x += sw + 12.0;
            let _ = k;
        }
        y += sw + 34.0;

        // add / remove combo colours
        let mut changed = false;
        if n < 8 && ui::button(&mut self.gfx, &self.input, lx, y, 150.0, 32.0, "+ Add colour", BtnKind::Normal) {
            let last = self.settings.skin_combo.last().cloned().unwrap_or_else(|| "#ffffff".into());
            self.settings.skin_combo.push(last);
            self.skin_sel = n;
        }
        if n > 1 && ui::button(&mut self.gfx, &self.input, lx + 160.0, y, 170.0, 32.0, "- Remove last", BtnKind::Normal) {
            self.settings.skin_combo.pop();
            if self.skin_sel < 100 && self.skin_sel >= self.settings.skin_combo.len() {
                self.skin_sel = self.settings.skin_combo.len() - 1;
            }
        }
        if ui::button(&mut self.gfx, &self.input, lx + 340.0, y, 200.0, 32.0, "Reset all colours", BtnKind::Normal) {
            let d = osu_offline::settings::Settings::default();
            self.settings.skin_combo = d.skin_combo;
            self.settings.skin_outline = d.skin_outline;
            self.settings.skin_cursor = d.skin_cursor;
            self.skin_sel = 0;
        }
        y += 52.0;

        // RGB sliders for the selected colour
        if self.skin_sel < 100 && self.skin_sel >= self.settings.skin_combo.len() {
            self.skin_sel = 0;
        }
        let cur_hex = match self.skin_sel {
            100 => self.settings.skin_outline.clone(),
            101 => self.settings.skin_cursor.clone(),
            i => self.settings.skin_combo[i].clone(),
        };
        let mut c = osu_offline::settings::parse_hex(&cur_hex).unwrap_or([255, 255, 255]);
        let names = ["Red", "Green", "Blue"];
        for ch in 0..3 {
            self.gfx.text_vc(lx, y + 13.0, 17.0, rgba(226, 224, 244, 255), names[ch]);
            let v = ui::slider(&mut self.gfx, &mut self.input, 20 + ch as u32, lx + 80.0, y, 330.0, c[ch] as f32, 0.0, 255.0);
            let nv = v.round().clamp(0.0, 255.0) as u8;
            if nv != c[ch] {
                c[ch] = nv;
                changed = true;
            }
            self.gfx.text_right(lx + 470.0, y + 13.0, 16.0, ui::MUTED, &format!("{}", c[ch]));
            y += 38.0;
        }
        if changed {
            let hex = osu_offline::settings::to_hex(c);
            match self.skin_sel {
                100 => self.settings.skin_outline = hex,
                101 => self.settings.skin_cursor = hex,
                i => self.settings.skin_combo[i] = hex,
            }
        }
        self.gfx.text_vc(lx, y + 14.0, 15.0, ui::DIM, &osu_offline::settings::to_hex(c));

        // live preview
        let py2 = y + 104.0;
        self.gfx.text(lx, py2 - 56.0, 14.0, ui::DIM, "Preview");
        let combo: Vec<[u8; 3]> = self.settings.skin_combo.iter().filter_map(|h| osu_offline::settings::parse_hex(h)).collect();
        let outline = self.settings.outline_rgb();
        let cursor = self.settings.cursor_rgb();
        for (i, c) in combo.iter().take(8).enumerate() {
            let cx = lx + 36.0 + i as f32 * 76.0;
            crate::playing::draw_hitcircle(
                &mut self.gfx,
                (cx, py2),
                32.0,
                rgba(c[0], c[1], c[2], 255),
                Some(i as u32 + 1),
                1.0,
                rgba(outline[0], outline[1], outline[2], 255),
            );
        }
        let (cx, cy, rr) = (lx + 36.0 + 8.0 * 76.0 + 10.0, py2, 16.0 * self.settings.cursor_scale);
        self.gfx.disc(cx, cy, rr, rgba(cursor[0], cursor[1], cursor[2], 150), 0.0);
        self.gfx.ring(cx, cy, rr, (rr * 0.16).max(2.0), WHITE);
        self.gfx.disc(cx, cy, rr * 0.14, WHITE, 0.0);

        if ui::button(&mut self.gfx, &self.input, px + pw - 36.0 - 130.0, py + ph - 66.0, 130.0, 46.0, "Done", BtnKind::Primary) {
            self.overlay = crate::Overlay::Settings;
        }
    }

    pub fn close_overlay_public(&mut self) {
        self.overlay = crate::Overlay::None;
        self.rebind = None;
        self.save_all();
    }
}
