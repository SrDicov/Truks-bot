//! Llamadas a modelos de lenguaje centralizadas, réplica de `addons/llm.go`.
//!
//! Orden de uso:
//! 1. Servidor de IA propio (compatible OpenAI): `LLM_BASE_URL` + `LLM_API_KEY`.
//! 2. Respaldo con DeepSeek: `DEEPSEEK_API_KEY`.

use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::{Value, json};
use whatsbot_core::{CoreError, Result};

const DEFAULT_MODEL: &str = "deepseek-v4.1-flash-free";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const FALLBACK_URL_REAL: &str = "https://api.deepseek.com/chat/completions";
/// Modelo de respaldo por defecto (DeepSeek V4.1 Flash, 1M de contexto).
pub const FALLBACK_MODEL: &str = "deepseek-flash";

type JsonMap = serde_json::Map<String, Value>;

/// Configuración de proveedores.
#[derive(Debug, Clone, Default)]
pub struct LlmConfig {
    /// Base del servidor propio (sin barra final).
    pub server_url: String,
    /// Clave del servidor propio.
    pub server_key: String,
    /// Modelo del servidor propio.
    pub server_model: String,
    /// Clave de DeepSeek.
    pub deepseek_key: String,
    /// Modelo de DeepSeek (`DEEPSEEK_MODEL`; vacío = [`FALLBACK_MODEL`]).
    pub deepseek_model: String,
    /// Modo thinking (`DEEPSEEK_THINKING`: enabled/disabled).
    pub thinking: Option<String>,
    /// Esfuerzo de razonamiento (`DEEPSEEK_REASONING_EFFORT`: low/high/max).
    pub reasoning_effort: Option<String>,
}

impl LlmConfig {
    /// Lee la configuración del entorno.
    pub fn from_env() -> Self {
        Self {
            server_url: std::env::var("LLM_BASE_URL")
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_string(),
            server_key: std::env::var("LLM_API_KEY")
                .unwrap_or_default()
                .trim()
                .to_string(),
            server_model: std::env::var("LLM_MODEL")
                .ok()
                .filter(|m| !m.trim().is_empty())
                .map(|m| m.trim().to_string())
                .unwrap_or_else(|| DEFAULT_MODEL.to_string()),
            deepseek_key: std::env::var("DEEPSEEK_API_KEY")
                .unwrap_or_default()
                .trim()
                .to_string(),
            deepseek_model: std::env::var("DEEPSEEK_MODEL")
                .unwrap_or_default()
                .trim()
                .to_string(),
            thinking: std::env::var("DEEPSEEK_THINKING")
                .ok()
                .map(|v| v.trim().to_lowercase())
                .filter(|v| v == "enabled" || v == "disabled"),
            reasoning_effort: std::env::var("DEEPSEEK_REASONING_EFFORT")
                .ok()
                .map(|v| v.trim().to_lowercase())
                .filter(|v| matches!(v.as_str(), "low" | "high" | "max")),
        }
    }
}

/// Petición de chat completions.
#[derive(Default)]
pub struct LlmRequest {
    /// Mensajes en formato OpenAI.
    pub messages: Vec<Value>,
    /// Temperatura opcional.
    pub temperature: Option<f64>,
    /// Máximo de tokens (0 = sin límite).
    pub max_tokens: i64,
    /// Fuerza respuesta JSON.
    pub json_mode: bool,
    /// Herramientas disponibles.
    pub tools: Vec<Value>,
    /// Elección de herramienta (por defecto `auto`).
    pub tool_choice: Option<Value>,
    /// Timeout de la petición.
    pub timeout: Option<Duration>,
    /// Cliente HTTP alternativo.
    pub http: Option<Client>,
    /// URL de respaldo.
    pub fallback_url: String,
    /// Clave de respaldo.
    pub fallback_key: String,
    /// Modelo de respaldo.
    pub fallback_model: String,
}

/// Cliente LLM con proveedores inyectables.
pub struct Llm {
    http: Client,
    config: LlmConfig,
}

