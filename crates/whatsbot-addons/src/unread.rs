//! `.unread`: historial de chats en `assets/chatHistory.json` y resumen con LLM.
//! Réplica de `addons/unread.go`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use whatsbot_core::{Addon, Context, Message, ReceivedMessage, Result, paths};

use crate::llm::{Llm, LlmRequest};

const MAX_HISTORY: usize = 5000;
const SAVE_EVERY: usize = 200;
const SYSTEM_PROMPT: &str = "Eres un asistente experto en resumir conversaciones caóticas de grupos de WhatsApp.
Se te entregará un registro de chat. Cada línea empieza con \"[Hace X msgs]\" indicando la antigüedad del mensaje, seguido del remitente y el contenido. Algunos mensajes indican \"[Audio]\", dales la misma importancia.

Tu tarea:
1. Analizar el texto e identificar los temas principales y puntos más relevantes discutidos.
2. Generar un resumen estructurado estrictamente como una lista de viñetas (bullet points).
3. Al final de cada viñeta, DEBES incluir una estimación de hace cuántos mensajes ocurrió esto (ej: \"(Aprox. hace 450 msgs)\").
4. Ignora comandos de bots, spam corto o saludos irrelevantes. Ve al grano.
5. Mantén un tono neutral, claro y fácil de escanear. No inventes información.";

/// Entrada del historial.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadEntry {
    /// Texto del mensaje.
    #[serde(default)]
    pub text: String,
    /// Remitente (usuario).
    #[serde(default)]
    pub sender: String,
    /// Marca temporal (epoch ms).
    #[serde(default)]
    pub t: i64,
}

type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;
type SummarizeFn = Arc<dyn Fn(&str) -> Result<String> + Send + Sync>;
type AvailableFn = Arc<dyn Fn() -> bool + Send + Sync>;

/// Addon del historial y resumen.
pub struct Unread {
    history: Mutex<HashMap<String, Vec<UnreadEntry>>>,
    counter: Mutex<usize>,
    path: PathBuf,
    now: NowFn,
    http: Client,
    asr_url: String,
    asr_key: String,
    prepare: crate::asr::PrepareFn,
    summarize: SummarizeFn,
    available: AvailableFn,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Unread {
    /// Addon con la ruta real y el LLM del entorno.
    pub fn new() -> Self {
        Self::with_path(paths::data_path(&["assets", "chatHistory.json"]))
    }

    /// Addon con ruta inyectada (tests).
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        let unread = Self {
            history: Mutex::new(HashMap::new()),
            counter: Mutex::new(0),
            path: path.into(),
            now: Arc::new(now_millis),
            http: Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .expect("cliente HTTP válido"),
            asr_url: crate::asr::DEEPSEEK_ASR_URL.into(),
            asr_key: std::env::var("DEEPSEEK_API_KEY").unwrap_or_default(),
            prepare: Arc::new(crate::asr::prepare_audio_chunks),
            summarize: Arc::new(|formatted| {
                Llm::new().chat(&LlmRequest {
                    messages: vec![
                        serde_json::json!({"role": "system", "content": SYSTEM_PROMPT}),
                        serde_json::json!({"role": "user", "content": formatted}),
                    ],
                    temperature: Some(0.3),
                    timeout: Some(Duration::from_secs(30)),
                    fallback_model: crate::llm::FALLBACK_MODEL.into(),
                    ..Default::default()
                })
            }),
            available: Arc::new(|| Llm::new().available()),
        };
        unread.load();
        unread
    }

    /// Sustituye el resumen y la comprobación de disponibilidad (tests).
    pub fn with_llm(
        mut self,
        summarize: impl Fn(&str) -> Result<String> + Send + Sync + 'static,
        available: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.summarize = Arc::new(summarize);
        self.available = Arc::new(available);
        self
    }

    /// Lee el historial de disco (reemplaza el actual).
    pub fn load(&self) {
        let Ok(cargado) = paths::read_json::<HashMap<String, Vec<UnreadEntry>>>(&self.path) else {
            return;
        };
        *whatsbot_core::lock(&self.history) = cargado;
    }

    /// Guarda una copia del historial en disco.
    pub fn save(&self) {
        let snapshot = self.default_typing();
        if let Err(err) = paths::write_json(&self.path, &snapshot) {
            tracing::error!(error = %err, "unread: no se pudo guardar el historial");
        }
    }

    /// Copia del historial.
    pub fn default_typing(&self) -> HashMap<String, Vec<UnreadEntry>> {
        whatsbot_core::lock(&self.history).clone()
    }

