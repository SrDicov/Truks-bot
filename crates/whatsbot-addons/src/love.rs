//! `.love`: medidor de amor determinista con imagen. Réplica de `addons/love.go`.
//!
//! La imagen se dibuja por sustitución de píxeles (como `SetNRGBA` en Go), con
//! supersampling y reescalado Lanczos. El texto usa una fuente TTF embebida.

use std::sync::{Arc, OnceLock};

use fontdue::{Font, FontSettings};
use image::imageops::FilterType;
use image::{Rgba, RgbaImage};
use whatsbot_core::{Addon, Context, Jid, Result};

use crate::shared::hash_porcentaje;

const WIDTH: u32 = 900;
const HEIGHT: u32 = 300;
const SUPERSAMPLE: u32 = 3;

type Img = RgbaImage;

/// Obtiene el avatar de un JID (inyectable en tests).
pub type AvatarFetch = Arc<dyn Fn(&Context, &str) -> Option<Img> + Send + Sync>;

const FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/HackNerdFont-Regular.ttf");

struct TextFont {
    font: Font,
}

fn text_font() -> &'static TextFont {
    static FONT: OnceLock<TextFont> = OnceLock::new();
    FONT.get_or_init(|| TextFont {
        font: Font::from_bytes(FONT_BYTES, FontSettings::default())
            .expect("fuente embebida válida"),
    })
}

impl TextFont {
    fn measure(&self, text: &str, px: f32) -> f32 {
        text.chars()
            .map(|c| self.font.metrics(c, px).advance_width)
            .sum()
    }

    fn draw(&self, dst: &mut Img, text: &str, px: f32, x: f32, baseline: f32, color: Rgba<u8>) {
        let mut pen_x = x;
        for ch in text.chars() {
            let (metrics, bitmap) = self.font.rasterize(ch, px);
            let gx = pen_x + metrics.xmin as f32;
            let gy = baseline - (metrics.ymin + metrics.height as i32) as f32;
            for row in 0..metrics.height {
                for col in 0..metrics.width {
                    let coverage = bitmap[row * metrics.width + col];
                    if coverage == 0 {
                        continue;
                    }
                    let x = gx.round() as i64 + col as i64;
                    let y = gy.round() as i64 + row as i64;
                    blend(dst, x, y, color, coverage);
                }
            }
            pen_x += metrics.advance_width;
        }
    }
}

/// Mezcla `color` sobre el destino con la cobertura del glifo.
fn blend(dst: &mut Img, x: i64, y: i64, color: Rgba<u8>, coverage: u8) {
    if x < 0 || y < 0 || x >= dst.width() as i64 || y >= dst.height() as i64 {
        return;
    }
    let (x, y) = (x as u32, y as u32);
    let alpha = coverage as f32 / 255.0 * color[3] as f32 / 255.0;
    let dst_px = dst.get_pixel(x, y);
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = (color[i] as f32 * alpha + dst_px[i] as f32 * (1.0 - alpha)) as u8;
    }
    dst.put_pixel(x, y, Rgba(out));
}

/// Paleta vibrante estilo WhatsApp para los avatares sin foto.
const PALETTE: [Rgba<u8>; 8] = [
    Rgba([0xE1, 0x70, 0x55, 0xFF]),
    Rgba([0x34, 0x9A, 0xE5, 0xFF]),
    Rgba([0x9C, 0x27, 0xB0, 0xFF]),
    Rgba([0x00, 0x96, 0x88, 0xFF]),
    Rgba([0xEF, 0x6C, 0x00, 0xFF]),
    Rgba([0x43, 0xA0, 0x47, 0xFF]),
    Rgba([0xF4, 0x50, 0x3E, 0xFF]),
    Rgba([0x5D, 0x40, 0xCF, 0xFF]),
];

/// Addon del medidor de amor.
pub struct Love {
    fetch_avatar: AvatarFetch,
}

impl Love {
    /// Addon con la obtención real de avatares (transporte).
    pub fn new() -> Self {
        Self {
            fetch_avatar: Arc::new(|ctx, jid| {
                let transport = ctx.transport.as_ref()?;
                let jid = Jid::parse(jid).ok()?;
                let data = transport.profile_picture(&jid).ok()??;
                image::load_from_memory(&data)
                    .ok()
                    .map(|img| img.to_rgba8())
            }),
        }
    }

