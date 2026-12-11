//! Núcleo de `occ`: ajuste de texto de burbujas, colores de avatar y utilidades.
//! Réplica de `addons/occ_bubbles.go`.
//!
//! El addon completo (identidad, dibujo, stickers y `Handle`) se porta por
//! fases; depende de las primitivas de `cita`.

use crate::draw::png;
use image::{Rgba, RgbaImage};

/// Línea de burbuja.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OccLine {
    /// Texto.
    pub text: String,
    /// Ancho medido.
    pub width: i32,
}

/// Función de medición de texto en píxeles.
pub type Measure<'a> = &'a dyn Fn(&str) -> i32;

/// Ajusta `text` a `max_width`, respetando saltos de línea y partiendo
/// palabras demasiado largas.
pub fn wrap_text(measure: Measure<'_>, text: &str, max_width: i32) -> Vec<OccLine> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let space_w = measure(" ");
    let mut lines: Vec<OccLine> = Vec::new();
    for para in text.split('\n') {
        let para = para.trim_end_matches(' ');
        if para.is_empty() {
            lines.push(OccLine::default());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0;
        for word in para.split_whitespace() {
            let w_w = measure(word);
            if !cur.is_empty() {
                if cur_w + space_w + w_w <= max_width {
                    cur.push(' ');
                    cur.push_str(word);
                    cur_w += space_w + w_w;
                    continue;
                }
                lines.push(OccLine {
                    text: std::mem::take(&mut cur),
                    width: cur_w,
                });
                cur_w = 0;
            }
            if w_w > max_width {
                let chunks = break_long_word(measure, word, max_width);
                let ultimo = chunks.len().saturating_sub(1);
                for (i, chunk) in chunks.into_iter().enumerate() {
                    if i == ultimo {
                        cur_w = measure(&chunk);
                        cur = chunk;
                    } else {
                        let width = measure(&chunk);
                        lines.push(OccLine { text: chunk, width });
                    }
                }
                continue;
            }
            cur = word.to_string();
            cur_w = w_w;
        }
        if !cur.is_empty() {
            lines.push(OccLine {
                text: cur,
                width: cur_w,
            });
        }
    }
    if lines.is_empty() {
        lines.push(OccLine::default());
    }
    lines
}

/// Parte una palabra larga en trozos que quepan.
pub fn break_long_word(measure: Measure<'_>, word: &str, max_width: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    for r in word.chars() {
        let mut cand = cur.clone();
        cand.push(r);
        let cand: String = cand.into_iter().collect();
        if !cur.is_empty() && measure(&cand) > max_width {
            out.push(cur.iter().collect());
            cur = vec![r];
            continue;
        }
        cur.push(r);
    }
    if !cur.is_empty() {
        out.push(cur.iter().collect());
    }
    if out.is_empty() {
        out.push(word.to_string());
    }
    out
}

/// Recorta con `…` si no cabe.
pub fn ellipsize(measure: Measure<'_>, text: &str, max_width: i32) -> String {
    if measure(text) <= max_width {
        return text.to_string();
    }
    let mut r: Vec<char> = text.chars().collect();
    while !r.is_empty() {
        r.pop();
        let cand: String = r.iter().collect::<String>() + "…";
        if measure(&cand) <= max_width {
            return cand;
        }
    }
    "…".to_string()
}

/// Duración `m:ss`.
pub fn format_duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Color determinista de avatar a partir del nombre.
pub fn avatar_color(name: &str) -> Rgba<u8> {
    const PALETTE: [Rgba<u8>; 6] = [
        Rgba([0x6a, 0x71, 0x75, 0xff]),
        Rgba([0x00, 0x7a, 0x64, 0xff]),
        Rgba([0x02, 0x77, 0x8e, 0xff]),
        Rgba([0x7c, 0x5d, 0x4e, 0xff]),
        Rgba([0x5e, 0x4e, 0x7c, 0xff]),
        Rgba([0x4e, 0x7c, 0x5e, 0xff]),
    ];
    let mut h: u32 = 2166136261;
    for r in name.chars() {
        h ^= r as u32;
        h = h.wrapping_mul(16777619);
    }
    PALETTE[h as usize % PALETTE.len()]
}

/// Inicial del avatar (mayúscula) o `~`.
pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "~".to_string())
}

/// Limpia un nombre de contacto para mostrarlo.
pub fn clean_name(name: &str, phone: &str) -> String {
    let name = name.trim();
    if name.is_empty()
        || name == "~"
        || name == "Usuario Oculto"
        || name.starts_with('~')
        || name == phone
    {
        return "~".to_string();
    }
    name.to_string()
}

// ─── Dibujo ───────────────────────────────────────────────────────────────

/// Lado del sticker final.
pub const OCC_SIZE: u32 = 512;
/// Factor de supersampling.
pub const OCC_SCALE: i32 = 2;
/// Lado del lienzo interno.
pub const OCC_CANVAS: i32 = (OCC_SIZE as i32) * OCC_SCALE;
/// Barras de onda por defecto.
pub const OCC_WAVE_BARS: usize = 32;

const BUBBLE: Rgba<u8> = Rgba([0x1f, 0x2c, 0x34, 0xff]);
const QUOTE: Rgba<u8> = Rgba([0x18, 0x22, 0x29, 0xff]);
const TEXT: Rgba<u8> = Rgba([0xe9, 0xed, 0xef, 0xff]);
const MUTED: Rgba<u8> = Rgba([0x86, 0x96, 0xa0, 0xff]);
const PENDING: Rgba<u8> = Rgba([0x59, 0x6a, 0x73, 0xff]);
const PLAYED: Rgba<u8> = Rgba([0xe9, 0xed, 0xef, 0xff]);
const DOT: Rgba<u8> = Rgba([0x53, 0xbd, 0xeb, 0xff]);

fn pon(img: &mut RgbaImage, x: i32, y: i32, c: Rgba<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, c);
    }
}

#[allow(dead_code)] // primitiva completa del original
fn fill_rect(dst: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, c: Rgba<u8>) {
    for py in y..y + h {
        for px in x..x + w {
            pon(dst, px, py, c);
        }
    }
}

fn inside_round_rect(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    if px < x || py < y || px >= x + w || py >= y + h {
        return false;
    }
    if r <= 0 {
        return true;
    }
    let r = r.min(w / 2).min(h / 2);
    let (mut cx, mut cy) = (x + r, y + r);
    if px < cx && py < cy {
        return (px - cx).pow(2) + (py - cy).pow(2) <= r * r;
    }
    if px >= x + w - r && py < cy {
        cx = x + w - r;
        return (px - cx).pow(2) + (py - cy).pow(2) <= r * r;
    }
    if px < cx && py >= y + h - r {
        cy = y + h - r;
        return (px - cx).pow(2) + (py - cy).pow(2) <= r * r;
    }
    if px >= x + w - r && py >= y + h - r {
        cx = x + w - r;
        cy = y + h - r;
        return (px - cx).pow(2) + (py - cy).pow(2) <= r * r;
    }
    true
}

