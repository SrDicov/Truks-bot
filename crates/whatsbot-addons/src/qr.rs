//! `.qr`: generación y lectura de códigos QR. Réplica de `addons/qr.go`.

use std::sync::Arc;

use image::{Rgba, RgbaImage};
use whatsbot_core::{Addon, Context, CoreError, Result};

const QR_MAX_TEXT: usize = 1000;
const QR_MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const QR_MAX_DECODED: usize = 1500;
const QR_SCALES: [u32; 7] = [1200, 800, 1600, 2000, 600, 2400, 0];

type Img = RgbaImage;
type EncodeFn = Arc<dyn Fn(&str) -> Result<Vec<u8>> + Send + Sync>;
type DecodeFn = Arc<dyn Fn(&Img) -> Result<String> + Send + Sync>;

/// Addon de códigos QR.
pub struct Qr {
    encode: EncodeFn,
    decode: DecodeFn,
}

impl Qr {
    /// Addon con codificación/decodificación reales.
    pub fn new() -> Self {
        Self {
            encode: Arc::new(qr_encode_real),
            decode: Arc::new(qr_decode_real),
        }
    }

    /// Addon con codificador/decodificador inyectados (tests).
    pub fn with(
        encode: impl Fn(&str) -> Result<Vec<u8>> + Send + Sync + 'static,
        decode: impl Fn(&Img) -> Result<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            encode: Arc::new(encode),
            decode: Arc::new(decode),
        }
    }

    fn fail(ctx: &Context, err: Option<&CoreError>) -> Result<()> {
        if let Some(err) = err {
            eprintln!("❌ [qr]: {err}");
        }
        ctx.react("❌")
    }

    fn decode_buffer(&self, buffer: &[u8]) -> Result<String> {
        let img = image::load_from_memory(buffer)
            .map_err(|err| CoreError::Message(err.to_string()))?
            .to_rgba8();
        for side in QR_SCALES {
            let candidate = if side > 0 {
                qr_fit_inside(&img, side)
            } else {
                img.clone()
            };
            if let Ok(data) = (self.decode)(&candidate) {
                if !data.is_empty() {
                    return Ok(data);
                }
            }
        }
        let gris = image::imageops::grayscale(&img);
        let gris = image::DynamicImage::ImageLuma8(gris).to_rgba8();
        if let Ok(data) = (self.decode)(&gris) {
            if !data.is_empty() {
                return Ok(data);
            }
        }
        Ok(String::new())
    }
}

impl Default for Qr {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Qr {
    fn commands(&self) -> Vec<String> {
        vec!["qr".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let text = ctx.args.join(" ").trim().to_string();

        if text.is_empty() {
            let (buffer, has_image) = qr_source_image(ctx)?;
            if !has_image || buffer.is_empty() {
                ctx.react("⚠️")?;
                return ctx.reply(
                    "📱 *Códigos QR*\n\n• `.qr <texto o url>` → genera un QR\n• Responde a una imagen con `.qr` → lee su contenido",
                );
            }
            if buffer.len() > QR_MAX_IMAGE_BYTES {
                ctx.react("⚠️")?;
                return ctx.reply("❌ Imagen demasiado grande (máx 16MB).");
            }
            ctx.react("🔍")?;
            let decoded = match self.decode_buffer(&buffer) {
                Ok(decoded) => decoded,
                Err(err) => return Self::fail(ctx, Some(&err)),
            };
            let clean = qr_clean(&decoded);
            if clean.is_empty() {
                ctx.react("❌")?;
                return ctx.reply(
                    "No encontré ningún QR legible en esa imagen. Acércala, mejora la luz o mándala en mejor calidad.",
                );
            }
            ctx.react("✅")?;
            let clean = if qr_js_length(&clean) > QR_MAX_DECODED {
                format!("{}…", qr_truncate(&clean, QR_MAX_DECODED))
            } else {
                clean
            };
            return ctx.reply(&format!("🔓 *Contenido del QR:*\n\n{clean}"));
        }

        if qr_js_length(&text) > QR_MAX_TEXT {
            ctx.react("⚠️")?;
            return ctx.reply(&format!("❌ Máximo {QR_MAX_TEXT} caracteres."));
        }

        ctx.react("⏳")?;
        let png = match (self.encode)(&text) {
            Ok(png) => png,
            Err(err) => return Self::fail(ctx, Some(&err)),
        };
        if let Err(err) = ctx.send_image(
            &png,
            &format!("📱 QR de {} caracteres", qr_js_length(&text)),
        ) {
            return Self::fail(ctx, Some(&err));
        }
        ctx.react("✅")
    }
}

/// Imagen adjunta al mensaje o citada.
fn qr_source_image(ctx: &Context) -> Result<(Vec<u8>, bool)> {
    if let Some(message) = &ctx.message {
        if message.message.image.is_some() {
            let data = ctx.download(&message.message)?;
            return Ok((data, true));
        }
    }
    if let Some(quoted) = ctx.quoted_message() {
        if quoted.image.is_some() {
            let data = ctx.download_quoted()?;
            return Ok((data, true));
        }
    }
    Ok((Vec::new(), false))
}

/// Normaliza saltos de línea y elimina bytes nulos.
pub fn qr_clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "")
        .trim()
        .to_string()
}