    /// Addon con obtención de avatares inyectada (tests).
    pub fn with_fetch(
        fetch: impl Fn(&Context, &str) -> Option<Img> + Send + Sync + 'static,
    ) -> Self {
        Self {
            fetch_avatar: Arc::new(fetch),
        }
    }
}

impl Default for Love {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Love {
    fn commands(&self) -> Vec<String> {
        vec!["love".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let sender = ctx.sender_jid().to_string();
        let mut nombre1 = ctx
            .message
            .as_ref()
            .map(|m| m.info.push_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "~".to_string());
        let mut user1 = sender;
        let mut user2 = String::new();
        let mut nombre2 = "~".to_string();

        let menciones: Vec<String> = ctx
            .context_info()
            .map(|ci| ci.mentioned_jid.clone())
            .unwrap_or_default();

        if menciones.len() >= 2 {
            user1 = menciones[0].clone();
            user2 = menciones[1].clone();
            nombre1 = nombre_store(ctx, &user1);
            nombre2 = nombre_store(ctx, &user2);
        } else if menciones.len() == 1 {
            user2 = menciones[0].clone();
            nombre2 = nombre_store(ctx, &user2);
        } else if let Some(ci) = ctx.context_info() {
            if !ci.participant.is_empty() {
                user2 = ci.participant.clone();
                nombre2 = nombre_store(ctx, &user2);
            }
        }

        if user2.is_empty() {
            return ctx.reply("💕 Menciona a alguien o responde a su mensaje para medir el amor.");
        }

        ctx.react("💖")?;
        let percent = love_porcentaje(&user1, &user2);

        let (jid1, res1) = love_resolve(ctx, &user1);
        let (jid2, res2) = love_resolve(ctx, &user2);
        if (nombre1.is_empty() || nombre1 == "~") && !res1.is_empty() && res1 != "~" {
            nombre1 = res1;
        }
        if (nombre2.is_empty() || nombre2 == "~") && !res2.is_empty() && res2 != "~" {
            nombre2 = res2;
        }

        let av1 = (self.fetch_avatar)(ctx, &jid1);
        let av2 = (self.fetch_avatar)(ctx, &jid2);

        let data =
            generar_imagen_con_avatares(percent, &nombre1, &nombre2, av1.as_ref(), av2.as_ref());

        let menciones_jid: Vec<Jid> = [user1, user2]
            .iter()
            .filter_map(|jid| Jid::parse(jid).ok())
            .collect();
        if let Err(err) =
            ctx.send_image_with_mentions(&data, &love_caption(percent), &menciones_jid)
        {
            tracing::error!(error = %err, "love: no se pudo enviar la imagen");
            return ctx.react("⚠️");
        }
        Ok(())
    }
}

/// Nombre guardado en el store para el JID.
fn nombre_store(ctx: &Context, jid: &str) -> String {
    if let Some(store) = &ctx.store {
        if let Some(contacto) = store.get(jid) {
            for clave in ["verifiedName", "notify", "name"] {
                if let Some(v) = contacto.get(clave).and_then(|v| v.as_str()) {
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    "~".to_string()
}

// shortcut: no resuelve @lid→PN como citaResolveUser; usa el JID tal cual y el
// nombre del store. Mejorar cuando se porte cita.go.
fn love_resolve(ctx: &Context, jid: &str) -> (String, String) {
    (jid.to_string(), nombre_store(ctx, jid))
}

/// Cálculo determinista (pareja ordenada).
pub fn love_porcentaje(user1: &str, user2: &str) -> i32 {
    let mut pareja = [user1, user2];
    pareja.sort();
    hash_porcentaje(&format!("{}{}", pareja[0], pareja[1]))
}

/// Caption según el porcentaje.
pub fn love_caption(percent: i32) -> String {
    match percent {
        p if p < 20 => {
            format!("💔 *{p}%* | Esto está más frío que el polo norte. Mejor quédense como amigos.")
        }
        p if p < 50 => {
            format!("🥀 *{p}%* | Hay algo, pero falta chispa. ¡Tienen que trabajar en ello!")
        }
        p if p < 80 => {
            format!("💖 *{p}%* | ¡Hacen bonita pareja! Tienen bastante potencial juntos.")
        }
        p if p < 100 => format!("🔥 *{p}%* | ¡Amor del bueno! Están hechos el uno para el otro."),
        _ => "✨ *100%* | ¡ALMAS GEMELAS! ¡Cásense ya! ✨".to_string(),
    }
}

fn circulo_relleno(dst: &mut Img, cx: f64, cy: f64, r: f64, c: Rgba<u8>) {
    if r <= 0.0 {
        return;
    }
    let (bw, bh) = (dst.width() as i64, dst.height() as i64);
    let x0 = (cx - r).floor() as i64;
    let x1 = (cx + r).ceil() as i64;
    let y0 = (cy - r).floor() as i64;
    let y1 = (cy + r).ceil() as i64;
    let r2 = r * r;
    for y in y0..=y1 {
        if y < 0 || y >= bh {
            continue;
        }
        for x in x0..=x1 {
            if x < 0 || x >= bw {
                continue;
            }
            let dx = x as f64 + 0.5 - cx;
            let dy = y as f64 + 0.5 - cy;
            if dx * dx + dy * dy <= r2 {
                dst.put_pixel(x as u32, y as u32, c);
            }
        }
    }
}

fn rellenar_poligono(dst: &mut Img, pts: &[(f64, f64)], c: Rgba<u8>) {
    if pts.len() < 3 {
        return;
    }
    let (bw, bh) = (dst.width() as i64, dst.height() as i64);
    let min_y = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_y = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let mut xs: Vec<f64> = Vec::with_capacity(pts.len());
    for y in (min_y.ceil() as i64)..=(max_y.floor() as i64) {
        if y < 0 || y >= bh {
            continue;
        }
        xs.clear();
        let sy = y as f64 + 0.5;
        for i in 0..pts.len() {
            let a = pts[i];
            let z = pts[(i + 1) % pts.len()];
            if (a.1 <= sy && z.1 > sy) || (z.1 <= sy && a.1 > sy) {
                let t = (sy - a.1) / (z.1 - a.1);
                xs.push(a.0 + t * (z.0 - a.0));
            }
        }
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut i = 0;
        while i + 1 < xs.len() {
            let mut xa = (xs[i] - 0.5).ceil() as i64;
            let mut xb = (xs[i + 1] - 0.5).floor() as i64;
            if xa < 0 {
                xa = 0;
            }
            if xb >= bw {
                xb = bw - 1;
            }
            for x in xa..=xb {
                dst.put_pixel(x as u32, y as u32, c);
            }
            i += 2;
        }
    }
}

fn corazon_poligono(cx: f64, cy: f64, w: f64, h: f64) -> Vec<(f64, f64)> {
    const N: usize = 160;
    (0..N)
        .map(|i| {
            let t = 2.0 * std::f64::consts::PI * i as f64 / N as f64;
            let st = t.sin();
            let hx = 16.0 * st * st * st;
            let hy =
                13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            (cx + hx * w / 32.0, cy + h - (hy + 17.0) * h / 29.0)
        })
        .collect()
}

fn destello(dst: &mut Img, cx: f64, cy: f64, r: f64, c: Rgba<u8>) {
    let pts: Vec<(f64, f64)> = (0..8)
        .map(|i| {
            let a = std::f64::consts::PI * i as f64 / 4.0;
            let rr = if i % 2 == 1 { r * 0.28 } else { r };
            (cx + rr * a.cos(), cy + rr * a.sin())
        })
        .collect();
    rellenar_poligono(dst, &pts, c);
}

fn fondo(dst: &mut Img) {
    let (w, h) = (dst.width() as f64, dst.height() as f64);
    for y in 0..dst.height() {
        let ty = y as f64 / (h - 1.0);
        for x in 0..dst.width() {
            let tx = x as f64 / (w - 1.0);
            let t = 0.65 * ty + 0.35 * tx;
            let dx = tx - 0.48;
            let dy = ty - 0.5;
            let d2 = dx * dx + dy * dy;
            let brillo = if d2 < 0.10 {
                (1.0 - d2 / 0.10) * 7.0
            } else {
                0.0
            };
            let g = (241.0 + (201.0 - 241.0) * t + brillo).min(255.0);
            let b = (244.0 + (217.0 - 244.0) * t + brillo).min(255.0);
            dst.put_pixel(x, y, Rgba([255, g as u8, b as u8, 255]));
        }
    }
}

fn detalles(dst: &mut Img) {
    let s = SUPERSAMPLE as f64;
    let corazones = [
        (40.0, 38.0, 16.0, 14.0),
        (820.0, 46.0, 12.0, 11.0),
        (332.0, 26.0, 10.0, 9.0),
        (784.0, 262.0, 14.0, 12.0),
        (142.0, 270.0, 11.0, 10.0),
    ];
    for (x, y, w, h) in corazones {
        let pts = corazon_poligono(x * s, y * s, w * s, h * s);
        rellenar_poligono(dst, &pts, Rgba([255, 255, 255, 72]));
    }
    let destellos = [
        (864.0, 152.0, 9.0),
        (34.0, 172.0, 7.0),
        (510.0, 275.0, 8.0),
        (356.0, 266.0, 6.0),
    ];
    for (x, y, r) in destellos {
        destello(dst, x * s, y * s, r * s, Rgba([255, 255, 255, 115]));
    }
}

fn dibujar_corazon(dst: &mut Img) {
    let s = SUPERSAMPLE as f64;
    let (cx, cy) = (450.0 * s, 70.0 * s);
    let (w, h) = (200.0 * s, 180.0 * s);
    rellenar_poligono(
        dst,
        &corazon_poligono(cx, cy + 7.0 * s, w, h),
        Rgba([150, 20, 80, 52]),
    );
    rellenar_poligono(
        dst,
        &corazon_poligono(cx, cy + 3.0 * s, w, h),
        Rgba([150, 20, 80, 44]),
    );
    rellenar_poligono(
        dst,
        &corazon_poligono(cx, cy - 6.0 * s, w + 12.0 * s, h + 12.0 * s),
        Rgba([255, 255, 255, 255]),
    );
    rellenar_poligono(
        dst,
        &corazon_poligono(cx, cy, w, h),
        Rgba([255, 20, 147, 255]),
    );
}

fn avatar_fallback(nombre: &str, size: u32) -> Img {
    let mut img = Img::new(size, size);
    let recortado = nombre.trim();
    let inicial = if recortado.is_empty() || recortado == "~" {
        "?".to_string()
    } else {
        recortado
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string())
    };
    let color =
        PALETTE[(hash_porcentaje(&format!("{recortado}{inicial}")) as usize) % PALETTE.len()];

    let half = size as f64 / 2.0;
    circulo_relleno(&mut img, half, half, half, color);

    let font = text_font();
    let px = size as f32 * 0.52;
    let ancho = font.measure(&inicial, px);
    font.draw(
        &mut img,
        &inicial,
        px,
        half as f32 - ancho / 2.0,
        half as f32 + size as f32 * 0.19,
        Rgba([255, 255, 255, 255]),
    );
    img
}

/// Recorta al cuadrado central y reescala (equivalente a `imaging.Fill`).
fn fill_center(src: &Img, size: u32) -> Img {
    let (w, h) = (src.width(), src.height());
    let side = w.min(h);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    let cropped = image::imageops::crop_imm(src, x, y, side, side).to_image();
    image::imageops::resize(&cropped, size, size, FilterType::Lanczos3)
}

fn dibujar_avatar(dst: &mut Img, src: Option<&Img>, nombre: &str, x: i64, y: i64, size: i64) {
    let cx = x as f64 + size as f64 / 2.0;
    let cy = y as f64 + size as f64 / 2.0;
    let r = size as f64 / 2.0;

    circulo_relleno(
        dst,
        cx,
        cy + size as f64 * 0.045,
        r + size as f64 * 0.02,
        Rgba([90, 25, 55, 42]),
    );
    circulo_relleno(
        dst,
        cx,
        cy + size as f64 * 0.02,
        r + size as f64 * 0.02,
        Rgba([90, 25, 55, 38]),
    );
    circulo_relleno(
        dst,
        cx,
        cy,
        r + size as f64 * 0.025,
        Rgba([255, 255, 255, 255]),
    );

    let avatar = match src {
        Some(src) => fill_center(src, size as u32),
        None => avatar_fallback(nombre, size as u32),
    };

    let ri = r as i64;
    let cxi = cx as i64;
    let cyi = cy as i64;
    for py in -ri..=ri {
        for px in -ri..=ri {
            if (px * px + py * py) as f64 > r * r {
                continue;
            }
            let sx = px + ri;
            let sy = py + ri;
            if sx < 0 || sy < 0 || sx >= avatar.width() as i64 || sy >= avatar.height() as i64 {
                continue;
            }
            let pixel = *avatar.get_pixel(sx as u32, sy as u32);
            let dx = cxi + px;
            let dy = cyi + py;
            if dx >= 0 && dy >= 0 && dx < dst.width() as i64 && dy < dst.height() as i64 {
                dst.put_pixel(dx as u32, dy as u32, pixel);
            }
        }
    }
}

fn dibujar_porcentaje(dst: &mut Img, percent: i32) {
    let font = text_font();
    let px = 50.0;
    let texto = format!("{percent}%");
    let ancho = font.measure(&texto, px);
    let x = WIDTH as f32 / 2.0 - ancho / 2.0;
    const BASELINE: f32 = 178.0;

    font.draw(
        dst,
        &texto,
        px,
        x + 2.0,
        BASELINE + 2.0,
        Rgba([120, 0, 65, 130]),
    );
    font.draw(dst, &texto, px, x, BASELINE, Rgba([255, 255, 255, 255]));
}

/// Banner 900x300 con avatares opcionales.
pub fn generar_imagen_con_avatares(
    percent: i32,
    nombre1: &str,
    nombre2: &str,
    av1: Option<&Img>,
    av2: Option<&Img>,
) -> Vec<u8> {
    let mut hi = Img::new(WIDTH * SUPERSAMPLE, HEIGHT * SUPERSAMPLE);
    fondo(&mut hi);
    detalles(&mut hi);

    let s = SUPERSAMPLE as i64;
    dibujar_avatar(&mut hi, av1, nombre1, 100 * s, 50 * s, 200 * s);
    dibujar_avatar(&mut hi, av2, nombre2, 600 * s, 50 * s, 200 * s);
    dibujar_corazon(&mut hi);

    let mut out = image::imageops::resize(&hi, WIDTH, HEIGHT, FilterType::Lanczos3);
    dibujar_porcentaje(&mut out, percent);

    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(out)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .expect("PNG en memoria");
    buf
}

/// Banner con el fallback de iniciales.
pub fn generar_imagen(percent: i32, nombre1: &str, nombre2: &str) -> Vec<u8> {
    generar_imagen_con_avatares(percent, nombre1, nombre2, None, None)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{ExtendedTextMessage, MessageInfo, ReceivedMessage};

    fn decodificar(data: &[u8]) -> Img {
        image::load_from_memory(data)
            .expect("PNG válido")
            .to_rgba8()
    }

    fn imagen_solida(c: Rgba<u8>, size: u32) -> Img {
        Img::from_pixel(size, size, c)
    }

    fn pix(img: &Img, x: u32, y: u32) -> Rgba<u8> {
        *img.get_pixel(x, y)
    }

    fn contar_blancos(img: &Img, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let c = pix(img, x, y);
                if c[0] > 240 && c[1] > 240 && c[2] > 240 && c[3] > 200 {
                    n += 1;
                }
            }
        }
        n
    }

    fn ctx_con_mensaje(c: &Arc<Capture>, command: &str, chat: &str, sender: &str) -> Context {
        let mut ctx = c.ctx(command, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse(chat).unwrap(),
                sender: Jid::parse(sender).unwrap(),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn love_commands() {
        assert_eq!(Love::new().commands(), vec!["love".to_string()]);
    }

    #[test]
    fn love_porcentaje_simetrico() {
        let a = love_porcentaje("a@s.whatsapp.net", "b@s.whatsapp.net");
        let b = love_porcentaje("b@s.whatsapp.net", "a@s.whatsapp.net");
        assert_eq!(a, b);
        assert!((0..=100).contains(&a));
    }

    #[test]
    fn love_caption_tabla() {
        let casos = [
            (10, "Esto está más frío"),
            (30, "falta chispa"),
            (60, "bonita pareja"),
            (90, "Amor del bueno"),
            (100, "ALMAS GEMELAS"),
        ];
        for (pct, want) in casos {
            let got = love_caption(pct);
            assert!(
                got.contains(want),
                "love_caption({pct})={got:?}, esperaba {want:?}"
            );
        }
    }

    #[test]
    fn caption_limites() {
        let casos = [
            (0, "más frío"),
            (19, "más frío"),
            (20, "falta chispa"),
            (49, "falta chispa"),
            (50, "bonita pareja"),
            (79, "bonita pareja"),
            (80, "Amor del bueno"),
            (99, "Amor del bueno"),
            (100, "ALMAS GEMELAS"),
        ];
        for (pct, want) in casos {
            assert!(love_caption(pct).contains(want), "pct={pct}");
        }
    }

    #[test]
    fn handle_con_dos_menciones_y_store() {
        use whatsbot_core::store::{Contact, Store};
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(dir.path().join("cache.json")));
        for (jid, nombre) in [
            ("111@s.whatsapp.net", "Ana"),
            ("222@s.whatsapp.net", "Luis"),
        ] {
            let mut fields = Contact::new();
            fields.insert("notify".into(), serde_json::json!(nombre));
            store.upsert(jid, fields);
        }

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("love", &[]);
        ctx.store = Some(store);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: whatsbot_core::Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("love".into()),
                    context_info: Some(whatsbot_core::ContextInfo {
                        mentioned_jid: vec![
                            "111@s.whatsapp.net".into(),
                            "222@s.whatsapp.net".into(),
                        ],
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));

        Love::with_fetch(|_, _| None).handle(&ctx).unwrap();
        let textos = c.texts();
        assert_eq!(textos.len(), 1);
        assert!(textos[0].contains('%'), "{textos:?}");
    }

    #[test]
    fn helpers_de_dibujo_y_fallback() {
        let mut img = Img::new(20, 20);
        circulo_relleno(&mut img, 10.0, 10.0, 5.0, Rgba([1, 2, 3, 255]));
        assert_eq!(img.get_pixel(10, 10)[0], 1);
        // Fuera del lienzo no pinta ni revienta.
        circulo_relleno(&mut img, -10.0, -10.0, 2.0, Rgba([1, 2, 3, 255]));

        let pts = corazon_poligono(50.0, 50.0, 20.0, 20.0);
        assert_eq!(pts.len(), 160);
        rellenar_poligono(&mut img, &pts, Rgba([9, 9, 9, 255]));
        rellenar_poligono(&mut img, &[(0.0, 0.0), (1.0, 1.0)], Rgba([1, 1, 1, 255]));

        blend(&mut img, 0, 0, Rgba([255, 255, 255, 255]), 128);
        blend(&mut img, -1, 0, Rgba([255, 255, 255, 255]), 128);

        for (nombre, size) in [("", 100u32), ("~", 50), ("ana", 80)] {
            let av = avatar_fallback(nombre, size);
            assert_eq!(av.dimensions(), (size, size), "nombre={nombre:?}");
        }

        let ancho = Img::from_pixel(40, 10, Rgba([1, 2, 3, 255]));
        let cuadrado = fill_center(&ancho, 20);
        assert_eq!(cuadrado.dimensions(), (20, 20));

        assert_eq!(love_porcentaje("", ""), love_porcentaje("", ""));
    }

    #[test]
    fn love_imagen() {
        let data = generar_imagen(75, "Ana", "Luis");
        let img = decodificar(&data);
        assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
    }

    #[test]
    fn love_sin_pareja() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_con_mensaje(&c, "love", "1205@g.us", "1205@g.us");
        Love::new().handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Menciona a alguien"), "texts={texts:?}");
    }

    #[test]
    fn love_handle_mencion() {
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con_mensaje(&c, "love", "1205@g.us", "1205@g.us");
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                sender: Jid::parse("1205@g.us").unwrap(),
                ..Default::default()
            },
            message: whatsbot_core::Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("love @584222".into()),
                    context_info: Some(whatsbot_core::ContextInfo {
                        mentioned_jid: vec!["584222@s.whatsapp.net".into()],
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        Love::new().handle(&ctx).unwrap();

        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let image = messages[0].image.as_ref().unwrap();
        let caption = image.caption.clone().unwrap_or_default();
        assert!(caption.contains('%'), "caption={caption:?}");
        let menciones = image
            .context_info
            .as_ref()
            .map(|ci| ci.mentioned_jid.len())
            .unwrap_or(0);
        assert_eq!(menciones, 2);
    }

    #[test]
    fn love_imagen_con_fotos_mock() {
        let verde = imagen_solida(Rgba([0, 190, 70, 255]), 200);
        let azul = imagen_solida(Rgba([30, 60, 220, 255]), 200);
        let data = generar_imagen_con_avatares(75, "Ana", "Luis", Some(&verde), Some(&azul));
        let img = decodificar(&data);
        assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));

        let a1 = pix(&img, 200, 150);
        assert!(
            a1[1] >= 150 && a1[0] <= 80,
            "avatar izquierdo={a1:?}, esperaba verde"
        );
        let a2 = pix(&img, 700, 150);
        assert!(
            a2[2] >= 150 && a2[1] <= 120,
            "avatar derecho={a2:?}, esperaba azul"
        );

        let corazon = pix(&img, 450, 225);
        assert!(
            corazon[0] >= 200 && corazon[1] <= 90 && corazon[2] >= 100,
            "corazón={corazon:?}, esperaba fucsia"
        );
        let blancos = contar_blancos(&img, 400, 140, 500, 180);
        assert!(
            blancos >= 20,
            "porcentaje no dibujado: solo {blancos} píxeles blancos"
        );
    }

    #[test]
    fn love_fallback_inicial() {
        let data = generar_imagen(75, "Ana", "~");
        let img = decodificar(&data);

        // Punto dentro del círculo y fuera del glifo. La fuente embebida no es
        // Go Bold (diferencia deliberada), así que no se muestrea (180,180).
        let c = pix(&img, 150, 150);
        let en_paleta = PALETTE
            .iter()
            .any(|p| c[0] == p[0] && c[1] == p[1] && c[2] == p[2]);
        assert!(en_paleta, "fallback={c:?}, esperaba color de la paleta");

        let blancos_a = contar_blancos(&img, 170, 100, 230, 150);
        assert!(
            blancos_a >= 5,
            "inicial 'A' no dibujada: {blancos_a} píxeles blancos"
        );
        let blancos_q = contar_blancos(&img, 670, 100, 730, 150);
        assert!(
            blancos_q >= 5,
            "inicial '?' no dibujada: {blancos_q} píxeles blancos"
        );
    }

    #[test]
    fn love_handle_con_fotos_mock() {
        let llamadas = Arc::new(AtomicUsize::new(0));
        let contador = llamadas.clone();
        let love = Love::with_fetch(move |_, _| {
            contador.fetch_add(1, Ordering::SeqCst);
            Some(imagen_solida(Rgba([10, 190, 40, 255]), 200))
        });

        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con_mensaje(&c, "love", "1205@g.us", "1205@g.us");
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                sender: Jid::parse("1205@g.us").unwrap(),
                ..Default::default()
            },
            message: whatsbot_core::Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("love @584222".into()),
                    context_info: Some(whatsbot_core::ContextInfo {
                        mentioned_jid: vec!["584222@s.whatsapp.net".into()],
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        love.handle(&ctx).unwrap();
        assert_eq!(llamadas.load(Ordering::SeqCst), 2);
        let caption = c.messages()[0]
            .image
            .as_ref()
            .and_then(|img| img.caption.clone())
            .unwrap_or_default();
        assert!(caption.contains('%'), "caption={caption:?}");
    }
}
