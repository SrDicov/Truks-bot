//! `.fx` / `.efecto`: efectos de imagen. Réplica de `addons/fx.go`.

use std::sync::Arc;

use image::{Rgba, RgbaImage};
use whatsbot_core::{Addon, Context, CoreError, Result};

const FX_MAX_BYTES: usize = 15 * 1024 * 1024;

const AYUDA: [&str; 7] = [
    "🎨 *Efectos de imagen*",
    "",
    "Responde a una imagen o sticker con:",
    "• `.fx blur` — desenfoque",
    "• `.fx gris` — blanco y negro",
    "• `.fx sepia` — tono vintage",
    "• `.fx espejo` — reflejo horizontal",
];

type DownloadFn = Arc<dyn Fn(&Context) -> Result<Vec<u8>> + Send + Sync>;

/// Addon de efectos de imagen.
pub struct Fx {
    download: DownloadFn,
}

impl Fx {
    /// Addon con descarga real desde el transporte.
    pub fn new() -> Self {
        Self {
            download: Arc::new(obtener_imagen),
        }
    }

    /// Addon con descarga inyectada (tests).
    pub fn with_download(
        download: impl Fn(&Context) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            download: Arc::new(download),
        }
    }
}

impl Default for Fx {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` si el efecto es uno de los soportados.
pub fn efecto_valido(efecto: &str) -> bool {
    matches!(efecto, "blur" | "gris" | "sepia" | "espejo")
}

/// Obtiene la imagen propia o la imagen/sticker citada (máx 15 MB).
fn obtener_imagen(ctx: &Context) -> Result<Vec<u8>> {
    let data = match &ctx.message {
        Some(message) if message.message.image.is_some() => ctx.download(&message.message)?,
        _ => {
            let Some(quoted) = ctx.quoted_message() else {
                return Ok(Vec::new());
            };
            if quoted.image.is_none() && quoted.sticker.is_none() {
                return Ok(Vec::new());
            }
            ctx.download_quoted()?
        }
    };
    if data.is_empty() || data.len() > FX_MAX_BYTES {
        return Ok(Vec::new());
    }
    Ok(data)
}

/// Aplica el efecto con la misma semántica que `sharp`.
pub fn aplicar(src: &RgbaImage, efecto: &str) -> Result<RgbaImage> {
    match efecto {
        "blur" => Ok(image::imageops::blur(src, 8.0)),
        "gris" => Ok(a_gris(src)),
        "sepia" => {
            let gris = a_gris(src);
            let mut out = gris.clone();
            for (x, y, pixel) in gris.enumerate_pixels() {
                let g = pixel[0] as u16;
                out.put_pixel(
                    x,
                    y,
                    Rgba([
                        g as u8,
                        (g * 220 / 255) as u8,
                        (g * 177 / 255) as u8,
                        pixel[3],
                    ]),
                );
            }
            Ok(out)
        }
        "espejo" => Ok(image::imageops::flip_horizontal(src)),
        otro => Err(CoreError::Message(format!("efecto desconocido: {otro}"))),
    }
}

fn a_gris(src: &RgbaImage) -> RgbaImage {
    let gris = image::imageops::grayscale(src);
    image::DynamicImage::ImageLuma8(gris).to_rgba8()
}

impl Addon for Fx {
    fn commands(&self) -> Vec<String> {
        vec!["fx".into(), "efecto".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let efecto = ctx
            .args
            .first()
            .map(|arg| arg.to_lowercase())
            .unwrap_or_default();
        if !efecto_valido(&efecto) {
            ctx.react("⚠️")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text(AYUDA.join("\n")),
                ctx.message.as_deref(),
            );
        }

        ctx.react("🔄")?;

        let input = (self.download)(ctx).unwrap_or_default();
        if input.is_empty() {
            let _ = ctx.react("❌");
            return ctx.send_quoted(
                &whatsbot_core::Message::text(
                    "No encontré imagen. Responde a una foto, imagen o sticker estático.",
                ),
                ctx.message.as_deref(),
            );
        }

        let src = match image::load_from_memory(&input) {
            Ok(img) => img.to_rgba8(),
            Err(err) => {
                let _ = ctx.react("❌");
                return Err(CoreError::Message(format!("fx: imagen inválida: {err}")));
            }
        };

        let out = match aplicar(&src, &efecto) {
            Ok(out) => out,
            Err(err) => {
                let _ = ctx.react("❌");
                return Err(err);
            }
        };

        let mut buf = Vec::new();
        if let Err(err) = image::DynamicImage::ImageRgba8(out)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        {
            let _ = ctx.react("❌");
            return Err(CoreError::Message(err.to_string()));
        }

        ctx.send_image(&buf, &format!("✨ {efecto}"))?;
        ctx.react("✨")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use std::sync::Mutex;

    fn imagen_4x4() -> RgbaImage {
        let mut src = RgbaImage::new(4, 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                src.put_pixel(x, y, Rgba([(10 * x) as u8, (20 * y) as u8, 30, 255]));
            }
        }
        src
    }

    #[test]
    fn fx_commands() {
        assert_eq!(
            Fx::new().commands(),
            vec!["fx".to_string(), "efecto".to_string()]
        );
    }

    #[test]
    fn fx_aplicar_efectos() {
        let src = imagen_4x4();

        let gris = aplicar(&src, "gris").unwrap();
        let pixel = gris.get_pixel(1, 1);
        assert_eq!(pixel[0], pixel[1]);
        assert_eq!(pixel[1], pixel[2]);

        let sepia = aplicar(&src, "sepia").unwrap();
        let pixel = sepia.get_pixel(2, 2);
        assert!(
            pixel[0] >= pixel[1] && pixel[1] >= pixel[2],
            "sepia={pixel:?}"
        );

        let espejo = aplicar(&src, "espejo").unwrap();
        assert_eq!(espejo.get_pixel(0, 0), src.get_pixel(3, 0));

        let blur = aplicar(&src, "blur").unwrap();
        assert_eq!(blur.dimensions(), src.dimensions());

        assert!(aplicar(&src, "nope").is_err());
    }

    #[test]
    fn fx_efecto_invalido() {
        let c = Arc::new(Capture::default());
        Fx::new().handle(&c.ctx("fx", &["brillo"])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Efectos de imagen"));
    }

    #[test]
    fn fx_sin_imagen() {
        let c = Arc::new(Capture::default());
        Fx::new().handle(&c.ctx("fx", &["blur"])).unwrap();
        assert_eq!(c.reactions(), vec!["🔄".to_string(), "❌".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No encontré imagen"));
    }

    #[test]
    fn fx_efecto_valido() {
        for efecto in ["blur", "gris", "sepia", "espejo"] {
            assert!(efecto_valido(efecto), "{efecto:?} debería ser válido");
        }
        assert!(!efecto_valido(""));
        assert!(!efecto_valido("BLUR"));
    }

    #[test]
    fn fx_envia_imagen_procesada() {
        let png = {
            let mut buf = Vec::new();
            image::DynamicImage::ImageRgba8(imagen_4x4())
                .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
                .unwrap();
            buf
        };
        let captions = Arc::new(Mutex::new(Vec::new()));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("fx", &["gris"]);
        ctx.send_hook = Some({
            let captions = captions.clone();
            Arc::new(move |msg: &whatsbot_core::Message| {
                if let Some(img) = &msg.image {
                    captions
                        .lock()
                        .unwrap()
                        .push(img.caption.clone().unwrap_or_default());
                }
                Ok(())
            })
        });
        Fx::with_download(move |_| Ok(png.clone()))
            .handle(&ctx)
            .unwrap();
        assert_eq!(
            captions.lock().unwrap().clone(),
            vec!["✨ gris".to_string()]
        );
    }
}
