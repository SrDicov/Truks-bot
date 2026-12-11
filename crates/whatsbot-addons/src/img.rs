//! `.img` / `.vision`: describe imágenes con la API multimodal.
//! Réplica de `addons/img.go`.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde_json::json;
use whatsbot_core::{Addon, Context, CoreError, Result};

use crate::llm::{Llm, LlmRequest};

const SYSTEM_INSTRUCTION: &str = "Describe esta imagen detalladamente. Si la imagen contiene texto, es de suma importancia que lo extraigas y lo proporciones textualmente tal cual aparece.";

type DownloadFn = Arc<dyn Fn(&Context, bool) -> Result<Vec<u8>> + Send + Sync>;
type ChatFn = Arc<dyn Fn(&str, &str) -> Result<String> + Send + Sync>;

/// Addon de descripción de imágenes.
pub struct Img {
    download: DownloadFn,
    chat: ChatFn,
}

impl Img {
    /// Addon con descarga y LLM reales.
    pub fn new() -> Self {
        let download: DownloadFn = Arc::new(|ctx, quoted| {
            if quoted {
                ctx.download_quoted()
            } else {
                let msg = ctx
                    .message
                    .as_ref()
                    .map(|m| m.message.clone())
                    .unwrap_or_default();
                ctx.download(&msg)
            }
        });

        let llm = Llm::new();
        let chat: ChatFn = Arc::new(move |data_url: &str, prompt: &str| {
            llm.chat(&LlmRequest {
                messages: vec![json!({
                    "role": "user",
                    "content": [
                        {"type": "text", "text": prompt},
                        {"type": "image_url", "image_url": {"url": data_url}},
                    ],
                })],
                timeout: Some(Duration::from_secs(90)),
                fallback_model: crate::llm::FALLBACK_MODEL.into(),
                ..Default::default()
            })
        });

        Self { download, chat }
    }

    /// Addon con descarga y chat inyectados (tests).
    pub fn with(
        download: impl Fn(&Context, bool) -> Result<Vec<u8>> + Send + Sync + 'static,
        chat: impl Fn(&str, &str) -> Result<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            download: Arc::new(download),
            chat: Arc::new(chat),
        }
    }

    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        eprintln!("Error en addon de imagen (img.js): {err}");
        ctx.react("❌")?;
        ctx.reply(&format!(
            "⚠️ No se pudo procesar la imagen.\nDetalle: {err}"
        ))
    }
}

impl Default for Img {
    fn default() -> Self {
        Self::new()
    }
}

/// `(mimetype, quoted, ok)` de la imagen adjunta o citada.
fn pick_image(ctx: &Context) -> (String, bool, bool) {
    if let Some(message) = &ctx.message {
        if let Some(image) = &message.message.image {
            return (image.mimetype.clone().unwrap_or_default(), false, true);
        }
    }
    if let Some(quoted) = ctx.quoted_message() {
        if let Some(image) = &quoted.image {
            return (image.mimetype.clone().unwrap_or_default(), true, true);
        }
    }
    (String::new(), false, false)
}

