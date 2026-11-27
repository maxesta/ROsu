//! Tiny 2D renderer on top of miniquad: one shader, one atlas, three draw layers.
//!
//! * layer 0 – background image (its own texture)
//! * layer 1 – slider bodies. Their geometry stores the distance to the slider's centre line as the
//!   depth value, and they are drawn in two passes (depth only, then colour with a depth test), so every
//!   pixel is blended exactly once: translucent sliders look right without any offscreen target
//! * layer 2 – everything else (SDF shapes and text, all from the same atlas)
//!
//! All public drawing functions take *virtual* coordinates (the UI is laid out on a canvas that is at
//! least 1024x768 virtual units); they are scaled to physical pixels internally.

use fontdue::{Font, FontSettings};
use miniquad::*;
use std::collections::HashMap;

pub type Color = [u8; 4];

pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    [r, g, b, a]
}
pub fn alpha(c: Color, a: f32) -> Color {
    [c[0], c[1], c[2], ((c[3] as f32) * a.clamp(0.0, 1.0)).round() as u8]
}
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    [l(a[0], b[0]), l(a[1], b[1]), l(a[2], b[2]), l(a[3], b[3])]
}

pub const WHITE: Color = [255, 255, 255, 255];
pub const BLACK: Color = [0, 0, 0, 255];

const ATLAS: u32 = 1024;
const MAX_QUADS: usize = 16383;
const MAX_VERTS: usize = MAX_QUADS * 4;

const VERT: &str = r#"#version 100
attribute vec3 in_pos;
attribute vec2 in_uv;
attribute vec4 in_color;
attribute vec4 in_p;
uniform vec2 u_screen;
uniform float u_zoff;
varying lowp vec4 v_color;
varying highp vec2 v_uv;
varying mediump vec4 v_p;
void main() {
    vec2 ndc = vec2(in_pos.x / u_screen.x * 2.0 - 1.0, 1.0 - in_pos.y / u_screen.y * 2.0);
    gl_Position = vec4(ndc, (in_pos.z + u_zoff) * 2.0 - 1.0, 1.0);
    v_color = in_color / 255.0; // miniquad passes byte attributes as plain (not normalised) floats
    v_uv = in_uv;
    v_p = in_p;
}
"#;

