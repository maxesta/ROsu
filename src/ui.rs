//! Theme, per-frame input state and a few immediate-mode widgets.

use crate::gfx::*;
use miniquad::{KeyCode, KeyMods};
use osu_offline::play::{mods, Rank};

pub const PANEL: Color = rgba(22, 20, 40, 214);
pub const PINK: Color = rgba(255, 102, 170, 255);
pub const PINK_DARK: Color = rgba(214, 60, 128, 255);
pub const BLUE: Color = rgba(102, 204, 255, 255);
pub const MUTED: Color = rgba(176, 174, 200, 255);
pub const DIM: Color = rgba(116, 114, 148, 255);
pub const GREEN: Color = rgba(136, 218, 94, 255);
pub const YELLOW: Color = rgba(255, 204, 34, 255);
pub const RED: Color = rgba(255, 96, 96, 255);

pub fn star_color(stars: f64) -> Color {
    const STOPS: [(f64, [u8; 3]); 10] = [
        (0.0, [66, 144, 251]),
        (1.25, [79, 192, 255]),
        (2.0, [79, 255, 213]),
        (2.5, [124, 255, 79]),
        (3.3, [246, 240, 92]),
        (4.2, [255, 128, 104]),
        (4.9, [255, 78, 111]),
        (5.8, [198, 69, 184]),
        (6.7, [124, 109, 235]),
        (8.0, [170, 150, 255]),
    ];
    let s = stars.max(0.0);
    for w in STOPS.windows(2) {
        if s <= w[1].0 {
            let t = ((s - w[0].0) / (w[1].0 - w[0].0)) as f32;
            return mix(rgba(w[0].1[0], w[0].1[1], w[0].1[2], 255), rgba(w[1].1[0], w[1].1[1], w[1].1[2], 255), t);
        }
    }
    rgba(170, 150, 255, 255)
}

pub fn rank_color(r: Rank) -> Color {
    match r {
        Rank::SS | Rank::S => rgba(255, 214, 102, 255),
        Rank::SSH | Rank::SH => rgba(226, 232, 244, 255),
        Rank::A => GREEN,
        Rank::B => rgba(90, 170, 255, 255),
        Rank::C => rgba(196, 128, 255, 255),
        Rank::D => RED,
    }
}

pub fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn fmt_ago(ts: u64, now: u64) -> String {
    let d = now.saturating_sub(ts);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        _ => format!("{} d ago", d / 86400),
    }
}

pub fn mods_label(m: u32) -> String {
    let s = osu_offline::play::mods_string(m);
    if s.is_empty() {
        String::new()
    } else {
        format!("+{s}")
    }
}

/// Toggles a mod, keeping incompatible ones apart.
pub fn toggle_mod(cur: u32, m: u32) -> u32 {
    const PF_BIT: u32 = 16384;
    let mut v = cur;
    match m {
        mods::EZ => {
            v ^= mods::EZ;
            if v & mods::EZ != 0 {
                v &= !mods::HR;
            }
        }
        mods::HR => {
            v ^= mods::HR;
            if v & mods::HR != 0 {
                v &= !mods::EZ;
            }
        }
        mods::DT => {
            v ^= mods::DT;
            if v & mods::DT != 0 {
                v &= !mods::HT;
            }
        }
        mods::HT => {
            v ^= mods::HT;
            if v & mods::HT != 0 {
                v &= !mods::DT;
            }
        }
        mods::NF => {
            v ^= mods::NF;
            if v & mods::NF != 0 {
                v &= !(mods::SD | PF_BIT);
            }
        }
        mods::SD => {
            if v & PF_BIT != 0 {
                v &= !PF_BIT; // perfect -> plain sudden death
            } else {
                v ^= mods::SD;
            }
            if v & mods::SD != 0 {
                v &= !mods::NF;
            }
        }
        mods::PF => {
            if v & PF_BIT != 0 {
                v &= !(PF_BIT | mods::SD);
            } else {
                v |= mods::PF;
                v &= !mods::NF;
            }
        }
        other => v ^= other,
    }
    v
}

#[derive(Default)]
pub struct Input {
    /// Mouse position in virtual units.
    pub mx: f32,
    pub my: f32,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub rpressed: bool,
    pub wheel: f32,
    pub typed: String,
    pub keys: Vec<(KeyCode, KeyMods)>,
    /// While true (an overlay is open) widgets below it ignore the mouse.
    pub block: bool,
    /// Id of the widget that currently owns a drag (sliders).
    pub active: u32,
}

impl Input {
    pub fn hover(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        !self.block && self.mx >= x && self.mx < x + w && self.my >= y && self.my < y + h
    }