fn round_rect(dst: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, r: i32, c: Rgba<u8>) {
    if w <= 0 || h <= 0 {
        return;
    }
    for py in y..y + h {
        for px in x..x + w {
            if inside_round_rect(px, py, x, y, w, h, r) {
                pon(dst, px, py, c);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)] // primitiva de dibujo 1:1
#[allow(dead_code)] // primitiva completa del original
fn round_rect_stroke(
    dst: &mut RgbaImage,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    r: i32,
    t: i32,
    c: Rgba<u8>,
) {
    if w <= 0 || h <= 0 || t <= 0 {
        return;
    }
    let ir = (r - t).max(0);
    for py in y..y + h {
        for px in x..x + w {
            if inside_round_rect(px, py, x, y, w, h, r)
                && !inside_round_rect(px, py, x + t, y + t, w - 2 * t, h - 2 * t, ir)
            {
                pon(dst, px, py, c);
            }
        }
    }
}

fn circle(dst: &mut RgbaImage, cx: i32, cy: i32, r: i32, c: Rgba<u8>) {
    if r <= 0 {
        return;
    }
    for py in cy - r..=cy + r {
        for px in cx - r..=cx + r {
            let (dx, dy) = (px - cx, py - cy);
            if dx * dx + dy * dy <= r * r {
                pon(dst, px, py, c);
            }
        }
    }
}

#[allow(dead_code)] // primitiva completa del original
fn circle_stroke(dst: &mut RgbaImage, cx: i32, cy: i32, r: i32, t: i32, c: Rgba<u8>) {
    if r <= 0 || t <= 0 {
        return;
    }
    let inner = (r - t).max(0);
    for py in cy - r..=cy + r {
        for px in cx - r..=cx + r {
            let (dx, dy) = (px - cx, py - cy);
            let d = dx * dx + dy * dy;
            if d <= r * r && d >= inner * inner {
                pon(dst, px, py, c);
            }
        }
    }
}

fn angle_in(ang: f64, start: f64, end: f64) -> bool {
    (-2..=2).any(|k| {
        let a = ang + 2.0 * std::f64::consts::PI * k as f64;
        a >= start && a <= end
    })
}

#[allow(dead_code)] // primitiva completa del original
#[allow(clippy::too_many_arguments)] // primitiva de dibujo 1:1
fn arc(dst: &mut RgbaImage, cx: i32, cy: i32, r: i32, t: i32, start: f64, end: f64, c: Rgba<u8>) {
    if r <= 0 || t <= 0 {
        return;
    }
    let inner = (r - t).max(0);
    for py in cy - r..=cy + r {
        for px in cx - r..=cx + r {
            let (dx, dy) = (px - cx, py - cy);
            let d = dx * dx + dy * dy;
            if d < inner * inner || d > r * r {
                continue;
            }
            let ang = (dy as f64).atan2(dx as f64);
            if angle_in(ang, start, end) {
                pon(dst, px, py, c);
            }
        }
    }
}

#[allow(dead_code)] // primitiva completa del original
fn line_thick(dst: &mut RgbaImage, x1: i32, y1: i32, x2: i32, y2: i32, t: i32, c: Rgba<u8>) {
    let t = t.max(1);
    let steps = ((x2 - x1).abs()).max((y2 - y1).abs()).max(1);
    let rad = (t / 2).max(1);
    for i in 0..=steps {
        let f = i as f64 / steps as f64;
        let x = (x1 as f64 + (x2 - x1) as f64 * f).round() as i32;
        let y = (y1 as f64 + (y2 - y1) as f64 * f).round() as i32;
        circle(dst, x, y, rad, c);
    }
}

#[allow(clippy::too_many_arguments)] // primitiva de dibujo 1:1
fn triangle(
    dst: &mut RgbaImage,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    x3: i32,
    y3: i32,
    c: Rgba<u8>,
) {
    let min_x = x1.min(x2).min(x3);
    let max_x = x1.max(x2).max(x3);
    let min_y = y1.min(y2).min(y3);
    let max_y = y1.max(y2).max(y3);
    let den = ((y2 - y3) * (x1 - x3) + (x3 - x2) * (y1 - y3)) as f64;
    if den == 0.0 {
        return;
    }
    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let a = ((y2 - y3) * (px - x3) + (x3 - x2) * (py - y3)) as f64 / den;
            let b = ((y3 - y1) * (px - x3) + (x1 - x3) * (py - y3)) as f64 / den;
            let cc = 1.0 - a - b;
            if a >= -0.001 && b >= -0.001 && cc >= -0.001 {
                pon(dst, px, py, c);
            }
        }
    }
}

// ─── Render de la burbuja ─────────────────────────────────────────────────

/// Modelo de la burbuja OCC.
#[derive(Debug, Clone, Default)]
pub struct OccModel {
    /// Nombre.
    pub name: String,
    /// Avatar (bytes de imagen).
    pub avatar: Vec<u8>,
    /// Texto.
    pub text: String,
    /// Hora.
    pub time: String,
    /// Nombre citado.
    pub quoted_name: String,
    /// Texto citado.
    pub quoted_text: String,
    /// Es audio.
    pub audio: bool,
    /// Duración (s).
    pub duration: i32,
    /// Onda.
    pub wave: Vec<f64>,
}

struct Bubble {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pad_x: i32,
    pad_top: i32,
    pad_bottom: i32,
    name_size: i32,
    name_h: i32,
    text_size: i32,
    text_line_h: i32,
    text_lines: Vec<OccLine>,
    quote_h: i32,
    quote_lines: Vec<OccLine>,
    quote_name_h: i32,
    quote_line_h: i32,
    time_size: i32,
    #[allow(dead_code)]
    time_h: i32,
    avatar_r: i32,
    avatar_cx: i32,
    avatar_cy: i32,
}

const NAME_PALETTE: [Rgba<u8>; 7] = [
    Rgba([0x53, 0xbd, 0xeb, 0xff]),
    Rgba([0x25, 0xd3, 0x66, 0xff]),
    Rgba([0xff, 0xa5, 0x00, 0xff]),
    Rgba([0xff, 0x7e, 0xb3, 0xff]),
    Rgba([0xb3, 0x88, 0xff, 0xff]),
    Rgba([0xff, 0xd1, 0x66, 0xff]),
    Rgba([0x7e, 0xd3, 0x7e, 0xff]),
];

/// Color determinista del nombre.
pub fn name_color(name: &str) -> Rgba<u8> {
    let mut h: u32 = 2166136261;
    for r in name.chars() {
        h ^= r as u32;
        h = h.wrapping_mul(16777619);
    }
    NAME_PALETTE[h as usize % NAME_PALETTE.len()]
}

/// Onda de respaldo determinista.
pub fn fallback_wave(data: &[u8], bars: usize) -> Vec<f64> {
    if bars == 0 {
        return Vec::new();
    }
    let mut seed: u32 = 2166136261;
    for b in data {
        seed ^= *b as u32;
        seed = seed.wrapping_mul(16777619);
    }
    let mut out = vec![0.0; bars];
    let mut state = seed;
    for (i, item) in out.iter_mut().enumerate() {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *item = 0.15 + 0.85 * (i as f64 * 0.55 + (state % 97) as f64 / 97.0).sin().abs();
    }
    out
}

/// Renderizador de burbujas OCC.
pub struct OccRenderer {
    cita: crate::cita::Cita,
}

impl OccRenderer {
    /// Crea el renderizador con la fuente embebida.
    pub fn new() -> Self {
        Self {
            cita: crate::cita::Cita::new(),
        }
    }

    fn medir(&self, text: &str, size: i32) -> i32 {
        self.cita.medir_mixto(text, size as f32)
    }

    fn dibujar(
        &self,
        dst: &mut RgbaImage,
        text: &str,
        x: i32,
        baseline: i32,
        size: i32,
        c: Rgba<u8>,
    ) {
        self.cita
            .dibujar_mixto(dst, text, x, baseline, size as f32, c, true);
    }

    fn layout_quote(&self, m: &OccModel, max_w: i32) -> (Vec<OccLine>, i32, i32, i32) {
        if m.quoted_text.trim().is_empty() {
            return (Vec::new(), 0, 0, 0);
        }
        let line_size = 32;
        let name_h = 44;
        let line_h = 42;
        let pad = 16;
        let bar = 8;
        let inner_w = (max_w - bar - pad * 2).max(80);
        let mut lines = wrap_text(&|t| self.medir(t, line_size), &m.quoted_text, inner_w);
        if lines.len() > 3 {
            lines.truncate(3);
            let last = lines.len() - 1;
            lines[last].text = ellipsize(
                &|t| self.medir(t, line_size),
                &format!("{}…", lines[last].text),
                inner_w,
            );
            lines[last].width = self.medir(&lines[last].text, line_size);
        }
        let total = pad * 2 + name_h + lines.len() as i32 * line_h;
        (lines, name_h, line_h, total)
    }

