//! `.acortar` / `.short`: acortador de enlaces con respaldo. Réplica de
//! `addons/acortar.go`.

use std::io::Read;
use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use whatsbot_core::{Addon, Context, CoreError, Message, Result};

/// Addon acortador de enlaces.
pub struct Acortar {
    http: Client,
    api_base: String,
    fallback_base: String,
}

impl Acortar {
    /// Addon con los servicios reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .expect("cliente HTTP válido"),
            api_base: "https://is.gd/create.php".into(),
            fallback_base: "https://tinyurl.com/api-create.php".into(),
        }
    }

    /// Addon con cliente y servicios inyectados (tests).
    pub fn with(
        http: Client,
        api_base: impl Into<String>,
        fallback_base: impl Into<String>,
    ) -> Self {
        Self {
            http,
            api_base: api_base.into(),
            fallback_base: fallback_base.into(),
        }
    }

    fn get(&self, target: &str) -> Result<reqwest::blocking::Response> {
        self.http
            .get(target)
            .header("User-Agent", "Mozilla/5.0")
            .header("Accept", "*/*")
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))
    }

    fn is_gd(&self, target: &str) -> Result<String> {
        let api = format!("{}?format=json&url={}", self.api_base, encode(target));
        let response = self.get(&api)?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        response
            .take(8192)
            .read_to_end(&mut body)
            .map_err(|err| CoreError::Message(err.to_string()))?;

        #[derive(Deserialize)]
        struct Parsed {
            #[serde(default)]
            shorturl: String,
            #[serde(default)]
            errormessage: String,
        }
        let parsed: Parsed = serde_json::from_slice(&body).map_err(|_| {
            CoreError::Message(format!(
                "is.gd responded HTTP {status} with non-JSON: {}",
                recortar(String::from_utf8_lossy(&body).trim(), 80)
            ))
        })?;
        if parsed.shorturl.is_empty() {
            let message = if parsed.errormessage.is_empty() {
                "is.gd rechazó el enlace".to_string()
            } else {
                parsed.errormessage
            };
            return Err(CoreError::Message(message));
        }
        Ok(parsed.shorturl)
    }

    fn alternativo(&self, target: &str) -> Result<String> {
        let api = format!("{}?url={}", self.fallback_base, encode(target));
        let response = self.get(&api)?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        response
            .take(4096)
            .read_to_end(&mut body)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let short = String::from_utf8_lossy(&body).trim().to_string();
        if !tiene_esquema(&short) {
            return Err(CoreError::Message(format!(
                "alternativo responded HTTP {status} with unexpected body: {:?}",
                recortar(&short, 80)
            )));
        }
        Ok(short)
    }

    fn error(&self, ctx: &Context, err: CoreError) -> Result<()> {
        eprintln!("❌ [acortar]: {err}");
        let _ = ctx.react("❌");
        ctx.send_quoted(
            &Message::text("❌ No pude acortar el enlace. Inténtalo de nuevo en unos minutos."),
            ctx.message.as_deref(),
        )
    }
}

