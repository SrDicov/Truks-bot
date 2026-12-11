//! `.resu`: transcribe audio/vídeo con el ASR de DeepSeek y resume con LLM.
//! Réplica de `addons/resume.go`.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::blocking::Client;
use serde_json::json;
use whatsbot_core::{Addon, Context, CoreError, Message, Result};

use crate::llm::{Llm, LlmRequest};

const SYSTEM_PROMPT: &str = "Eres un asistente experto en síntesis. Tu única tarea es leer la transcripción proporcionada y resumir su mensaje principal en exactamente UNA sola oración. Es estrictamente necesario que el resumen generado esté en el mismo idioma en el que está escrita la transcripción original. No añadas introducciones, viñetas ni comentarios extra.";

type DownloadFn = Arc<dyn Fn(&Context, Option<&Message>) -> Result<Vec<u8>> + Send + Sync>;

/// Addon de resumen de audio/vídeo.
pub struct Resume {
    http: Client,
    asr_url: String,
    asr_key: String,
    deepseek_url: String,
    llm: Llm,
    download: DownloadFn,
    prepare: crate::asr::PrepareFn,
}

impl Resume {
    /// Addon con los servicios reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(120))
                .build()
                .expect("cliente HTTP válido"),
            asr_url: crate::asr::DEEPSEEK_ASR_URL.into(),
            asr_key: std::env::var("DEEPSEEK_API_KEY").unwrap_or_default(),
            deepseek_url: "https://api.deepseek.com/chat/completions".into(),
            llm: Llm::new(),
            prepare: Arc::new(crate::asr::prepare_audio_chunks),
            download: Arc::new(|ctx, quoted| match quoted {
                Some(quoted) => ctx.download(quoted),
                None => {
                    let msg = ctx
                        .message
                        .as_ref()
                        .map(|m| m.message.clone())
                        .unwrap_or_default();
                    ctx.download(&msg)
                }
            }),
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
        download: impl Fn(&Context, Option<&Message>) -> Result<Vec<u8>> + Send + Sync + 'static,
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

    fn transcribe(&self, audio: &[u8]) -> Result<String> {
        crate::asr::transcribir(
            &self.http,
            &self.asr_url,
            &self.asr_key,
            &self.prepare,
            audio,
        )
    }

    fn summarize(&self, transcription: &str, user_prompt: &str) -> Result<String> {
        let mut instruction = SYSTEM_PROMPT.to_string();
        if !user_prompt.is_empty() {
            instruction.push_str(&format!(
                " Adicionalmente, el usuario ha solicitado que apliques esta condición/enfoque a tu resumen: \"{user_prompt}\"."
            ));
        }
        self.llm.chat(&LlmRequest {
            messages: vec![
                json!({"role": "system", "content": instruction}),
                json!({"role": "user", "content": transcription}),
            ],
            timeout: Some(Duration::from_secs(90)),
            http: Some(self.http.clone()),
            fallback_url: self.deepseek_url.clone(),
            fallback_model: crate::llm::FALLBACK_MODEL.into(),
            ..Default::default()
        })
    }

    fn fail(&self, ctx: &Context, err: &CoreError) {
        tracing::error!(error = %err, "Error en addon .resu:");
        let _ = ctx.react("❌");
    }
}