    pub fn clicked(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        self.pressed && self.hover(x, y, w, h)
    }

    pub fn end_frame(&mut self) {
        self.pressed = false;
        self.released = false;
        self.rpressed = false;
        self.wheel = 0.0;
        self.typed.clear();
        self.keys.clear();
        if !self.down {
            self.active = 0;
        }
    }

    pub fn key(&self, k: KeyCode) -> bool {
        self.keys.iter().any(|(c, _)| *c == k)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Normal,
    Primary,
    On,
}

pub fn button(g: &mut Gfx, inp: &Input, x: f32, y: f32, w: f32, h: f32, label: &str, kind: BtnKind) -> bool {
    let hov = inp.hover(x, y, w, h);
    let (top, bot, fg) = match kind {
        BtnKind::Primary => {
            if hov {
                (rgba(255, 130, 190, 255), rgba(230, 80, 150, 255), WHITE)
            } else {
                (PINK, PINK_DARK, WHITE)
            }
        }
        BtnKind::On => {
            if hov {
                (rgba(90, 80, 150, 255), rgba(66, 58, 118, 255), WHITE)
            } else {
                (rgba(76, 66, 136, 255), rgba(56, 48, 104, 255), WHITE)
            }
        }
        BtnKind::Normal => {
            if hov {
                (rgba(64, 60, 104, 245), rgba(46, 42, 80, 245), WHITE)
            } else {
                (rgba(40, 36, 70, 235), rgba(30, 27, 54, 235), rgba(226, 224, 244, 255))
            }
        }
    };
    g.rrect_grad(x, y, w, h, 9.0, top, bot);
    if kind == BtnKind::On {
        g.rrect(x, y + h - 3.0, w, 3.0, 1.5, PINK);
    }
    let size = (h * 0.38).clamp(13.0, 22.0);
    g.text_center(x + w / 2.0, y + h / 2.0, size, fg, label);
    inp.clicked(x, y, w, h)
}

/// Horizontal slider. Returns the (possibly changed) value.
pub fn slider(g: &mut Gfx, inp: &mut Input, id: u32, x: f32, y: f32, w: f32, value: f32, min: f32, max: f32) -> f32 {
    let h = 26.0;
    let hov = inp.hover(x - 8.0, y, w + 16.0, h);
    if inp.pressed && hov {
        inp.active = id;
    }
    let mut v = value;
    if inp.active == id && inp.down {
        v = min + ((inp.mx - x) / w).clamp(0.0, 1.0) * (max - min);
    }
    let t = ((v - min) / (max - min)).clamp(0.0, 1.0);
    let cy = y + h / 2.0;
    g.rrect(x, cy - 3.0, w, 6.0, 3.0, rgba(60, 56, 92, 255));
    g.rrect(x, cy - 3.0, (w * t).max(6.0), 6.0, 3.0, PINK);
    let knob = if hov || inp.active == id { 11.0 } else { 9.0 };
    g.disc(x + w * t, cy, knob, WHITE, 0.0);
    v
}

/// Labelled on/off switch. Returns the new value.
pub fn toggle(g: &mut Gfx, inp: &Input, x: f32, y: f32, w: f32, label: &str, value: bool) -> bool {
    let h = 30.0;
    let hov = inp.hover(x, y, w, h);
    g.text_vc(x, y + h / 2.0, 17.0, if hov { WHITE } else { rgba(226, 224, 244, 255) }, label);
    let (sw, sh) = (46.0, 24.0);
    let sx = x + w - sw;
    let sy = y + (h - sh) / 2.0;
    g.rrect(sx, sy, sw, sh, sh / 2.0, if value { PINK } else { rgba(64, 60, 96, 255) });
    let kx = if value { sx + sw - sh / 2.0 } else { sx + sh / 2.0 };
    g.disc(kx, sy + sh / 2.0, sh / 2.0 - 3.0, WHITE, 0.0);
    if inp.clicked(x, y, w, h) {
        !value
    } else {
        value
    }
}

/// Dim backdrop + centred panel; returns the panel rect.
pub fn modal(g: &mut Gfx, w: f32, h: f32, title: &str) -> (f32, f32, f32, f32) {
    let (vw, vh) = (g.vw, g.vh);
    g.rect(0.0, 0.0, vw, vh, rgba(0, 0, 0, 170));
    let x = (vw - w) / 2.0;
    let y = (vh - h) / 2.0;
    g.rrect(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 15.0, rgba(255, 255, 255, 26));
    g.rrect(x, y, w, h, 14.0, rgba(24, 22, 44, 250));
    g.text(x + 26.0, y + 18.0, 26.0, WHITE, title);
    (x, y, w, h)
}