    fn layout_text_fit(&self, text: &str, max_w: i32, max_h: i32) -> (i32, i32, Vec<OccLine>) {
        let text = if text.trim().is_empty() { " " } else { text };
        let mut size = 44;
        while size >= 30 {
            let lines = wrap_text(&|t| self.medir(t, size), text, max_w);
            let line_h = (size as f64 * 1.32).round() as i32;
            if lines.len() as i32 * line_h <= max_h {
                return (size, line_h, lines);
            }
            size -= 2;
        }
        let size = 30;
        let mut lines = wrap_text(&|t| self.medir(t, size), text, max_w);
        let line_h = (size as f64 * 1.32).round() as i32;
        let max_lines = (max_h / line_h).max(1) as usize;
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            let last = lines.len() - 1;
            lines[last].text = ellipsize(
                &|t| self.medir(t, size),
                &format!("{}…", lines[last].text),
                max_w,
            );
            lines[last].width = self.medir(&lines[last].text, size);
        }
        (size, line_h, lines)
    }

    fn layout_bubble(&self, m: &OccModel) -> Bubble {
        let s = OCC_SCALE;
        let av_d = 64 * s;
        let margin = 8 * s;
        let bubble_x = margin + av_d + 8 * s;
        let bubble_w = OCC_CANVAS - bubble_x - margin;
        let (pad_x, pad_top, pad_bottom) = (12 * s, 10 * s, 8 * s);
        let (name_size, name_h) = (20 * s, 26 * s);
        let (time_size, time_h) = (13 * s, 18 * s);
        let text_max_w = bubble_w - 2 * pad_x;

        let (quote_lines, quote_name_h, quote_line_h, quote_h) = self.layout_quote(m, text_max_w);
        let gap_quote = if quote_h > 0 { 8 * s } else { 0 };

        let mut lay = Bubble {
            x: bubble_x,
            y: 0,
            w: bubble_w,
            h: 0,
            pad_x,
            pad_top,
            pad_bottom,
            name_size,
            name_h,
            text_size: 0,
            text_line_h: 0,
            text_lines: Vec::new(),
            quote_h,
            quote_lines,
            quote_name_h,
            quote_line_h,
            time_size,
            time_h,
            avatar_r: av_d / 2,
            avatar_cx: margin + av_d / 2,
            avatar_cy: 0,
        };

        if m.audio {
            let player_h = 78 * s;
            lay.h = pad_top + name_h + quote_h + gap_quote + player_h + pad_bottom;
            return lay;
        }

        let fixed_h = pad_top + name_h + quote_h + gap_quote + time_h + pad_bottom;
        let max_text_h = OCC_CANVAS - 16 * s - fixed_h;
        let (text_size, text_line_h, text_lines) =
            self.layout_text_fit(&m.text, text_max_w, max_text_h);
        lay.text_size = text_size;
        lay.text_line_h = text_line_h;
        lay.text_lines = text_lines;
        lay.h = fixed_h + lay.text_lines.len() as i32 * lay.text_line_h;
        lay
    }

    /// Dibuja la burbuja completa en el lienzo.
    pub fn draw_sticker(&self, dst: &mut RgbaImage, m: &OccModel, progress: f64) {
        let s = OCC_SCALE;
        let mut lay = self.layout_bubble(m);
        let mut y = (OCC_CANVAS - lay.h) / 2;
        if y < 8 * s {
            y = 8 * s;
        }
        if y + lay.h > OCC_CANVAS - 8 * s {
            y = OCC_CANVAS - 8 * s - lay.h;
        }
        lay.y = y;
        lay.avatar_cy = y + lay.avatar_r;

        self.draw_avatar(dst, m, lay.avatar_cx, lay.avatar_cy, lay.avatar_r);
        triangle(
            dst,
            lay.x + 8,
            lay.y + 2,
            lay.x - 2,
            lay.y - 12 * s,
            lay.x + 12 * s + 6,
            lay.y + 2,
            BUBBLE,
        );
        round_rect(dst, lay.x, lay.y, lay.w, lay.h, 14 * s, BUBBLE);
        self.draw_content(dst, m, &lay, progress);
    }

    fn draw_content(&self, dst: &mut RgbaImage, m: &OccModel, lay: &Bubble, progress: f64) {
        let s = OCC_SCALE;
        let x = lay.x + lay.pad_x;
        let y = lay.y + lay.pad_top;
        let mut name = m.name.clone();
        if name.is_empty() {
            name = "~".into();
        }
        name = ellipsize(
            &|t| self.medir(t, lay.name_size),
            &name,
            lay.w - 2 * lay.pad_x,
        );
        self.dibujar(dst, &name, x, y + 18 * s, lay.name_size, name_color(&name));
        let mut cursor_y = y + lay.name_h;

        if lay.quote_h > 0 {
            let (q_pad, bar) = (8 * s, 4 * s);
            let (q_x, q_y) = (x, cursor_y);
            let q_w = lay.w - 2 * lay.pad_x;
            round_rect(dst, q_x, q_y, q_w, lay.quote_h, 8 * s, QUOTE);
            round_rect(
                dst,
                q_x + 6 * s,
                q_y + 6 * s,
                bar,
                lay.quote_h - 12 * s,
                2 * s,
                name_color(&m.quoted_name),
            );
            let mut q_name = m.quoted_name.clone();
            if q_name.is_empty() {
                q_name = "~".into();
            }
            q_name = ellipsize(&|t| self.medir(t, 32), &q_name, q_w - 24 * s);
            self.dibujar(
                dst,
                &q_name,
                q_x + 16 * s,
                q_y + q_pad + 15 * s,
                16 * s,
                name_color(&q_name),
            );
            for (i, line) in lay.quote_lines.iter().enumerate() {
                let base = q_y + q_pad + lay.quote_name_h + i as i32 * lay.quote_line_h + 14 * s;
                self.dibujar(dst, &line.text, q_x + 16 * s, base, 16 * s, MUTED);
            }
            cursor_y += lay.quote_h + 8 * s;
        }

        if m.audio {
            self.draw_audio_player(dst, m, lay, cursor_y, progress);
            return;
        }
        for (i, line) in lay.text_lines.iter().enumerate() {
            let base = cursor_y
                + ((lay.text_size as f64) * 0.95).round() as i32
                + i as i32 * lay.text_line_h;
            self.dibujar(dst, &line.text, x, base, lay.text_size, TEXT);
        }
        let tw = self.medir(&m.time, lay.time_size);
        let tx = lay.x + lay.w - lay.pad_x - tw;
        let ty = lay.y + lay.h - lay.pad_bottom - 2 * s;
        self.dibujar(dst, &m.time, tx, ty, lay.time_size, MUTED);
    }

    fn draw_audio_player(
        &self,
        dst: &mut RgbaImage,
        m: &OccModel,
        lay: &Bubble,
        top: i32,
        progress: f64,
    ) {
        let s = OCC_SCALE;
        let progress = progress.clamp(0.0, 1.0);
        let inner_x = lay.x + lay.pad_x;
        let inner_w = lay.w - 2 * lay.pad_x;
        let player_h = lay.h - (top - lay.y) - lay.pad_bottom;
        let wave_top = top + 8 * s;
        let wave_bottom = top + player_h - 24 * s;
        let wave_cy = (wave_top + wave_bottom) / 2;
        let pause_cx = inner_x + 20 * s;
        let (bar_w, bar_h) = (5 * s, 22 * s);
        round_rect(
            dst,
            pause_cx - bar_w - 3 * s,
            wave_cy - bar_h / 2,
            bar_w,
            bar_h,
            2 * s,
            PLAYED,
        );
        round_rect(
            dst,
            pause_cx + 3 * s,
            wave_cy - bar_h / 2,
            bar_w,
            bar_h,
            2 * s,
            PLAYED,
        );

        let bars = if m.wave.is_empty() {
            OCC_WAVE_BARS
        } else {
            m.wave.len()
        };
        let wave = if m.wave.is_empty() {
            fallback_wave(m.time.as_bytes(), bars)
        } else {
            m.wave.clone()
        };
        let pill_w = 44 * s;
        let wave_x = pause_cx + 26 * s;
        let mut wave_w = inner_x + inner_w - pill_w - 10 * s - wave_x;
        if wave_w < 60 * s {
            wave_w = 60 * s;
        }
        let bw = 3 * s;
        let mut gap = s;
        if bars > 1 {
            gap = (wave_w - bars as i32 * bw) / (bars as i32 - 1);
        }
        if gap < s {
            gap = s;
        }
        let wave_h = wave_bottom - wave_top;
        for (i, amp) in wave.iter().take(bars).enumerate() {
            let amp = amp.clamp(0.0, 1.0);
            let h = 6 * s + (amp * (wave_h - 6 * s) as f64) as i32;
            let c = if (i as f64) < progress * bars as f64 {
                PLAYED
            } else {
                PENDING
            };
            round_rect(
                dst,
                wave_x + i as i32 * (bw + gap),
                wave_cy - h / 2,
                bw,
                h,
                bw / 2,
                c,
            );
        }
        let dot_x = wave_x + (progress * wave_w as f64) as i32;
        circle(dst, dot_x, wave_cy, 5 * s, DOT);

        let mut elapsed = (progress * m.duration as f64).round() as i32;
        elapsed = elapsed.clamp(0, m.duration);
        self.dibujar(
            dst,
            &format_duration(elapsed as i64),
            inner_x,
            top + player_h - 6 * s,
            13 * s,
            MUTED,
        );
        let pill_x = inner_x + inner_w - pill_w;
        let pill_y = wave_cy - 12 * s;
        round_rect(dst, pill_x, pill_y, pill_w, 24 * s, 12 * s, QUOTE);
        let pw = self.medir("1×", 12 * s);
        self.dibujar(
            dst,
            "1×",
            pill_x + (pill_w - pw) / 2,
            pill_y + 16 * s,
            12 * s,
            MUTED,
        );
    }

    fn draw_avatar(&self, dst: &mut RgbaImage, m: &OccModel, cx: i32, cy: i32, radius: i32) {
        if !m.avatar.is_empty() {
            if let Ok(img) = image::load_from_memory(&m.avatar) {
                let d = (radius * 2) as u32;
                let fill = fill_center(&img.to_rgba8(), d, d);
                let fill = circle_alpha(fill);
                blit(&mut *dst, &fill, cx - radius, cy - radius);
                return;
            }
        }
        circle(dst, cx, cy, radius, avatar_color(&m.name));
        let inicial = initial(&m.name);
        let size = (radius as f64 * 0.95) as i32;
        let w = self.medir(&inicial, size);
        self.dibujar(
            dst,
            &inicial,
            cx - w / 2,
            cy + size / 3,
            size,
            Rgba([255, 255, 255, 255]),
        );
    }

    /// Renderiza el sticker estático (512x512 PNG).
    pub fn render(&self, m: &OccModel) -> Vec<u8> {
        let mut canvas = RgbaImage::new(OCC_CANVAS as u32, OCC_CANVAS as u32);
        self.draw_sticker(&mut canvas, m, -1.0);
        let final_img = image::imageops::resize(
            &canvas,
            OCC_SIZE,
            OCC_SIZE,
            image::imageops::FilterType::Lanczos3,
        );
        png(&final_img)
    }

    /// Renderiza los frames del sticker animado.
    pub fn render_frames(&self, m: &OccModel, fps: i32) -> Vec<Vec<u8>> {
        let fps = fps.max(1);
        let total = (m.duration * fps).max(1);
        let mut out = Vec::with_capacity(total as usize);
        for i in 0..total {
            let mut canvas = RgbaImage::new(OCC_CANVAS as u32, OCC_CANVAS as u32);
            let progress = if total > 1 {
                i as f64 / (total - 1) as f64
            } else {
                1.0
            };
            self.draw_sticker(&mut canvas, m, progress);
            let final_img = image::imageops::resize(
                &canvas,
                OCC_SIZE,
                OCC_SIZE,
                image::imageops::FilterType::Lanczos3,
            );
            out.push(png(&final_img));
        }
        out
    }
}