impl Default for Resume {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Resume {
    fn commands(&self) -> Vec<String> {
        vec!["resu".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let msg = ctx.message.as_ref().map(|m| m.message.clone());
        let quoted = ctx.quoted_message().cloned();

        // Se desenvuelven view-once/efímeros antes de mirar el audio o vídeo.
        let es_audio = |m: &Message| crate::sa::unwrap_message(m).audio.is_some();
        let es_video = |m: &Message| crate::sa::unwrap_message(m).video.is_some();
        let is_audio = msg.as_ref().map(es_audio).unwrap_or(false);
        let is_quoted_audio = quoted.as_ref().map(es_audio).unwrap_or(false);
        let is_video = msg.as_ref().map(es_video).unwrap_or(false);
        let is_quoted_video = quoted.as_ref().map(es_video).unwrap_or(false);

        if !is_audio && !is_quoted_audio && !is_video && !is_quoted_video {
            return ctx.react("❓");
        }

        if let Err(err) = ctx.react("⏳") {
            tracing::error!(error = %err, "Error en addon .resu:");
            let _ = ctx.react("❌");
            return Ok(());
        }

        let user_prompt = ctx.args.join(" ").trim().to_string();
        let download_quoted = if is_quoted_audio || is_quoted_video {
            quoted.as_ref()
        } else {
            None
        };

        let buffer = match (self.download)(ctx, download_quoted) {
            Ok(buffer) => buffer,
            Err(err) => {
                self.fail(ctx, &err);
                return Ok(());
            }
        };

        let audio = if is_audio || is_quoted_audio {
            buffer
        } else {
            match resume_extract_audio_ffmpeg(&buffer) {
                Ok(audio) => audio,
                Err(err) => {
                    self.fail(ctx, &err);
                    return Ok(());
                }
            }
        };

        if audio.is_empty() {
            self.fail(
                ctx,
                &CoreError::Message("El video no contiene pista de audio".into()),
            );
            return Ok(());
        }

        let transcription = match self.transcribe(&audio) {
            Ok(text) => text,
            Err(err) => {
                self.fail(ctx, &err);
                return Ok(());
            }
        };
        if transcription.is_empty() {
            self.fail(ctx, &CoreError::Message("El ASR no devolvió texto.".into()));
            return Ok(());
        }

        let summary = match self.summarize(&transcription, &user_prompt) {
            Ok(summary) => summary,
            Err(err) => {
                self.fail(ctx, &err);
                return Ok(());
            }
        };

        if let Err(err) = ctx.send_quoted(
            &Message::text(format!("📝 \n{summary}")),
            ctx.message.as_deref(),
        ) {
            self.fail(ctx, &err);
            return Ok(());
        }
        ctx.react("✅")
    }
}

/// Extrae MP3 de un vídeo con ffmpeg tras validar la pista de audio.
pub fn resume_extract_audio_ffmpeg(video: &[u8]) -> Result<Vec<u8>> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir();
    let input_path = dir.join(format!("video_{stamp}.mp4"));
    let output_path = dir.join(format!("audio_{stamp}.mp3"));

    std::fs::write(&input_path, video)?;
    let result = (|| -> Result<Vec<u8>> {
        if let Ok(false) = has_audio_stream(&input_path) {
            return Err(CoreError::Message(
                "Error al extraer el audio del video con ffmpeg".into(),
            ));
        }
        run_command(
            "ffmpeg",
            &[
                "-i",
                &input_path.to_string_lossy(),
                "-vn",
                "-acodec",
                "libmp3lame",
                "-q:a",
                "2",
                "-y",
                &output_path.to_string_lossy(),
            ],
        )
        .map_err(|_| CoreError::Message("Error al extraer el audio del video con ffmpeg".into()))?;
        let audio = std::fs::read(&output_path).map_err(|_| {
            CoreError::Message("El archivo de audio extraído no pudo ser leído".into())
        })?;
        if audio.is_empty() {
            return Err(CoreError::Message(
                "El video no contiene pista de audio".into(),
            ));
        }
        Ok(audio)
    })();

