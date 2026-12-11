//! `.paste`: sube texto a paste.rs con respaldo a 0x0.st. Réplica de
//! `addons/paste.go`.

use std::time::Duration;

use reqwest::blocking::Client;
use whatsbot_core::{Addon, Context, CoreError, Message, Result};

const PASTE_MAX_CHARS: usize = 100_000;

/// Addon de pegado de texto.
pub struct Paste {
    http: Client,
    rs_url: String,
    x0_url: String,
}

impl Paste {
    /// Addon con los servicios reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .expect("cliente HTTP válido"),
            rs_url: "https://paste.rs".into(),
            x0_url: "https://0x0.st".into(),
        }
    }

    /// Addon con cliente y URLs inyectados (tests).
    pub fn with(http: Client, rs_url: impl Into<String>, x0_url: impl Into<String>) -> Self {
        Self {
            http,
            rs_url: rs_url.into(),
            x0_url: x0_url.into(),
        }
    }

    /// Sube el texto plano a paste.rs.
    fn subir_rs(&self, texto: &str) -> Result<String> {
        let response = self
            .http
            .post(&self.rs_url)
            .header("User-Agent", "Mozilla/5.0")
            .body(texto.to_string())
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CoreError::Message(format!("paste.rs HTTP {status}")));
        }
        let out = response
            .text()
            .map_err(|err| CoreError::Message(err.to_string()))?
            .trim()
            .to_string();
        if !url_pattern(&out) {
            return Err(CoreError::Message(
                "Respuesta inesperada de paste.rs".into(),
            ));
        }
        Ok(out)
    }

    /// Sube el texto como archivo a 0x0.st (respaldo).
    fn subir_0x0(&self, texto: &str) -> Result<String> {
        let part = reqwest::blocking::multipart::Part::text(texto.to_string())
            .file_name("paste.txt")
            .mime_str("text/plain")
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let form = reqwest::blocking::multipart::Form::new().part("file", part);

        let response = self
            .http
            .post(&self.x0_url)
            .header("User-Agent", "Mozilla/5.0")
            .multipart(form)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CoreError::Message(format!("0x0.st HTTP {status}")));
        }
        let out = response
            .text()
            .map_err(|err| CoreError::Message(err.to_string()))?
            .trim()
            .to_string();
        if !url_pattern(&out) {
            return Err(CoreError::Message("Respuesta inesperada de 0x0.st".into()));
        }
        Ok(out)
    }
}

impl Default for Paste {
    fn default() -> Self {
        Self::new()
    }
}

fn url_pattern(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

impl Addon for Paste {
    fn commands(&self) -> Vec<String> {
        vec!["paste".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let quoted_text = ctx
            .quoted_message()
            .and_then(|quoted| quoted.conversation.clone())
            .unwrap_or_default();
        let mut text = quoted_text.trim().to_string();
        if text.is_empty() {
            text = ctx.args.join(" ").trim().to_string();
        }

        if text.is_empty() {
            ctx.react("⚠️")?;
            return ctx.send_quoted(
                &Message::text(
                    "📤 *Paste*\n\n• `.paste <texto>`\n• Responde a un mensaje con `.paste`",
                ),
                ctx.message.as_deref(),
            );
        }
        if text.chars().count() > PASTE_MAX_CHARS {
            ctx.react("❌")?;
            return ctx.send_quoted(
                &Message::text(format!("Máximo {PASTE_MAX_CHARS} caracteres.")),
                ctx.message.as_deref(),
            );
        }

        ctx.react("⏳")?;

        let link = match self.subir_rs(&text) {
            Ok(link) => link,
            Err(err) => {
                eprintln!("⚠️ [paste] respaldo a 0x0.st: {err}");
                match self.subir_0x0(&text) {
                    Ok(link) => link,
                    Err(err) => {
                        eprintln!("❌ [paste]: {err}");
                        return ctx.react("❌");
                    }
                }
            }
        };

        ctx.send_quoted(&Message::text(format!("📤 {link}")), ctx.message.as_deref())?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use whatsbot_core::message::{ContextInfo, ExtendedTextMessage, MessageInfo, ReceivedMessage};

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn quoted_ctx(c: &Arc<Capture>, cmd: &str, quoted: &str) -> Context {
        let mut ctx = c.ctx(cmd, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some(cmd.to_string()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(whatsbot_core::Message::text(quoted))),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn paste_commands() {
        assert_eq!(Paste::new().commands(), vec!["paste".to_string()]);
    }

    #[test]
    fn paste_sin_texto() {
        let c = Arc::new(Capture::default());
        Paste::new().handle(&c.ctx("paste", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("📤 *Paste*"));
    }

    #[test]
    fn paste_args() {
        let (url, handle) = serve_many(1, |_| {
            Response::ok("text/plain", b"https://paste.rs/abc\n".to_vec())
        });
        let paste = Paste::with(cliente(), &url, "http://127.0.0.1:1");
        let c = Arc::new(Capture::default());
        paste.handle(&c.ctx("paste", &["hola", "mundo"])).unwrap();

        let request = handle.join().unwrap().remove(0);
        assert!(request.ends_with("hola mundo"), "request={request:?}");
        assert_eq!(c.texts(), vec!["📤 https://paste.rs/abc".to_string()]);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn paste_usa_citado() {
        let (url, handle) = serve_many(1, |_| {
            Response::ok("text/plain", b"https://paste.rs/citado".to_vec())
        });
        let paste = Paste::with(cliente(), &url, "http://127.0.0.1:1");
        let c = Arc::new(Capture::default());
        paste
            .handle(&quoted_ctx(&c, "paste", "texto citado"))
            .unwrap();

        let request = handle.join().unwrap().remove(0);
        assert!(request.ends_with("texto citado"), "request={request:?}");
        assert_eq!(c.texts(), vec!["📤 https://paste.rs/citado".to_string()]);
    }

    #[test]
    fn paste_respaldo_0x0() {
        let (rs, _h1) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: b"boom".to_vec(),
        });
        let (x0, h2) = serve_many(1, |_| {
            Response::ok("text/plain", b"https://0x0.st/xyz\n".to_vec())
        });
        let paste = Paste::with(cliente(), &rs, &x0);
        let c = Arc::new(Capture::default());
        paste.handle(&c.ctx("paste", &["texto"])).unwrap();

        let request = h2.join().unwrap().remove(0);
        assert!(request.contains("paste.txt"), "request={request:?}");
        assert!(request.contains("texto"), "request={request:?}");
        assert_eq!(c.texts(), vec!["📤 https://0x0.st/xyz".to_string()]);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn paste_ambos_fallan() {
        let (rs, _h1) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: b"boom".to_vec(),
        });
        let (x0, _h2) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: b"boom".to_vec(),
        });
        let paste = Paste::with(cliente(), &rs, &x0);
        let c = Arc::new(Capture::default());
        paste.handle(&c.ctx("paste", &["texto"])).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);
        assert!(c.texts().is_empty());
    }

    #[test]
    fn paste_maximo_caracteres() {
        let c = Arc::new(Capture::default());
        let largo = "a".repeat(PASTE_MAX_CHARS + 1);
        Paste::new().handle(&c.ctx("paste", &[&largo])).unwrap();
        assert_eq!(c.reactions(), vec!["❌".to_string()]);
        assert_eq!(c.texts(), vec!["Máximo 100000 caracteres.".to_string()]);
    }
}
