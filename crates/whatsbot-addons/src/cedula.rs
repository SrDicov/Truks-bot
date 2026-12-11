//! `.cedula` / `.ci`: consulta de cédula venezolana. Réplica de `addons/cedula.go`.

use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::Value;
use whatsbot_core::{Addon, Context, Result};

use crate::shared::query_escape;

/// Addon de consulta de cédula.
pub struct Cedula {
    http: Client,
    url: String,
    app_id: String,
    token: String,
}

impl Cedula {
    /// Addon con la API real y credenciales del entorno.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .expect("cliente HTTP válido"),
            url: "https://api.cedula.com.ve/api/v1".into(),
            app_id: std::env::var("CEDULA_APP_ID").unwrap_or_default(),
            token: std::env::var("CEDULA_TOKEN").unwrap_or_default(),
        }
    }

    /// Addon con cliente, URL y credenciales inyectados (tests).
    pub fn with(
        http: Client,
        url: impl Into<String>,
        app_id: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        Self {
            http,
            url: url.into(),
            app_id: app_id.into(),
            token: token.into(),
        }
    }
}

impl Default for Cedula {
    fn default() -> Self {
        Self::new()
    }
}

/// Limpia el input y determina la nacionalidad.
fn preparar(raw: &str) -> (String, String, bool) {
    let recortado = raw.trim();
    let mut limpio: String = recortado
        .chars()
        .filter(|c| *c != '.' && *c != '-' && *c != ' ')
        .collect();
    limpio = limpio.trim().to_string();

    let lower = limpio.to_lowercase();
    if lower.starts_with('v') || lower.starts_with('e') {
        limpio = limpio[1..].trim().to_string();
    }

    let nacionalidad = if recortado.to_lowercase().starts_with('e') {
        "E"
    } else {
        "V"
    };

    let ok = !limpio.is_empty() && limpio.len() <= 12 && limpio.chars().all(|c| c.is_ascii_digit());
    (nacionalidad.to_string(), limpio, ok)
}

/// Traduce el `error_str` de la API a un mensaje legible.
fn error_mensaje(err: &str) -> String {
    match err {
        "INVALID_TOKEN" => {
            "Token o App-ID inválido. Verifica tus credenciales en cedula.com.ve".to_string()
        }
        "NOT_FOUND" | "RECORD_NOT_FOUND" | "CEDULA_NOT_FOUND" => {
            "Cédula no encontrada en los registros".to_string()
        }
        "INVALID_CEDULA" => "Número de cédula inválido".to_string(),
        "LIMIT_EXCEEDED" => "Límite de consultas alcanzado. Intenta más tarde".to_string(),
        "" => "Error: Desconocido".to_string(),
        otro => format!("Error: {otro}"),
    }
}

#[derive(Debug, Deserialize)]
struct Cne {
    #[serde(default)]
    estado: String,
    #[serde(default)]
    municipio: String,
    #[serde(default)]
    parroquia: String,
    #[serde(default)]
    centro_electoral: String,
}

#[derive(Debug, Deserialize)]
struct Datos {
    #[serde(default)]
    cedula: String,
    #[serde(default)]
    primer_nombre: String,
    #[serde(default)]
    segundo_nombre: String,
    #[serde(default)]
    primer_apellido: String,
    #[serde(default)]
    segundo_apellido: String,
    #[serde(default)]
    rif: String,
    #[serde(default)]
    fecha_nac: String,
    #[serde(default)]
    cne: Option<Cne>,
}

#[derive(Debug, Deserialize)]
struct Respuesta {
    #[serde(default)]
    error: Value,
    #[serde(default)]
    error_str: Value,
    #[serde(default)]
    data: Value,
}

/// Interpreta tanto `error:true` como `error:"INVALID_TOKEN"`.
fn es_cierto(raw: &Value) -> bool {
    match raw {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !s.trim().is_empty(),
        _ => true,
    }
}

fn error_texto(raw: &Value) -> String {
    match raw {
        Value::String(s) => s.trim().to_string(),
        _ => String::new(),
    }
}

fn valor_o_na(v: &str) -> &str {
    if v.is_empty() { "N/A" } else { v }
}

