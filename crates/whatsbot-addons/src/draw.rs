//! Primitivas de dibujo compartidas (equivalente a `draw_shared.go`).

use std::sync::OnceLock;

use fontdue::{Font, FontSettings};
use image::{Rgba, RgbaImage};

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

/// Ancho en píxeles del texto a ese tamaño.
pub fn medir_texto(text: &str, px: f32) -> f32 {
    let font = text_font();
    text.chars()
        .map(|c| font.font.metrics(c, px).advance_width)
        .sum()
}

/// Dibuja texto con la esquina superior izquierda en (x, y) como baseline.
pub fn texto(dst: &mut RgbaImage, text: &str, x: i32, y: i32, px: f32, color: Rgba<u8>) {
    let font = text_font();
    let mut pen_x = x as f32;
    for ch in text.chars() {
        let (metrics, bitmap) = font.font.rasterize(ch, px);
        let gx = pen_x + metrics.xmin as f32;
        let gy = y as f32 - (metrics.ymin + metrics.height as i32) as f32;
        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let coverage = bitmap[row * metrics.width + col];
                if coverage == 0 {
                    continue;
                }
                blend(
                    dst,
                    gx.round() as i64 + col as i64,
                    gy.round() as i64 + row as i64,
                    color,
                    coverage,
                );
            }
        }
        pen_x += metrics.advance_width;
    }
}

/// Dibuja texto centrado horizontalmente en `cx` con baseline `y`.
pub fn texto_centrado(dst: &mut RgbaImage, text: &str, cx: i32, y: i32, px: f32, color: Rgba<u8>) {
    let ancho = medir_texto(text, px);
    texto(dst, text, cx - (ancho / 2.0) as i32, y, px, color);
}

fn blend(dst: &mut RgbaImage, x: i64, y: i64, color: Rgba<u8>, coverage: u8) {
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

/// Lienzo opaco del color indicado.
pub fn lienzo(w: u32, h: u32, fondo: Rgba<u8>) -> RgbaImage {
    RgbaImage::from_pixel(w, h, fondo)
}

/// Círculo relleno.
pub fn circulo(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, c: Rgba<u8>) {
    if r <= 0 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let dx = (x - cx) as f64;
            let dy = (y - cy) as f64;
            if dx * dx + dy * dy <= (r * r) as f64 {
                img.put_pixel(x as u32, y as u32, c);
            }
        }
    }
}

/// Franja de anillo entre ángulos (radianes).
#[allow(clippy::too_many_arguments)] // primitiva de dibujo 1:1 con draw_shared.go
pub fn anillo(
    img: &mut RgbaImage,
    cx: i32,
    cy: i32,
    r_in: i32,
    r_out: i32,
    ang_ini: f64,
    ang_fin: f64,
    c: Rgba<u8>,
) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for y in cy - r_out..=cy + r_out {
        for x in cx - r_out..=cx + r_out {
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let dx = (x - cx) as f64;
            let dy = (y - cy) as f64;
            let dist = dx.hypot(dy);
            if dist < r_in as f64 || dist > r_out as f64 {
                continue;
            }
            let mut ang = dy.atan2(dx);
            while ang < ang_ini {
                ang += 2.0 * std::f64::consts::PI;
            }
            if ang >= ang_ini && ang <= ang_fin {
                img.put_pixel(x as u32, y as u32, c);
            }
        }
    }
}

/// Línea con grosor.
pub fn linea(img: &mut RgbaImage, x1: i32, y1: i32, x2: i32, y2: i32, grosor: i32, c: Rgba<u8>) {
    let pasos = ((x2 - x1) as f64).hypot((y2 - y1) as f64) as i32;
    let pasos = pasos.max(1);
    for i in 0..=pasos {
        let t = i as f64 / pasos as f64;
        let x = (x1 as f64 + (x2 - x1) as f64 * t) as i32;
        let y = (y1 as f64 + (y2 - y1) as f64 * t) as i32;
        circulo(img, x, y, grosor / 2, c);
    }
}

/// Avatar circular gris con la inicial.
pub fn avatar(size: u32, nombre: &str) -> RgbaImage {
    let mut img = RgbaImage::new(size, size);
    let recortado = nombre.trim();
    let inicial = if recortado.is_empty() || recortado == "~" {
        "~".to_string()
    } else {
        recortado
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "~".to_string())
    };
    circulo(
        &mut img,
        size as i32 / 2,
        size as i32 / 2,
        size as i32 / 2,
        Rgba([0x88, 0x88, 0x88, 0xff]),
    );
    let px = size as f32 * 0.5;
    let ancho = medir_texto(&inicial, px);
    texto(
        &mut img,
        &inicial,
        size as i32 / 2 - (ancho / 2.0) as i32,
        (size as f64 * 0.68) as i32,
        px,
        Rgba([255, 255, 255, 255]),
    );
    img
}

/// Recorta el avatar en círculo, lo pega y dibuja un borde blanco.
pub fn dibujar_avatar_circulo(dst: &mut RgbaImage, src: &RgbaImage, x: i32, y: i32, size: i32) {
    let (cx, cy, r) = (x + size / 2, y + size / 2, size / 2);
    for py in 0..size {
        for px in 0..size {
            let dx = (px - r) as f64;
            let dy = (py - r) as f64;
            if dx * dx + dy * dy > (r * r) as f64 {
                continue;
            }
            let sx = (px as u32) * src.width() / size as u32;
            let sy = (py as u32) * src.height() / size as u32;
            let pixel = if sx < src.width() && sy < src.height() {
                *src.get_pixel(sx, sy)
            } else {
                Rgba([0, 0, 0, 0])
            };
            let (tx, ty) = (x + px, y + py);
            if tx >= 0 && ty >= 0 && tx < dst.width() as i32 && ty < dst.height() as i32 {
                dst.put_pixel(tx as u32, ty as u32, pixel);
            }
        }
    }
    anillo(
        dst,
        cx,
        cy,
        r - 2,
        r,
        0.0,
        2.0 * std::f64::consts::PI,
        Rgba([255, 255, 255, 255]),
    );
}

/// Codifica el lienzo como PNG.
pub fn png(img: &RgbaImage) -> Vec<u8> {
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .expect("PNG en memoria");
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circulo_y_anillo_pintan() {
        let mut img = lienzo(50, 50, Rgba([0, 0, 0, 255]));
        circulo(&mut img, 25, 25, 10, Rgba([255, 0, 0, 255]));
        assert_eq!(*img.get_pixel(25, 25), Rgba([255, 0, 0, 255]));
        assert_eq!(*img.get_pixel(0, 0), Rgba([0, 0, 0, 255]));

        anillo(
            &mut img,
            25,
            25,
            12,
            15,
            0.0,
            std::f64::consts::PI,
            Rgba([0, 255, 0, 255]),
        );
        assert_eq!(*img.get_pixel(25 + 13, 25), Rgba([0, 255, 0, 255]));
    }

    #[test]
    fn avatar_y_png() {
        let av = avatar(100, "Ana");
        assert_eq!(av.dimensions(), (100, 100));
        let mut dst = lienzo(120, 120, Rgba([0, 0, 0, 255]));
        dibujar_avatar_circulo(&mut dst, &av, 10, 10, 100);
        let data = png(&dst);
        let decoded = image::load_from_memory(&data).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (120, 120));
    }
}
