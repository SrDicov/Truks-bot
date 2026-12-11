//! `.tr` / `.tri`: transcripción de audio y limpieza con LLM.
//! Réplica de `addons/trans.go`.

use std::sync::Arc;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::json;
use whatsbot_core::{Addon, Context, Message, Result};

use crate::llm::{Llm, LlmRequest};

const SYSTEM_PROMPT: &str = "Eres un editor de texto experto. Tu única tarea es tomar la transcripción de voz proporcionada y limpiarla: elimina muletillas, tartamudeos y repeticiones innecesarias, y corrige errores gramaticales. Es de suma importancia que mantengas estrictamente el mismo idioma en el que está hablada la transcripción original. No añadas introducciones, explicaciones, ni comentarios extra. Solo devuelve el texto limpio.";

type DownloadFn = Arc<dyn Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync>;

/// Addon de transcripción.
pub struct Trans {
    http: Client,
    asr_url: String,
    asr_key: String,
    deepseek_url: String,
    llm: Llm,
    download: DownloadFn,
    prepare: crate::asr::PrepareFn,
}

impl Trans {
    /// Addon con los servicios reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .expect("cliente HTTP válido"),
            asr_url: crate::asr::DEEPSEEK_ASR_URL.into(),
            asr_key: std::env::var("DEEPSEEK_API_KEY").unwrap_or_default(),
            deepseek_url: "https://api.deepseek.com/chat/completions".into(),
            llm: Llm::new(),
            download: Arc::new(|ctx, msg| ctx.download(msg)),
            prepare: Arc::new(crate::asr::prepare_audio_chunks),
        }
    }

    /// Addon con dependencias inyectadas (tests).
    #[allow(clippy::too_many_arguments)] // constructor de test
    pub fn with(
        http: Client,
        asr_url: impl Into<String>,
        asr_key: impl Into<String>,
        deepseek_url: impl Into<String>,
        llm: Llm,
        download: impl Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync + 'static,
        prepare: impl Fn(&[u8]) -> Result<Vec<Vec<u8>>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            http,
            asr_url: asr_url.into(),
            asr_key: asr_key.into(),
            deepseek_url: deepseek_url.into(),
            llm,
            download: Arc::new(download),
            prepare: Arc::new(prepare),
        }
    }

    /// Prepara el audio y une la transcripción de todos los trozos.
    fn transcribir(&self, data: &[u8]) -> Result<String> {
        crate::asr::transcribir(
            &self.http,
            &self.asr_url,
            &self.asr_key,
            &self.prepare,
            data,
        )
    }

    /// Pide al LLM la limpieza del texto (lógica `.tri`).
    fn limpiar(&self, texto: &str) -> Result<String> {
        self.llm.chat(&LlmRequest {
            messages: vec![
                json!({"role": "system", "content": SYSTEM_PROMPT}),
                json!({"role": "user", "content": texto}),
            ],
            timeout: Some(Duration::from_secs(60)),
            http: Some(self.http.clone()),
            fallback_url: self.deepseek_url.clone(),
            fallback_model: crate::llm::FALLBACK_MODEL.into(),
            ..Default::default()
        })
    }

    /// Ejecuta el flujo una vez detectado el audio.
    fn procesar(&self, ctx: &Context, target: &Message, cmd: &str) -> Result<()> {
        ctx.react("⏳")?;
        let buffer = (self.download)(ctx, target)?;
        let transcription = self.transcribir(&buffer)?;

        match cmd {
            "tr" => {
                ctx.send_quoted(
                    &Message::text(format!("🎙️ \n{transcription}")),
                    ctx.message.as_deref(),
                )?;
                ctx.react("✅")
            }
            "tri" => match self.limpiar(&transcription) {
                Ok(clean) => {
                    ctx.send_quoted(
                        &Message::text(format!("✨ \n{clean}")),
                        ctx.message.as_deref(),
                    )?;
                    ctx.react("✅")
                }
                Err(err) => {
                    eprintln!("Error en DeepSeek: {err}");
                    ctx.send_quoted(
                        &Message::text(format!(
                            "⚠️ (Fallback a transcripción cruda)\n\n{transcription}"
                        )),
                        ctx.message.as_deref(),
                    )
                }
            },
            _ => Ok(()),
        }
    }
}