impl Default for OccRenderer {
    fn default() -> Self {
        Self::new()
    }
}

fn circle_alpha(mut img: RgbaImage) -> RgbaImage {
    let d = img.width();
    let r = d as f64 / 2.0;
    for y in 0..d {
        for x in 0..d {
            let dx = x as f64 + 0.5 - r;
            let dy = y as f64 + 0.5 - r;
            let dist = dx.hypot(dy);
            let a = if dist >= r {
                0.0
            } else if dist > r - 1.0 {
                (r - dist).max(0.0)
            } else {
                1.0
            };
            let mut px = *img.get_pixel(x, y);
            px[3] = (px[3] as f64 * a) as u8;
            img.put_pixel(x, y, px);
        }
    }
    img
}

fn fill_center(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let side = src.width().min(src.height());
    let x = (src.width() - side) / 2;
    let y = (src.height() - side) / 2;
    let cropped = image::imageops::crop_imm(src, x, y, side, side).to_image();
    image::imageops::resize(&cropped, w, h, image::imageops::FilterType::Lanczos3)
}

fn blit(dst: &mut RgbaImage, src: &RgbaImage, x: i32, y: i32) {
    for sy in 0..src.height() as i32 {
        for sx in 0..src.width() as i32 {
            let (tx, ty) = (x + sx, y + sy);
            if tx < 0 || ty < 0 || tx >= dst.width() as i32 || ty >= dst.height() as i32 {
                continue;
            }
            let src_px = *src.get_pixel(sx as u32, sy as u32);
            if src_px[3] == 0 {
                continue;
            }
            let dst_px = *dst.get_pixel(tx as u32, ty as u32);
            let a = src_px[3] as f32 / 255.0;
            let mut out = [0u8; 4];
            for i in 0..4 {
                out[i] = (src_px[i] as f32 * a + dst_px[i] as f32 * (1.0 - a)) as u8;
            }
            dst.put_pixel(tx as u32, ty as u32, Rgba(out));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(text: &str) -> i32 {
        // Cada carácter mide 10 px.
        text.chars().count() as i32 * 10
    }

    fn renderer() -> OccRenderer {
        OccRenderer::new()
    }

    fn wave_constante() -> Vec<f64> {
        vec![0.5; OCC_WAVE_BARS]
    }

    #[test]
    fn render_texto_png_transparente_en_esquinas() {
        let data = renderer().render(&OccModel {
            name: "Contacto".into(),
            text: "Hola mundo".into(),
            time: "13:20".into(),
            ..Default::default()
        });
        let img = image::load_from_memory(&data).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (OCC_SIZE, OCC_SIZE));
        for (x, y) in [(0, 0), (OCC_SIZE - 1, OCC_SIZE - 1)] {
            assert_eq!(
                img.get_pixel(x, y)[3],
                0,
                "esquina ({x},{y}) debe ser transparente"
            );
        }
        assert_eq!(
            img.get_pixel(OCC_SIZE / 2, 4)[3],
            0,
            "no debe haber header arriba"
        );
        assert_eq!(
            img.get_pixel(OCC_SIZE / 2, OCC_SIZE - 5)[3],
            0,
            "no debe haber barra abajo"
        );
    }

    #[test]
    fn render_audio_png() {
        let data = renderer().render(&OccModel {
            name: "Contacto".into(),
            audio: true,
            time: "13:20".into(),
            duration: 12,
            wave: wave_constante(),
            ..Default::default()
        });
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!(img.width(), OCC_SIZE);
    }

    #[test]
    fn render_audio_sin_onda_usa_fallback() {
        // Sin onda se sintetiza una a partir del reloj: no debe fallar.
        let data = renderer().render(&OccModel {
            name: "Contacto".into(),
            audio: true,
            time: "13:20".into(),
            duration: 3,
            ..Default::default()
        });
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!(img.width(), OCC_SIZE);
    }

    #[test]
    fn layout_recorta_cita_y_texto_largo() {
        let r = renderer();
        let m = OccModel {
            name: "Contacto".into(),
            text: "palabra ".repeat(300),
            quoted_text: "linea ".repeat(200),
            quoted_name: "Ana".into(),
            time: "13:20".into(),
            ..Default::default()
        };
        let lay = r.layout_bubble(&m);
        assert!(lay.quote_lines.len() <= 3, "{}", lay.quote_lines.len());
        assert!(
            lay.quote_lines.last().unwrap().text.ends_with('…'),
            "{:?}",
            lay.quote_lines.last()
        );
        assert!(!lay.text_lines.is_empty());
        assert!(!r.render(&m).is_empty());
    }

    fn dot_x_position(data: &[u8]) -> i32 {
        let img = image::load_from_memory(data).unwrap().to_rgba8();
        let mut sum = 0i64;
        let mut n = 0i64;
        for (x, _y, pixel) in img.enumerate_pixels() {
            let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
            if b > 200 && g > 150 && r < 120 && b > r + 80 {
                sum += x as i64;
                n += 1;
            }
        }
        assert!(n > 0, "no se encontró el punto azul");
        (sum / n) as i32
    }

    #[test]
    fn frames_dot_avanza() {
        let frames = renderer().render_frames(
            &OccModel {
                name: "Félix".into(),
                audio: true,
                time: "13:20".into(),
                duration: 2,
                wave: wave_constante(),
                ..Default::default()
            },
            4,
        );
        assert!(frames.len() >= 2, "frames={}", frames.len());
        let first = dot_x_position(&frames[0]);
        let last = dot_x_position(&frames[frames.len() - 1]);
        assert!(
            last > first,
            "el punto no avanzó: first={first} last={last}"
        );
    }

    #[test]
    fn layout_cabe_en_el_lienzo() {
        // Invariante: la burbuja nunca supera el lienzo, así que los topes de
        // `y` en draw_sticker (líneas 607/610) son defensas inalcanzables.
        let r = renderer();
        let extremos = [
            OccModel {
                text: "x ".repeat(5000),
                quoted_text: "q ".repeat(2000),
                quoted_name: "N".into(),
                ..Default::default()
            },
            OccModel {
                audio: true,
                duration: 600,
                wave: vec![1.0; 400],
                text: "y".repeat(5000),
                ..Default::default()
            },
            OccModel {
                text: "z".repeat(5000),
                name: "A".repeat(500),
                ..Default::default()
            },
        ];
        for m in extremos {
            let lay = r.layout_bubble(&m);
            assert!(lay.h <= OCC_CANVAS - 16, "h={} no cabe en el lienzo", lay.h);
        }
    }

    #[test]
    fn draw_sticker_bordes() {
        let mut canvas = RgbaImage::new(OCC_CANVAS as u32, OCC_CANVAS as u32);
        // Triángulo degenerado (área cero): no dibuja.
        triangle(&mut canvas, 0, 0, 5, 5, 10, 10, Rgba([1, 1, 1, 255]));
        // Blit fuera de límites: se recorta.
        let src = RgbaImage::from_pixel(4, 4, Rgba([255, 255, 255, 255]));
        blit(&mut canvas, &src, -2, -2);
        // Onda de respaldo sin barras.
        assert!(fallback_wave(b"x", 0).is_empty());

        let r = renderer();
        // Texto enorme: la burbuja se recorta arriba y abajo.
        let m = OccModel {
            name: "Ana".into(),
            text: "palabra ".repeat(2000),
            ..Default::default()
        };
        assert!(!r.render(&m).is_empty());

        // Cita sin nombre: se dibuja "~".
        let m = OccModel {
            name: "Ana".into(),
            quoted_text: "algo".into(),
            quoted_name: String::new(),
            ..Default::default()
        };
        assert!(!r.render(&m).is_empty());

        // Audio con muchísimas barras: el hueco se recorta al mínimo.
        let m = OccModel {
            name: "Ana".into(),
            audio: true,
            duration: 1,
            wave: vec![0.5; 500],
            ..Default::default()
        };
        assert!(!r.render(&m).is_empty());
    }

    #[test]
    fn render_con_avatar_y_frames_minimos() {
        // Avatar real y opaco: cubre fill_center, circle_alpha y blit de verdad.
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([200, 30, 30, 255]));
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(63, 63, Rgba([0, 255, 0, 255]));
        let mut avatar = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut avatar),
                image::ImageFormat::Png,
            )
            .unwrap();
        let data = renderer().render(&OccModel {
            name: "Ana".into(),
            text: "hola".into(),
            avatar,
            ..Default::default()
        });
        assert!(!data.is_empty());

        // Duración 0: un único frame con progreso 1.0.
        let frames = renderer().render_frames(
            &OccModel {
                audio: true,
                duration: 0,
                wave: wave_constante(),
                ..Default::default()
            },
            4,
        );
        assert_eq!(frames.len(), 1);

        let _ = OccRenderer::default().render(&OccModel::default());
    }

    #[test]
    fn avatar_fallback_opaco() {
        let renderer = renderer();
        let mut dst = RgbaImage::new(OCC_CANVAS as u32, OCC_CANVAS as u32);
        renderer.draw_avatar(&mut dst, &OccModel::default(), 64, 64, 64);
        assert_ne!(
            dst.get_pixel(64, 64)[3],
            0,
            "el avatar de respaldo debe ser opaco"
        );
        assert_eq!(initial("Félix"), "F");
    }

    #[test]
    fn wrap_respeta_ancho_y_parrafos() {
        let lines = wrap_text(&measure, "hola mundo cruel\n\nsegunda", 100);
        assert_eq!(lines[0].text, "hola mundo");
        assert_eq!(lines[0].width, 100);
        assert_eq!(lines[1].text, "cruel");
        assert_eq!(lines[2], OccLine::default());
        assert_eq!(lines[3].text, "segunda");
    }

    #[test]
    fn wrap_y_break_vacios() {
        assert_eq!(wrap_text(&measure, "", 10), vec![OccLine::default()]);
        assert_eq!(break_long_word(&measure, "", 10), vec![String::new()]);
    }

    #[test]
    fn wrap_parte_palabras_largas() {
        let lines = wrap_text(&measure, "aaaaaaaaaaaa bb", 50);
        assert_eq!(lines[0].text, "aaaaa");
        assert_eq!(lines[1].text, "aaaaa");
        assert_eq!(lines[2].text, "aa bb");
    }

    #[test]
    fn ellipsize_recorta() {
        assert_eq!(ellipsize(&measure, "corto", 100), "corto");
        assert_eq!(ellipsize(&measure, "hola mundo", 50), "hola…");
        assert_eq!(ellipsize(&measure, "x", 0), "…");
    }

    #[test]
    fn duracion_formato() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(65), "1:05");
        assert_eq!(format_duration(-3), "0:00");
    }

    #[test]
    fn avatar_color_determinista() {
        assert_eq!(avatar_color("Ana"), avatar_color("Ana"));
        assert_ne!(avatar_color("Ana"), avatar_color("Luis"));
    }

    #[test]
    fn inicial_y_nombre() {
        assert_eq!(initial("ana"), "A");
        assert_eq!(initial("  "), "~");
        assert_eq!(clean_name("", "584"), "~");
        assert_eq!(clean_name("~Luis", "584"), "~");
        assert_eq!(clean_name("584", "584"), "~");
        assert_eq!(clean_name("Luis", "584"), "Luis");
    }
}