    let _ = std::fs::remove_file(&input_path);
    let _ = std::fs::remove_file(&output_path);
    result
}

fn has_audio_stream(input_path: &std::path::Path) -> Result<bool> {
    let out = run_command(
        "ffprobe",
        &[
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            &input_path.to_string_lossy(),
        ],
    )?;
    Ok(!String::from_utf8_lossy(&out).trim().is_empty())
}

fn run_command(name: &str, args: &[&str]) -> Result<Vec<u8>> {
    let output = std::process::Command::new(name)
        .args(args)
        .output()
        .map_err(|err| CoreError::Message(format!("{name}: {err}")))?;
    if !output.status.success() {
        return Err(CoreError::Message(format!(
            "{name}: {} ({})",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::llm::LlmConfig;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use whatsbot_core::message::{MediaMessage, MessageInfo, ReceivedMessage};

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn ctx_con(msg: Message) -> (Context, Arc<Capture>) {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("resu", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: msg,
        }));
        (ctx, c)
    }

    #[test]
    fn resume_commands() {
        assert_eq!(Resume::new().commands(), vec!["resu".to_string()]);
    }

    #[test]
    fn resume_sin_media() {
        let (ctx, c) = ctx_con(Message::text("resu"));
        Resume::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn resume_flujo_video_extrae_audio() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let video_path = dir.path().join("clip.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "1",
                "-shortest",
            ])
            .arg(&video_path)
            .status()
            .unwrap();
        assert!(status.success());
        let video = std::fs::read(&video_path).unwrap();

        let (url, _handle) = serve_many(2, |request| {
            if request.contains("asr") {
                Response::ok(
                    "application/json",
                    r#"{"text":"transcripción del video"}"#.as_bytes().to_vec(),
                )
            } else {
                Response::ok(
                    "application/json",
                    r#"{"choices":[{"message":{"content":"Resumen del video."}}]}"#
                        .as_bytes()
                        .to_vec(),
                )
            }
        });
        let llm = Llm::with(cliente(), crate::llm::LlmConfig::default());
        let resume = Resume::with(
            cliente(),
            format!("{url}/asr"),
            "clave",
            format!("{url}/chat"),
            llm,
            move |_, _| Ok(video.clone()),
            |_| Ok(vec![b"trozo".to_vec()]),
        );

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("resu", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            },
        }));
        resume.handle(&ctx).unwrap();
        let textos = c.texts();
        assert!(
            textos.iter().any(|t| t.contains("Resumen del video.")),
            "{textos:?}"
        );
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn resume_flujo_audio() {
        let (url, _handle) = serve_many(2, |request| {
            if request.contains("asr") {
                Response::ok(
                    "application/json",
                    r#"{"text":"esta es la transcripción del audio"}"#.as_bytes().to_vec(),
                )
            } else {
                Response::ok(
                    "application/json",
                    r#"{"choices":[{"message":{"content":"Resumen en una oración."}}]}"#
                        .as_bytes()
                        .to_vec(),
                )
            }
        });
        let llm = Llm::with(cliente(), LlmConfig::default());
        let resume = Resume::with(
            cliente(),
            format!("{url}/asr"),
            "clave",
            format!("{url}/chat/completions"),
            llm,
            |_, _| Ok(b"OggS audio".to_vec()),
            |_| Ok(vec![b"trozo".to_vec()]),
        );

        let (ctx, c) = ctx_con(Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        });
        resume.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Resumen en una oración."));
    }

    #[test]
    fn resume_audio_envuelto() {
        let (url, _handle) = serve_many(2, |request| {
            if request.contains("asr") {
                Response::ok(
                    "application/json",
                    r#"{"text":"audio envuelto"}"#.as_bytes().to_vec(),
                )
            } else {
                Response::ok(
                    "application/json",
                    r#"{"choices":[{"message":{"content":"Resumen."}}]}"#
                        .as_bytes()
                        .to_vec(),
                )
            }
        });
        let llm = Llm::with(cliente(), LlmConfig::default());
        let resume = Resume::with(
            cliente(),
            format!("{url}/asr"),
            "clave",
            format!("{url}/chat"),
            llm,
            |_, _| Ok(b"OggS audio".to_vec()),
            |_| Ok(vec![b"trozo".to_vec()]),
        );
        let (ctx, c) = ctx_con(Message {
            view_once: Some(Box::new(Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            })),
            ..Default::default()
        });
        resume.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
        assert!(c.texts()[0].contains("Resumen."));
    }

    #[test]
    fn resume_falla_transcripcion() {
        let (url, _handle) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: b"boom".to_vec(),
        });
        let llm = Llm::with(cliente(), LlmConfig::default());
        let resume = Resume::with(
            cliente(),
            url,
            "clave",
            "http://127.0.0.1:1",
            llm,
            |_, _| Ok(b"audio".to_vec()),
            |_| Ok(vec![b"trozo".to_vec()]),
        );

        let (ctx, c) = ctx_con(Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        });
        resume.handle(&ctx).unwrap();
        let reactions = c.reactions();
        assert_eq!(reactions.last().map(String::as_str), Some("❌"));
    }
}
