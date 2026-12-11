//! `.cat`: réplica de `addons/cat.go` (TheCatAPI).

use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use whatsbot_core::{Addon, Context, CoreError, Result};

use crate::shared::RateLimiter;

const CAT_API: &str = "https://api.thecatapi.com/v1/images/search?limit=1";

/// Addon de fotos de gatos.
pub struct Cat {
    api: String,
    http: Client,
    api_key: Option<String>,
    limite: RateLimiter,
}

impl Cat {
    /// Addon con la API real y su límite de uso.
    pub fn new() -> Self {
        Self {
            api: CAT_API.to_string(),
            http: Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .expect("cliente HTTP válido"),
            api_key: std::env::var("CAT_API_KEY")
                .ok()
                .filter(|key| !key.is_empty()),
            limite: RateLimiter::new(4, Duration::from_secs(10 * 60)),
        }
    }

    /// Addon con API, cliente, clave y límite inyectados (tests).
    pub fn with(
        api: impl Into<String>,
        http: Client,
        api_key: Option<String>,
        limite: RateLimiter,
    ) -> Self {
        Self {
            api: api.into(),
            http,
            api_key,
            limite,
        }
    }

    fn obtener_url(&self) -> Result<String> {
        let mut request = self
            .http
            .get(&self.api)
            .header("Accept", "application/json");
        if let Some(key) = &self.api_key {
            request = request.header("x-api-key", key);
        }
        let response = request
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!("HTTP {}", response.status())));
        }
        #[derive(Deserialize)]
        struct Entrada {
            url: String,
        }
        let raw = response
            .bytes()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let data: Vec<Entrada> =
            serde_json::from_slice(&raw).map_err(|err| CoreError::Message(err.to_string()))?;
        match data.into_iter().next() {
            Some(entrada) if !entrada.url.is_empty() => Ok(entrada.url),
            _ => Err(CoreError::Message("sin URL".into())),
        }
    }

    fn descargar(&self, url: &str) -> Result<Vec<u8>> {
        let response = self
            .http
            .get(url)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!("HTTP {}", response.status())));
        }
        Ok(response
            .bytes()
            .map_err(|err| CoreError::Message(err.to_string()))?
            .to_vec())
    }
}

impl Default for Cat {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` si el error parece un timeout (mismo criterio textual que Go).
fn cat_es_timeout(err: Option<&CoreError>) -> bool {
    let Some(err) = err else {
        return false;
    };
    let texto = err.to_string().to_lowercase();
    ["timeout", "deadline", "abort"]
        .iter()
        .any(|needle| texto.contains(needle))
}

impl Addon for Cat {
    fn commands(&self) -> Vec<String> {
        vec!["cat".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !self.limite.allow(&ctx.sender_jid().to_string()) {
            return ctx.react("❌");
        }
        ctx.react("⏳")?;

        let outcome = (|| -> Result<()> {
            let url = self.obtener_url()?;
            let data = self.descargar(&url)?;
            ctx.send_image(&data, "Meow! 🐱")
        })();

        let error = match outcome {
            Ok(()) => return ctx.react("✅"),
            Err(err) => err,
        };
        let _ = ctx.react("❌");
        let mensaje = if cat_es_timeout(Some(&error)) {
            "Se tardó mucho 😿 Intenta de nuevo."
        } else {
            "Error obteniendo el michi 😿"
        };
        ctx.reply(mensaje)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::testserver::{Response, serve_once};
    use whatsbot_core::message::Message;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn cliente_rapido() -> RateLimiter {
        RateLimiter::new(4, Duration::from_secs(600))
    }

    #[test]
    fn cat_commands() {
        assert_eq!(Cat::new().commands(), vec!["cat".to_string()]);
    }

    #[test]
    fn cat_obtener_url() {
        let (url, handle) = serve_once(Response::ok(
            "application/json",
            br#"[{"url":"https://cdn.example/cat.jpg"}]"#.to_vec(),
        ));
        let cat = Cat::with(url, cliente(), Some("clave".into()), cliente_rapido());
        let got = cat.obtener_url().unwrap();
        assert_eq!(got, "https://cdn.example/cat.jpg");
        let request = handle.join().unwrap();
        assert!(
            request.to_lowercase().contains("x-api-key: clave"),
            "request={request:?}"
        );
    }

    #[test]
    fn cat_error_http() {
        let (url, _handle) = serve_once(Response {
            status: 500,
            content_type: "text/plain",
            body: b"boom".to_vec(),
        });
        let cat = Cat::with(url, cliente(), None, cliente_rapido());
        assert!(cat.obtener_url().is_err());
    }

    #[test]
    fn cat_detecta_timeout() {
        assert!(cat_es_timeout(Some(&CoreError::Message(
            "context deadline exceeded".into()
        ))));
        assert!(!cat_es_timeout(None));
        assert!(!cat_es_timeout(Some(&CoreError::Message(
            "HTTP 500".into()
        ))));
    }

    #[test]
    fn cat_handle_error() {
        let (url, _handle) = serve_once(Response {
            status: 502,
            content_type: "text/plain",
            body: b"boom".to_vec(),
        });
        let cat = Cat::with(url, cliente(), None, cliente_rapido());

        let texts = Arc::new(Mutex::new(Vec::<String>::new()));
        let reactions = Arc::new(Mutex::new(Vec::<String>::new()));
        let ctx = Context {
            command: "cat".into(),
            send_hook: Some({
                let texts = texts.clone();
                Arc::new(move |msg: &Message| {
                    texts.lock().unwrap().push(msg.extract_text());
                    Ok(())
                })
            }),
            react_hook: Some({
                let reactions = reactions.clone();
                Arc::new(move |emoji: &str| {
                    reactions.lock().unwrap().push(emoji.to_string());
                    Ok(())
                })
            }),
            ..Default::default()
        };
        cat.handle(&ctx).unwrap();

        let texts = texts.lock().unwrap();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Error obteniendo el michi"));
        let reactions = reactions.lock().unwrap();
        assert!(reactions.len() >= 2);
        assert_eq!(reactions.last().unwrap(), "❌");
    }
}