impl Llm {
    /// Cliente con la configuración del entorno.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(DEFAULT_TIMEOUT)
                .build()
                .expect("cliente HTTP válido"),
            config: LlmConfig::from_env(),
        }
    }

    /// Cliente con configuración inyectada (tests).
    pub fn with(http: Client, config: LlmConfig) -> Self {
        Self { http, config }
    }

    /// `true` si hay al menos un proveedor configurado.
    pub fn available(&self) -> bool {
        (!self.config.server_url.is_empty() && !self.config.server_key.is_empty())
            || !self.config.deepseek_key.is_empty()
    }

    /// Texto de la respuesta del asistente.
    pub fn chat(&self, req: &LlmRequest) -> Result<String> {
        let msg = self.chat_message(req)?;
        Ok(content(&msg))
    }

    /// Mensaje completo del asistente (conserva `tool_calls`).
    pub fn chat_message(&self, req: &LlmRequest) -> Result<JsonMap> {
        if req.messages.is_empty() {
            return Err(CoreError::Message("llm: no hay mensajes".into()));
        }

        let mut primary_err: Option<CoreError> = None;
        if !self.config.server_url.is_empty() && !self.config.server_key.is_empty() {
            let url = format!("{}/chat/completions", self.config.server_url);
            match self.do_request(
                &url,
                &self.config.server_key,
                &self.config.server_model,
                req,
                false,
            ) {
                Ok(msg) => return Ok(msg),
                Err(err) => {
                    tracing::warn!(error = %err, "LLM: falló el servidor de IA, usando respaldo DeepSeek");
                    primary_err = Some(err);
                }
            }
        }

        let mut fb_url = req.fallback_url.trim().to_string();
        let using_real_fallback = fb_url.is_empty();
        if using_real_fallback {
            fb_url = FALLBACK_URL_REAL.to_string();
        }
        let mut fb_key = req.fallback_key.trim().to_string();
        if fb_key.is_empty() {
            fb_key = self.config.deepseek_key.clone();
        }
        if using_real_fallback && fb_key.is_empty() {
            if let Some(err) = primary_err {
                return Err(CoreError::Message(format!(
                    "llm: servidor de IA: {err}; DEEPSEEK_API_KEY no configurada"
                )));
            }
            return Err(CoreError::Message(
                "llm: configura LLM_BASE_URL/LLM_API_KEY o DEEPSEEK_API_KEY".into(),
            ));
        }

        let fb_model = if !self.config.deepseek_model.is_empty() {
            self.config.deepseek_model.clone()
        } else if req.fallback_model.trim().is_empty() {
            FALLBACK_MODEL.to_string()
        } else {
            req.fallback_model.trim().to_string()
        };
        self.do_request(&fb_url, &fb_key, &fb_model, req, true)
    }

    fn do_request(
        &self,
        url: &str,
        key: &str,
        model: &str,
        req: &LlmRequest,
        es_deepseek: bool,
    ) -> Result<JsonMap> {
        let mut body = json!({"model": model, "messages": req.messages});
        // Ajustes propios de DeepSeek (thinking y esfuerzo de razonamiento).
        if es_deepseek {
            if let Some(thinking) = &self.config.thinking {
                body["thinking"] = json!({"type": thinking});
            }
            if let Some(effort) = &self.config.reasoning_effort {
                body["reasoning_effort"] = json!(effort);
            }
        }
        if let Some(temperature) = req.temperature {
            body["temperature"] = json!(temperature);
        }
        if req.max_tokens > 0 {
            body["max_tokens"] = json!(req.max_tokens);
        }
        if req.json_mode {
            body["response_format"] = json!({"type": "json_object"});
        }
        if !req.tools.is_empty() {
            body["tools"] = json!(req.tools);
            body["tool_choice"] = req.tool_choice.clone().unwrap_or_else(|| json!("auto"));
        }

        let client = req.http.clone().unwrap_or_else(|| self.http.clone());
        let mut builder = client
            .post(url)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        if !key.is_empty() {
            builder = builder.header("Authorization", format!("Bearer {key}"));
        }
        let timeout = req.timeout.unwrap_or(DEFAULT_TIMEOUT);
        builder = builder.timeout(timeout);

        let response = builder
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let status = response.status().as_u16();
        let payload = read_body_limited(response, MAX_RESPONSE_BYTES)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if payload.len() as u64 >= MAX_RESPONSE_BYTES {
            return Err(CoreError::Message("llm: respuesta demasiado grande".into()));
        }
        if !(200..300).contains(&status) {
            return Err(CoreError::Message(format!(
                "llm: HTTP {status}: {}",
                snippet(&payload)
            )));
        }

        #[derive(serde::Deserialize)]
        struct Parsed {
            #[serde(default)]
            choices: Vec<Choice>,
            #[serde(default)]
            error: Option<ApiError>,
        }
        #[derive(serde::Deserialize)]
        struct Choice {
            #[serde(default)]
            message: Option<JsonMap>,
        }
        #[derive(serde::Deserialize)]
        struct ApiError {
            #[serde(default)]
            message: String,
        }

        let parsed: Parsed = serde_json::from_slice(&payload)
            .map_err(|err| CoreError::Message(format!("llm: respuesta inválida: {err}")))?;
        if let Some(error) = parsed.error {
            if !error.message.is_empty() {
                return Err(CoreError::Message(format!("llm: {}", error.message)));
            }
        }
        match parsed.choices.into_iter().next().and_then(|c| c.message) {
            Some(message) => Ok(message),
            None => Err(CoreError::Message(format!(
                "llm: respuesta sin choices: {}",
                snippet(&payload)
            ))),
        }
    }
}

