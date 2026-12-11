//! `.ping` y `.pong`: réplica de `addons/misc.go`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use whatsbot_core::{Addon, Context, Message, Result};

/// Medidor de latencia inyectable (equivale a `miscPingServer`).
pub type PingFn = Arc<dyn Fn(&Context) -> Result<Duration> + Send + Sync>;

/// Addon de ping/pong.
pub struct Misc {
    ping: PingFn,
}

impl Misc {
    /// Addon con el medidor real (transporte) o 0 sin cliente.
    pub fn new() -> Self {
        Self {
            ping: Arc::new(|ctx| match &ctx.transport {
                Some(transport) => transport.ping(),
                None => Ok(Duration::ZERO),
            }),
        }
    }

    /// Addon con medidor inyectado (tests).
    pub fn with_ping(ping: impl Fn(&Context) -> Result<Duration> + Send + Sync + 'static) -> Self {
        Self {
            ping: Arc::new(ping),
        }
    }
}

impl Default for Misc {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Misc {
    fn commands(&self) -> Vec<String> {
        vec!["ping".into(), "pong".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        match ctx.command.as_str() {
            "ping" => {
                ctx.react("📡")?;
                let elapsed = (self.ping)(ctx)?;
                let text = format!(
                    "🚀 *Ping a WhatsApp*\n\n⚡ Latencia: *{}ms*",
                    elapsed.as_millis()
                );
                ctx.send_quoted(&Message::text(text), ctx.message.as_deref())?;
                ctx.react("✅")
            }
            "pong" => {
                let start = Instant::now();
                let mut msg_id = String::new();
                if ctx.send_id_hook.is_some() || ctx.transport.is_some() {
                    if let Ok(id) = ctx.send_text_id("🏓") {
                        msg_id = id;
                    }
                }
                if msg_id.is_empty() {
                    ctx.send_quoted(&Message::text("🏓"), ctx.message.as_deref())?;
                }
                ctx.edit(
                    &msg_id,
                    &format!("🏓 pong: {}ms", start.elapsed().as_millis()),
                )
            }
            _ => ctx.react("❓"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use whatsbot_core::CoreError;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    #[derive(Default)]
    struct Capture {
        texts: Mutex<Vec<String>>,
        reactions: Mutex<Vec<String>>,
    }

    impl Capture {
        fn ctx(self: &Arc<Self>, command: &str) -> Context {
            let textos = self.clone();
            let reacciones = self.clone();
            Context {
                command: command.into(),
                send_hook: Some(Arc::new(move |msg: &Message| {
                    textos.texts.lock().unwrap().push(msg.extract_text());
                    Ok(())
                })),
                react_hook: Some(Arc::new(move |emoji: &str| {
                    reacciones.reactions.lock().unwrap().push(emoji.to_string());
                    Ok(())
                })),
                ..Default::default()
            }
        }

        fn texts(&self) -> Vec<String> {
            whatsbot_core::lock(&self.texts).clone()
        }

        fn reactions(&self) -> Vec<String> {
            whatsbot_core::lock(&self.reactions).clone()
        }
    }

    #[test]
    fn misc_commands() {
        assert_eq!(
            Misc::new().commands(),
            vec!["ping".to_string(), "pong".to_string()]
        );
    }

    #[test]
    fn misc_ping() {
        let c = Arc::new(Capture::default());
        Misc::with_ping(|_| Ok(Duration::from_millis(42)))
            .handle(&c.ctx("ping"))
            .unwrap();
        let textos = c.texts();
        assert_eq!(textos.len(), 1);
        for fragment in ["🚀 *Ping a WhatsApp*", "⚡ Latencia: *42ms*"] {
            assert!(textos[0].contains(fragment), "falta {fragment:?}");
        }
        assert_eq!(c.reactions(), vec!["📡".to_string(), "✅".to_string()]);
    }

    #[test]
    fn misc_pong() {
        let c = Arc::new(Capture::default());
        Misc::new().handle(&c.ctx("pong")).unwrap();
        let textos = c.texts();
        assert_eq!(textos.len(), 2);
        assert_eq!(textos[0], "🏓");
        assert!(textos[1].starts_with("🏓 pong: "));
        assert!(textos[1].ends_with("ms"));
        assert!(c.reactions().is_empty());
    }

    #[test]
    fn misc_ping_propaga_error() {
        let c = Arc::new(Capture::default());
        let err = Misc::with_ping(|_| Err(CoreError::Message("sin red".into())))
            .handle(&c.ctx("ping"))
            .unwrap_err();
        assert!(err.to_string().contains("sin red"));
        assert_eq!(c.reactions(), vec!["📡".to_string()]);
    }

    #[test]
    fn misc_comando_desconocido() {
        let c = Arc::new(Capture::default());
        Misc::new().handle(&c.ctx("otro")).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn misc_pong_edita_en_lugar_de_enviar() {
        let editado = Arc::new(Mutex::new(String::new()));
        let ctx = Context {
            command: "pong".into(),
            message: Some(Arc::new(ReceivedMessage {
                info: MessageInfo::default(),
                ..Default::default()
            })),
            send_id_hook: Some(Arc::new(|_| Ok("ID-PONG".to_string()))),
            edit_hook: Some({
                let editado = editado.clone();
                Arc::new(move |id: &str, texto: &str| {
                    *editado.lock().unwrap() = format!("{id}|{texto}");
                    Ok(())
                })
            }),
            ..Default::default()
        };
        Misc::new().handle(&ctx).unwrap();
        let editado = editado.lock().unwrap().clone();
        assert!(
            editado.starts_with("ID-PONG|🏓 pong: "),
            "edición={editado:?}"
        );
    }
}