// ─── Addon `.occ` ─────────────────────────────────────────────────────────

use std::sync::Arc;

use chrono::{DateTime, Local};
use whatsbot_core::{Addon, Context, CoreError, Jid, Message, Result};

use crate::sa::{Kind, classify, unwrap_message};

type EncodeFn = Arc<dyn Fn(&[u8]) -> Result<Vec<u8>> + Send + Sync>;
type EncodeAnimFn = Arc<dyn Fn(&[Vec<u8>], i32) -> Result<Vec<u8>> + Send + Sync>;
type ExifFn = Arc<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>;
type DownloadFn = Arc<dyn Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync>;
type PrepareAudioFn =
    Arc<dyn Fn(&Context, &[u8], f64, f64, f64) -> Result<(Vec<u8>, u32)> + Send + Sync>;
type DecodeWaveFn = Arc<dyn Fn(&[u8], usize) -> Vec<f64> + Send + Sync>;
type FramesFn = Arc<dyn Fn(&OccModel, i32) -> Vec<Vec<u8>> + Send + Sync>;
type IdentityFn = Arc<
    dyn Fn(&Context, Option<&Message>, &str) -> (String, Vec<u8>, String, String) + Send + Sync,
>;
type NowFn = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;

const OCC_AUDIO_FPS: i32 = 10;
const OCC_STATIC_MAX_AUDIO: f64 = 10.0;

/// Addon `.occ` / `.ocurrencia`.
pub struct Occ {
    renderer: OccRenderer,
    encode: EncodeFn,
    encode_animated: EncodeAnimFn,
    apply_exif: ExifFn,
    download: DownloadFn,
    prepare_audio: PrepareAudioFn,
    decode_wave: DecodeWaveFn,
    render_frames: FramesFn,
    identity: IdentityFn,
    now: NowFn,
}

