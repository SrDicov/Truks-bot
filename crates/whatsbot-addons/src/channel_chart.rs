//! Gráfica del reporte cambiario. Réplica de `addons/channel_chart.go`.

use std::collections::BTreeMap;

use chrono::{DateTime, Local};
use image::{Rgba, RgbaImage};
use serde::Deserialize;
use serde_json::Value;
use whatsbot_core::{CoreError, Result};

use crate::draw::{circulo, lienzo, linea, medir_texto, png, texto};
use crate::tasas::parse_ves;

const BG: Rgba<u8> = Rgba([0x1E, 0x24, 0x33, 0xFF]);
const GRID: Rgba<u8> = Rgba([0x94, 0xA3, 0xB8, 0x40]);
const TEXT: Rgba<u8> = Rgba([0xF1, 0xF5, 0xF9, 0xFF]);
const MUTED: Rgba<u8> = Rgba([0xCB, 0xD5, 0xE1, 0xFF]);
const BCV: Rgba<u8> = Rgba([0x93, 0xC5, 0xFD, 0xFF]);
const EUR: Rgba<u8> = Rgba([0xC4, 0xB5, 0xFD, 0xFF]);
const BINANCE: Rgba<u8> = Rgba([0xFD, 0xBA, 0x74, 0xFF]);
const GREEN: Rgba<u8> = Rgba([0x86, 0xEF, 0xAC, 0xFF]);
const RED: Rgba<u8> = Rgba([0xFC, 0xA5, 0xA5, 0xFF]);
const AMBER: Rgba<u8> = Rgba([0xFC, 0xD3, 0x4D, 0xFF]);

/// Punto del historial.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Punto {
    /// Fecha (YYYY-MM-DD).
    #[serde(default)]
    pub date: String,
    /// Dólar BCV.
    #[serde(default)]
    pub bcv_usd: Value,
    /// Euro BCV.
    #[serde(default)]
    pub bcv_eur: Value,
    /// USDT Binance.
    #[serde(default)]
    pub binance_usdt: Value,
}

/// Historial de tasas.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Historial {
    /// Puntos diarios.
    #[serde(default)]
    pub daily: Vec<Punto>,
    /// Puntos intradía.
    #[serde(default)]
    pub intraday: Vec<Punto>,
}

/// Convierte un valor JSON a número (número o texto es-VE/en-US).
pub fn numero(raw: &Value) -> f64 {
    match raw {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(_) => parse_ves(raw),
        _ => 0.0,
    }
}

/// Etiqueta corta `dd/mm` para una fecha ISO.
pub fn etiqueta(fecha: &str) -> String {
    let bytes = fecha.as_bytes();
    if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        return format!("{}/{}", &fecha[8..10], &fecha[5..7]);
    }
    fecha.to_string()
}

/// Selecciona y limpia los puntos a graficar.
pub fn seleccionar_datos(h: &Historial) -> Vec<Punto> {
    let mut unico: BTreeMap<String, Punto> = BTreeMap::new();
    for item in h.daily.iter().chain(h.intraday.iter()) {
        if numero(&item.bcv_usd) > 0.0 && numero(&item.binance_usdt) > 0.0 {
            unico.insert(item.date.clone(), item.clone());
        }
    }
    let mut sorted: Vec<Punto> = unico.into_values().collect();
    sorted.sort_by(|a, b| a.date.cmp(&b.date));

    let mut nums: Vec<f64> = sorted
        .iter()
        .map(|p| numero(&p.bcv_usd))
        .filter(|n| *n > 0.0)
        .collect();
    nums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mediana = if nums.is_empty() {
        0.0
    } else {
        nums[nums.len() / 2]
    };
    if mediana > 100.0 {
        sorted.retain(|p| numero(&p.bcv_usd) >= 10.0);
    }
    if sorted.len() > 30 {
        sorted = sorted[sorted.len() - 30..].to_vec();
    }
    sorted
}

fn round_rect(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, r: i32, c: Rgba<u8>) {
    let r = r.max(1);
    for py in y..y + h {
        for px in x..x + w {
            let dentro = px >= x + r && px < x + w - r || py >= y + r && py < y + h - r;
            if dentro {
                pon(img, px, py, c);
            }
        }
    }
    circulo(img, x + r, y + r, r, c);
    circulo(img, x + w - r - 1, y + r, r, c);
    circulo(img, x + r, y + h - r - 1, r, c);
    circulo(img, x + w - r - 1, y + h - r - 1, r, c);
}

fn pon(img: &mut RgbaImage, x: i32, y: i32, c: Rgba<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, c);
    }
}