impl Default for Llm {
    fn default() -> Self {
        Self::new()
    }
}

/// Lee un cuerpo HTTP sin descargar más de `max` bytes.
pub(crate) fn read_body_limited(
    response: reqwest::blocking::Response,
    max: u64,
) -> std::result::Result<Vec<u8>, std::io::Error> {
    use std::io::Read;
    let mut reader = response.take(max + 1);
    let mut out = Vec::new();
    reader.read_to_end(&mut out)?;
    Ok(out)
}

/// Extrae el texto de un mensaje del asistente.
pub fn content(msg: &JsonMap) -> String {
    match msg.get("content") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<String>()
            .trim()
            .to_string(),
        _ => String::new(),
    }
}

fn snippet(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let s = s.trim().replace('\n', " ");
    if s.chars().count() > 300 {
        let mut out: String = s.chars().take(300).collect();
        out.push('…');
        out
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testserver::{Response, serve_many};

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn stub(content: &str) -> Vec<u8> {
        json!({"choices": [{"message": {"content": content}}]})
            .to_string()
            .into_bytes()
    }

    fn request() -> LlmRequest {
        LlmRequest {
            messages: vec![json!({"role": "user", "content": "hola"})],
            ..Default::default()
        }
    }

    #[test]
    fn llm_usa_servidor_primero() {
        let (url, handle) = serve_many(1, |request| {
            assert!(
                request.contains("\"model\":\"modelo-servidor\""),
                "request={request:?}"
            );
            Response::ok("application/json", stub("respuesta del servidor"))
        });
        let llm = Llm::with(
            cliente(),
            LlmConfig {
                server_url: url,
                server_key: "clave-prueba".into(),
                server_model: "modelo-servidor".into(),
                ..Default::default()
            },
        );
        let got = llm.chat(&request()).unwrap();
        assert_eq!(got, "respuesta del servidor");
        handle.join().unwrap();
    }

    #[test]
    fn llm_cae_al_respaldo() {
        let (primario, _h1) = serve_many(1, |_| Response {
            status: 503,
            content_type: "application/json",
            body: stub("caído"),
        });
        let (respaldo, handle) = serve_many(1, |request| {
            assert!(
                request.contains("\"model\":\"modelo-respaldo\""),
                "request={request:?}"
            );
            Response::ok("application/json", stub("respuesta de deepseek"))
        });
        let llm = Llm::with(
            cliente(),
            LlmConfig {
                server_url: primario,
                server_key: "clave-prueba".into(),
                server_model: "modelo-servidor".into(),
                ..Default::default()
            },
        );
        let mut req = request();
        req.fallback_url = respaldo;
        req.fallback_key = "clave-respaldo".into();
        req.fallback_model = "modelo-respaldo".into();
        let got = llm.chat(&req).unwrap();
        assert_eq!(got, "respuesta de deepseek");
        handle.join().unwrap();
    }

    #[test]
    fn llm_sin_servidor_usa_respaldo() {
        let (respaldo, handle) = serve_many(1, |request| {
            assert!(
                request.contains("\"model\":\"deepseek-flash\""),
                "request={request:?}"
            );
            Response::ok("application/json", stub("solo respaldo"))
        });
        let llm = Llm::with(cliente(), LlmConfig::default());
        let mut req = request();
        req.fallback_url = respaldo;
        req.fallback_key = "clave-respaldo".into();
        let got = llm.chat(&req).unwrap();
        assert_eq!(got, "solo respaldo");
        handle.join().unwrap();
    }

    #[test]
    fn llm_thinking_y_effort_se_injectan() {
        let (respaldo, handle) = serve_many(1, |request| {
            assert!(
                request.contains("\"thinking\":{\"type\":\"disabled\"}"),
                "request={request:?}"
            );
            assert!(
                request.contains("\"reasoning_effort\":\"max\""),
                "request={request:?}"
            );
            Response::ok("application/json", stub("ok"))
        });
        let llm = Llm::with(
            cliente(),
            LlmConfig {
                thinking: Some("disabled".into()),
                reasoning_effort: Some("max".into()),
                ..Default::default()
            },
        );
        let mut req = request();
        req.fallback_url = respaldo;
        req.fallback_key = "k".into();
        assert_eq!(llm.chat(&req).unwrap(), "ok");
        handle.join().unwrap();
    }

    #[test]
    fn llm_conserva_reasoning_content() {
        let (respaldo, handle) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"choices":[{"message":{"content":"hola","reasoning_content":"pienso"}}]}"#
                    .to_vec(),
            )
        });
        let llm = Llm::with(cliente(), LlmConfig::default());
        let mut req = request();
        req.fallback_url = respaldo;
        req.fallback_key = "k".into();
        let msg = llm.chat_message(&req).unwrap();
        assert_eq!(
            msg.get("reasoning_content").and_then(Value::as_str),
            Some("pienso")
        );
        handle.join().unwrap();
    }

    #[test]
    fn llm_modelo_deepseek_configurable() {
        let (respaldo, handle) = serve_many(1, |request| {
            assert!(
                request.contains("\"model\":\"deepseek-v4-pro\""),
                "request={request:?}"
            );
            Response::ok("application/json", stub("ok"))
        });
        let llm = Llm::with(
            cliente(),
            LlmConfig {
                deepseek_model: "deepseek-v4-pro".into(),
                ..Default::default()
            },
        );
        let mut req = request();
        req.fallback_url = respaldo;
        req.fallback_key = "k".into();
        assert_eq!(llm.chat(&req).unwrap(), "ok");
        handle.join().unwrap();
    }

    #[test]
    fn llm_sin_proveedores() {
        let llm = Llm::with(cliente(), LlmConfig::default());
        assert!(!llm.available());
        let err = llm.chat(&request()).unwrap_err();
        assert!(err.to_string().contains("DEEPSEEK_API_KEY"), "err={err}");
    }

    #[test]
    fn llm_available() {
        let mut config = LlmConfig {
            server_url: "http://servidor/v1".into(),
            server_key: "clave".into(),
            ..Default::default()
        };
        assert!(Llm::with(cliente(), config.clone()).available());
        config.server_key = String::new();
        assert!(!Llm::with(cliente(), config).available());
    }

    #[test]
    fn llm_content_extrae_texto() {
        let msg: JsonMap =
            serde_json::from_str(r#"{"content":[{"type":"text","text":"par"},{"text":"te"}]}"#)
                .unwrap();
        assert_eq!(content(&msg), "parte");
        let msg: JsonMap = serde_json::from_str(r#"{"content":"  hola  "}"#).unwrap();
        assert_eq!(content(&msg), "hola");
        assert_eq!(content(&JsonMap::new()), "");
    }
}