/// Imita `String.length` de JavaScript (unidades UTF-16).
pub fn qr_js_length(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Recorta a `units` unidades UTF-16 sin partir un carácter.
pub fn qr_truncate(s: &str, units: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in s.chars() {
        let len = c.len_utf16();
        if used + len > units {
            break;
        }
        out.push(c);
        used += len;
    }
    out
}

/// Reescala para que quepa en `side`, sin agrandar.
fn qr_fit_inside(img: &Img, side: u32) -> Img {
    let max_dim = img.width().max(img.height());
    if max_dim > side && max_dim > 0 {
        let scale = side as f64 / max_dim as f64;
        let w = (img.width() as f64 * scale) as u32;
        let h = (img.height() as f64 * scale) as u32;
        image::imageops::resize(
            img,
            w.max(1),
            h.max(1),
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        img.clone()
    }
}

fn qr_encode_real(text: &str) -> Result<Vec<u8>> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M)
        .map_err(|err| CoreError::Message(err.to_string()))?;
    let modules = code.to_colors();
    let width = code.width() as u32;
    const QUIET: u32 = 4;
    let total_modules = width + QUIET * 2;
    const SIZE: u32 = 640;
    let mut img = Img::from_pixel(SIZE, SIZE, Rgba([255, 255, 255, 255]));
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mx = x * total_modules / SIZE;
            let my = y * total_modules / SIZE;
            if mx < QUIET || my < QUIET || mx >= QUIET + width || my >= QUIET + width {
                continue;
            }
            let module = modules[((my - QUIET) * width + (mx - QUIET)) as usize];
            if module == qrcode::Color::Dark {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
    }
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .map_err(|err| CoreError::Message(err.to_string()))?;
    Ok(buf)
}

