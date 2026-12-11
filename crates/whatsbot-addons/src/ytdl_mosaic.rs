//! Mosaico 1200x800 de resultados de búsqueda de `ytdl`.
//! Réplica de `addons/ytdl_mosaic.go`.

use std::time::Duration;

use image::{Rgba, RgbaImage};
use reqwest::blocking::Client;
use whatsbot_core::{CoreError, Result};

use crate::draw::{lienzo, medir_texto, texto};
use crate::ytdl::{YtdlSearchResult, fmt_duration};

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 800;
const COLS: u32 = 3;
const ROWS: u32 = 2;
const MARGIN: i32 = 24;
const GAP: i32 = 18;
const PAD: i32 = 10;
const QUALITY: u8 = 82;
const TIMEOUT: Duration = Duration::from_secs(5);

const BG: Rgba<u8> = Rgba([0x0f, 0x0f, 0x0f, 0xff]);
const CARD: Rgba<u8> = Rgba([0x18, 0x18, 0x18, 0xff]);
const RED: Rgba<u8> = Rgba([0xff, 0x00, 0x00, 0xff]);
const GRAY: Rgba<u8> = Rgba([0xaa, 0xaa, 0xaa, 0xff]);
const WHITE: Rgba<u8> = Rgba([0xff, 0xff, 0xff, 0xff]);
const NO_THUMB: Rgba<u8> = Rgba([0x21, 0x21, 0x21, 0xff]);

/// Construye el mosaico JPEG con las miniaturas de los resultados.
pub fn build_mosaic(results: &[YtdlSearchResult], http: &Client) -> Result<Vec<u8>> {
    if results.is_empty() {
        return Err(CoreError::Message(
            "ytdl: no hay resultados para generar el mosaico".into(),
        ));
    }
    let count = results.len().min((COLS * ROWS) as usize);

    let thumbs: Vec<Option<RgbaImage>> = (0..count)
        .map(|i| fetch_thumb(&results[i].thumbnail, http))
        .collect();

    let card_w = (WIDTH as i32 - 2 * MARGIN - (COLS as i32 - 1) * GAP) / COLS as i32;
    let card_h = (HEIGHT as i32 - 2 * MARGIN - (ROWS as i32 - 1) * GAP) / ROWS as i32;
    let thumb_w = card_w - 2 * PAD;
    let thumb_h = thumb_w * 9 / 16;

    let mut canvas = lienzo(WIDTH, HEIGHT, BG);

    for i in 0..count {
        let card_x = MARGIN + (i as i32 % COLS as i32) * (card_w + GAP);
        let card_y = MARGIN + (i as i32 / COLS as i32) * (card_h + GAP);
        rounded_rect(&mut canvas, card_x, card_y, card_w, card_h, 12, CARD, false);

        let thumb_x = card_x + PAD;
        let thumb_y = card_y + PAD;
        match &thumbs[i] {
            None => {
                rect(&mut canvas, thumb_x, thumb_y, thumb_w, thumb_h, NO_THUMB);
                draw_centered(
                    &mut canvas,
                    &(i + 1).to_string(),
                    thumb_x,
                    thumb_y,
                    thumb_w,
                    thumb_h,
                    54.0,
                    GRAY,
                );
            }
            Some(thumb) => {
                let filled = fill_center(thumb, thumb_w as u32, thumb_h as u32);
                blit(&mut canvas, &filled, thumb_x, thumb_y);
            }
        }

        draw_rank(&mut canvas, thumb_x + 8, thumb_y + 8, i + 1);
        draw_duration(
            &mut canvas,
            thumb_x,
            thumb_y,
            thumb_w,
            thumb_h,
            &fmt_duration(results[i].duration),
        );

        let title = if results[i].title.trim().is_empty() {
            "Sin título".to_string()
        } else {
            results[i].title.trim().to_string()
        };
        let channel = if results[i].channel.trim().is_empty() {
            "Desconocido".to_string()
        } else {
            results[i].channel.trim().to_string()
        };

        let text_x = thumb_x + 2;
        let title_y = thumb_y + thumb_h + 29;
        let title_lines = wrap(&title, thumb_w as f32, 2, 22.0);
        for (line, text) in title_lines.iter().enumerate() {
            texto(
                &mut canvas,
                text,
                text_x,
                title_y + line as i32 * 26,
                22.0,
                WHITE,
            );
        }
        let channel_lines = wrap(&channel, thumb_w as f32, 1, 16.0);
        if let Some(first) = channel_lines.first() {
            texto(&mut canvas, first, text_x, title_y + 2 * 26 + 2, 16.0, GRAY);
        }
    }

    let mut buf = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, QUALITY);
    encoder
        .encode_image(&image::DynamicImage::ImageRgba8(canvas))
        .map_err(|err| {
            CoreError::Message(format!("ytdl: error al codificar el mosaico JPEG: {err}"))
        })?;
    Ok(buf)
}