/// Directorio temporal único para el codificador.
fn temp_dir_occ(prefijo: &str) -> std::path::PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("{prefijo}_{stamp}"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Codifica el PNG del render a WebP estático con ffmpeg.
fn encode_webp_real(png: &[u8]) -> Result<Vec<u8>> {
    let dir = temp_dir_occ("occ_webp");
    let input = dir.join("in.png");
    let output = dir.join("occ.webp");
    let resultado = std::fs::write(&input, png)
        .map_err(CoreError::from)
        .and_then(|()| {
            crate::sa::encode_static_with(
                &input,
                &output,
                "scale=512:512",
                "",
                false,
                crate::sa::STATIC_LIMIT,
                &dir,
                Arc::new(crate::sa::ffmpeg_run),
            )
        });
    let _ = std::fs::remove_dir_all(&dir);
    resultado
}

/// Codifica los frames PNG a WebP animado ajustando la calidad al límite.
fn encode_animated_real(frames: &[Vec<u8>], fps: i32) -> Result<Vec<u8>> {
    let dir = temp_dir_occ("occ_anim");
    let frames_dir = dir.join("frames");
    std::fs::create_dir_all(&frames_dir).map_err(CoreError::from)?;
    for (i, frame) in frames.iter().enumerate() {
        std::fs::write(frames_dir.join(format!("frame_{:04}.png", i + 1)), frame)
            .map_err(CoreError::from)?;
    }
    let pattern = frames_dir.join("frame_%04d.png");
    let output = dir.join("occ.webp");
    let fps = fps.max(1);
    let ruta = output.clone();
    let encode = move |q: i32| -> std::result::Result<(), CoreError> {
        let mut args = crate::sa::ffmpeg_base();
        args.extend([
            "-y".into(),
            "-framerate".into(),
            fps.to_string(),
            "-i".into(),
            pattern.to_string_lossy().to_string(),
            "-c:v".into(),
            "libwebp".into(),
            "-lossless".into(),
            "0".into(),
            "-q:v".into(),
            q.to_string(),
            "-compression_level".into(),
            "4".into(),
            "-loop".into(),
            "0".into(),
            "-an".into(),
            ruta.to_string_lossy().to_string(),
        ]);
        crate::sa::ffmpeg_run(&args)
    };
    let search = crate::sa::QualitySearch {
        output_path: output,
        budget: crate::sa::ANIMATED_LIMIT,
        start: 75,
        min: 10,
        max: 100,
        low_ratio: 0.85,
        encode: Arc::new(encode),
    };
    let resultado = search.run();
    let _ = std::fs::remove_dir_all(&dir);
    resultado
}

impl Occ {
    /// Addon con valores reales.
    pub fn new() -> Self {
        let renderer = OccRenderer::new();
        let renderer_arc = Arc::new(OccRenderer::new());
        let renderer_frames = renderer_arc.clone();
        Self {
            renderer,
            encode: Arc::new(encode_webp_real),
            encode_animated: Arc::new(encode_animated_real),
            apply_exif: Arc::new(crate::sa::apply_exif),
            download: Arc::new(|ctx: &Context, msg: &Message| ctx.download(msg)),
            prepare_audio: Arc::new(
                |_ctx: &Context, data: &[u8], source: f64, max: f64, start: f64| {
                    let dir = temp_dir_occ("occ_audio");
                    let resultado = crate::sa::prepare_audio_in_dir(
                        &dir,
                        data,
                        source,
                        max,
                        start,
                        &|_| crate::sa::ProbeInfo::default(),
                        &|input, output, start, dur| {
                            crate::sa::extract_ogg_ffmpeg(input, output, start, dur)
                        },
                    );
                    let _ = std::fs::remove_dir_all(&dir);
                    resultado
                },
            ),
            decode_wave: Arc::new(|_data: &[u8], _bars: usize| Vec::new()),
            render_frames: Arc::new(move |model: &OccModel, fps: i32| {
                renderer_frames.render_frames(model, fps)
            }),
            identity: Arc::new(identity_default),
            now: Arc::new(Local::now),
        }
    }

    /// Sustituye el codificador WebP estático (tests).
    pub fn with_encode(
        mut self,
        encode: impl Fn(&[u8]) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.encode = Arc::new(encode);
        self
    }

    /// Sustituye el codificador WebP animado (tests).
    pub fn with_encode_animated(
        mut self,
        encode: impl Fn(&[Vec<u8>], i32) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.encode_animated = Arc::new(encode);
        self
    }

    /// Sustituye la inyección de EXIF (tests).
    pub fn with_exif(mut self, apply: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static) -> Self {
        self.apply_exif = Arc::new(apply);
        self
    }

    /// Sustituye la descarga (tests).
    pub fn with_download(
        mut self,
        download: impl Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.download = Arc::new(download);
        self
    }

    /// Sustituye la preparación de audio (tests).
    pub fn with_prepare_audio(
        mut self,
        prepare: impl Fn(&Context, &[u8], f64, f64, f64) -> Result<(Vec<u8>, u32)>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.prepare_audio = Arc::new(prepare);
        self
    }

    /// Sustituye la decodificación de onda (tests).
    pub fn with_decode_wave(
        mut self,
        decode: impl Fn(&[u8], usize) -> Vec<f64> + Send + Sync + 'static,
    ) -> Self {
        self.decode_wave = Arc::new(decode);
        self
    }

    /// Sustituye el render de frames (tests).
    pub fn with_render_frames(
        mut self,
        frames: impl Fn(&OccModel, i32) -> Vec<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.render_frames = Arc::new(frames);
        self
    }

    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        tracing::error!(error = %err, "❌ [occ] Error:");
        let _ = ctx.react("❌");
        ctx.reply("❌ No pude crear el sticker OCC. Revisa el texto o audio e inténtalo de nuevo.")
    }

    fn handle_inner(&self, ctx: &Context) -> Result<()> {
        let Some(message) = &ctx.message else {
            return Ok(());
        };
        let quoted = ctx
            .quoted_message()
            .cloned()
            .map(|m| unwrap_message(&m).clone());

        let mut text = String::new();
        let mut audio_data: Vec<u8> = Vec::new();
        let mut audio_secs = 0.0;
        let mut audio_ptt = false;
        let mut is_audio = false;
        let mut target_raw = String::new();

        if let Some(quoted) = &quoted {
            target_raw = ctx
                .context_info()
                .map(|ci| ci.participant.clone())
                .unwrap_or_default();
            if target_raw.is_empty() {
                target_raw = ctx.chat_jid().to_string();
            }
            let media = classify(quoted);
            if media.kind == Kind::Audio {
                is_audio = true;
                audio_ptt = media.ptt;
                audio_secs = quoted
                    .audio
                    .as_ref()
                    .map(|a| a.seconds as f64)
                    .unwrap_or(0.0);
                audio_data = (self.download)(ctx, quoted)?;
            } else {
                text = quoted.extract_text();
                if text.is_empty() {
                    text = media_placeholder(quoted);
                }
            }
        }

        if !is_audio && text.trim().is_empty() {
            text = ctx.args.join(" ").trim().to_string();
            target_raw = ctx.sender_jid().to_string();
        }
        if !is_audio && text.trim().is_empty() {
            let _ = ctx.react("⚠️");
            return ctx.reply(&usage_text());
        }
        if is_audio && audio_data.is_empty() {
            return Self::fail(ctx, &CoreError::Message("audio citado vacío".into()));
        }

        ctx.react("⏳")?;
        let (name, avatar, quoted_name, quoted_text) =
            (self.identity)(ctx, quoted.as_ref(), &target_raw);
        let mut model = OccModel {
            name,
            avatar,
            text: clean_text(&text),
            time: (self.now)().format("%H:%M").to_string(),
            quoted_name,
            quoted_text: clean_text(&quoted_text),
            audio: is_audio,
            ..Default::default()
        };
        let _ = message;

        if is_audio {
            let (ogg, seconds) =
                match (self.prepare_audio)(ctx, &audio_data, audio_secs, OCC_STATIC_MAX_AUDIO, 0.0)
                {
                    Ok(result) => result,
                    Err(err) => {
                        return Self::fail(
                            ctx,
                            &CoreError::Message(format!("preparando audio: {err}")),
                        );
                    }
                };
            let seconds = seconds.max(1);
            model.duration = seconds as i32;
            model.wave = (self.decode_wave)(&ogg, OCC_WAVE_BARS);
            if model.wave.is_empty() {
                model.wave = fallback_wave(&ogg, OCC_WAVE_BARS);
            }
            let frames = (self.render_frames)(&model, OCC_AUDIO_FPS);
            let webp = match (self.encode_animated)(&frames, OCC_AUDIO_FPS) {
                Ok(data) => data,
                Err(err) => return Self::fail(ctx, &err),
            };
            let webp = (self.apply_exif)(&webp);
            if let Err(err) = ctx.send_audio_sticker(&webp, &ogg, seconds, true, audio_ptt, true) {
                return Self::fail(ctx, &err);
            }
            return ctx.react("✅");
        }

        let png = self.renderer.render(&model);
        let webp = match (self.encode)(&png) {
            Ok(data) => data,
            Err(err) => return Self::fail(ctx, &err),
        };
        let webp = (self.apply_exif)(&webp);
        if let Err(err) = ctx.send_sticker(&webp, false) {
            return Self::fail(ctx, &err);
        }
        ctx.react("✅")
    }
}

impl Default for Occ {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Occ {
    fn commands(&self) -> Vec<String> {
        vec!["occ".into(), "ocurrencia".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        self.handle_inner(ctx)
    }
}

/// `true` si el mensaje citado lo envió la propia cuenta.
pub fn outgoing(ctx: &Context) -> bool {
    let Some(ci) = ctx.context_info() else {
        return false;
    };
    if ci.participant.is_empty() {
        return false;
    }
    let Ok(jid) = Jid::parse(&ci.participant) else {
        return false;
    };
    ctx.transport
        .as_ref()
        .and_then(|t| t.self_jid())
        .map(|self_jid| jid.user == self_jid.user)
        .unwrap_or(false)
}

/// Texto de ayuda de `.occ`.
pub fn usage_text() -> String {
    [
        "🪄 *Sticker OCC (.occ)*",
        "• Responde a un *texto* con `.occ` para recrear una captura de WhatsApp.",
        "• Responde a un *audio* con `.occ` para crear la nota de voz con su audio.",
        "• También puedes escribir `.occ tu texto`.",
        "Modo oscuro, burbuja y onda incluidas.",
    ]
    .join("\n")
}

/// Placeholder para medios sin texto.
pub fn media_placeholder(msg: &Message) -> String {
    let msg = unwrap_message(msg);
    if msg.image.is_some() {
        return "Foto".into();
    }
    if msg.video.is_some() {
        return "Vídeo".into();
    }
    if msg.sticker.is_some() {
        return "Sticker".into();
    }
    if msg.document.is_some() {
        return "Documento".into();
    }
    if msg.location || msg.live_location {
        return "Ubicación".into();
    }
    if msg.contact.is_some() {
        return "Contacto".into();
    }
    String::new()
}

/// Normaliza y recorta el texto de la burbuja.
pub fn clean_text(s: &str) -> String {
    let s = s
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', " ");
    let s = s.trim();
    let mut chars: Vec<char> = s.chars().collect();
    if chars.len() > 1200 {
        chars.truncate(1200);
        chars.push('…');
    }
    chars.into_iter().collect()
}

fn identity_default(
    ctx: &Context,
    quoted: Option<&Message>,
    target_raw: &str,
) -> (String, Vec<u8>, String, String) {
    let target = if target_raw.is_empty() {
        ctx.chat_jid().to_string()
    } else {
        target_raw.to_string()
    };
    let (pure, name, phone) = crate::cita::resolve_user(ctx, &target);
    let name = clean_name(&name, &phone);
    let avatar = ctx
        .transport
        .as_ref()
        .and_then(|t| Jid::parse(&pure).ok().map(|jid| (t, jid)))
        .and_then(|(t, jid)| t.profile_picture(&jid).ok().flatten())
        .unwrap_or_default();

    let mut quoted_name = String::new();
    let mut quoted_text = String::new();
    if let Some(quoted) = quoted {
        if let Some(ci) = quoted.context_info() {
            if let Some(nested) = &ci.quoted_message {
                quoted_text = nested.extract_text();
                if quoted_text.is_empty() {
                    quoted_text = media_placeholder(nested);
                }
            }
            let q_raw = if ci.participant.is_empty() {
                target.clone()
            } else {
                ci.participant.clone()
            };
            let (_, q_name, q_phone) = crate::cita::resolve_user(ctx, &q_raw);
            quoted_name = clean_name(&q_name, &q_phone);
        }
    }
    (name, avatar, quoted_name, quoted_text)
}

#[cfg(test)]
mod addon_occ_tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, MediaMessage, MessageInfo, ReceivedMessage,
    };