impl Addon for Cedula {
    fn commands(&self) -> Vec<String> {
        vec!["cedula".into(), "ci".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if self.app_id.is_empty() || self.token.is_empty() {
            return ctx.reply(
                "⚙️ *API de cédulas no configurada*\n\n\
                 Para usar este comando necesitas obtener credenciales gratis en:\n\
                 https://cedula.com.ve\n\n\
                 Luego agrega en tu archivo *.env*:\n\
                 ```\nCEDULA_APP_ID=tu_app_id\nCEDULA_TOKEN=tu_token\n```",
            );
        }

        let raw = ctx.args.join(" ").trim().to_string();
        if raw.is_empty() {
            return ctx.reply(
                "📋 *Consulta de Cédula*\n\n\
                 Uso: `.cedula <número>`\n\
                 Ejemplo: `.cedula 32832480`\n\n\
                 También puedes usar: `.ci <número>`",
            );
        }

        let (nacionalidad, limpio, ok) = preparar(&raw);
        if !ok {
            return ctx.reply(
                "⚠️ Número de cédula inválido. Solo se permiten dígitos (1-12 caracteres).",
            );
        }

        ctx.react("🔍")?;

        let consulta = format!(
            "{}?app_id={}&token={}&nacionalidad={}&cedula={}",
            self.url,
            query_escape(&self.app_id),
            query_escape(&self.token),
            query_escape(&nacionalidad),
            query_escape(&limpio)
        );

        let response = match self
            .http
            .get(&consulta)
            .header("User-Agent", "Mozilla/5.0 (compatible; WhatsBotOnMySelf)")
            .header("Accept", "application/json")
            .header("Referer", "https://cedula.com.ve/")
            .send()
        {
            Ok(response) => response,
            Err(err) => {
                tracing::error!(error = %err, "cedula: error de red");
                let _ = ctx.react("❌");
                return ctx.reply(
                    "❌ Error al consultar la API. Verifica tu conexión e intenta de nuevo.",
                );
            }
        };

        let status = response.status().as_u16();
        let body = match response.bytes() {
            Ok(body) => body,
            Err(err) => {
                tracing::error!(status, error = %err, "cedula: error leyendo respuesta");
                let _ = ctx.react("❌");
                return ctx.reply(
                    "❌ Error al consultar la API. Verifica tu conexión e intenta de nuevo.",
                );
            }
        };
        if !(200..300).contains(&status) {
            tracing::error!(status, body = %preview(&body), "cedula: HTTP inesperado");
            let _ = ctx.react("❌");
            return ctx.reply(&format!("❌ Error al consultar la API (HTTP {status})."));
        }

        let parsed: Respuesta = match serde_json::from_slice(&body) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::error!(status, body = %preview(&body), error = %err, "cedula: JSON inválido");
                let _ = ctx.react("❌");
                return ctx
                    .reply("❌ Error al consultar la API. Respuesta inesperada del proveedor.");
            }
        };

        let datos: Option<Datos> = if parsed.data.is_object() {
            serde_json::from_value(parsed.data.clone()).ok()
        } else {
            None
        };
        let err_texto = error_texto(&parsed.error_str);
        if datos.is_none() || es_cierto(&parsed.error) || !err_texto.is_empty() {
            tracing::warn!(status, error_str = %err_texto, "cedula: consulta fallida");
            let _ = ctx.react("❌");
            return ctx.reply(&format!(
                "❌ *Consulta fallida*\n\n{}",
                error_mensaje(&err_texto)
            ));
        }
        let d = datos.expect("datos comprobados arriba");

        let nombre = format!("{} {}", d.primer_nombre.trim(), d.segundo_nombre.trim())
            .trim()
            .to_string();
        let apellido = format!("{} {}", d.primer_apellido.trim(), d.segundo_apellido.trim())
            .trim()
            .to_string();
        let rif = if d.rif.is_empty() { "N/A" } else { &d.rif };

        let mut out = String::new();
        out.push_str("🪪 *Datos de Cédula*\n");
        out.push_str("━━━━━━━━━━━━━━━━━\n");
        out.push_str(&format!("📄 *Cédula:* {nacionalidad}-{}\n", d.cedula));
        out.push_str(&format!("👤 *Nombre:* {nombre}\n"));
        out.push_str(&format!("👥 *Apellido:* {apellido}\n"));
        out.push_str(&format!("🏢 *RIF:* {rif}\n"));
        if !d.fecha_nac.is_empty() {
            out.push_str(&format!("🎂 *Fecha Nac:* {}\n", d.fecha_nac));
        }
        if let Some(cne) = &d.cne {
            out.push_str("\n🗳️ *Datos Electorales*\n");
            out.push_str(&format!("📍 Estado: {}\n", valor_o_na(&cne.estado)));
            out.push_str(&format!("🏘️ Municipio: {}\n", valor_o_na(&cne.municipio)));
            out.push_str(&format!("📌 Parroquia: {}\n", valor_o_na(&cne.parroquia)));
            out.push_str(&format!(
                "🏛️ Centro: {}\n",
                valor_o_na(&cne.centro_electoral)
            ));
        }

        ctx.react("✅")?;
        ctx.reply(&out)
    }
}

