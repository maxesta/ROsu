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
        let lx = px + 36.0;
        let sx = px + 250.0;
        let sw = 290.0;
        let mut y = py + 72.0;

        // ---- sliders
        let mut vols = (self.settings.volume_master, self.settings.volume_music, self.settings.volume_effects);
        let rows_f: [(&str, u32, f32, f32, f32); 5] = [
            ("Master volume", 1, vols.0, 0.0, 1.0),
            ("Music volume", 2, vols.1, 0.0, 1.0),
            ("Effects volume", 3, vols.2, 0.0, 1.0),
            ("Background dim", 4, self.settings.dim, 0.0, 1.0),
            ("Cursor size", 5, self.settings.cursor_scale, 0.5, 2.0),
        ];
        let mut out = [0.0f32; 5];
        for (i, (label, id, val, lo, hi)) in rows_f.iter().enumerate() {
            self.gfx.text_vc(lx, y + 13.0, 17.0, rgba(226, 224, 244, 255), label);
            out[i] = ui::slider(&mut self.gfx, &mut self.input, *id, sx, y, sw, *val, *lo, *hi);
            let txt = if i == 4 { format!("{:.1}×", out[i]) } else { format!("{:.0}%", out[i] * 100.0) };
            self.gfx.text_right(px + pw - 36.0, y + 13.0, 16.0, ui::MUTED, &txt);
            y += 40.0;
        }
        vols = (out[0], out[1], out[2]);
        self.settings.volume_master = vols.0;
        self.settings.volume_music = vols.1;
        self.settings.volume_effects = vols.2;
        self.settings.dim = out[3];
        self.settings.cursor_scale = out[4];
        self.audio.set_volumes(vols.0, vols.1, vols.2);

        // audio offset
        self.gfx.text_vc(lx, y + 13.0, 17.0, rgba(226, 224, 244, 255), "Audio offset");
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
        y += 34.0;

        // ---- toggles
        let tw = (pw - 72.0 - 30.0) / 2.0;
        let bg_before = self.settings.show_background;
        self.settings.show_background = ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Show background", self.settings.show_background);
        self.settings.mouse_buttons =
            ui::toggle(&mut self.gfx, &self.input, lx + tw + 30.0, y, tw, "Mouse buttons hit", self.settings.mouse_buttons);
        y += 38.0;
        let fs_before = self.settings.fullscreen;
        self.settings.fullscreen = ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Fullscreen (F11)", self.settings.fullscreen);
        self.settings.vsync = ui::toggle(&mut self.gfx, &self.input, lx + tw + 30.0, y, tw, "VSync (on restart)", self.settings.vsync);
        y += 38.0;
        self.settings.save_replays = ui::toggle(&mut self.gfx, &self.input, lx, y, tw, "Save replays (.osr)", self.settings.save_replays);
        let rdir = self.data_dir.join("replays");
        if ui::button(&mut self.gfx, &self.input, lx + tw + 30.0, y, tw, 30.0, "Open replays folder", BtnKind::Normal) {
            let _ = std::fs::create_dir_all(&rdir);
            open_folder(&rdir);
        }
        y += 46.0;
        if self.settings.fullscreen != fs_before {
            window::set_fullscreen(self.settings.fullscreen);
        }
        if self.settings.show_background != bg_before {
            let bg = match self.cur_entry_idx() {
                Some(i) if self.settings.show_background => self.lib.maps[i].background_path(),
                _ => None,
            };
            self.request_bg(bg);
        }

        // ---- key bindings
        self.gfx.text_vc(lx, y + 20.0, 17.0, rgba(226, 224, 244, 255), "Hit keys");
        let k1 = if self.rebind == Some(0) { "Press a key…".to_string() } else { self.settings.key1.clone() };
        let k2 = if self.rebind == Some(1) { "Press a key…".to_string() } else { self.settings.key2.clone() };
        let kind1 = if self.rebind == Some(0) { BtnKind::On } else { BtnKind::Normal };
        let kind2 = if self.rebind == Some(1) { BtnKind::On } else { BtnKind::Normal };
        if ui::button(&mut self.gfx, &self.input, sx, y, 140.0, 40.0, &k1, kind1) {
            self.rebind = Some(0);
        }
        if ui::button(&mut self.gfx, &self.input, sx + 150.0, y, 140.0, 40.0, &k2, kind2) {
            self.rebind = Some(1);
        }
        self.gfx.text_vc(sx + 310.0, y + 20.0, 13.0, ui::DIM, "click, then press a key");
        y += 62.0;

        // ---- folders
        let data = self.data_dir.clone();
        let import = self.data_dir.join("import");
        let w3 = (pw - 72.0 - 24.0) / 3.0;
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

        let path_txt = self.gfx.fit(&format!("Data: {}", data.display()), 13.0, pw - 72.0);
        self.gfx.text(lx, y, 13.0, ui::DIM, &path_txt);
        let stats = format!(
            "{} maps · {} plays · {:.1}pp total — everything stays on this computer",
            self.lib.maps.len(),
            self.scores.play_count(),
            self.scores.total_pp()
        );
        self.gfx.text(lx, y + 20.0, 13.0, ui::DIM, &stats);

        if ui::button(&mut self.gfx, &self.input, px + pw - 36.0 - 130.0, py + ph - 66.0, 130.0, 46.0, "Done", BtnKind::Primary) {
            self.close_overlay_public();
        }
    }

    pub fn close_overlay_public(&mut self) {
        self.overlay = crate::Overlay::None;
        self.rebind = None;
        self.save_all();
    }
}