const FRAG: &str = r#"#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying lowp vec4 v_color;
varying highp vec2 v_uv;
varying mediump vec4 v_p;
uniform sampler2D u_tex;
void main() {
    float kind = v_p.x;
    if (kind < 0.5) {
        gl_FragColor = v_color * texture2D(u_tex, v_uv);
    } else if (kind < 1.5) {
        // disc / ring. uv is in units of the radius; p.y = inner radius ratio; p.z = radius in px; p.w = edge darkening
        float d = length(v_uv);
        float px = 1.0 / max(v_p.z, 1.0);
        float a = clamp((1.0 - d) / px, 0.0, 1.0);
        if (v_p.y > 0.0) {
            a *= clamp((d - v_p.y) / px, 0.0, 1.0);
        }
        vec3 c = v_color.rgb * (1.0 - v_p.w * d * d);
        gl_FragColor = vec4(c, v_color.a * a);
    } else if (kind < 2.5) {
        // slider body. uv.x = distance from the centre line (0..1), uv.y = radius in px,
        // p.y = where the white border starts, p.z = edge darkening, p.w = body opacity
        float d = v_uv.x;
        if (d > 1.0) { discard; }
        vec3 inner = v_color.rgb * (1.0 - v_p.z * d * d);
        float edge = smoothstep(v_p.y - 0.015, v_p.y + 0.015, d);
        vec3 col = mix(inner, vec3(1.0), edge);
        float a = mix(v_p.w, 1.0, edge) * clamp((1.0 - d) * v_uv.y, 0.0, 1.0);
        gl_FragColor = vec4(col, v_color.a * a);
    } else if (kind < 3.5) {
        // smooth capsule (lines). uv = (x along the segment, y across) in px; p.y = length, p.z = radius
        float x = clamp(v_uv.x, 0.0, v_p.y);
        float d = length(vec2(v_uv.x - x, v_uv.y));
        float a = clamp(v_p.z - d + 0.5, 0.0, 1.0);
        gl_FragColor = vec4(v_color.rgb, v_color.a * a);
    } else {
        // rounded rectangle. uv = offset from centre in px; p.y,p.z = half size; p.w = corner radius
        vec2 q = abs(v_uv) - vec2(v_p.y, v_p.z) + vec2(v_p.w);
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - v_p.w;
        float a = clamp(0.5 - d, 0.0, 1.0);
        gl_FragColor = vec4(v_color.rgb, v_color.a * a);
    }
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vtx {
    pos: [f32; 3],
    uv: [f32; 2],
    col: [u8; 4],
    p: [f32; 4],
}

#[repr(C)]
struct Uniforms {
    screen: [f32; 2],
    zoff: f32,
}

#[derive(Clone, Copy)]
struct Glyph {
    uv: [f32; 4], // u0, v0, u1, v1
    w: f32,
    h: f32,
    xmin: f32,
    ymin: f32,
    adv: f32,
}

struct Layer {
    v: Vec<Vtx>,
}

/// Off-screen target the slider bodies are drawn into (nearest fragment wins, no blending), so that
/// the fade of a slider is applied exactly once per pixel when the target is composited onto the screen.
struct SliderTarget {
    pass: RenderPass,
    color: TextureId,
    w: u32,
    h: u32,
}

pub struct Gfx {
    ctx: Box<dyn RenderingBackend>,
    pipe_flat: Pipeline,
    pipe_slider: Pipeline,
    slider_rt: Option<SliderTarget>,
    vbufs: [BufferId; 3],
    ibuf: BufferId,
    atlas: TextureId,
    layers: [Layer; 3],
    bg_tex: Option<TextureId>,
    font: Font,
    glyphs: HashMap<(char, u16), Glyph>,
    pen: (u32, u32, u32), // x, y, row height
    atlas_full: bool,
    white_uv: [f32; 2],
    /// physical pixels per virtual unit
    pub scale: f32,
    /// virtual canvas size
    pub vw: f32,
    pub vh: f32,
    pub pw: f32,
    pub ph: f32,
    clear: (f32, f32, f32),
}

fn blank_atlas() -> Vec<u8> {
    let mut px = vec![0u8; (ATLAS * ATLAS * 4) as usize];
    for y in 0..4 {
        for x in 0..4 {
            let i = ((y * ATLAS + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    px
}

impl Gfx {
    pub fn new() -> Gfx {
        let mut ctx = window::new_rendering_backend();

        let shader = ctx
            .new_shader(
                ShaderSource::Glsl { vertex: VERT, fragment: FRAG },
                ShaderMeta {
                    images: vec!["u_tex".to_string()],
                    uniforms: UniformBlockLayout {
                        uniforms: vec![UniformDesc::new("u_screen", UniformType::Float2), UniformDesc::new("u_zoff", UniformType::Float1)],
                    },
                },
            )
            .unwrap_or_else(|e| panic!("shader compile failed: {e:?}"));

        let attrs = [
            VertexAttribute::new("in_pos", VertexFormat::Float3),
            VertexAttribute::new("in_uv", VertexFormat::Float2),
            VertexAttribute::new("in_color", VertexFormat::Byte4),
            VertexAttribute::new("in_p", VertexFormat::Float4),
        ];
        let blend = BlendState::new(
            Equation::Add,
            BlendFactor::Value(BlendValue::SourceAlpha),
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
        );
        let pipe_flat =
            ctx.new_pipeline(&[BufferLayout::default()], &attrs, shader, PipelineParams { color_blend: Some(blend), ..Default::default() });
        // slider bodies: drawn into an off-screen target without blending; the nearest fragment wins
        let pipe_slider = ctx.new_pipeline(
            &[BufferLayout::default()],
            &attrs,
            shader,
            PipelineParams { depth_test: Comparison::Less, depth_write: true, ..Default::default() },
        );

        let vbufs = [0, 1, 2].map(|_| ctx.new_buffer(BufferType::VertexBuffer, BufferUsage::Stream, BufferSource::empty::<Vtx>(MAX_VERTS)));
        let mut idx: Vec<u16> = Vec::with_capacity(MAX_QUADS * 6);
        for q in 0..MAX_QUADS as u16 {
            let b = q * 4;
            idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        let ibuf = ctx.new_buffer(BufferType::IndexBuffer, BufferUsage::Immutable, BufferSource::slice(&idx));

        // Atlas: transparent, with a solid white block in the corner for flat-coloured quads.
        let px = blank_atlas();
        let atlas = ctx.new_texture(
            TextureAccess::Static,
            TextureSource::Bytes(&px),
            TextureParams { width: ATLAS, height: ATLAS, format: TextureFormat::RGBA8, ..Default::default() },
        );

        let font = Font::from_bytes(&include_bytes!("../assets/font.otf")[..], FontSettings::default()).expect("embedded font is valid");

        let (pw, ph) = window::screen_size();
        let mut g = Gfx {
            ctx,
            pipe_flat,
            pipe_slider,
            slider_rt: None,
            vbufs,
            ibuf,
            atlas,
            layers: [Layer { v: Vec::new() }, Layer { v: Vec::new() }, Layer { v: Vec::new() }],
            bg_tex: None,
            font,
            glyphs: HashMap::new(),
            pen: (6, 0, 0),
            atlas_full: false,
            white_uv: [2.0 / ATLAS as f32, 2.0 / ATLAS as f32],
            scale: 1.0,
            vw: 1024.0,
            vh: 768.0,
            pw,
            ph,
            clear: (0.04, 0.035, 0.07),
        };
        g.resize(pw, ph);
        g
    }

    pub fn resize(&mut self, pw: f32, ph: f32) {
        self.pw = pw.max(1.0);
        self.ph = ph.max(1.0);
        let s = (self.ph / 768.0).min(self.pw / 1024.0).max(0.1);
        if (s - self.scale).abs() > 1e-4 {
            // glyphs are rasterised at the physical size: drop the cache when the size changes
            self.atlas_full = true;
        }
        self.scale = s;
        self.vw = self.pw / s;
        self.vh = self.ph / s;
    }

    // ------------------------------------------------------------ frame

    pub fn begin_frame(&mut self) {
        let (w, h) = window::screen_size();
        if (w - self.pw).abs() > 0.5 || (h - self.ph).abs() > 0.5 {
            self.resize(w, h);
        }
        if self.atlas_full {
            self.reset_atlas();
        }
        for l in &mut self.layers {
            l.v.clear();
        }
    }

    fn reset_atlas(&mut self) {
        let px = blank_atlas();
        self.ctx.texture_update(self.atlas, &px);
        self.glyphs.clear();
        self.pen = (6, 0, 0);
        self.atlas_full = false;
    }

    fn draw_layer(&mut self, li: usize, tex: TextureId, zoff: f32) {
        let n = self.layers[li].v.len();
        let uniforms = Uniforms { screen: [self.pw, self.ph], zoff };
        let mut start = 0;
        while start < n {
            let end = (start + MAX_VERTS).min(n);
            let chunk = &self.layers[li].v[start..end];
            self.ctx.buffer_update(self.vbufs[li], BufferSource::slice(chunk));
            self.ctx.apply_bindings(&Bindings { vertex_buffers: vec![self.vbufs[li]], index_buffer: self.ibuf, images: vec![tex] });
            self.ctx.apply_uniforms(UniformsSource::table(&uniforms));
            self.ctx.draw(0, ((end - start) / 4 * 6) as i32, 1);
            start = end;
        }
    }

    fn ensure_slider_target(&mut self) -> (RenderPass, TextureId) {
        let (w, h) = (self.pw.max(1.0) as u32, self.ph.max(1.0) as u32);
        if let Some(rt) = &self.slider_rt {
            if rt.w == w && rt.h == h {
                return (rt.pass, rt.color);
            }
        }
        if let Some(old) = self.slider_rt.take() {
            self.ctx.delete_render_pass(old.pass); // also frees its textures
        }
        let params = |format| TextureParams {
            format,
            width: w,
            height: h,
            min_filter: FilterMode::Nearest,
            mag_filter: FilterMode::Nearest,
            ..Default::default()
        };
        let color = self.ctx.new_render_texture(params(TextureFormat::RGBA8));
        let depth = self.ctx.new_render_texture(params(TextureFormat::Depth));
        let pass = self.ctx.new_render_pass(color, Some(depth));
        self.slider_rt = Some(SliderTarget { pass, color, w, h });
        (pass, color)
    }

    pub fn end_frame(&mut self) {
        // slider bodies first, into their own target (the frame's draw order keeps them under everything else)
        let sliders = if self.layers[1].v.is_empty() {
            None
        } else {
            let (pass, color) = self.ensure_slider_target();
            self.ctx.begin_pass(Some(pass), PassAction::Clear { color: Some((0.0, 0.0, 0.0, 0.0)), depth: Some(1.0), stencil: None });
            self.ctx.apply_pipeline(&self.pipe_slider);
            self.draw_layer(1, self.atlas, 0.0);
            self.ctx.end_render_pass();
            Some(color)
        };

        let (r, g, b) = self.clear;
        self.ctx.begin_default_pass(PassAction::clear_color(r, g, b, 1.0));
        // layer 0: background image
        if let Some(bg) = self.bg_tex {
            if !self.layers[0].v.is_empty() {
                self.ctx.apply_pipeline(&self.pipe_flat);
                self.draw_layer(0, bg, 0.0);
            }
        }
        // the slider target, as one full-screen quad (render targets are bottom-up: v = 1 - y / h)
        if let Some(tex) = sliders {
            let white = [255u8; 4];
            let q = |x: f32, y: f32| Vtx { pos: [x, y, 0.0], uv: [x / self.pw, 1.0 - y / self.ph], col: white, p: [0.0; 4] };
            let quad = [q(0.0, 0.0), q(self.pw, 0.0), q(self.pw, self.ph), q(0.0, self.ph)];
            self.ctx.apply_pipeline(&self.pipe_flat);
            self.ctx.buffer_update(self.vbufs[1], BufferSource::slice(&quad));
            self.ctx.apply_bindings(&Bindings { vertex_buffers: vec![self.vbufs[1]], index_buffer: self.ibuf, images: vec![tex] });
            self.ctx.apply_uniforms(UniformsSource::table(&Uniforms { screen: [self.pw, self.ph], zoff: 0.0 }));
            self.ctx.draw(0, 6, 1);
        }
        // layer 2: everything else
        if !self.layers[2].v.is_empty() {
            self.ctx.apply_pipeline(&self.pipe_flat);
            self.draw_layer(2, self.atlas, 0.0);
        }
        self.ctx.end_render_pass();
        self.ctx.commit_frame();
    }

    // ------------------------------------------------------------ textures

    pub fn set_background(&mut self, tex: Option<TextureId>) {
        if let Some(old) = self.bg_tex.take() {
            self.ctx.delete_texture(old);
        }
        self.bg_tex = tex;
    }

    pub fn has_background(&self) -> bool {
        self.bg_tex.is_some()
    }

    pub fn make_texture(&mut self, w: u32, h: u32, rgba8: &[u8]) -> TextureId {
        self.ctx.new_texture(
            TextureAccess::Static,
            TextureSource::Bytes(rgba8),
            TextureParams { width: w, height: h, format: TextureFormat::RGBA8, ..Default::default() },
        )
    }

    /// Draws the background texture covering the whole canvas; `tint` darkens it.
    pub fn background(&mut self, img_w: f32, img_h: f32, tint: Color) {
        if self.bg_tex.is_none() || img_w < 1.0 || img_h < 1.0 {
            return;
        }
        let (cw, ch) = (self.pw, self.ph);
        let s = (cw / img_w).max(ch / img_h);
        let (dw, dh) = (img_w * s, img_h * s);
        let u = (1.0 - cw / dw) / 2.0;
        let v = (1.0 - ch / dh) / 2.0;
        let quad = [([0.0, 0.0], [u, v]), ([cw, 0.0], [1.0 - u, v]), ([cw, ch], [1.0 - u, 1.0 - v]), ([0.0, ch], [u, 1.0 - v])];
        for (p, uv) in quad {
            self.layers[0].v.push(Vtx { pos: [p[0], p[1], 0.0], uv, col: tint, p: [0.0; 4] });
        }
    }

    // ------------------------------------------------------------ primitives (virtual units)

    fn quad(&mut self, layer: usize, pts: [[f32; 2]; 4], uvs: [[f32; 2]; 4], cols: [Color; 4], p: [f32; 4], z: f32) {
        let v = &mut self.layers[layer].v;
        for i in 0..4 {
            v.push(Vtx { pos: [pts[i][0], pts[i][1], z], uv: uvs[i], col: cols[i], p });
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        self.rect_grad(x, y, w, h, c, c);
    }

    /// Flat rectangle with a vertical colour gradient.
    pub fn rect_grad(&mut self, x: f32, y: f32, w: f32, h: f32, top: Color, bottom: Color) {
        let s = self.scale;
        let (x0, y0, x1, y1) = (x * s, y * s, (x + w) * s, (y + h) * s);
        let uv = self.white_uv;
        self.quad(2, [[x0, y0], [x1, y0], [x1, y1], [x0, y1]], [uv; 4], [top, top, bottom, bottom], [0.0; 4], 0.0);
    }

    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color) {
        self.rrect_grad(x, y, w, h, radius, c, c);
    }

    pub fn rrect_grad(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, top: Color, bottom: Color) {
        let s = self.scale;
        let (hw, hh) = (w * s / 2.0, h * s / 2.0);
        let (cx, cy) = ((x + w / 2.0) * s, (y + h / 2.0) * s);
        let r = (radius * s).min(hw).min(hh);
        let (ex, ey) = (hw + 1.0, hh + 1.0);
        self.quad(
            2,
            [[cx - ex, cy - ey], [cx + ex, cy - ey], [cx + ex, cy + ey], [cx - ex, cy + ey]],
            [[-ex, -ey], [ex, -ey], [ex, ey], [-ex, ey]],
            [top, top, bottom, bottom],
            [4.0, hw, hh, r],
            0.0,
        );
    }

    /// Filled disc; `edge_dark` (0..1) darkens the colour towards the rim.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: Color, edge_dark: f32) {
        self.ring_impl(cx, cy, r, 0.0, c, edge_dark);
    }

    pub fn ring(&mut self, cx: f32, cy: f32, r_outer: f32, thickness: f32, c: Color) {
        let inner = ((r_outer - thickness) / r_outer).clamp(0.0, 0.999);
        self.ring_impl(cx, cy, r_outer, inner, c, 0.0);
    }

    fn ring_impl(&mut self, cx: f32, cy: f32, r: f32, inner: f32, c: Color, dark: f32) {
        let s = self.scale;
        let (cx, cy, rp) = (cx * s, cy * s, (r * s).max(0.5));
        let e = rp + 1.0;
        let k = e / rp;
        self.quad(
            2,
            [[cx - e, cy - e], [cx + e, cy - e], [cx + e, cy + e], [cx - e, cy + e]],
            [[-k, -k], [k, -k], [k, k], [-k, k]],
            [c; 4],
            [1.0, inner, rp, dark],
            0.0,
        );
    }

    /// Anti-aliased line with round caps.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), thickness: f32, c: Color) {
        let s = self.scale;
        let (ax, ay, bx, by) = (a.0 * s, a.1 * s, b.0 * s, b.1 * s);
        let rp = (thickness * s / 2.0).max(0.5);
        let (dx, dy) = (bx - ax, by - ay);
        let len = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = if len > 1e-4 { (dx / len, dy / len) } else { (1.0, 0.0) };
        let (nx, ny) = (-uy, ux);
        let e = rp + 1.0;
        let corner = |along: f32, side: f32| -> [f32; 2] { [ax + ux * along + nx * side, ay + uy * along + ny * side] };
        self.quad(
            2,
            [corner(-e, -e), corner(len + e, -e), corner(len + e, e), corner(-e, e)],
            [[-e, -e], [len + e, -e], [len + e, e], [-e, e]],
            [c; 4],
            [3.0, len, rp, 0.0],
            0.0,
        );
    }

    /// A slider body along the polyline `pts` (virtual units) with radius `r`.
    ///
    /// The geometry is a set of strips and fans whose depth is proportional to the distance from the
    /// centre line, so the nearest part wins at every pixel. `z` (0..~0.8) orders different sliders:
    /// smaller is in front. Overlapping parts are resolved by depth in an off-screen target (no blending), so
    /// the fade (`color.a`) and `body_alpha` are applied exactly once when that target is composited.
    pub fn slider_body(&mut self, pts: &[(f32, f32)], r: f32, color: Color, z: f32, body_alpha: f32) {
        let s = self.scale;
        let rp = (r * s).max(1.0);
        let mut p: Vec<[f32; 2]> = Vec::with_capacity(pts.len());
        for q in pts {
            let v = [q.0 * s, q.1 * s];
            if p.last().map_or(true, |l| (l[0] - v[0]).hypot(l[1] - v[1]) > 0.05) {
                p.push(v);
            }
        }
        if p.is_empty() {
            return;
        }
        const K: f32 = 0.01;
        let prm = [2.0, 0.88, 0.35, body_alpha.clamp(0.0, 1.0)];
        let mk = |pos: [f32; 2], d: f32| Vtx { pos: [pos[0], pos[1], z + K * d], uv: [d, rp], col: color, p: prm };
        let rot = |v: [f32; 2], a: f32| -> [f32; 2] {
            let (sn, cs) = a.sin_cos();
            [v[0] * cs - v[1] * sn, v[0] * sn + v[1] * cs]
        };
        let unit = |a: [f32; 2], b: [f32; 2]| -> [f32; 2] {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = dx.hypot(dy).max(1e-6);
            [dx / l, dy / l]
        };
        // fan of `slices` triangles around `c`, sweeping the rim vector `w0` by `sweep` radians
        let fan = |out: &mut Vec<Vtx>, c: [f32; 2], w0: [f32; 2], sweep: f32, slices: usize| {
            let cv = mk(c, 0.0);
            for j in 0..slices {
                let (a0, a1) = (sweep * j as f32 / slices as f32, sweep * (j + 1) as f32 / slices as f32);
                let (r0, r1) = (rot(w0, a0), rot(w0, a1));
                out.extend_from_slice(&[
                    cv,
                    mk([c[0] + r0[0] * rp, c[1] + r0[1] * rp], 1.0),
                    mk([c[0] + r1[0] * rp, c[1] + r1[1] * rp], 1.0),
                    cv,
                ]);
            }
        };
        let out = &mut self.layers[1].v;
        let n = p.len();
        if n == 1 {
            fan(out, p[0], [1.0, 0.0], std::f32::consts::TAU, 24);
            return;
        }
        for i in 0..n - 1 {
            let u = unit(p[i], p[i + 1]);
            let nm = [-u[1], u[0]];
            let (a, b) = (p[i], p[i + 1]);
            let off = |c: [f32; 2], k: f32| [c[0] + nm[0] * rp * k, c[1] + nm[1] * rp * k];
            out.extend_from_slice(&[mk(a, 0.0), mk(off(a, 1.0), 1.0), mk(off(b, 1.0), 1.0), mk(b, 0.0)]);
            out.extend_from_slice(&[mk(a, 0.0), mk(b, 0.0), mk(off(b, -1.0), 1.0), mk(off(a, -1.0), 1.0)]);
        }
        // round joins on the outer side of every bend
        for i in 1..n - 1 {
            let d0 = unit(p[i - 1], p[i]);
            let d1 = unit(p[i], p[i + 1]);
            let cross = d0[0] * d1[1] - d0[1] * d1[0];
            let dot = d0[0] * d1[0] + d0[1] * d1[1];
            let ang = cross.atan2(dot);
            // Even tiny bends need their wedge filled: on a densely sampled curve the unfilled slivers add up
            // to pixel-sized cracks. Only a truly straight join can be skipped.
            if ang.abs() < 1e-5 {
                continue;
            }
            let n0 = [-d0[1], d0[0]];
            let w0 = if cross > 0.0 { [-n0[0], -n0[1]] } else { n0 };
            let slices = ((ang.abs() / 0.3).ceil() as usize).clamp(1, 12);
            fan(out, p[i], w0, ang, slices);
        }
        // round caps
        let u0 = unit(p[0], p[1]);
        fan(out, p[0], [-u0[1], u0[0]], std::f32::consts::PI, 10);
        let ul = unit(p[n - 2], p[n - 1]);
        fan(out, p[n - 1], [ul[1], -ul[0]], std::f32::consts::PI, 10);
    }

    // ------------------------------------------------------------ text

    fn px_size(&self, size: f32) -> u16 {
        (size * self.scale).round().clamp(6.0, 400.0) as u16
    }

    fn glyph(&mut self, ch: char, px: u16) -> Option<Glyph> {
        let ch = if self.font.lookup_glyph_index(ch) == 0 && !ch.is_whitespace() { '?' } else { ch };
        if let Some(g) = self.glyphs.get(&(ch, px)) {
            return Some(*g);
        }
        let (m, bmp) = self.font.rasterize(ch, px as f32);
        let (w, h) = (m.width as u32, m.height as u32);
        let mut g = Glyph { uv: [0.0; 4], w: w as f32, h: h as f32, xmin: m.xmin as f32, ymin: m.ymin as f32, adv: m.advance_width };
        if w > 0 && h > 0 {
            if self.atlas_full {
                return None;
            }
            let (mut x, mut y, mut row) = self.pen;
            if x + w + 1 > ATLAS {
                y += row + 1;
                x = 4;
                row = 0;
            }
            if y + h + 1 > ATLAS {
                self.atlas_full = true; // atlas is rebuilt at the start of the next frame
                return None;
            }
            let mut rgba = vec![255u8; (w * h * 4) as usize];
            for (i, c) in bmp.iter().enumerate() {
                rgba[i * 4 + 3] = *c;
            }
            self.ctx.texture_update_part(self.atlas, x as i32, y as i32, w as i32, h as i32, &rgba);
            let a = ATLAS as f32;
            g.uv = [x as f32 / a, y as f32 / a, (x + w) as f32 / a, (y + h) as f32 / a];
            self.pen = (x + w + 1, y, row.max(h));
        }
        self.glyphs.insert((ch, px), g);
        Some(g)
    }

    /// Width of `text` in virtual units.
    pub fn text_width(&mut self, text: &str, size: f32) -> f32 {
        let px = self.px_size(size);
        let mut w = 0.0;
        for ch in text.chars() {
            if let Some(g) = self.glyph(ch, px) {
                w += g.adv;
            }
        }
        w / self.scale
    }

    /// Height of one line of text in virtual units.
    pub fn text_height(&self, size: f32) -> f32 {
        let px = self.px_size(size) as f32;
        match self.font.horizontal_line_metrics(px) {
            Some(m) => (m.ascent - m.descent) / self.scale,
            None => size * 1.2,
        }
    }

    /// Draws text with its top-left corner at (x, y); returns the width drawn.
    pub fn text(&mut self, x: f32, y: f32, size: f32, c: Color, text: &str) -> f32 {
        let px = self.px_size(size);
        let ascent = self.font.horizontal_line_metrics(px as f32).map(|m| m.ascent).unwrap_or(px as f32 * 0.95);
        let baseline = (y * self.scale + ascent).round();
        let mut pen = x * self.scale;
        let start = pen;
        for ch in text.chars() {
            let Some(g) = self.glyph(ch, px) else { continue };
            if g.w > 0.0 {
                let gx = (pen + g.xmin).round();
                let gy = baseline - g.ymin - g.h;
                let uv = g.uv;
                self.quad(
                    2,
                    [[gx, gy], [gx + g.w, gy], [gx + g.w, gy + g.h], [gx, gy + g.h]],
                    [[uv[0], uv[1]], [uv[2], uv[1]], [uv[2], uv[3]], [uv[0], uv[3]]],
                    [c; 4],
                    [0.0; 4],
                    0.0,
                );
            }
            pen += g.adv;
        }
        (pen - start) / self.scale
    }

    /// Text vertically centred on `yc`.
    pub fn text_vc(&mut self, x: f32, yc: f32, size: f32, c: Color, text: &str) -> f32 {
        let h = self.text_height(size);
        self.text(x, yc - h / 2.0 - size * 0.02, size, c, text)
    }

    pub fn text_center(&mut self, cx: f32, yc: f32, size: f32, c: Color, text: &str) {
        let w = self.text_width(text, size);
        self.text_vc(cx - w / 2.0, yc, size, c, text);
    }

    pub fn text_right(&mut self, rx: f32, yc: f32, size: f32, c: Color, text: &str) {
        let w = self.text_width(text, size);
        self.text_vc(rx - w, yc, size, c, text);
    }

    /// Shortens `text` with an ellipsis so that it fits in `max_w` virtual units.
    pub fn fit(&mut self, text: &str, size: f32, max_w: f32) -> String {
        if self.text_width(text, size) <= max_w {
            return text.to_string();
        }
        let mut out: Vec<char> = text.chars().collect();
        while !out.is_empty() {
            out.pop();
            let cand: String = out.iter().collect::<String>() + "…";
            if self.text_width(&cand, size) <= max_w {
                return cand;
            }
        }
        String::new()
    }
}
