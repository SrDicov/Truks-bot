//! `.definir` / `.def`: diccionario RAE con respaldo en inglés.
//! Réplica de `addons/definir.go`.

use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use whatsbot_core::{Addon, Context, Result};

const MAX_SENTIDOS: usize = 4;

/// Addon de diccionario.
pub struct Definir {
    http: Client,
    rae_url: String,
    en_url: String,
}

impl Definir {
    /// Addon con las APIs reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .expect("cliente HTTP válido"),
            rae_url: "https://rae-api.com/api/words/".into(),
            en_url: "https://api.dictionaryapi.dev/api/v2/entries/en/".into(),
        }
    }

    /// Addon con cliente y URLs inyectados (tests).
    pub fn with(http: Client, rae_url: impl Into<String>, en_url: impl Into<String>) -> Self {
        Self {
            http,
            rae_url: rae_url.into(),
            en_url: en_url.into(),
        }
    }

    fn fetch_json<T: DeserializeOwned>(&self, target: &str, user_agent: &str) -> Option<T> {
        let mut request = self.http.get(target);
        if !user_agent.is_empty() {
            request = request.header("User-Agent", user_agent);
        }
        let response = request.send().ok()?;
        if !response.status().is_success() {
            return None;
        }
        serde_json::from_slice(&response.bytes().ok()?).ok()
    }

    fn buscar_rae(&self, palabra: &str) -> Option<String> {
        let target = con_path(&self.rae_url, &palabra.to_lowercase());
        let parsed: RaeResponse = self.fetch_json(&target, "Mozilla/5.0")?;
        if parsed.ok == Some(false) {
            return None;
        }
        let data = parsed.data?;
        formatear_rae(Some(&data), palabra)
    }

    fn buscar_en(&self, palabra: &str) -> Option<String> {
        let target = con_path(&self.en_url, palabra);
        let entries: Vec<EnEntry> = self.fetch_json(&target, "")?;
        formatear_en(entries.first())
    }
}

impl Default for Definir {
    fn default() -> Self {
        Self::new()
    }
}

/// Añade la palabra como segmento de path (escapada).
fn con_path(base: &str, palabra: &str) -> String {
    let mut url = match url::Url::parse(base) {
        Ok(url) => url,
        Err(_) => return format!("{base}{palabra}"),
    };
    if let Ok(mut segments) = url.path_segments_mut() {
        segments.push(palabra);
    }
    url.to_string()
}

#[derive(Debug, Default, Deserialize)]
struct RaeSense {
    #[serde(default)]
    raw: String,
}

#[derive(Debug, Default, Deserialize)]
struct RaeOrigin {
    #[serde(default)]
    raw: String,
}

#[derive(Debug, Default, Deserialize)]
struct RaeMeaning {
    #[serde(default)]
    origin: Option<RaeOrigin>,
    #[serde(default)]
    senses: Option<Vec<RaeSense>>,
}

#[derive(Debug, Default, Deserialize)]
struct RaeData {
    #[serde(default)]
    word: String,
    #[serde(default)]
    meanings: Vec<RaeMeaning>,
}

#[derive(Debug, Default, Deserialize)]
struct RaeResponse {
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    data: Option<RaeData>,
}

#[derive(Debug, Default, Deserialize)]
struct EnDefinition {
    #[serde(default)]
    definition: String,
}

#[derive(Debug, Default, Deserialize)]
struct EnMeaning {
    #[serde(default, rename = "partOfSpeech")]
    part_of_speech: String,
    #[serde(default)]
    definitions: Vec<EnDefinition>,
}

#[derive(Debug, Default, Deserialize)]
struct EnEntry {
    #[serde(default)]
    word: String,
    #[serde(default)]
    phonetic: String,
    #[serde(default)]
    meanings: Vec<EnMeaning>,
}

/// Formatea la respuesta de la RAE (equivalente a `formatearRae`).
fn formatear_rae(data: Option<&RaeData>, palabra: &str) -> Option<String> {
    let vacio = RaeData::default();
    let data: &RaeData = data.unwrap_or(&vacio);
    let word = if data.word.is_empty() {
        palabra
    } else {
        &data.word
    };
    let mut out = format!("📖 *{word}*\n");
    if let Some(origin) = data.meanings.first().and_then(|m| m.origin.as_ref()) {
        if !origin.raw.is_empty() {
            out.push_str(&format!("\n🌱 _{}_\n", origin.raw));
        }
    }

    let mut count = 0;
    for meaning in &data.meanings {
        let Some(senses) = &meaning.senses else {
            continue;
        };
        for sense in senses {
            if sense.raw.is_empty() || count >= MAX_SENTIDOS {
                break;
            }
            out.push('\n');
            out.push_str(&sense.raw);
            count += 1;
        }
        if count >= MAX_SENTIDOS {
            break;
        }
    }
    if count == 0 {
        return None;
    }
    Some(out.trim().to_string())
}