    /// Últimas `n` entradas de un chat.
    pub fn get_recent(&self, jid: &str, n: usize) -> Vec<UnreadEntry> {
        let history = whatsbot_core::lock(&self.history);
        let Some(entries) = history.get(jid) else {
            return Vec::new();
        };
        let n = n.min(entries.len());
        entries[entries.len() - n..].to_vec()
    }

    /// Añade una entrada y guarda cada 200 mensajes.
    pub fn append(&self, jid: &str, entry: UnreadEntry) {
        let save = {
            let mut history = whatsbot_core::lock(&self.history);
            let entries = history.entry(jid.to_string()).or_default();
            entries.push(entry);
            if entries.len() > MAX_HISTORY {
                let excess = entries.len() - MAX_HISTORY;
                entries.drain(0..excess);
            }
            let mut counter = whatsbot_core::lock(&self.counter);
            *counter += 1;
            if *counter >= SAVE_EVERY {
                *counter = 0;
                true
            } else {
                false
            }
        };
        if save {
            self.save();
        }
    }

    /// Procesa un mensaje entrante para el historial.
    pub fn handle_incoming(&self, ctx: &Context, msg: &ReceivedMessage) {
        if msg.info.is_from_me {
            return;
        }
        let jid = msg.info.chat.to_string();
        let sender_jid = if msg.info.sender.to_string().is_empty() {
            jid.clone()
        } else {
            msg.info.sender.to_string()
        };
        let sender = sender_jid.split('@').next().unwrap_or("").to_string();

        let mut text = msg.message.extract_text();
        if msg.message.audio.is_some() && !self.asr_key.is_empty() {
            match self.transcribe(ctx, &msg.message) {
                Ok(t) => text = format!("[Audio] {t}"),
                Err(err) => {
                    tracing::error!(error = %err, "unread: error transcribiendo audio");
                    text = "[Audio ininteligible]".to_string();
                }
            }
        }
        if text.is_empty() {
            return;
        }
        self.append(
            &jid,
            UnreadEntry {
                text,
                sender,
                t: (self.now)(),
            },
        );
    }

    fn transcribe(&self, ctx: &Context, msg: &Message) -> Result<String> {
        let data = ctx.download(msg)?;
        crate::asr::transcribir(
            &self.http,
            &self.asr_url,
            &self.asr_key,
            &self.prepare,
            &data,
        )
    }
}

impl Default for Unread {
    fn default() -> Self {
        Self::new()
    }
}

/// Prefijo entero con signo (equivalente a `unreadParseIntPrefix`).
pub fn parse_int_prefix(s: &str) -> i64 {
    let s = s.trim();
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut neg = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        neg = bytes[i] == b'-';
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return 0;
    }
    let n: i64 = s[start..i].parse().unwrap_or(0);
    if neg { -n } else { n }
}