fn poligono_alpha(img: &mut RgbaImage, pts: &[(i32, i32)], c: Rgba<u8>) {
    if pts.len() < 3 {
        return;
    }
    let min_x = pts.iter().map(|p| p.0).min().unwrap().max(0);
    let min_y = pts.iter().map(|p| p.1).min().unwrap().max(0);
    let max_x = pts
        .iter()
        .map(|p| p.0)
        .max()
        .unwrap()
        .min(img.width() as i32 - 1);
    let max_y = pts
        .iter()
        .map(|p| p.1)
        .max()
        .unwrap()
        .min(img.height() as i32 - 1);
    if max_x <= min_x || max_y <= min_y {
        return;
    }

    let dentro = |px: i32, py: i32| -> bool {
        let mut inside = false;
        let mut j = pts.len() - 1;
        for i in 0..pts.len() {
            let (xi, yi) = pts[i];
            let (xj, yj) = pts[j];
            if (yi > py) != (yj > py)
                && (px as f64) < (xj - xi) as f64 * (py - yi) as f64 / (yj - yi) as f64 + xi as f64
            {
                inside = !inside;
            }
            j = i;
        }
        inside
    };

    let alpha = c[3] as f32 / 255.0;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            if !dentro(x, y) {
                continue;
            }
            let dst = *img.get_pixel(x as u32, y as u32);
            let mut out = [0u8; 4];
            for i in 0..4 {
                out[i] = (c[i] as f32 * alpha + dst[i] as f32 * (1.0 - alpha)) as u8;
            }
            img.put_pixel(x as u32, y as u32, Rgba(out));
        }
    }
}

fn var_pct(actual: f64, prev: f64) -> f64 {
    if prev == 0.0 {
        return 0.0;
    }
    (actual - prev) / prev * 100.0
}

/// Formato es-VE con separador de miles y decimales.
pub fn fmt(v: f64, dec: usize) -> String {
    let s = format!("{v:.dec$}");
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest.to_string()),
        None => (false, s),
    };
    let parts: Vec<&str> = s.splitn(2, '.').collect();
    let ent = parts[0];
    let mut out = String::new();
    let chars: Vec<char> = ent.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if i > 0 && (chars.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(*ch);
    }
    if parts.len() == 2 {
        out.push(',');
        out.push_str(parts[1]);
    }
    if neg { format!("-{out}") } else { out }
}

/// Badge con signo y porcentaje.
pub fn badge(v: f64) -> String {
    let signo = if v < 0.0 { "" } else { "+" };
    format!("{signo}{}%", fmt(v, 2))
}

fn ancho(s: &str, px: f32) -> i32 {
    medir_texto(s, px) as i32
}

fn etiqueta_linea(img: &mut RgbaImage, s: &str, x: i32, baseline: i32, px: f32, c: Rgba<u8>) {
    let w = ancho(s, px);
    let alto = px as i32 + px as i32 / 4 + 8;
    round_rect(img, x - 8, baseline - px as i32 - 4, w + 16, alto, 8, BG);
    texto(img, s, x, baseline, px, c);
}