impl Default for Trans {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Trans {
    fn commands(&self) -> Vec<String> {
        vec!["tr".into(), "tri".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let mut target: Option<Message> = None;
        // Se desenvuelven view-once/efímeros/audio-sticker antes de mirar el audio.
        if let Some(message) = &ctx.message {
            if crate::sa::unwrap_message(&message.message).audio.is_some() {
                target = Some(message.message.clone());
            }
        }
        if target.is_none() {
            if let Some(quoted) = ctx.quoted_message() {
                if crate::sa::unwrap_message(quoted).audio.is_some() {
                    target = Some(quoted.clone());
                }
            }
        }
        let Some(target) = target else {
            return ctx.react("❓");
        };

        if let Err(err) = self.procesar(ctx, &target, &ctx.command) {
            eprintln!("Error en addon de transcripción: {err}");
            return ctx.react("❌");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::llm::LlmConfig;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, MediaMessage, MessageInfo, ReceivedMessage,
    };

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    struct Setup {
        asr: String,
        deepseek: String,
    }

    fn setup(
        asr: Response,
        deepseek: Option<Response>,
    ) -> (Setup, std::thread::JoinHandle<Vec<String>>) {
        let (asr_url, asr_handle) = serve_many(1, move |_| Response {
            status: asr.status,
            content_type: asr.content_type,
            body: asr.body.clone(),
        });
        let deepseek_url = match deepseek {
            Some(response) => {
                let (url, _h) = serve_many(1, move |_| Response {
                    status: response.status,
                    content_type: response.content_type,
                    body: response.body.clone(),
                });
                url
            }
            None => "http://127.0.0.1:1".to_string(),
        };
        (
            Setup {
                asr: asr_url,
                deepseek: deepseek_url,
            },
            asr_handle,
        )
    }

    fn json_ok(body: &str) -> Response {
        Response::ok("application/json", body.as_bytes().to_vec())
    }

    fn trans(setup: &Setup) -> Trans {
        let llm = Llm::with(cliente(), LlmConfig::default());
        Trans::with(
            cliente(),
            &setup.asr,
            "clave-prueba",
            &setup.deepseek,
            llm,
            |_, _| Ok(b"audio".to_vec()),
            |_| Ok(vec![b"trozo".to_vec()]),
        )
    }

    fn audio_ctx(c: &Arc<Capture>, cmd: &str) -> Context {
        let mut ctx = c.ctx(cmd, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            },
        }));
        ctx
    }