fn qr_decode_real(img: &Img) -> Result<String> {
    let gris = image::imageops::grayscale(img);
    let mut prepared = rqrr::PreparedImage::prepare(gris);
    for grid in prepared.detect_grids() {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() {
                return Ok(content);
            }
        }
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::testutil::Capture;

    #[test]
    fn qr_commands() {
        assert_eq!(Qr::new().commands(), vec!["qr".to_string()]);
    }

    #[test]
    fn qr_genera_imagen() {
        let qr = Qr::with(
            |text| {
                assert_eq!(text, "hola mundo");
                Ok(b"\x89PNG\r\n\x1a\nfake".to_vec())
            },
            |_| Ok(String::new()),
        );
        let c = Arc::new(Capture::default());
        qr.handle(&c.ctx("qr", &["hola", "mundo"])).unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let caption = messages[0]
            .image
            .as_ref()
            .and_then(|img| img.caption.clone())
            .unwrap_or_default();
        assert!(
            caption.contains("QR de 10 caracteres"),
            "caption={caption:?}"
        );
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn qr_ayuda_sin_argumentos() {
        let c = Arc::new(Capture::default());
        Qr::new().handle(&c.ctx("qr", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Códigos QR"));
        assert!(texts[0].contains(".qr <texto o url>"));
    }

    #[test]
    fn qr_texto_demasiado_largo() {
        let c = Arc::new(Capture::default());
        let largo = "a".repeat(QR_MAX_TEXT + 1);
        Qr::new().handle(&c.ctx("qr", &[&largo])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Máximo 1000 caracteres"));
    }

    #[test]
    fn qr_falla_encode() {
        let qr = Qr::with(
            |_| Err(CoreError::Message("boom".into())),
            |_| Ok(String::new()),
        );
        let c = Arc::new(Capture::default());
        qr.handle(&c.ctx("qr", &["hola"])).unwrap();
        let reactions = c.reactions();
        assert_eq!(reactions.last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn qr_decode_buffer_real() {
        let qr = Qr::new();
        let png = (qr.encode)("https://ejemplo.test/qr").unwrap();
        let got = qr.decode_buffer(&png).unwrap();
        assert_eq!(got, "https://ejemplo.test/qr");
    }

    #[test]
    fn qr_js_length_surrogates() {
        assert_eq!(qr_js_length("hola"), 4);
        assert_eq!(
            qr_js_length("😺"),
            2,
            "un emoji fuera del BMP ocupa 2 unidades"
        );
    }

    #[test]
    fn qr_decode_buffer_invalido() {
        let qr = Qr::new();
        assert!(qr.decode_buffer(b"no es una imagen").is_err());
    }

    #[test]
    fn qr_clean_normaliza() {
        assert_eq!(qr_clean("\0hola\r\nmundo\r"), "hola\nmundo");
    }

    #[test]
    fn qr_truncate_respeta_surrogates() {
        assert_eq!(qr_truncate("a😺b", 3), "a😺");
        assert_eq!(qr_truncate("a😺b", 2), "a");
    }

    fn png_de(ancho: u32, alto: u32) -> Vec<u8> {
        let img = Img::from_pixel(ancho, alto, Rgba([10, 20, 30, 255]));
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    fn ctx_con_imagen_adjunta(c: &Arc<Capture>) -> Context {
        use whatsbot_core::message::{MediaMessage, MessageInfo, ReceivedMessage};
        use whatsbot_core::{Jid, Message};

        let mut ctx = c.ctx("qr", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            message: Message {
                image: Some(MediaMessage {
                    mimetype: Some("image/png".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn qr_decode_buffer_prueba_escalas_y_gris() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Falla en las 7 escalas y acierta solo en la pasada en gris final.
        let llamadas = Arc::new(AtomicUsize::new(0));
        let n = llamadas.clone();
        let qr = Qr::with(
            |_| Ok(Vec::new()),
            move |img| {
                assert_eq!(img.width(), img.height());
                if n.fetch_add(1, Ordering::SeqCst) < QR_SCALES.len() {
                    return Err(CoreError::Message("no legible".into()));
                }
                Ok("leído en gris".into())
            },
        );
        // 700 px: fuerza el reescalado en la escala de 600.
        let png = png_de(700, 700);
        assert_eq!(qr.decode_buffer(&png).unwrap(), "leído en gris");
        assert_eq!(llamadas.load(Ordering::SeqCst), QR_SCALES.len() + 1);
    }

    #[test]
    fn qr_decode_buffer_sin_contenido() {
        let qr = Qr::with(|_| Ok(Vec::new()), |_| Ok(String::new()));
        assert_eq!(qr.decode_buffer(&png_de(10, 10)).unwrap(), "");
    }

    #[test]
    fn qr_lee_imagen_adjunta_y_recorta() {
        let largo = "x".repeat(QR_MAX_DECODED + 10);
        let esperado = largo.clone();
        let qr = Qr::with(|_| Ok(Vec::new()), move |_| Ok(esperado.clone()));
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con_imagen_adjunta(&c);
        ctx.download_hook = Some(Arc::new(|_| Ok(png_de(10, 10))));
        qr.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["🔍".to_string(), "✅".to_string()]);
        let texto = &c.texts()[0];
        assert!(texto.contains("Contenido del QR"), "texto={texto}");
        assert!(texto.ends_with('…'), "debía recortarse");
    }

    #[test]
    fn qr_lee_imagen_citada() {
        use whatsbot_core::message::{
            ContextInfo, ExtendedTextMessage, MediaMessage, MessageInfo, ReceivedMessage,
        };
        use whatsbot_core::{Jid, Message};

        let qr = Qr::with(|_| Ok(Vec::new()), |_| Ok("desde la cita".into()));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("qr", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(Message {
                            image: Some(MediaMessage::default()),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        ctx.download_hook = Some(Arc::new(|_| Ok(png_de(10, 10))));
        qr.handle(&ctx).unwrap();
        assert!(c.texts()[0].contains("desde la cita"), "{:?}", c.texts());
    }

    #[test]
    fn qr_imagen_demasiado_grande() {
        let qr = Qr::with(|_| Ok(Vec::new()), |_| Ok(String::new()));
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con_imagen_adjunta(&c);
        ctx.download_hook = Some(Arc::new(|_| Ok(vec![0u8; QR_MAX_IMAGE_BYTES + 1])));
        qr.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        assert!(c.texts()[0].contains("demasiado grande"));
    }

    #[test]
    fn qr_error_y_vacio_al_decodificar() {
        let qr = Qr::with(|_| Ok(Vec::new()), |_| Ok(String::new()));
        let c = Arc::new(Capture::default());

        // Imagen inválida: no se puede decodificar.
        let mut ctx = ctx_con_imagen_adjunta(&c);
        ctx.download_hook = Some(Arc::new(|_| Ok(b"no es imagen".to_vec())));
        qr.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Imagen válida pero sin QR: se informa al usuario.
        let mut ctx = ctx_con_imagen_adjunta(&c);
        ctx.download_hook = Some(Arc::new(|_| Ok(png_de(10, 10))));
        qr.handle(&ctx).unwrap();
        assert!(c.texts().iter().any(|t| t.contains("No encontré")));
    }

    #[test]
    fn qr_falla_envio_imagen() {
        let qr = Qr::with(|_| Ok(b"png".to_vec()), |_| Ok(String::new()));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("qr", &["hola"]);
        ctx.send_hook = Some(Arc::new(|_| Err(CoreError::Message("sin red".into()))));
        qr.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }
}