impl Addon for Img {
    fn commands(&self) -> Vec<String> {
        vec!["img".into(), "vision".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let (mimetype, quoted, ok) = pick_image(ctx);
        if !ok {
            return ctx.react("❓");
        }

        ctx.react("👁️")?;

        let buffer = match (self.download)(ctx, quoted) {
            Ok(buffer) if !buffer.is_empty() => buffer,
            Ok(_) => return Self::fail(ctx, &CoreError::Message("imagen vacía".into())),
            Err(err) => return Self::fail(ctx, &err),
        };

        let base64_image = base64::engine::general_purpose::STANDARD.encode(&buffer);
        let mimetype = if mimetype.is_empty() {
            "image/jpeg".to_string()
        } else {
            mimetype
        };
        let data_url = format!("data:{mimetype};base64,{base64_image}");

        let user_args = ctx.args.join(" ").trim().to_string();
        let mut final_prompt = SYSTEM_INSTRUCTION.to_string();
        if !user_args.is_empty() {
            final_prompt.push_str("\n\nInstrucción adicional del usuario: ");
            final_prompt.push_str(&user_args);
        }

        let description = match (self.chat)(&data_url, &final_prompt) {
            Ok(description) => description,
            Err(err) => return Self::fail(ctx, &err),
        };

        ctx.reply(&format!("📸 \n\n{description}"))?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{MediaMessage, MessageInfo, ReceivedMessage};

    fn ctx_con_imagen(c: &Arc<Capture>, with_image: bool) -> Context {
        let mut ctx = c.ctx("img", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: if with_image {
                whatsbot_core::Message {
                    image: Some(MediaMessage {
                        mimetype: Some("image/jpeg".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }
            } else {
                whatsbot_core::Message::text("img")
            },
        }));
        ctx
    }

    #[test]
    fn img_commands() {
        assert_eq!(
            Img::new().commands(),
            vec!["img".to_string(), "vision".to_string()]
        );
    }

    #[test]
    fn img_sin_imagen() {
        let c = Arc::new(Capture::default());
        Img::new().handle(&ctx_con_imagen(&c, false)).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn img_describe() {
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let prompts_chat = prompts.clone();
        let img = Img::with(
            |_, _| Ok(b"jpegdata".to_vec()),
            move |data_url: &str, prompt: &str| {
                assert!(data_url.starts_with("data:"));
                assert!(!prompt.is_empty());
                prompts_chat.lock().unwrap().push(prompt.to_string());
                Ok("Un gato naranja.".to_string())
            },
        );
        let c = Arc::new(Capture::default());
        img.handle(&ctx_con_imagen(&c, true)).unwrap();
        assert_eq!(c.reactions(), vec!["👁️".to_string(), "✅".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("gato naranja"));
        assert_eq!(prompts.lock().unwrap().len(), 1);
    }

    #[test]
    fn img_falla_chat() {
        let img = Img::with(
            |_, _| Ok(b"jpegdata".to_vec()),
            |_, _| Err(CoreError::Message("api caída".into())),
        );
        let c = Arc::new(Capture::default());
        img.handle(&ctx_con_imagen(&c, true)).unwrap();
        let reactions = c.reactions();
        assert_eq!(reactions.last().map(String::as_str), Some("❌"));
    }

    fn ctx_imagen(c: &Arc<Capture>, mimetype: Option<&str>) -> Context {
        let mut ctx = c.ctx("img", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                image: Some(MediaMessage {
                    mimetype: mimetype.map(str::to_string),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn img_pick_image_adjunta_y_citada() {
        let c = Arc::new(Capture::default());
        // Sin imagen ni cita.
        let mut ctx = ctx_con_imagen(&c, false);
        assert_eq!(pick_image(&ctx), (String::new(), false, false));

        // Cita sin imagen.
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(whatsbot_core::Message::text("solo texto"))),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        assert_eq!(pick_image(&ctx), (String::new(), false, false));

        // Cita con imagen.
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(whatsbot_core::Message {
                            image: Some(MediaMessage {
                                mimetype: Some("image/png".into()),
                                ..Default::default()
                            }),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        assert_eq!(pick_image(&ctx), ("image/png".to_string(), true, true));
    }

    #[test]
    fn img_errores_de_descarga_y_mime_vacio() {
        let c = Arc::new(Capture::default());

        // Descarga vacía.
        let img = Img::with(|_, _| Ok(Vec::new()), |_, _| Ok("x".into()));
        img.handle(&ctx_con_imagen(&c, true)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Error de descarga.
        let img = Img::with(
            |_, _| Err(CoreError::Message("sin descarga".into())),
            |_, _| Ok("x".into()),
        );
        img.handle(&ctx_con_imagen(&c, true)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Mimetype vacío: se asume image/jpeg.
        let img = Img::with(
            |_, _| Ok(b"x".to_vec()),
            |url, _| {
                assert!(url.starts_with("data:image/jpeg;base64,"), "url={url}");
                Ok("descrita".into())
            },
        );
        img.handle(&ctx_imagen(&c, None)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn img_cita_descarga_la_citada() {
        let img = Img::with(
            |_, quoted| {
                assert!(quoted, "debía descargar la cita");
                Ok(b"jpeg".to_vec())
            },
            |_, _| Ok("ok".into()),
        );
        let ctx = Context {
            message: Some(Arc::new(ReceivedMessage {
                info: MessageInfo::default(),
                message: whatsbot_core::Message {
                    extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                        context_info: Some(whatsbot_core::message::ContextInfo {
                            quoted_message: Some(Box::new(whatsbot_core::Message {
                                image: Some(MediaMessage::default()),
                                ..Default::default()
                            })),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            })),
            ..Default::default()
        };
        img.handle(&ctx).unwrap();
    }

    #[test]
    fn img_descarga_y_chat_reales() {
        let c = Arc::new(Capture::default());
        let img = Img::default();
        assert_eq!(img.commands().len(), 2);

        let mut ctx = c.ctx("img", &[]);
        ctx.download_hook = Some(Arc::new(|_| Ok(b"datos".to_vec())));
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message::text("x"),
        }));
        // Sin cita: descarga el mensaje actual.
        assert_eq!((img.download)(&ctx, false).unwrap(), b"datos");
        // Citada: usa la descarga de la cita.
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(whatsbot_core::Message::text("original"))),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        assert_eq!((img.download)(&ctx, true).unwrap(), b"datos");

        // La closure real del LLM construye la petición multimodal; sin clave
        // configurada falla de inmediato (no se toca la red).
        if !Llm::new().available() {
            assert!((img.chat)("data:image/jpeg;base64,AA==", "describe").is_err());
        }
    }
}