fn preview(body: &[u8]) -> String {
    let s = String::from_utf8_lossy(body);
    let s = s.trim();
    if s.chars().count() > 300 {
        let mut out: String = s.chars().take(300).collect();
        out.push('…');
        out
    } else {
        s.to_string()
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
    fn cedula_commands() {
        assert_eq!(
            Cedula::new().commands(),
            vec!["cedula".to_string(), "ci".to_string()]
        );
    }

    #[test]
    fn cedula_preparar() {
        let casos = [
            ("32832480", "V", "32832480", true),
            ("V-12.345.678", "V", "12345678", true),
            ("E-12.345.678", "E", "12345678", true),
            ("v 123", "V", "123", true),
            ("12", "V", "12", true),
            ("67", "V", "67", true),
            ("1010101", "V", "1010101", true),
            ("676767", "V", "676767", true),
            ("abc", "V", "abc", false),
            ("1234567890123", "V", "1234567890123", false),
        ];
        for (raw, nac, limpio, ok) in casos {
            assert_eq!(
                preparar(raw),
                (nac.to_string(), limpio.to_string(), ok),
                "raw={raw}"
            );
        }
    }

    #[test]
    fn cedula_error() {
        let casos = [
            (
                "INVALID_TOKEN",
                "Token o App-ID inválido. Verifica tus credenciales en cedula.com.ve",
            ),
            ("NOT_FOUND", "Cédula no encontrada en los registros"),
            ("RECORD_NOT_FOUND", "Cédula no encontrada en los registros"),
            (
                "LIMIT_EXCEEDED",
                "Límite de consultas alcanzado. Intenta más tarde",
            ),
            ("OTRO", "Error: OTRO"),
            ("", "Error: Desconocido"),
        ];
        for (entrada, want) in casos {
            assert_eq!(error_mensaje(entrada), want, "entrada={entrada}");
        }
    }

    #[test]
    fn cedula_sin_credenciales() {
        let c = Arc::new(Capture::default());
        Cedula::with(cliente(), "http://127.0.0.1:1", "", "")
            .handle(&c.ctx("cedula", &["12345678"]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("no configurada"));
    }

    #[test]
    fn cedula_invalida() {
        let c = Arc::new(Capture::default());
        Cedula::with(cliente(), "http://127.0.0.1:1", "app", "token")
            .handle(&c.ctx("cedula", &["abc"]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("inválido"));
    }

    #[test]
    fn cedula_data_false_con_error_str() {
        let (url, _h) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"error":true,"data":false,"error_str":"INVALID_TOKEN"}"#.to_vec(),
            )
        });
        let c = Arc::new(Capture::default());
        Cedula::with(cliente(), url, "app", "token")
            .handle(&c.ctx("ci", &["10854336"]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(
            texts[0].contains("Token o App-ID inválido"),
            "texts={texts:?}"
        );
    }

    #[test]
    fn cedula_http_inesperado() {
        let (url, _h) = serve_many(1, |_| Response {
            status: 502,
            content_type: "text/html",
            body: b"<html>proxy</html>".to_vec(),
        });
        let c = Arc::new(Capture::default());
        Cedula::with(cliente(), url, "app", "token")
            .handle(&c.ctx("ci", &["10854336"]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("HTTP 502"));
    }

    #[test]
    fn cedula_consulta_ok() {
        let (url, handle) = serve_many(1, |request| {
            assert!(request.contains("nacionalidad=V"), "request={request:?}");
            assert!(request.contains("cedula=12345678"), "request={request:?}");
            Response::ok(
                "application/json",
                r#"{"error":false,"error_str":false,"data":{"cedula":"12345678","primer_nombre":"Ana","segundo_nombre":"María","primer_apellido":"Pérez","segundo_apellido":"Gómez","rif":"V12345678","fecha_nac":"1990-01-01","cne":{"estado":"Distrito Capital","municipio":"Libertador","parroquia":"Catedral","centro_electoral":"Escuela"}}}"#
                    .as_bytes()
                    .to_vec(),
            )
        });
        let c = Arc::new(Capture::default());
        Cedula::with(cliente(), url, "app", "token")
            .handle(&c.ctx("cedula", &["V-12.345.678"]))
            .unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions(), vec!["🔍".to_string(), "✅".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        for want in [
            "Datos de Cédula",
            "V-12345678",
            "Ana María",
            "Pérez Gómez",
            "Distrito Capital",
        ] {
            assert!(texts[0].contains(want), "texto sin {want:?}:\n{}", texts[0]);
        }
    }

    #[test]
    fn cedula_numeros_cortos_y_normales() {
        for num in ["67", "1010101", "676767"] {
            let (url, _h) = serve_many(1, move |request| {
                assert!(
                    request.contains(&format!("cedula={num}")),
                    "request={request:?}"
                );
                Response::ok(
                    "application/json",
                    format!(r#"{{"error":false,"error_str":false,"data":{{"cedula":"{num}","primer_nombre":"Ana"}}}}"#)
                        .into_bytes(),
                )
            });
            let c = Arc::new(Capture::default());
            Cedula::with(cliente(), url, "app", "token")
                .handle(&c.ctx("ci", &[num]))
                .unwrap();
            let texts = c.texts();
            assert_eq!(texts.len(), 1);
            assert!(
                texts[0].contains(&format!("V-{num}")),
                "num={num} texts={texts:?}"
            );
        }
    }
}
