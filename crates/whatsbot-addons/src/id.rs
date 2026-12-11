//! `.id`: muestra el JID del chat actual. Réplica de `addons/id.go`.

use whatsbot_core::{Addon, Context, Result};

/// Addon de información del chat.
pub struct Id;

impl Addon for Id {
    fn commands(&self) -> Vec<String> {
        vec!["id".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let text = format!(
            "📝 *Info del Chat*\n\n🆔 *ID:* `{}`",
            ctx.chat_jid().to_non_ad()
        );
        if let Err(err) = ctx.reply(&text) {
            tracing::error!(error = %err, "id: no se pudo responder");
            return ctx.react("❌");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    #[test]
    fn id_commands() {
        assert_eq!(Id.commands(), vec!["id".to_string()]);
    }

    #[test]
    fn id_handle() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("id", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                ..Default::default()
            },
            ..Default::default()
        }));
        Id.handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("1205@g.us"), "textos={texts:?}");
        assert!(texts[0].contains("Info del Chat"));
    }
}