/// Genera el PNG del reporte cambiario (1200x720).
pub fn chart_png(h: &Historial, now: DateTime<Local>) -> Result<Vec<u8>> {
    let datos = seleccionar_datos(h);
    if datos.len() < 2 {
        return Err(CoreError::Message(
            "se necesitan al menos 2 días de historial".into(),
        ));
    }
    const W: i32 = 1200;
    const H: i32 = 720;
    const S: i32 = 2;
    let sc = |v: i32| v * S;
    let mut img = lienzo((W * S) as u32, (H * S) as u32, BG);

    texto(
        &mut img,
        "REPORTE CAMBIARIO — VENEZUELA",
        sc(40),
        sc(62),
        108.0,
        TEXT,
    );
    texto(
        &mut img,
        "Dólar y Euro • últimos 30 días",
        sc(40),
        sc(104),
        60.0,
        MUTED,
    );

    let last = datos.last().unwrap();
    let bcv = numero(&last.bcv_usd);
    let eur = numero(&last.bcv_eur);
    let bin = numero(&last.binance_usdt);
    let brecha = if bcv > 0.0 {
        (bin - bcv) / bcv * 100.0
    } else {
        0.0
    };
    let prev = &datos[datos.len() - 2];
    let bcv_var = var_pct(bcv, numero(&prev.bcv_usd));
    let eur_var = var_pct(eur, numero(&prev.bcv_eur));
    let bin_var = var_pct(bin, numero(&prev.binance_usdt));

    let color_var = |v: f64| if v < 0.0 { RED } else { GREEN };
    let brecha_color = if brecha > 25.0 {
        RED
    } else if brecha > 10.0 {
        AMBER
    } else {
        GREEN
    };

    let mut metrico =
        |x: i32, label: &str, value: &str, badge: &str, accent: Rgba<u8>, badge_color: Rgba<u8>| {
            texto(&mut img, label, x, sc(172), 52.0, MUTED);
            texto(&mut img, value, x, sc(228), 80.0, accent);
            texto(&mut img, badge, x, sc(268), 44.0, badge_color);
        };
    metrico(
        sc(40),
        "BCV USD",
        &fmt(bcv, 2),
        &format!("{} vs ayer", badge(bcv_var)),
        BCV,
        color_var(bcv_var),
    );
    if eur > 0.0 {
        metrico(
            sc(330),
            "BCV EUR",
            &fmt(eur, 2),
            &format!("{} vs ayer", badge(eur_var)),
            EUR,
            color_var(eur_var),
        );
    } else {
        metrico(sc(330), "BCV EUR", "—", "sin datos", EUR, MUTED);
    }
    metrico(
        sc(620),
        "Binance P2P",
        &fmt(bin, 2),
        &format!("{} vs ayer", badge(bin_var)),
        BINANCE,
        color_var(bin_var),
    );
    metrico(
        sc(910),
        "Brecha",
        &format!("{}%", fmt(brecha, 2)),
        &format!("Dif. Bs. {}", fmt(bin - bcv, 2)),
        brecha_color,
        MUTED,
    );

    let (left, right) = (sc(110), sc(1160));
    let (top, bottom) = (sc(310), sc(590));
    let mut min_v = numero(&datos[0].bcv_usd);
    let mut max_v = min_v;
    for p in &datos {
        for v in [numero(&p.bcv_usd), numero(&p.binance_usdt)] {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        let e = numero(&p.bcv_eur);
        if e > 0.0 {
            min_v = min_v.min(e);
            max_v = max_v.max(e);
        }
    }
    let mut pad = (max_v - min_v) * 0.08;
    if pad == 0.0 {
        pad = 1.0;
    }
    min_v -= pad;
    max_v += pad;

    let y_of = |v: f64| bottom as f64 - (v - min_v) / (max_v - min_v) * (bottom - top) as f64;
    let x_of = |i: usize| {
        if datos.len() == 1 {
            left
        } else {
            left + i as i32 * (right - left) / (datos.len() as i32 - 1)
        }
    };

    for i in 0..=4 {
        let v = min_v + (max_v - min_v) * i as f64 / 4.0;
        let y = y_of(v) as i32;
        for x in left..right {
            pon(&mut img, x, y, GRID);
        }
        texto(&mut img, &fmt(v, 0), sc(40), y + sc(8), 44.0, MUTED);
    }

    let bcv_pts: Vec<(i32, i32)> = (0..datos.len())
        .map(|i| (x_of(i), y_of(numero(&datos[i].bcv_usd)) as i32))
        .collect();
    let bin_pts: Vec<(i32, i32)> = (0..datos.len())
        .map(|i| (x_of(i), y_of(numero(&datos[i].binance_usdt)) as i32))
        .collect();
    let eur_pts: Vec<(i32, i32)> = (0..datos.len())
        .map(|i| {
            let e = numero(&datos[i].bcv_eur);
            (x_of(i), y_of(if e > 0.0 { e } else { min_v }) as i32)
        })
        .collect();
    let eur_ok: Vec<bool> = datos.iter().map(|p| numero(&p.bcv_eur) > 0.0).collect();

    let mut area: Vec<(i32, i32)> = bcv_pts.clone();
    area.extend(bin_pts.iter().rev().copied());
    poligono_alpha(&mut img, &area, Rgba([0x93, 0xC5, 0xFD, 0x28]));

    for i in 1..bcv_pts.len() {
        linea(
            &mut img,
            bcv_pts[i - 1].0,
            bcv_pts[i - 1].1,
            bcv_pts[i].0,
            bcv_pts[i].1,
            sc(3),
            BCV,
        );
        linea(
            &mut img,
            bin_pts[i - 1].0,
            bin_pts[i - 1].1,
            bin_pts[i].0,
            bin_pts[i].1,
            sc(3),
            BINANCE,
        );
        if eur_ok[i] && eur_ok[i - 1] {
            linea(
                &mut img,
                eur_pts[i - 1].0,
                eur_pts[i - 1].1,
                eur_pts[i].0,
                eur_pts[i].1,
                sc(3),
                EUR,
            );
        }
    }

    let last_bcv = *bcv_pts.last().unwrap();
    let last_bin = *bin_pts.last().unwrap();
    circulo(&mut img, last_bcv.0, last_bcv.1, sc(5), BCV);
    circulo(&mut img, last_bin.0, last_bin.1, sc(5), BINANCE);
    let lb = format!("Bs. {}", fmt(numero(&datos.last().unwrap().bcv_usd), 2));
    etiqueta_linea(
        &mut img,
        &lb,
        last_bcv.0 - ancho(&lb, 44.0) - sc(30),
        last_bcv.1 + sc(10),
        44.0,
        BCV,
    );
    let ln = format!(
        "Bs. {}",
        fmt(numero(&datos.last().unwrap().binance_usdt), 2)
    );
    etiqueta_linea(
        &mut img,
        &ln,
        last_bin.0 - ancho(&ln, 44.0) - sc(30),
        last_bin.1 - sc(20),
        44.0,
        BINANCE,
    );
    if *eur_ok.last().unwrap() {
        let last_eur = *eur_pts.last().unwrap();
        circulo(&mut img, last_eur.0, last_eur.1, sc(8), EUR);
        let le = format!("Bs. {}", fmt(numero(&datos.last().unwrap().bcv_eur), 2));
        etiqueta_linea(
            &mut img,
            &le,
            last_eur.0 - ancho(&le, 44.0) - sc(30),
            last_eur.1 + sc(10),
            44.0,
            EUR,
        );
    }

    let step = (datos.len() / 6).max(1);
    for i in (0..datos.len()).step_by(step) {
        let lbl = etiqueta(&datos[i].date);
        texto(
            &mut img,
            &lbl,
            x_of(i) - ancho(&lbl, 44.0) / 2,
            bottom + sc(36),
            44.0,
            MUTED,
        );
    }

    circulo(&mut img, sc(100), sc(676), sc(9), BCV);
    texto(&mut img, "BCV USD", sc(118), sc(686), 48.0, TEXT);
    circulo(&mut img, sc(320), sc(676), sc(9), EUR);
    texto(&mut img, "BCV EUR", sc(338), sc(686), 48.0, TEXT);
    circulo(&mut img, sc(540), sc(676), sc(9), BINANCE);
    texto(&mut img, "Binance P2P", sc(558), sc(686), 48.0, TEXT);
    let pie = format!("{} VET • BCV + Binance", now.format("%d/%m/%Y %H:%M"));
    texto(
        &mut img,
        &pie,
        W * S - ancho(&pie, 36.0) - sc(40),
        sc(686),
        36.0,
        MUTED,
    );

    let final_img = image::imageops::resize(
        &img,
        W as u32,
        H as u32,
        image::imageops::FilterType::CatmullRom,
    );
    Ok(png(&final_img))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn punto(date: &str, bcv: f64, eur: f64, bin: f64) -> Punto {
        Punto {
            date: date.into(),
            bcv_usd: json!(bcv),
            bcv_eur: json!(eur),
            binance_usdt: json!(bin),
        }
    }

    #[test]
    fn selecciona_ordena_y_limpia() {
        let h = Historial {
            daily: vec![
                punto("2026-01-03", 100.0, 110.0, 120.0),
                punto("2026-01-01", 90.0, 95.0, 100.0),
            ],
            intraday: vec![
                punto("2026-01-02", 95.0, 100.0, 110.0),
                // Duplicado: gana el intradía.
                punto("2026-01-03", 101.0, 111.0, 121.0),
                // Sin Binance: se descarta.
                Punto {
                    date: "2026-01-04".into(),
                    bcv_usd: json!(105.0),
                    ..Default::default()
                },
            ],
        };
        let datos = seleccionar_datos(&h);
        assert_eq!(datos.len(), 3);
        assert_eq!(datos[0].date, "2026-01-01");
        assert_eq!(datos[2].date, "2026-01-03");
        assert_eq!(numero(&datos[2].bcv_usd), 101.0);
    }

    #[test]
    fn etiqueta_dd_mm() {
        assert_eq!(etiqueta("2026-11-24"), "24/11");
        assert_eq!(etiqueta("raro"), "raro");
    }

    #[test]
    fn formato_y_badge() {
        assert_eq!(fmt(1234567.89, 2), "1.234.567,89");
        assert_eq!(fmt(-1000.0, 0), "-1.000");
        assert_eq!(badge(1.5), "+1,50%");
        assert_eq!(badge(-2.0), "-2,00%");
    }

    #[test]
    fn genera_png_1200x720() {
        let h = Historial {
            daily: vec![
                punto("2026-01-01", 90.0, 95.0, 100.0),
                punto("2026-01-02", 95.0, 100.0, 110.0),
                punto("2026-01-03", 101.0, 111.0, 121.0),
            ],
            ..Default::default()
        };
        let now = Local.with_ymd_and_hms(2026, 1, 3, 12, 0, 0).unwrap();
        let data = chart_png(&h, now).unwrap();
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (1200, 720));

        let corto = Historial {
            daily: vec![punto("2026-01-01", 90.0, 95.0, 100.0)],
            ..Default::default()
        };
        assert!(chart_png(&corto, now).is_err());
    }
}
