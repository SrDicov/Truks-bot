//! `.ocr`: extracción de texto de imágenes; tesseract local y api.ocr.space de
//! respaldo. Réplica de `addons/ocr.go`.

use std::sync::Arc;
use std::time::Duration;

use reqwest::blocking::Client;
use whatsbot_core::{Addon, Context, CoreError, Result};

type LocalFn = Arc<dyn Fn(&[u8]) -> Result<String> + Send + Sync>;

/// Addon de OCR.
pub struct Ocr {
    http: Client,
    url: String,
    api_key: String,
    local: LocalFn,
}

impl Ocr {
    /// Addon con la API real y la clave del entorno.
    pub fn new() -> Self {
        let api_key = resolve_api_key(std::env::var("OCR_SPACE_KEY").ok().as_deref()).to_string();
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .expect("cliente HTTP válido"),
            url: "https://api.ocr.space/parse/image".into(),
            api_key,
            local: Arc::new(tesseract_local),
        }
    }

    /// Addon con cliente, URL y clave inyectados (tests).
    pub fn with(http: Client, url: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            http,
            url: url.into(),
            api_key: api_key.into(),
            local: Arc::new(|_| Err(CoreError::Message("sin motor local".into()))),
        }
    }

    /// Sustituye el motor OCR local (tests).
    pub fn with_local(
        mut self,
        local: impl Fn(&[u8]) -> Result<String> + Send + Sync + 'static,
    ) -> Self {
        self.local = Arc::new(local);
        self
    }
}

/// OCR local público (tesseract) para reutilizar desde `chat`.
pub fn tesseract_local_pub(data: &[u8]) -> Result<String> {
    tesseract_local(data)
}