/// Formatea la entrada inglesa (equivalente a `definirEn`).
fn formatear_en(entry: Option<&EnEntry>) -> Option<String> {
    let entry = entry?;
    let mut out = format!("📖 *{}* 🇬🇧\n", entry.word);
    if !entry.phonetic.is_empty() {
        out.push_str(&format!("🔊 _{}_\n", entry.phonetic));
    }

    let mut count = 0;
    for meaning in &entry.meanings {
        out.push_str(&format!("\n*{}*\n", meaning.part_of_speech));
        for definition in meaning.definitions.iter().take(2) {
            if count >= MAX_SENTIDOS {
                break;
            }
            out.push_str(&format!("• {}\n", definition.definition));
            count += 1;
        }
        if count >= MAX_SENTIDOS {
            break;
        }
    }
    if count == 0 {
        return None;
    }
    Some(out.trim().to_string())
}

impl Addon for Definir {
    fn commands(&self) -> Vec<String> {
        vec!["definir".into(), "def".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let mut palabra = ctx.args.join(" ").trim().to_string();
        if palabra.is_empty() {
            if let Some(quoted) = ctx.quoted_message() {
                let txt = quoted.conversation.clone().unwrap_or_default();
                if let Some(first) = txt.split_whitespace().next() {
                    palabra = first.to_string();
                }
            }
        }
        if palabra.is_empty() || palabra.chars().any(|c| " \t\r\n".contains(c)) {
            ctx.react("⚠️")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text("📚 *Diccionario*\n\nUso: `.definir <palabra>`"),
                ctx.message.as_deref(),
            );
        }

        ctx.react("🔍")?;

        let resultado = self
            .buscar_rae(&palabra)
            .or_else(|| self.buscar_en(&palabra));

        let Some(texto) = resultado else {
            ctx.react("❌")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text(format!(
                    "No encontré \"{palabra}\" en el diccionario."
                )),
                ctx.message.as_deref(),
            );
        };

        ctx.send_quoted(&whatsbot_core::Message::text(texto), ctx.message.as_deref())?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, Message, MessageInfo, ReceivedMessage,
    };

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    #[test]
    fn definir_commands() {
        assert_eq!(
            Definir::new().commands(),
            vec!["definir".to_string(), "def".to_string()]
        );
    }

    #[test]
    fn definir_rae() {
        let (rae, _h1) = serve_many(1, |request| {
            assert!(request.starts_with("GET /casa"), "request={request:?}");
            Response::ok(
                "application/json",
                r#"{"ok":true,"data":{"word":"casa","meanings":[{"origin":{"raw":"lat. casa"},"senses":[{"raw":"Edificio para habitar."},{"raw":"Familia."}]}]}}"#
                    .as_bytes()
                    .to_vec(),
            )
        });
        let definir = Definir::with(cliente(), format!("{rae}/"), "http://127.0.0.1:1/");
        let c = Arc::new(Capture::default());
        definir.handle(&c.ctx("definir", &["casa"])).unwrap();
        assert_eq!(
            c.texts(),
            vec!["📖 *casa*\n\n🌱 _lat. casa_\n\nEdificio para habitar.\nFamilia.".to_string()]
        );
        assert_eq!(c.reactions(), vec!["🔍".to_string(), "✅".to_string()]);
    }

    #[test]
    fn definir_respaldo_ingles() {
        let (en, _h) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                r#"[{"word":"dog","phonetic":"/dɒɡ/","meanings":[{"partOfSpeech":"noun","definitions":[{"definition":"animal"},{"definition":"guy"},{"definition":"tercero"}]}]}]"#
                    .as_bytes()
                    .to_vec(),
            )
        });
        let definir = Definir::with(cliente(), "http://127.0.0.1:1/", format!("{en}/"));
        let c = Arc::new(Capture::default());
        definir.handle(&c.ctx("def", &["dog"])).unwrap();
        assert_eq!(
            c.texts(),
            vec!["📖 *dog* 🇬🇧\n🔊 _/dɒɡ/_\n\n*noun*\n• animal\n• guy".to_string()]
        );
    }

    #[test]
    fn definir_sin_resultado() {
        let (rae, _h1) = serve_many(1, |_| Response {
            status: 404,
            content_type: "application/json",
            body: b"{}".to_vec(),
        });
        let (en, _h2) = serve_many(1, |_| Response {
            status: 404,
            content_type: "application/json",
            body: b"[]".to_vec(),
        });
        let definir = Definir::with(cliente(), format!("{rae}/"), format!("{en}/"));
        let c = Arc::new(Capture::default());
        definir.handle(&c.ctx("definir", &["zzzz"])).unwrap();
        assert_eq!(c.reactions(), vec!["🔍".to_string(), "❌".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No encontré \"zzzz\""));
    }

    #[test]
    fn definir_sin_argumentos() {
        let c = Arc::new(Capture::default());
        Definir::new().handle(&c.ctx("definir", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Uso: `.definir <palabra>`"));
    }

    #[test]
    fn definir_palabra_citada() {
        let (rae, _h) = serve_many(1, |request| {
            assert!(request.starts_with("GET /perro"), "request={request:?}");
            Response::ok(
                "application/json",
                r#"{"ok":true,"data":{"word":"perro","meanings":[{"senses":[{"raw":"Mamífero doméstico."}]}]}}"#
                    .as_bytes()
                    .to_vec(),
            )
        });
        let definir = Definir::with(cliente(), format!("{rae}/"), "http://127.0.0.1:1/");
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("definir", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("definir".into()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(Message::text("perro ladra fuerte"))),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        definir.handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("📖 *perro*"), "texts={texts:?}");
    }
}
