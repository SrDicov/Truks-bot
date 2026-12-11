//! `.pin` / `.unpin`: fija o desfija el mensaje citado. Réplica de
//! `addons/pin.go`.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use whatsbot_core::message::{Message, PinMessage, PinType};
use whatsbot_core::transport::GroupInfo;
use whatsbot_core::{Addon, Context, Jid, Result};

use crate::shared::sender_is_admin_or_owner_with;

type OwnersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type GroupInfoFn = Arc<dyn Fn(&Context) -> Result<GroupInfo> + Send + Sync>;

/// Addon de fijado de mensajes.
pub struct Pin {
    owners: OwnersFn,
    group_info: GroupInfoFn,
}

impl Pin {
    /// Addon con entorno y transporte reales.
    pub fn new() -> Self {
        Self {
            owners: Arc::new(crate::shared::owner_numbers),
            group_info: Arc::new(|ctx| ctx.group_info()),
        }
    }

    /// Addon con dueños y grupo inyectados (tests).
    pub fn with(
        owners: impl Fn() -> Vec<String> + Send + Sync + 'static,
        group_info: impl Fn(&Context) -> Result<GroupInfo> + Send + Sync + 'static,
    ) -> Self {
        Self {
            owners: Arc::new(owners),
            group_info: Arc::new(group_info),
        }
    }
}

impl Default for Pin {
    fn default() -> Self {
        Self::new()
    }
}

/// 24 h por defecto, 7 días con "1", 30 días con "2".
pub fn pin_duration(args: &[String]) -> u32 {
    match args.first().map(String::as_str) {
        Some("1") => 604800,
        Some("2") => 2592000,
        _ => 86400,
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Addon for Pin {
    fn commands(&self) -> Vec<String> {
        vec!["pin".into(), "unpin".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !ctx.is_group() {
            return Ok(());
        }
        let info = match (self.group_info)(ctx) {
            Ok(info) => info,
            Err(err) => {
                tracing::error!(error = %err, "PIN: no se pudo obtener el grupo");
                return ctx.react("❌");
            }
        };
        if !sender_is_admin_or_owner_with(ctx, &info, &(self.owners)()) {
            return ctx.react("⛔");
        }

        let Some(context_info) = ctx.context_info() else {
            return ctx.reply("⚠️ Debes responder al mensaje que deseas fijar o desfijar.");
        };
        if context_info.stanza_id.is_empty() {
            return ctx.reply("⚠️ Debes responder al mensaje que deseas fijar o desfijar.");
        }

        let participante = match Jid::parse(&context_info.participant) {
            Ok(jid) => jid.to_non_ad().to_string(),
            Err(_) => context_info.participant.clone(),
        };

        let (fijar, segundos) = match ctx.command.as_str() {
            "unpin" => (false, 0),
            "pin" => (true, pin_duration(&ctx.args)),
            _ => return Ok(()),
        };

        let msg = Message {
            pin: Some(PinMessage {
                remote_jid: ctx.chat_jid().to_non_ad().to_string(),
                id: context_info.stanza_id.clone(),
                participant: participante,
                from_me: false,
                pin_type: if fijar {
                    PinType::PinForAll
                } else {
                    PinType::UnpinForAll
                },
                sender_timestamp_ms: now_millis(),
                duration_secs: segundos,
            }),
            ..Default::default()
        };

        if let Err(err) = ctx.send_message(&msg) {
            tracing::error!(error = %err, "PIN: no se pudo enviar la operación");
            return ctx.react("❌");
        }
        if fijar {
            ctx.react("📌")
        } else {
            ctx.react("📍")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{ContextInfo, ExtendedTextMessage, MessageInfo, ReceivedMessage};

    fn grupo(user: &str) -> Jid {
        Jid::new(user, whatsbot_core::jid::GROUP_SERVER)
    }

    fn ctx_grupo(c: &Arc<Capture>, command: &str) -> Context {
        let mut ctx = c.ctx(command, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: grupo("1205"),
                sender: grupo("1205"),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    fn pin_con_grupo(owners: Vec<String>) -> Pin {
        Pin::with(move || owners.clone(), |_| Ok(GroupInfo::default()))
    }

    #[test]
    fn pin_commands() {
        assert_eq!(
            Pin::new().commands(),
            vec!["pin".to_string(), "unpin".to_string()]
        );
    }

    #[test]
    fn pin_duration_tabla() {
        let casos: Vec<(Vec<&str>, u32)> = vec![
            (vec![], 86400),
            (vec!["1"], 604800),
            (vec!["2"], 2592000),
            (vec!["9"], 86400),
        ];
        for (args, want) in casos {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert_eq!(pin_duration(&args), want, "args={args:?}");
        }
    }

    #[test]
    fn pin_sin_grupo() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("pin", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        Pin::new().handle(&ctx).unwrap();
        assert!(c.reactions().is_empty());
    }

    #[test]
    fn pin_no_autorizado() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_grupo(&c, "pin");
        pin_con_grupo(Vec::new()).handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["⛔".to_string()]);
    }

    #[test]
    fn pin_sin_mensaje_citado() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_grupo(&c, "pin");
        pin_con_grupo(vec!["1205".to_string()])
            .handle(&ctx)
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Debes responder al mensaje"));
    }

    #[test]
    fn pin_participant_sin_dispositivo() {
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_grupo(&c, "pin");
        if let Some(message) = ctx.message.clone() {
            ctx.message = Some(Arc::new(ReceivedMessage {
                info: message.info.clone(),
                message: Message {
                    extended_text: Some(ExtendedTextMessage {
                        text: Some("pin".into()),
                        context_info: Some(ContextInfo {
                            stanza_id: "ABC123".into(),
                            participant: "584141234567:12@s.whatsapp.net".into(),
                            ..Default::default()
                        }),
                    }),
                    ..Default::default()
                },
            }));
        }

        let enviado = Arc::new(Mutex::new(None));
        {
            let enviado = enviado.clone();
            ctx.send_hook = Some(Arc::new(move |msg: &Message| {
                *enviado.lock().unwrap() = Some(msg.clone());
                Ok(())
            }));
        }

        pin_con_grupo(vec!["1205".to_string()])
            .handle(&ctx)
            .unwrap();
        let enviado = enviado.lock().unwrap();
        let pin = enviado
            .as_ref()
            .and_then(|m| m.pin.as_ref())
            .expect("no se envió PinMessage");
        assert_eq!(pin.participant, "584141234567@s.whatsapp.net");
        assert_eq!(pin.remote_jid, "1205@g.us");
        assert_eq!(pin.pin_type, PinType::PinForAll);
        assert_eq!(pin.duration_secs, 86400);
    }
}