/// OCR local con tesseract (español + inglés).
fn tesseract_local(data: &[u8]) -> Result<String> {
    let dir = std::env::temp_dir().join(format!(
        "ocr_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir)?;
    let img = dir.join("in.png");
    let resultado = (|| -> Result<String> {
        std::fs::write(&img, data)?;
        let args: Vec<String> = vec![
            img.to_string_lossy().to_string(),
            "stdout".into(),
            "-l".into(),
            "spa+eng".into(),
        ];
        // Alpine expone `tesseract-ocr` (alias); Debian/Ubuntu solo `tesseract`.
        let salida = match crate::sa::run_timeout(
            "tesseract-ocr",
            &args,
            std::time::Duration::from_secs(60),
        ) {
            Ok(s) => Ok(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                crate::sa::run_timeout("tesseract", &args, std::time::Duration::from_secs(60))
            }
            Err(e) => Err(e),
        }
        .map_err(|err| CoreError::Message(format!("tesseract: {err}")))?;
        if !salida.status.success() {
            return Err(CoreError::Message(format!(
                "tesseract: {} ({})",
                salida.status,
                String::from_utf8_lossy(&salida.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&salida.stdout).trim().to_string())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    resultado
}

impl Default for Ocr {
    fn default() -> Self {
        Self::new()
    }
}

/// Clave de la API: la del entorno o `helloworld`.
pub fn resolve_api_key(value: Option<&str>) -> &str {
    match value {
        Some(v) if !v.is_empty() => v,
        _ => "helloworld",
    }
}

#[derive(serde::Deserialize)]
struct ParsedResult {
    #[serde(default, rename = "ParsedText")]
    parsed_text: String,
}

#[derive(serde::Deserialize)]
struct Respuesta {
    #[serde(default, rename = "ParsedResults")]
    parsed_results: Vec<ParsedResult>,
    #[serde(default, rename = "ErrorMessage")]
    error_message: String,
}

/// Extrae el primer resultado textual no vacío.
pub fn parsear_texto(raw: &[u8]) -> Result<String> {
    let parsed: Respuesta =
        serde_json::from_slice(raw).map_err(|err| CoreError::Message(err.to_string()))?;
    let _ = parsed.error_message;
    Ok(parsed
        .parsed_results
        .first()
        .map(|r| r.parsed_text.trim().to_string())
        .unwrap_or_default())
}

/// Construye el formulario multipart igual que `ocr.js`.
pub fn ocr_multipart(buffer: &[u8], mimetype: &str, api_key: &str) -> Result<(Vec<u8>, String)> {
    let boundary = format!(
        "----whatsbotboundary{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let mimetype = if mimetype.is_empty() {
        "image/jpeg"
    } else {
        mimetype
    };

    let mut body: Vec<u8> = Vec::new();
    let cabecera = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"image.jpg\"\r\nContent-Type: {mimetype}\r\n\r\n"
    );
    body.extend_from_slice(cabecera.as_bytes());
    body.extend_from_slice(buffer);
    body.extend_from_slice(b"\r\n");
    for (clave, valor) in [
        ("language", "spa"),
        ("detectOrientation", "true"),
        ("isOverlayRequired", "false"),
        ("apikey", api_key),
    ] {
        let campo = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{clave}\"\r\n\r\n{valor}\r\n"
        );
        body.extend_from_slice(campo.as_bytes());
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    Ok((body, format!("multipart/form-data; boundary={boundary}")))
}

impl Addon for Ocr {
    fn commands(&self) -> Vec<String> {
        vec!["ocr".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let mut buffer = Vec::new();
        let mut mimetype = String::new();

        if let Some(message) = &ctx.message {
            if let Some(image) = &message.message.image {
                mimetype = image.mimetype.clone().unwrap_or_default();
                buffer = ctx.download(&message.message)?;
            }
        } else if let Some(quoted) = ctx.quoted_message() {
            if let Some(image) = &quoted.image {
                mimetype = image.mimetype.clone().unwrap_or_default();
                buffer = ctx.download_quoted()?;
            }
        }

        if buffer.is_empty() {
            return ctx.reply(
                "❌ Por favor envía una imagen o responde a un mensaje con imagen usando el comando ocr",
            );
        }
        if buffer.len() > 10 * 1024 * 1024 {
            return ctx.reply("❌ La imagen es demasiado grande (máximo 10 MB).");
        }

        // Motor local primero: sin clave ni red. Si falla, se usa la API.
        if let Ok(texto) = (self.local)(&buffer) {
            let texto = texto.trim();
            if !texto.is_empty() {
                ctx.react("✅")?;
                return ctx.reply(&format!("📝 *Texto extraído:*\n\n{texto}"));
            }
        }

        let (body, content_type) = match ocr_multipart(&buffer, &mimetype, &self.api_key) {
            Ok(result) => result,
            Err(err) => {
                let _ = ctx.react("❌");
                return ctx.reply(&format!("❌ Error al procesar: {err}"));
            }
        };

        let response = match self
            .http
            .post(&self.url)
            .header("Content-Type", content_type)
            .body(body)
            .send()
        {
            Ok(response) => response,
            Err(err) => {
                let _ = ctx.react("❌");
                return ctx.reply(&format!("❌ Error al procesar: {err}"));
            }
        };
        let status = response.status().as_u16();
        let raw = match response.bytes() {
            Ok(raw) => raw,
            Err(err) => {
                let _ = ctx.react("❌");
                return ctx.reply(&format!("❌ Error al procesar: {err}"));
            }
        };
        if !(200..300).contains(&status) {
            let _ = ctx.react("❌");
            return ctx.reply(&format!(
                "❌ Error al procesar: HTTP error! status: {status}"
            ));
        }

        let texto = match parsear_texto(&raw) {
            Ok(texto) => texto,
            Err(_) => {
                let _ = ctx.react("❌");
                return ctx.reply("❌ Error al procesar la imagen.");
            }
        };
        if texto.is_empty() {
            let _ = ctx.react("❌");
            return ctx.reply("❌ No se detectó texto en la imagen.");
        }
        ctx.react("✅")?;
        ctx.reply(&format!("📝 *Texto extraído:*\n\n{texto}"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;

    #[test]
    fn ocr_commands() {
        assert_eq!(Ocr::new().commands(), vec!["ocr".to_string()]);
    }

    #[test]
    fn ocr_parsear_texto() {
        let texto =
            parsear_texto(br#"{"ParsedResults":[{"ParsedText":"  hola mundo  "}]}"#).unwrap();
        assert_eq!(texto, "hola mundo");
        let texto = parsear_texto(br#"{"ParsedResults":[]}"#).unwrap();
        assert_eq!(texto, "");
        assert!(parsear_texto(b"no json").is_err());
    }

    #[test]
    fn ocr_multipart_campos() {
        let (body, content_type) = ocr_multipart(b"imagen", "image/png", "clave").unwrap();
        assert!(content_type.starts_with("multipart/form-data"));
        let texto = String::from_utf8_lossy(&body);
        for want in [
            "name=\"file\"",
            "image.jpg",
            "language",
            "spa",
            "apikey",
            "clave",
            "detectOrientation",
        ] {
            assert!(texto.contains(want), "multipart sin {want:?}");
        }
    }

    #[test]
    fn ocr_api_key() {
        assert_eq!(resolve_api_key(None), "helloworld");
        assert_eq!(resolve_api_key(Some("")), "helloworld");
        assert_eq!(resolve_api_key(Some("secreta")), "secreta");
    }

    #[test]
    fn ocr_flujo_con_imagen() {
        use crate::testserver::{Response, serve_many};
        use whatsbot_core::message::{MediaMessage, MessageInfo, ReceivedMessage};

        let (server, handle) = serve_many(1, |peticion| {
            assert!(peticion.contains("multipart/form-data"), "{peticion}");
            assert!(peticion.contains("apikey"), "{peticion}");
            Response::ok(
                "application/json",
                br#"{"ParsedResults":[{"ParsedText":"hola desde OCR"}]}"#.to_vec(),
            )
        });

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("ocr", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                image: Some(MediaMessage {
                    mimetype: Some("image/png".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        ctx.download_hook = Some(Arc::new(|_| Ok(b"imagen".to_vec())));

        let http = reqwest::blocking::Client::builder().build().unwrap();
        Ocr::with(http, server, "clave").handle(&ctx).unwrap();
        handle.join().unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("hola desde OCR"), "{textos:?}");
        assert_eq!(c.reactions(), vec!["✅".to_string()]);
    }

    #[test]
    fn ocr_sin_imagen() {
        let c = Arc::new(Capture::default());
        Ocr::new().handle(&c.ctx("ocr", &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("envía una imagen"));
    }

    #[test]
    fn ocr_local_evita_la_api() {
        use whatsbot_core::message::{MediaMessage, MessageInfo, ReceivedMessage};

        let http = reqwest::blocking::Client::builder().build().unwrap();
        // URL muerta: si se llamara a la API, fallaría.
        let addon = Ocr::with(http, "http://127.0.0.1:1", "clave")
            .with_local(|_| Ok("texto local".to_string()));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("ocr", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            },
        }));
        ctx.download_hook = Some(Arc::new(|_| Ok(b"imagen".to_vec())));
        addon.handle(&ctx).unwrap();
        assert!(c.texts()[0].contains("texto local"), "{:?}", c.texts());
        assert_eq!(c.reactions(), vec!["✅".to_string()]);
    }

    #[test]
    fn tesseract_local_real() {
        // Imagen en blanco: tesseract responde sin texto.
        let img = image::RgbaImage::from_pixel(20, 20, image::Rgba([255, 255, 255, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(tesseract_local(&png).unwrap(), "");
        // Datos que no son imagen: error del motor.
        assert!(tesseract_local(b"no es imagen").is_err());
    }
}