fn fetch_thumb(url: &str, http: &Client) -> Option<RgbaImage> {
    if url.trim().is_empty() {
        return None;
    }
    let response = http
        .get(url)
        .timeout(TIMEOUT)
        .send()
        .ok()?
        .error_for_status()
        .ok()?;
    let bytes = response.bytes().ok()?;
    image::load_from_memory(&bytes)
        .ok()
        .map(|img| img.to_rgba8())
}

fn rect(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, c: Rgba<u8>) {
    for py in y..y + h {
        for px in x..x + w {
            if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height() {
                img.put_pixel(px as u32, py as u32, c);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)] // primitiva de dibujo 1:1 con ytdl_mosaic.go
fn rounded_rect(
    img: &mut RgbaImage,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: i32,
    c: Rgba<u8>,
    over: bool,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let radius = radius.min(w / 2).min(h / 2);
    for py in 0..h {
        for px in 0..w {
            let cx = if px < radius {
                radius - 1
            } else if px >= w - radius {
                w - radius
            } else {
                px
            };
            let cy = if py < radius {
                radius - 1
            } else if py >= h - radius {
                h - radius
            } else {
                py
            };
            let inside = if cx != px || cy != py {
                let dx = px - cx;
                let dy = py - cy;
                dx * dx + dy * dy <= radius * radius
            } else {
                true
            };
            if !inside {
                continue;
            }
            let tx = x + px;
            let ty = y + py;
            if tx < 0 || ty < 0 || tx as u32 >= img.width() || ty as u32 >= img.height() {
                continue;
            }
            if over {
                let dst = *img.get_pixel(tx as u32, ty as u32);
                let alpha = c[3] as f32 / 255.0;
                let mut out = [0u8; 4];
                for i in 0..4 {
                    out[i] = (c[i] as f32 * alpha + dst[i] as f32 * (1.0 - alpha)) as u8;
                }
                img.put_pixel(tx as u32, ty as u32, Rgba(out));
            } else {
                img.put_pixel(tx as u32, ty as u32, c);
            }
        }
    }
}

fn draw_rank(img: &mut RgbaImage, x: i32, y: i32, num: usize) {
    rounded_rect(img, x, y, 36, 28, 14, RED, false);
    draw_centered(img, &num.to_string(), x, y, 36, 28, 18.0, WHITE);
}

fn draw_duration(
    img: &mut RgbaImage,
    thumb_x: i32,
    thumb_y: i32,
    thumb_w: i32,
    thumb_h: i32,
    label: &str,
) {
    if label.is_empty() {
        return;
    }
    let text_width = medir_texto(label, 15.0) as i32;
    let mut bw = text_width + 18;
    let bh = 24;
    if bw > thumb_w - 16 {
        bw = thumb_w - 16;
    }
    if bw < bh {
        bw = bh;
    }
    let x = thumb_x + thumb_w - bw - 8;
    let y = thumb_y + thumb_h - bh - 8;
    rounded_rect(img, x, y, bw, bh, 6, Rgba([0, 0, 0, 0xb0]), true);
    draw_centered(img, label, x, y, bw, bh, 15.0, WHITE);
}

#[allow(clippy::too_many_arguments)] // primitiva de dibujo 1:1 con ytdl_mosaic.go
fn draw_centered(
    img: &mut RgbaImage,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    px: f32,
    c: Rgba<u8>,
) {
    let text_w = medir_texto(text, px) as i32;
    let ascent = (px * 0.8) as i32;
    let text_x = x + (w - text_w) / 2;
    let text_y = y + (h - px as i32) / 2 + ascent;
    texto(img, text, text_x, text_y, px, c);
}

fn wrap(text: &str, max_width: f32, max_lines: usize, px: f32) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() || max_lines == 0 {
        return Vec::new();
    }
    let joined: Vec<char> = words.join(" ").chars().collect();
    let mut runes = joined;
    let mut lines: Vec<String> = Vec::with_capacity(max_lines);
    while !runes.is_empty() && lines.len() < max_lines {
        let last = lines.len() == max_lines - 1;
        let mut n = 0;
        while n < runes.len()
            && medir_texto(&runes[..=n].iter().collect::<String>(), px) <= max_width
        {
            n += 1;
        }
        if n == 0 {
            n = 1;
        }
        let mut line: Vec<char> = runes[..n].to_vec();
        let mut rest: Vec<char> = runes[n..].to_vec();
        if !rest.is_empty() && last {
            let ellipsis = "…";
            let limit = max_width - medir_texto(ellipsis, px);
            while !line.is_empty() && medir_texto(&line.iter().collect::<String>(), px) > limit {
                line.pop();
            }
            line.extend(ellipsis.chars());
            rest.clear();
        }
        lines.push(line.into_iter().collect());
        runes = rest;
    }
    lines
}

fn fill_center(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let side = src.width().min(src.height());
    let x = (src.width() - side) / 2;
    let y = (src.height() - side) / 2;
    let cropped = image::imageops::crop_imm(src, x, y, side, side).to_image();
    image::imageops::resize(&cropped, w, h, image::imageops::FilterType::Lanczos3)
}

fn blit(dst: &mut RgbaImage, src: &RgbaImage, x: i32, y: i32) {
    for sy in 0..src.height() {
        for sx in 0..src.width() {
            let tx = x + sx as i32;
            let ty = y + sy as i32;
            if tx >= 0 && ty >= 0 && (tx as u32) < dst.width() && (ty as u32) < dst.height() {
                dst.put_pixel(tx as u32, ty as u32, *src.get_pixel(sx, sy));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testserver::{Response, serve_many};

    fn jpeg_8x8() -> Vec<u8> {
        let mut img = RgbaImage::new(8, 8);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let mut buf = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
        encoder
            .encode_image(&image::DynamicImage::ImageRgba8(img))
            .unwrap();
        buf
    }

    #[test]
    fn mosaico_1200x800_jpeg_con_fallo_parcial() {
        let jpeg = jpeg_8x8();
        let (server, handle) = serve_many(6, move |request| {
            if request.contains("falla") {
                return Response {
                    status: 500,
                    content_type: "text/plain",
                    body: b"no disponible".to_vec(),
                };
            }
            Response::ok("image/jpeg", jpeg.clone())
        });

        let results: Vec<YtdlSearchResult> = (0..6)
            .map(|i| YtdlSearchResult {
                id: format!("id{i}"),
                title: format!("Resultado {}", i + 1),
                channel: "Canal".into(),
                duration: 90.0,
                thumbnail: format!("{server}/{}", if i == 2 { "falla.jpg" } else { "ok.jpg" }),
                ..Default::default()
            })
            .collect();
        let http = Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let mosaic = build_mosaic(&results, &http).unwrap();
        handle.join().unwrap();

        let img = image::load_from_memory(&mosaic).unwrap();
        assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
        assert_eq!(
            image::guess_format(&mosaic).unwrap(),
            image::ImageFormat::Jpeg
        );
    }
}