    fn ctx_occ(c: &Arc<Capture>, quoted: Option<Message>, args: &[&str]) -> Context {
        let mut ctx = c.ctx("occ", args);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some(".occ".into()),
                    context_info: Some(ContextInfo {
                        quoted_message: quoted.map(Box::new),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    fn occ_stub() -> Occ {
        Occ::new()
            .with_encode(|_| Ok(b"RIFF0000WEBP".to_vec()))
            .with_encode_animated(|_, _| Ok(b"RIFF0000WEBP".to_vec()))
            .with_exif(|b: &[u8]| b.to_vec())
    }

    #[test]
    fn occ_commands() {
        assert_eq!(
            Occ::new().commands(),
            vec!["occ".to_string(), "ocurrencia".to_string()]
        );
    }

    #[test]
    fn occ_usage() {
        let c = Arc::new(Capture::default());
        Occ::new().handle(&ctx_occ(&c, None, &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Sticker OCC"));
    }

    #[test]
    fn occ_handle_text() {
        let stickers = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
        let registro = stickers.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(&c, Some(Message::text("Hola, ¿cómo estás?")), &[]);
        ctx.sticker_hook = Some(Arc::new(move |data: &[u8], animated: bool| {
            assert!(!animated, "el sticker debía ser estático");
            registro.lock().unwrap().push(data.to_vec());
            Ok(())
        }));
        occ_stub().handle(&ctx).unwrap();
        assert_eq!(stickers.lock().unwrap().len(), 1);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn occ_handle_args_text() {
        let stickers = Arc::new(std::sync::Mutex::new(0usize));
        let registro = stickers.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(&c, None, &["Hola", "mundo"]);
        ctx.sticker_hook = Some(Arc::new(move |_: &[u8], _: bool| {
            *registro.lock().unwrap() += 1;
            Ok(())
        }));
        occ_stub().handle(&ctx).unwrap();
        assert_eq!(*stickers.lock().unwrap(), 1);
    }

    #[test]
    fn occ_handle_audio() {
        let enviados = Arc::new(std::sync::Mutex::new(0usize));
        let registro = enviados.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(
            &c,
            Some(Message {
                audio: Some(MediaMessage {
                    seconds: 7,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            &[],
        );
        ctx.audio_sticker_hook = Some(Arc::new(
            move |_webp: &[u8], _ogg: &[u8], _secs: u32, _anim: bool, _ptt: bool, _wrap: bool| {
                *registro.lock().unwrap() += 1;
                Ok(())
            },
        ));
        let occ = occ_stub()
            .with_download(|_, _| Ok(b"audio".to_vec()))
            .with_prepare_audio(|_, _, _, _, _| Ok((b"ogg".to_vec(), 7)))
            .with_decode_wave(|_, _| vec![0.2, 0.6, 1.0])
            .with_render_frames(|_, _| vec![b"png".to_vec()]);
        occ.handle(&ctx).unwrap();
        assert_eq!(*enviados.lock().unwrap(), 1);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn occ_commands_y_usage() {
        assert_eq!(
            Occ::new().commands(),
            vec!["occ".to_string(), "ocurrencia".to_string()]
        );
        let c = Arc::new(Capture::default());
        Occ::new().handle(&ctx_occ(&c, None, &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert!(texts[0].contains("Sticker OCC"), "texts={texts:?}");
    }

    #[test]
    fn occ_outgoing_test() {
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(&c, None, &[]);
        ctx.transport = Some(Arc::new(crate::testutil::FakeTransport));
        let mut msg = ReceivedMessage::default();
        msg.message.extended_text = Some(ExtendedTextMessage {
            text: Some(".occ".into()),
            context_info: Some(ContextInfo {
                participant: "58412345678@s.whatsapp.net".into(),
                ..Default::default()
            }),
        });
        ctx.message = Some(Arc::new(msg));
        assert!(outgoing(&ctx));
    }

    #[test]
    fn occ_media_placeholder_test() {
        assert_eq!(
            media_placeholder(&Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            }),
            "Foto"
        );
        assert_eq!(
            media_placeholder(&Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            }),
            "Vídeo"
        );
        assert_eq!(
            media_placeholder(&Message {
                sticker: Some(MediaMessage::default()),
                ..Default::default()
            }),
            "Sticker"
        );
    }

    #[test]
    fn occ_outgoing_bordes() {
        let c = Arc::new(Capture::default());
        // Sin mensaje ni contexto.
        assert!(!outgoing(&Context::default()));
        assert!(!outgoing(&ctx_occ(&c, None, &[])));

        let con_contexto = |participant: &str| -> Context {
            let mut ctx = ctx_occ(&c, None, &[]);
            let mut msg = ReceivedMessage::default();
            msg.message.extended_text = Some(ExtendedTextMessage {
                text: Some(".occ".into()),
                context_info: Some(ContextInfo {
                    participant: participant.into(),
                    ..Default::default()
                }),
            });
            ctx.message = Some(Arc::new(msg));
            ctx
        };

        // Participante vacío, JID inválido y sin transporte.
        for p in ["", "sin-arroba", "58412345678@s.whatsapp.net"] {
            assert!(!outgoing(&con_contexto(p)), "p={p:?}");
        }

        // Con transporte: solo coincide el mismo usuario.
        let mut ctx = con_contexto("58412345678@s.whatsapp.net");
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(Some(
            Jid::new("584000000000", whatsbot_core::jid::DEFAULT_USER_SERVER),
        ))));
        assert!(!outgoing(&ctx));
        let mut ctx = con_contexto("584000000000@s.whatsapp.net");
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(Some(
            Jid::new("584000000000", whatsbot_core::jid::DEFAULT_USER_SERVER),
        ))));
        assert!(outgoing(&ctx));
    }

    #[test]
    fn occ_media_placeholder_restantes_y_clean_text() {
        for (msg, want) in [
            (
                Message {
                    document: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "Documento",
            ),
            (
                Message {
                    location: true,
                    ..Default::default()
                },
                "Ubicación",
            ),
            (
                Message {
                    live_location: true,
                    ..Default::default()
                },
                "Ubicación",
            ),
            (
                Message {
                    contact: Some(whatsbot_core::message::ContactMessage {
                        vcard: String::new(),
                    }),
                    ..Default::default()
                },
                "Contacto",
            ),
            (Message::text("hola"), ""),
        ] {
            assert_eq!(media_placeholder(&msg), want);
        }

        assert_eq!(clean_text(" a\tb\r\nc\r "), "a b\nc");
        assert_eq!(clean_text("corto"), "corto");
        let limpio = clean_text(&"x".repeat(1300));
        assert_eq!(limpio.chars().count(), 1201);
        assert!(limpio.ends_with('…'));
    }

    #[test]
    fn occ_identity_default() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_occ(&c, None, &[]);
        let (name, avatar, qname, qtext) = identity_default(&ctx, None, "");
        assert!(!name.is_empty());
        assert!(avatar.is_empty());
        assert!(qname.is_empty() && qtext.is_empty());

        // Cita anidada con medio sin texto y participante.
        let citado = Message {
            extended_text: Some(ExtendedTextMessage {
                text: Some("x".into()),
                context_info: Some(ContextInfo {
                    participant: "58412345678@s.whatsapp.net".into(),
                    quoted_message: Some(Box::new(Message {
                        image: Some(MediaMessage::default()),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let (_, _, qname, qtext) =
            identity_default(&ctx, Some(&citado), "58412345678@s.whatsapp.net");
        assert_eq!(qtext, "Foto");
        assert!(!qname.is_empty());

        // Avatar desde el transporte.
        let mut ctx = ctx_occ(&c, None, &[]);
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport {
            foto: Some(b"foto".to_vec()),
            ..crate::testutil::RecordingTransport::new(None)
        }));
        let (_, avatar, _, _) = identity_default(&ctx, None, "584@s.whatsapp.net");
        assert_eq!(avatar, b"foto");
    }

    #[test]
    fn occ_pipeline_real_ffmpeg() {
        // Estático real: PNG del render → WebP con ffmpeg.
        let capturado = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let registro = capturado.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(&c, Some(Message::text("Hola mundo")), &[]);
        ctx.sticker_hook = Some(Arc::new(move |data: &[u8], animated: bool| {
            assert!(!animated);
            *registro.lock().unwrap() = data.to_vec();
            Ok(())
        }));
        Occ::new().handle(&ctx).unwrap();
        let webp = capturado.lock().unwrap().clone();
        assert!(
            webp.starts_with(b"RIFF"),
            "webp={:?}",
            &webp[..8.min(webp.len())]
        );
        assert!(webp.windows(4).any(|w| w == b"WEBP"));
        assert!(webp.windows(4).any(|w| w == b"EXIF"), "debía llevar EXIF");

        // Audio real: se genera un OGG/Opus con ffmpeg y se procesa entero.
        let dir = tempfile::tempdir().unwrap();
        let ogg = dir.path().join("voz.ogg");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:a",
                "libopus",
            ])
            .arg(&ogg)
            .status()
            .unwrap();
        assert!(status.success());
        let datos = std::fs::read(&ogg).unwrap();

        // Extracción con inicio > 0 (rama -ss).
        let recorte = dir.path().join("recorte.ogg");
        crate::sa::extract_ogg_ffmpeg(&ogg, &recorte, 0.5, 0.5).unwrap();
        assert!(recorte.exists());

        let enviados = Arc::new(std::sync::Mutex::new(0usize));
        let registro = enviados.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(
            &c,
            Some(Message {
                audio: Some(MediaMessage {
                    // 0 fuerza la sonda de duración por defecto.
                    seconds: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            &[],
        );
        ctx.download_hook = Some(Arc::new(move |_| Ok(datos.clone())));
        ctx.audio_sticker_hook = Some(Arc::new(
            move |webp: &[u8], ogg: &[u8], _s: u32, _a: bool, _p: bool, _w: bool| {
                assert!(webp.starts_with(b"RIFF"));
                assert!(ogg.starts_with(b"OggS"));
                *registro.lock().unwrap() += 1;
                Ok(())
            },
        ));
        Occ::new().handle(&ctx).unwrap();
        assert_eq!(*enviados.lock().unwrap(), 1);
    }

    #[test]
    fn occ_cita_sin_texto_y_identity() {
        // Cita de una imagen sin texto: se usa el placeholder "Foto".
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_occ(
            &c,
            Some(Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            }),
            &[],
        );
        let sticker = Arc::new(std::sync::Mutex::new(0usize));
        let registro = sticker.clone();
        ctx.sticker_hook = Some(Arc::new(move |_, _| {
            *registro.lock().unwrap() += 1;
            Ok(())
        }));
        occ_stub().handle(&ctx).unwrap();
        assert_eq!(*sticker.lock().unwrap(), 1);

        // identity_default con context_info sin quoted anidado ni participante.
        let citado = Message {
            extended_text: Some(ExtendedTextMessage {
                text: Some("x".into()),
                context_info: Some(ContextInfo::default()),
            }),
            ..Default::default()
        };
        let (_, _, qname, qtext) = identity_default(&ctx, Some(&citado), "");
        assert_eq!(qname, "~", "sin nombre real se usa el marcador");
        assert!(qtext.is_empty());
    }

    #[test]
    fn occ_handle_errores_y_bordes() {
        let c = Arc::new(Capture::default());
        assert!(Occ::default().is_heavy());

        // Sin mensaje.
        Occ::new().handle(&c.ctx("occ", &[])).unwrap();
        assert!(c.texts().is_empty());

        let audio = || Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        };

        // Audio citado vacío.
        let ctx = ctx_occ(&c, Some(audio()), &[]);
        Occ::new()
            .with_download(|_, _| Ok(Vec::new()))
            .handle(&ctx)
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude crear el sticker OCC"),
            "{:?}",
            c.texts()
        );

        // Error preparando el audio.
        let ctx = ctx_occ(&c, Some(audio()), &[]);
        occ_stub()
            .with_download(|_, _| Ok(b"audio".to_vec()))
            .with_prepare_audio(|_, _, _, _, _| Err(CoreError::Message("ffmpeg".into())))
            .handle(&ctx)
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude crear el sticker OCC")
        );

        // Onda vacía (respaldo) y error al codificar el animado.
        let ctx = ctx_occ(&c, Some(audio()), &[]);
        occ_stub()
            .with_download(|_, _| Ok(b"audio".to_vec()))
            .with_prepare_audio(|_, _, _, _, _| Ok((b"ogg".to_vec(), 2)))
            .with_decode_wave(|_, _| Vec::new())
            .with_render_frames(|_, _| vec![b"png".to_vec()])
            .with_encode_animated(|_, _| Err(CoreError::Message("webp".into())))
            .handle(&ctx)
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude crear el sticker OCC")
        );

        // Error al enviar el audio-sticker.
        let mut ctx = ctx_occ(&c, Some(audio()), &[]);
        ctx.audio_sticker_hook = Some(Arc::new(|_, _, _, _, _, _| {
            Err(CoreError::Message("sin envío".into()))
        }));
        occ_stub()
            .with_download(|_, _| Ok(b"audio".to_vec()))
            .with_prepare_audio(|_, _, _, _, _| Ok((b"ogg".to_vec(), 2)))
            .with_render_frames(|_, _| vec![b"png".to_vec()])
            .handle(&ctx)
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude crear el sticker OCC")
        );

        // Error al codificar el estático.
        let ctx = ctx_occ(&c, Some(Message::text("hola")), &[]);
        Occ::new()
            .with_encode(|_| Err(CoreError::Message("webp".into())))
            .handle(&ctx)
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude crear el sticker OCC")
        );

        // Error al enviar el sticker.
        let mut ctx = ctx_occ(&c, Some(Message::text("hola")), &[]);
        ctx.sticker_hook = Some(Arc::new(|_, _| Err(CoreError::Message("sin envío".into()))));
        occ_stub().handle(&ctx).unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude crear el sticker OCC")
        );
    }
}

#[cfg(test)]
mod draw_tests {
    use super::*;

    #[test]
    fn primitivas_de_dibujo() {
        let mut img = RgbaImage::new(60, 60);
        fill_rect(&mut img, 0, 0, 10, 10, Rgba([1, 2, 3, 255]));
        assert_eq!(img.get_pixel(5, 5)[0], 1);

        round_rect(&mut img, 5, 5, 40, 30, 8, Rgba([9, 9, 9, 255]));
        assert_eq!(img.get_pixel(25, 20)[0], 9);
        round_rect_stroke(&mut img, 5, 5, 40, 30, 8, 2, Rgba([7, 7, 7, 255]));

        circle(&mut img, 30, 30, 10, Rgba([4, 4, 4, 255]));
        assert_eq!(img.get_pixel(30, 30)[0], 4);
        circle_stroke(&mut img, 30, 30, 12, 2, Rgba([5, 5, 5, 255]));

        arc(
            &mut img,
            30,
            30,
            14,
            2,
            0.0,
            std::f64::consts::PI,
            Rgba([6, 6, 6, 255]),
        );
        assert!(angle_in(0.0, -0.1, 0.1));
        assert!(!angle_in(std::f64::consts::PI, -0.1, 0.1));

        line_thick(&mut img, 5, 50, 55, 50, 3, Rgba([8, 8, 8, 255]));
        triangle(&mut img, 10, 10, 50, 10, 30, 40, Rgba([2, 2, 2, 255]));
        assert_eq!(img.get_pixel(30, 15)[0], 2);

        // Fuera de límites no revienta.
        let mut pequeno = RgbaImage::new(5, 5);
        circle(&mut pequeno, 0, 0, 10, Rgba([1, 1, 1, 255]));
        round_rect(&mut pequeno, -5, -5, 10, 10, 3, Rgba([1, 1, 1, 255]));
        triangle(&mut pequeno, -10, -10, 10, -10, 0, 10, Rgba([1, 1, 1, 255]));
        fill_rect(&mut pequeno, 0, 0, 0, 5, Rgba([1, 1, 1, 255]));
    }

    #[test]
    fn primitivas_con_guardas() {
        let mut img = RgbaImage::new(10, 10);
        // Tamaños y radios no positivos: no dibujan.
        round_rect(&mut img, 0, 0, 0, 5, 2, Rgba([1, 1, 1, 255]));
        round_rect(&mut img, 0, 0, 5, 0, 2, Rgba([1, 1, 1, 255]));
        round_rect(&mut img, 0, 0, 5, 5, 0, Rgba([1, 1, 1, 255]));
        round_rect_stroke(&mut img, 0, 0, 0, 5, 2, 1, Rgba([1, 1, 1, 255]));
        round_rect_stroke(&mut img, 0, 0, 5, 5, 2, 0, Rgba([1, 1, 1, 255]));
        circle(&mut img, 5, 5, 0, Rgba([1, 1, 1, 255]));
        circle_stroke(&mut img, 5, 5, 0, 1, Rgba([1, 1, 1, 255]));
        circle_stroke(&mut img, 5, 5, 5, 0, Rgba([1, 1, 1, 255]));
        arc(&mut img, 5, 5, 0, 1, 0.0, 1.0, Rgba([1, 1, 1, 255]));
        arc(&mut img, 5, 5, 5, 0, 0.0, 1.0, Rgba([1, 1, 1, 255]));
    }
}
