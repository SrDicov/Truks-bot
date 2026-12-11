//! `.bal`: saldo de DeepSeek. Réplica de `addons/bal.go`.

use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::Value;
use whatsbot_core::{Addon, Context, CoreError, Result};

/// Addon de saldo.
pub struct Bal {
    http: Client,
    api_url: String,
    key: String,
}

impl Bal {
    /// Addon con la API real y la clave del entorno.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("cliente HTTP válido"),
            api_url: "https://api.deepseek.com/user/balance".into(),
            key: std::env::var("DEEPSEEK_API_KEY").unwrap_or_default(),
        }
    }

    /// Addon con cliente, URL y clave inyectados (tests).
    pub fn with(http: Client, api_url: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            http,
            api_url: api_url.into(),
            key: key.into(),
        }
    }

    fn fetch_balance(&self) -> Result<(String, String)> {
        let response = self
            .http
            .get(&self.api_url)
            .header("Authorization", format!("Bearer {}", self.key))
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CoreError::Message(format!("Error en API HTTP: {status}")));
        }

        #[derive(serde::Deserialize)]
        struct Response {
            #[serde(default)]
            balance_infos: Vec<BalanceInfo>,
        }
        #[derive(serde::Deserialize)]
        struct BalanceInfo {
            #[serde(default)]
            total_balance: Value,
            #[serde(default)]
            currency: String,
        }

        let body = response
            .bytes()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let data: Response =
            serde_json::from_slice(&body).map_err(|err| CoreError::Message(err.to_string()))?;

        let mut balance = "0.00".to_string();
        let mut currency = "USD".to_string();
        if let Some(info) = data.balance_infos.first() {
            let raw = raw_to_string(&info.total_balance);
            if !raw.is_empty() {
                balance = raw;
            }
            if !info.currency.is_empty() {
                currency = info.currency.clone();
            }
        }
        Ok((balance, currency))
    }
}

impl Default for Bal {
    fn default() -> Self {
        Self::new()
    }
}

/// Reproduce `total_balance || '0.00'` de JS: números sin decimales forzados
/// y cadenas tal cual.
fn raw_to_string(raw: &Value) -> String {
    match raw {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

impl Addon for Bal {
    fn commands(&self) -> Vec<String> {
        vec!["bal".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if let Err(err) = ctx.react("⏳") {
            tracing::error!(error = %err, "bal: no se pudo reaccionar");
            let _ = ctx.react("❌");
            return Ok(());
        }

        let (balance, currency) = match self.fetch_balance() {
            Ok(data) => data,
            Err(err) => {
                tracing::error!(error = %err, "bal: no se pudo consultar el saldo");
                let _ = ctx.react("❌");
                return Ok(());
            }
        };

        let text = format!("💰 *Balance DeepSeek*\n\n💵 Saldo: *{balance} {currency}*");
        if let Err(err) =
            ctx.send_quoted(&whatsbot_core::Message::text(text), ctx.message.as_deref())
        {
            tracing::error!(error = %err, "bal: no se pudo enviar el texto");
            let _ = ctx.react("❌");
            return Ok(());
        }

        if let Err(err) = ctx.react("✅") {
            tracing::error!(error = %err, "bal: no se pudo confirmar");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    #[test]
    fn bal_commands() {
        assert_eq!(Bal::new().commands(), vec!["bal".to_string()]);
    }

    #[test]
    fn bal_handle_saldo() {
        let (url, handle) = serve_many(1, |request| {
            assert!(
                request.contains("Bearer"),
                "falta el bearer token: {request:?}"
            );
            Response::ok(
                "application/json",
                br#"{"balance_infos":[{"total_balance":"12.34","currency":"USD"}]}"#.to_vec(),
            )
        });
        let bal = Bal::with(cliente(), url, "clave");
        let c = Arc::new(Capture::default());
        bal.handle(&c.ctx("bal", &[])).unwrap();
        handle.join().unwrap();

        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("12.34 USD"));
        assert!(texts[0].contains("Balance DeepSeek"));
    }

    #[test]
    fn bal_handle_error_http() {
        let (url, _handle) = serve_many(1, |_| Response {
            status: 401,
            content_type: "text/plain",
            body: Vec::new(),
        });
        let bal = Bal::with(cliente(), url, "clave");
        let c = Arc::new(Capture::default());
        bal.handle(&c.ctx("bal", &[])).unwrap();
        let reactions = c.reactions();
        assert_eq!(reactions.last().map(String::as_str), Some("❌"));
        assert!(c.texts().is_empty());
    }

    #[test]
    fn bal_raw_to_string() {
        assert_eq!(raw_to_string(&serde_json::json!("9.99")), "9.99");
        assert_eq!(raw_to_string(&serde_json::json!(12.5)), "12.5");
        assert_eq!(raw_to_string(&serde_json::json!(null)), "");
    }
}
