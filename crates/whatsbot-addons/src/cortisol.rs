//! `.cor`: medidor de cortisol (broma). Réplica de `addons/cortisol.go`.

use std::sync::Arc;

use chrono::{DateTime, Local};
use image::Rgba;
use whatsbot_core::{Addon, Context, Result};

use crate::draw::{
    anillo, avatar, circulo, dibujar_avatar_circulo, lienzo, linea, png, texto_centrado,
};
use crate::shared::hash_porcentaje;

type NowFn = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;

/// Addon del medidor de cortisol.
pub struct Cortisol {
    now: NowFn,
}

impl Cortisol {
    /// Addon con el reloj real.
    pub fn new() -> Self {
        Self {
            now: Arc::new(Local::now),
        }
    }

    /// Addon con reloj inyectado (tests).
    pub fn with_clock(now: impl Fn() -> DateTime<Local> + Send + Sync + 'static) -> Self {
        Self { now: Arc::new(now) }
    }
}

impl Default for Cortisol {
    fn default() -> Self {
        Self::new()
    }
}

fn nombre_store(ctx: &Context, jid: &str) -> String {
    if let Some(store) = &ctx.store {
        if let Some(contacto) = store.get(jid) {
            for clave in ["notify", "name"] {
                if let Some(v) = contacto.get(clave).and_then(|v| v.as_str()) {
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    "Usuario".to_string()
}

/// Hash con fecha diaria.
pub fn porcentaje(usuario: &str, ahora: DateTime<Local>) -> i32 {
    hash_porcentaje(&format!("{usuario}{}", ahora.format("%Y:%m:%d")))
}

/// Texto según el porcentaje.
pub fn caption(percent: i32) -> &'static str {
    match percent {
        p if p < 20 => "Modo Zen...",
        p if p < 40 => "Todo chill 😌",
        p if p < 60 => "Normal 🤔",
        p if p < 80 => "Alerta alta 😬",
        _ => "Al máximo 🔥",
    }
}

/// Dibuja el velocímetro 800x500.
pub fn generar_imagen(percent: i32, nombre: &str) -> Vec<u8> {
    let mut img = lienzo(800, 500, Rgba([255, 255, 255, 255]));
    let (cx, cy, radio, grosor) = (400i32, 400i32, 220i32, 90i32);

    texto_centrado(
        &mut img,
        "CORTISOL LEVEL",
        cx,
        60,
        45.0,
        Rgba([0, 0, 0, 255]),
    );

    let segmentos: [(Rgba<u8>, f64, f64); 5] = [
        (Rgba([0x00, 0xb0, 0x50, 0xff]), 1.0, 1.2),
        (Rgba([0x92, 0xd0, 0x50, 0xff]), 1.2, 1.4),
        (Rgba([0xff, 0xc0, 0x00, 0xff]), 1.4, 1.6),
        (Rgba([0xff, 0x70, 0x00, 0xff]), 1.6, 1.8),
        (Rgba([0xff, 0x00, 0x00, 0xff]), 1.8, 2.0),
    ];
    for (color, start, end) in segmentos {
        anillo(
            &mut img,
            cx,
            cy,
            radio - grosor / 2,
            radio + grosor / 2,
            start * std::f64::consts::PI,
            end * std::f64::consts::PI,
            color,
        );
    }
    for i in 1..=4 {
        let ang = std::f64::consts::PI + i as f64 * 0.2 * std::f64::consts::PI;
        let x1 = cx + ((radio - grosor / 2) as f64 * ang.cos()) as i32;
        let y1 = cy + ((radio - grosor / 2) as f64 * ang.sin()) as i32;
        let x2 = cx + ((radio + grosor / 2 + 2) as f64 * ang.cos()) as i32;
        let y2 = cy + ((radio + grosor / 2 + 2) as f64 * ang.sin()) as i32;
        linea(&mut img, x1, y1, x2, y2, 10, Rgba([255, 255, 255, 255]));
    }

    let negro = Rgba([0, 0, 0, 255]);
    texto_centrado(&mut img, "LOW", 170, 280, 30.0, negro);
    texto_centrado(&mut img, "NORMAL", cx, 120, 30.0, negro);
    texto_centrado(&mut img, "HIGH", 635, 280, 30.0, negro);

    let aguja = std::f64::consts::PI + percent as f64 / 100.0 * std::f64::consts::PI;
    let ax = cx + ((radio - 30) as f64 * aguja.cos()) as i32;
    let ay = cy + ((radio - 30) as f64 * aguja.sin()) as i32;
    let oscuro = Rgba([0x33, 0x33, 0x33, 0xff]);
    linea(&mut img, cx, cy, ax, ay, 24, oscuro);

    circulo(&mut img, cx, cy, 40, oscuro);
    circulo(&mut img, cx, cy, 22, Rgba([255, 255, 255, 255]));
    circulo(&mut img, cx, cy, 12, oscuro);

    let av = avatar(100, nombre);
    dibujar_avatar_circulo(&mut img, &av, 30, 30, 100);
    png(&img)
}

impl Addon for Cortisol {
    fn commands(&self) -> Vec<String> {
        vec!["cor".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let sender = ctx.sender_jid().to_string();
        let mut target_user = sender;
        let mut target_name = ctx
            .message
            .as_ref()
            .map(|m| m.info.push_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Usuario".to_string());

        if let Some(info) = ctx.context_info() {
            if !info.mentioned_jid.is_empty() {
                target_user = info.mentioned_jid[0].clone();
                target_name = nombre_store(ctx, &target_user);
            } else if !info.participant.is_empty() {
                target_user = info.participant.clone();
                target_name = nombre_store(ctx, &target_user);
            }
        }

        ctx.react("🧠")?;
        let percent = porcentaje(&target_user, (self.now)());
        let data = generar_imagen(percent, &target_name);
        let texto = format!("*{target_name}* : *{percent}%* | {}", caption(percent));
        if let Err(err) = ctx.send_image(&data, &texto) {
            tracing::error!(error = %err, "cor: no se pudo enviar la imagen");
            return ctx.react("⚠️");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::TimeZone;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    fn ahora() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 24, 0, 0, 0).unwrap()
    }

    #[test]
    fn cortisol_commands() {
        assert_eq!(Cortisol::new().commands(), vec!["cor".to_string()]);
    }

    #[test]
    fn cortisol_porcentaje() {
        let a = porcentaje("58412345678@s.whatsapp.net", ahora());
        let b = porcentaje("58412345678@s.whatsapp.net", ahora());
        assert_eq!(a, b);
        assert!((0..=100).contains(&a));
    }

    #[test]
    fn cortisol_caption() {
        let casos = [
            (10, "Modo Zen..."),
            (30, "Todo chill 😌"),
            (50, "Normal 🤔"),
            (70, "Alerta alta 😬"),
            (90, "Al máximo 🔥"),
        ];
        for (pct, want) in casos {
            assert_eq!(caption(pct), want, "caption({pct})");
        }
    }

    #[test]
    fn cortisol_imagen() {
        let data = generar_imagen(50, "Ana");
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (800, 500));
    }

    #[test]
    fn cortisol_handle() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cor", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: whatsbot_core::Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: whatsbot_core::Jid::new(
                    "58412345678",
                    whatsbot_core::jid::DEFAULT_USER_SERVER,
                ),
                ..Default::default()
            },
            ..Default::default()
        }));

        Cortisol::with_clock(ahora).handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["🧠".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Usuario"), "caption={:?}", texts[0]);
        assert!(texts[0].contains('%'));
    }
}