    fn quoted_audio_ctx(c: &Arc<Capture>, cmd: &str) -> Context {
        let mut ctx = c.ctx(cmd, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some(cmd.to_string()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(Message {
                            audio: Some(MediaMessage::default()),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn trans_commands() {
        assert_eq!(
            Trans::new().commands(),
            vec!["tr".to_string(), "tri".to_string()]
        );
    }

    #[test]
    fn trans_sin_audio() {
        let c = Arc::new(Capture::default());
        Trans::new().handle(&c.ctx("tr", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn trans_tr() {
        let (setup, handle) = setup(json_ok(r#"{"text":"hola mundo"}"#), None);
        let c = Arc::new(Capture::default());
        trans(&setup).handle(&audio_ctx(&c, "tr")).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.contains("Bearer clave-prueba"),
            "request={request:?}"
        );
        assert_eq!(c.texts(), vec!["🎙️ \nhola mundo".to_string()]);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn trans_tri() {
        let (setup, _handle) = setup(
            json_ok(r#"{"text":"eh hola eh"}"#),
            Some(json_ok(
                r#"{"choices":[{"message":{"content":"  hola  "}}]}"#,
            )),
        );
        let c = Arc::new(Capture::default());
        trans(&setup).handle(&audio_ctx(&c, "tri")).unwrap();
        assert_eq!(c.texts(), vec!["✨ \nhola".to_string()]);
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn trans_tri_fallback() {
        let (setup, _handle) = setup(
            json_ok(r#"{"text":"eh hola eh"}"#),
            Some(Response {
                status: 500,
                content_type: "text/plain",
                body: b"boom".to_vec(),
            }),
        );
        let c = Arc::new(Capture::default());
        trans(&setup).handle(&audio_ctx(&c, "tri")).unwrap();
        assert_eq!(
            c.texts(),
            vec!["⚠️ (Fallback a transcripción cruda)\n\neh hola eh".to_string()]
        );
        assert_eq!(c.reactions(), vec!["⏳".to_string()]);
    }

    #[test]
    fn trans_audio_citado() {
        let (setup, _handle) = setup(json_ok(r#"{"text":"citado"}"#), None);
        let c = Arc::new(Capture::default());
        trans(&setup).handle(&quoted_audio_ctx(&c, "tr")).unwrap();
        assert_eq!(c.texts(), vec!["🎙️ \ncitado".to_string()]);
    }

    #[test]
    fn trans_asr_falla() {
        let (setup, _handle) = setup(
            Response {
                status: 500,
                content_type: "text/plain",
                body: b"boom".to_vec(),
            },
            None,
        );
        let c = Arc::new(Capture::default());
        trans(&setup).handle(&audio_ctx(&c, "tr")).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);
    }

    #[test]
    fn trans_audio_envuelto() {
        let (setup, _handle) = setup(json_ok(r#"{"text":"envuelto"}"#), None);
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("tr", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("tr".into()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(Message {
                            view_once: Some(Box::new(Message {
                                audio: Some(MediaMessage::default()),
                                ..Default::default()
                            })),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        trans(&setup).handle(&ctx).unwrap();
        assert_eq!(c.texts(), vec!["🎙️ \nenvuelto".to_string()]);
    }

    #[test]
    fn trans_varios_trozos_y_respuestas_vacias() {
        // Dos trozos: se concatenan las transcripciones.
        let (asr, handle) = serve_many(2, |_| json_ok(r#"{"text":"parte"}"#));
        let c = Arc::new(Capture::default());
        let llm = Llm::with(cliente(), LlmConfig::default());
        Trans::with(
            cliente(),
            asr,
            "k",
            "http://127.0.0.1:1",
            llm,
            |_, _| Ok(b"audio".to_vec()),
            |_| Ok(vec![b"a".to_vec(), b"b".to_vec()]),
        )
        .handle(&audio_ctx(&c, "tr"))
        .unwrap();
        handle.join().unwrap();
        assert_eq!(c.texts(), vec!["🎙️ \nparte parte".to_string()]);

        // Sin texto en la respuesta: error y reacción ❌.
        let (asr, handle) = serve_many(1, |_| json_ok(r#"{"text":"  "}"#));
        let c = Arc::new(Capture::default());
        let llm = Llm::with(cliente(), LlmConfig::default());
        Trans::with(
            cliente(),
            asr,
            "k",
            "http://127.0.0.1:1",
            llm,
            |_, _| Ok(b"audio".to_vec()),
            |_| Ok(vec![b"a".to_vec()]),
        )
        .handle(&audio_ctx(&c, "tr"))
        .unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);

        // Preparación vacía: error controlado.
        let c = Arc::new(Capture::default());
        let llm = Llm::with(cliente(), LlmConfig::default());
        Trans::with(
            cliente(),
            "http://127.0.0.1:1",
            "k",
            "http://127.0.0.1:1",
            llm,
            |_, _| Ok(b"audio".to_vec()),
            |_| Ok(Vec::new()),
        )
        .handle(&audio_ctx(&c, "tr"))
        .unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);
    }
}