impl Addon for Unread {
    fn commands(&self) -> Vec<String> {
        vec!["unread".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let jid = ctx.chat_jid().to_string();
        let requested = ctx
            .args
            .first()
            .map(|arg| parse_int_prefix(arg))
            .unwrap_or(0);
        let requested = if requested == 0 { 500 } else { requested };
        let limit = requested.min(MAX_HISTORY as i64);
        if limit < 10 {
            return ctx.react("❓");
        }

        let history = self
            .history
            .lock()
            .unwrap()
            .get(&jid)
            .cloned()
            .unwrap_or_default();
        if history.is_empty() {
            return ctx.send_text("📭 No hay historial para este chat aún.");
        }
        if !(self.available)() {
            return ctx.react("❌");
        }

        ctx.react("⏳")?;

        let limit = (limit as usize).min(history.len());
        let slice = &history[history.len() - limit..];
        let lines: Vec<String> = slice
            .iter()
            .enumerate()
            .map(|(i, m)| format!("[Hace {} msgs] @{}: {}", slice.len() - i, m.sender, m.text))
            .collect();
        let formatted = lines.join("\n");

        let summary = match (self.summarize)(&formatted) {
            Ok(summary) => summary,
            Err(err) => {
                return ctx.send_text(&format!("❌ Error al generar el resumen. {err}"));
            }
        };

        ctx.send_text(&format!(
            "🧠 *Resumen de los últimos {} mensajes:*\n\n{summary}",
            slice.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::CoreError;
    use whatsbot_core::Jid;

    fn unread(dir: &std::path::Path) -> Unread {
        Unread::with_path(dir.join("chatHistory.json"))
    }

    #[test]
    fn unread_commands() {
        assert_eq!(Unread::new().commands(), vec!["unread".to_string()]);
    }

    #[test]
    fn unread_append_y_recent() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path());
        for i in 0..3 {
            unread.append(
                "1205@g.us",
                UnreadEntry {
                    text: "msg".into(),
                    sender: "u".into(),
                    t: i,
                },
            );
        }
        let recientes = unread.get_recent("1205@g.us", 2);
        assert_eq!(recientes.len(), 2);
        assert_eq!(recientes[1].text, "msg");
        assert!(unread.get_recent("otro@g.us", 5).is_empty());
    }

    #[test]
    fn unread_save_y_load() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path());
        unread.append(
            "1205@g.us",
            UnreadEntry {
                text: "hola".into(),
                sender: "584@s.whatsapp.net".into(),
                t: 1,
            },
        );
        unread.save();
        assert!(dir.path().join("chatHistory.json").exists());

        *unread.history.lock().unwrap() = HashMap::new();
        unread.load();
        let got = unread.get_recent("1205@g.us", 1);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, "hola");
    }

    #[test]
    fn unread_default_typing_es_copia() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path());
        unread.append(
            "a@g.us",
            UnreadEntry {
                text: "x".into(),
                ..Default::default()
            },
        );
        let mut copia = unread.default_typing();
        copia.get_mut("a@g.us").unwrap()[0].text = "mutado".into();
        assert_eq!(unread.get_recent("a@g.us", 1)[0].text, "x");
    }

    #[test]
    fn unread_parse_int_prefix() {
        for (entrada, want) in [
            ("42", 42),
            ("+7", 7),
            ("-3", -3),
            ("12abc", 12),
            ("nope", 0),
            ("", 0),
        ] {
            assert_eq!(parse_int_prefix(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn unread_handle_errores() {
        let dir = tempfile::tempdir().unwrap();
        let unread =
            unread(dir.path()).with_llm(|_| Err(CoreError::Message("api caída".into())), || true);
        unread.append(
            "1205@g.us",
            UnreadEntry {
                text: "hola".into(),
                ..Default::default()
            },
        );
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("unread", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        unread.handle(&ctx).unwrap();
        assert!(
            c.texts()[0].contains("Error al generar el resumen"),
            "{:?}",
            c.texts()
        );

        // Sin historial responde con aviso.
        let vacio = Arc::new(Capture::default());
        let mut ctx2 = vacio.ctx("unread", &["50"]);
        let mut mensaje = (*ctx.message.clone().unwrap()).clone();
        mensaje.info.chat = Jid::new("otro", whatsbot_core::jid::GROUP_SERVER);
        ctx2.message = Some(Arc::new(mensaje));
        unread.handle(&ctx2).unwrap();
        assert!(
            vacio.texts()[0].contains("No hay historial"),
            "{:?}",
            vacio.texts()
        );
    }

    #[test]
    fn unread_handle_resume() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path()).with_llm(
            |formatted| {
                assert!(formatted.contains("@u"));
                Ok("resumen".into())
            },
            || true,
        );
        unread.append(
            "1205@g.us",
            UnreadEntry {
                text: "hola".into(),
                sender: "u".into(),
                t: 1,
            },
        );
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("unread", &["50"]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        unread.handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("🧠 *Resumen de los últimos 1 mensajes:*"));
        assert!(texts[0].contains("resumen"));
    }

    #[test]
    fn unread_reloj_real_y_default() {
        let ahora = now_millis();
        assert!(ahora > 1_600_000_000_000, "ahora={ahora}");
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Unread::default().commands().len(), 1);
        let _ = unread(dir.path());
    }

    #[test]
    fn unread_append_rota_y_guarda() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path());
        for i in 0..MAX_HISTORY + 2 {
            unread.append(
                "a@g.us",
                UnreadEntry {
                    text: format!("m{i}"),
                    ..Default::default()
                },
            );
        }
        let recientes = unread.get_recent("a@g.us", MAX_HISTORY + 10);
        assert_eq!(recientes.len(), MAX_HISTORY);
        assert_eq!(
            recientes.last().unwrap().text,
            format!("m{}", MAX_HISTORY + 1)
        );
        assert_eq!(recientes[0].text, "m2", "los dos más viejos se descartaron");

        // SAVE_EVERY entradas fuerzan el guardado automático en disco.
        assert!(dir.path().join("chatHistory.json").exists());
    }

    #[test]
    fn unread_save_falla_sin_panico() {
        let dir = tempfile::tempdir().unwrap();
        // La ruta es un directorio: escribir el JSON falla y solo se registra.
        let unread = Unread::with_path(dir.path());
        unread.save();
    }

    fn ctx_con_chat(c: &Arc<Capture>) -> Context {
        let mut ctx = c.ctx("unread", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn unread_handle_limite_y_disponibilidad() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path()).with_llm(|_| Ok("r".into()), || false);
        unread.append(
            "1205@g.us",
            UnreadEntry {
                text: "hola".into(),
                ..Default::default()
            },
        );
        let c = Arc::new(Capture::default());

        let mut ctx = ctx_con_chat(&c);
        ctx.args = vec!["5".into()];
        unread.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);

        let mut ctx = ctx_con_chat(&c);
        ctx.args = vec!["50".into()];
        unread.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn unread_handle_incoming_texto_y_descartes() {
        let dir = tempfile::tempdir().unwrap();
        let unread = unread(dir.path());
        let c = Arc::new(Capture::default());
        let ctx = ctx_con_chat(&c);

        // De mí mismo: se ignora.
        unread.handle_incoming(
            &ctx,
            &ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    is_from_me: true,
                    ..Default::default()
                },
                message: Message::text("mío"),
            },
        );
        assert!(unread.get_recent("1205@g.us", 5).is_empty());

        // Sin remitente se usa el chat; sin texto no se guarda.
        unread.handle_incoming(
            &ctx,
            &ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    ..Default::default()
                },
                message: Message::text("hola"),
            },
        );
        let entradas = unread.get_recent("1205@g.us", 1);
        assert_eq!(entradas[0].sender, "1205");
        assert_eq!(entradas[0].text, "hola");

        // Audio sin clave de Groq: no hay texto que guardar.
        unread.handle_incoming(
            &ctx,
            &ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    ..Default::default()
                },
                message: Message {
                    audio: Some(whatsbot_core::message::MediaMessage::default()),
                    ..Default::default()
                },
            },
        );
        assert_eq!(unread.get_recent("1205@g.us", 10).len(), 1);
    }

    #[test]
    fn unread_handle_incoming_audio_transcrito() {
        use crate::testserver::{Response, serve_many};

        let dir = tempfile::tempdir().unwrap();
        let mut unread = unread(dir.path());
        let (url, server) = serve_many(1, |request| {
            assert!(request.starts_with("POST /v1"), "request={request:?}");
            assert!(request.contains("Bearer clave"), "request={request:?}");
            assert!(request.contains("name=\"file\""), "request={request:?}");
            Response::ok("application/json", br#"{"text":"hola audio"}"#.to_vec())
        });
        unread.asr_url = format!("{url}/v1");
        unread.asr_key = "clave".into();
        unread.prepare = Arc::new(|_| Ok(vec![b"trozo".to_vec()]));

        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con_chat(&c);
        ctx.download_hook = Some(Arc::new(|_| Ok(vec![1u8, 2, 3])));
        unread.handle_incoming(
            &ctx,
            &ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    ..Default::default()
                },
                message: Message {
                    audio: Some(whatsbot_core::message::MediaMessage::default()),
                    ..Default::default()
                },
            },
        );
        server.join().unwrap();
        assert_eq!(
            unread.get_recent("1205@g.us", 1)[0].text,
            "[Audio] hola audio"
        );
    }

    #[test]
    fn unread_transcribe_errores() {
        use crate::testserver::{Response, serve_many};

        let dir = tempfile::tempdir().unwrap();
        let mut unread = unread(dir.path());
        let (url, server) = serve_many(2, |request| {
            if request.contains("whisper") {
                Response {
                    status: 500,
                    content_type: "text/plain",
                    body: b"sin cuota".to_vec(),
                }
            } else {
                Response::ok("application/json", b"no es json".to_vec())
            }
        });
        unread.asr_url = format!("{url}/v1");
        unread.asr_key = "clave".into();
        unread.prepare = Arc::new(|_| Ok(vec![b"trozo".to_vec()]));

        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con_chat(&c);
        ctx.download_hook = Some(Arc::new(|_| Ok(vec![1u8, 2, 3])));
        let audio = Message {
            audio: Some(whatsbot_core::message::MediaMessage::default()),
            ..Default::default()
        };

        // HTTP no exitoso: el mensaje se guarda como ininteligible.
        assert!(unread.transcribe(&ctx, &audio).is_err());
        unread.handle_incoming(
            &ctx,
            &ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    ..Default::default()
                },
                message: audio.clone(),
            },
        );
        assert_eq!(
            unread.get_recent("1205@g.us", 1)[0].text,
            "[Audio ininteligible]"
        );

        // JSON inválido en una respuesta 200.
        assert!(unread.transcribe(&ctx, &audio).is_err());
        server.join().unwrap();
    }
}