impl Default for Acortar {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` si el texto empieza por `http://` o `https://` (sin distinguir caso).
fn tiene_esquema(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Igual que `url.QueryEscape`.
fn encode(raw: &str) -> String {
    crate::shared::query_escape(raw)
}

/// Primer token, `https://` por defecto y validación con URL.
fn normalizar(texto: &str) -> Option<String> {
    let raw = texto.split_whitespace().next().unwrap_or("");
    if raw.is_empty() {
        return None;
    }
    let raw = if tiene_esquema(raw) {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let parsed = url::Url::parse(&raw).ok()?;
    if parsed.host_str().unwrap_or("").is_empty() {
        return None;
    }
    Some(raw)
}

/// Recorta a `max` caracteres añadiendo `…`.
fn recortar(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    } else {
        s.to_string()
    }
}

impl Addon for Acortar {
    fn commands(&self) -> Vec<String> {
        vec!["acortar".into(), "short".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let mut texto = ctx.args.join(" ");
        if texto.trim().is_empty() {
            if let Some(quoted) = ctx.quoted_message() {
                texto = quoted.conversation.clone().unwrap_or_default();
                if texto.is_empty() {
                    texto = quoted
                        .extended_text
                        .as_ref()
                        .and_then(|ext| ext.text.clone())
                        .unwrap_or_default();
                }
            }
        }

        if texto.trim().is_empty() {
            ctx.react("⚠️")?;
            return ctx.send_quoted(
                &Message::text("🔗 *Acortador*\n\nUso: `.acortar https://enlace-largo.com`"),
                ctx.message.as_deref(),
            );
        }

        let Some(target) = normalizar(&texto) else {
            ctx.react("❌")?;
            return ctx.send_quoted(
                &Message::text("Ese enlace no parece válido."),
                ctx.message.as_deref(),
            );
        };

        ctx.react("⏳")?;

        let short = match self.is_gd(&target) {
            Ok(short) => short,
            Err(err) => {
                eprintln!("⚠️ [acortar] is.gd falló ({err}); usando alternativo");
                match self.alternativo(&target) {
                    Ok(short) => short,
                    Err(err) => return self.error(ctx, err),
                }
            }
        };
        if short.is_empty() {
            return self.error(
                ctx,
                CoreError::Message("sin respuesta de los acortadores".into()),
            );
        }

        ctx.send_quoted(
            &Message::text(format!("🔗 {short}")),
            ctx.message.as_deref(),
        )?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, MediaMessage, MessageInfo, ReceivedMessage,
    };

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn setup<F>(count: usize, respond: F) -> (String, std::thread::JoinHandle<Vec<String>>)
    where
        F: Fn(&str) -> Response + Send + 'static,
    {
        serve_many(count, respond)
    }

    fn quoted_ctx(c: &Arc<crate::testutil::Capture>, cmd: &str, quoted: &str) -> Context {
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
    fn acortar_commands() {
        assert_eq!(
            Acortar::new().commands(),
            vec!["acortar".to_string(), "short".to_string()]
        );
    }

    #[test]
    fn acortar_sin_argumentos() {
        let c = Arc::new(crate::testutil::Capture::default());
        Acortar::new().handle(&c.ctx("acortar", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Uso: `.acortar https://enlace-largo.com`"));
    }

    #[test]
    fn acortar_enlace_invalido() {
        let c = Arc::new(crate::testutil::Capture::default());
        Acortar::new()
            .handle(&c.ctx("acortar", &["http://"]))
            .unwrap();
        assert_eq!(c.reactions(), vec!["❌".to_string()]);
        assert_eq!(c.texts(), vec!["Ese enlace no parece válido.".to_string()]);
    }

    #[test]
    fn acortar_ok() {
        let (url, handle) = setup(1, |_| {
            Response::ok(
                "application/json",
                br#"{"shorturl":"https://is.gd/abc"}"#.to_vec(),
            )
        });
        let acortar = Acortar::with(cliente(), &url, format!("{url}/fallback"));
        let c = Arc::new(crate::testutil::Capture::default());
        acortar
            .handle(&c.ctx("acortar", &["example.com/largo"]))
            .unwrap();
        assert_eq!(c.texts(), vec!["🔗 https://is.gd/abc".to_string()]);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);

        let request = handle.join().unwrap().remove(0);
        assert!(request.contains("format=json"), "request={request:?}");
        assert!(
            request.contains("url=https%3A%2F%2Fexample.com%2Flargo"),
            "request={request:?}"
        );
    }

    #[test]
    fn acortar_error_api() {
        let (url, _handle) = setup(2, |_| {
            Response::ok(
                "application/json",
                br#"{"errormessage":"rate limit"}"#.to_vec(),
            )
        });
        let acortar = Acortar::with(cliente(), &url, format!("{url}/fallback"));
        let c = Arc::new(crate::testutil::Capture::default());
        acortar
            .handle(&c.ctx("short", &["https://example.com"]))
            .unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No pude acortar"));
    }

    #[test]
    fn acortar_fallback_html_de_is_gd() {
        let (url, _handle) = setup(2, |request| {
            if request.starts_with("GET /fallback") {
                return Response::ok("text/plain", b"https://tinyurl.com/abc123\n".to_vec());
            }
            Response::ok("text/html", b"<html>502 proxy</html>".to_vec())
        });
        let acortar = Acortar::with(cliente(), &url, format!("{url}/fallback"));
        let c = Arc::new(crate::testutil::Capture::default());
        acortar
            .handle(&c.ctx("acortar", &["https://example.com/largo"]))
            .unwrap();
        assert_eq!(c.texts(), vec!["🔗 https://tinyurl.com/abc123".to_string()]);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn acortar_texto_citado() {
        let (url, handle) = setup(1, |_| {
            Response::ok(
                "application/json",
                br#"{"shorturl":"https://is.gd/x"}"#.to_vec(),
            )
        });
        let acortar = Acortar::with(cliente(), &url, format!("{url}/fallback"));
        let c = Arc::new(crate::testutil::Capture::default());
        acortar
            .handle(&quoted_ctx(&c, "acortar", "https://example.com/x"))
            .unwrap();
        assert_eq!(c.texts(), vec!["🔗 https://is.gd/x".to_string()]);
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.contains("url=https%3A%2F%2Fexample.com%2Fx"),
            "request={request:?}"
        );
    }

    #[test]
    fn acortar_normalizar() {
        let got = normalizar("  example.com/a  ").unwrap();
        assert_eq!(got, "https://example.com/a");
        let parsed = url::Url::parse(&got).unwrap();
        assert_eq!(parsed.host_str(), Some("example.com"));
        let _ = MediaMessage::default();
    }
}
