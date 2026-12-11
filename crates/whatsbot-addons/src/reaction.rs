//! `.reaction`: sesión de 60 s que muestra las reacciones en vivo.
//! Réplica de `addons/reaction.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::message::ReactionMessage;
use whatsbot_core::{Addon, Context, Jid, Result};

type EditFn = Arc<dyn Fn(&Jid, &str, &str) + Send + Sync>;

struct Session {
    reactions: Mutex<HashMap<String, String>>,
    jid: Jid,
    msg_id: String,
}

/// Addon de sesiones de reacción.
pub struct Reaction {
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    timeout: Duration,
}

impl Reaction {
    /// Addon con timeout de 60 s.
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            timeout: Duration::from_secs(60),
        }
    }

    /// Addon con timeout inyectado (tests).
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            timeout,
        }
    }

    fn edit_fn(ctx: &Context) -> EditFn {
        let transport = ctx.transport.clone();
        Arc::new(move |jid: &Jid, msg_id: &str, text: &str| {
            if let Some(transport) = &transport {
                if let Err(err) = transport.edit_message(jid, msg_id, text) {
                    eprintln!("❌ [reaction] Error al editar: {err}");
                }
            }
        })
    }

    /// Aplica una reacción recibida a su sesión y edita el mensaje en vivo.
    pub fn handle_reaction(&self, reaction: &ReactionMessage, edit: &EditFn) {
        let target_id = &reaction.target_id;
        let session = {
            let sessions = whatsbot_core::lock(&self.sessions);
            sessions.get(target_id).cloned()
        };
        let Some(session) = session else {
            return;
        };

        let user = if reaction.participant.is_empty() {
            reaction.remote_jid.clone()
        } else {
            reaction.participant.clone()
        };
        let mut reactions = session.reactions.lock().unwrap();
        if !reaction.text.is_empty() {
            reactions.insert(user, reaction.text.clone());
        } else {
            reactions.remove(&user);
        }
        let snapshot = reactions.clone();
        drop(reactions);

        edit(
            &session.jid,
            &session.msg_id,
            &format_reactions(&snapshot, false),
        );
    }
}

impl Default for Reaction {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Reaction {
    fn commands(&self) -> Vec<String> {
        vec!["reaction".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if ctx.transport.is_none() {
            return ctx.react("❌");
        }
        let msg_id = match ctx.send_text_id("🪄 Reacciona a este mensaje 👇") {
            Ok(id) => id,
            Err(err) => {
                tracing::error!(error = %err, "reaction: no se pudo enviar el mensaje");
                return ctx.react("❌");
            }
        };

        let session = Arc::new(Session {
            reactions: Mutex::new(HashMap::new()),
            jid: ctx.chat_jid(),
            msg_id: msg_id.clone(),
        });
        self.sessions
            .lock()
            .unwrap()
            .insert(msg_id, session.clone());

        let sessions = self.sessions.clone();
        let edit = Self::edit_fn(ctx);
        let timeout = self.timeout;
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            let reactions = session.reactions.lock().unwrap().clone();
            sessions.lock().unwrap().remove(&session.msg_id);
            edit(
                &session.jid,
                &session.msg_id,
                &format_reactions(&reactions, true),
            );
        });
        Ok(())
    }
}

/// Texto en vivo/final, igual que `reaction.js`.
pub fn format_reactions(reactions: &HashMap<String, String>, final_: bool) -> String {
    if reactions.is_empty() {
        return if final_ {
            "😐 Nadie reaccionó...".to_string()
        } else {
            "🪄 Reacciona a este mensaje 👇".to_string()
        };
    }
    let mut users: Vec<&String> = reactions.keys().collect();
    users.sort();
    let lines: Vec<String> = users
        .iter()
        .map(|user| {
            let number = user.split('@').next().unwrap_or(user);
            format!("{} — {number}", reactions[*user])
        })
        .collect();
    if final_ {
        format!("✅ Reacción finalizada:\n{}", lines.join("\n"))
    } else {
        format!("💫 Reacciones actuales:\n{}", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;

    #[test]
    fn reaction_commands() {
        assert_eq!(Reaction::new().commands(), vec!["reaction".to_string()]);
    }

    #[test]
    fn reaction_format() {
        let vacio = HashMap::new();
        assert_eq!(
            format_reactions(&vacio, false),
            "🪄 Reacciona a este mensaje 👇"
        );
        assert_eq!(format_reactions(&vacio, true), "😐 Nadie reaccionó...");

        let mut reactions = HashMap::new();
        reactions.insert("584111@s.whatsapp.net".to_string(), "👍".to_string());
        reactions.insert("584222@s.whatsapp.net".to_string(), "❤️".to_string());
        let vivo = format_reactions(&reactions, false);
        assert!(vivo.contains("Reacciones actuales"));
        assert!(vivo.contains("👍 — 584111"));
        assert!(vivo.contains("❤️ — 584222"));

        let mut uno = HashMap::new();
        uno.insert("584111@s.whatsapp.net".to_string(), "👍".to_string());
        let final_ = format_reactions(&uno, true);
        assert!(final_.contains("Reacción finalizada"));
        assert!(final_.contains("👍 — 584111"));
    }

    #[test]
    fn sesion_de_reacciones_en_vivo() {
        use std::sync::Mutex;

        let reaction = Reaction::with_timeout(Duration::from_secs(3600));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("reaction", &[]);
        ctx.transport = Some(Arc::new(crate::testutil::FakeTransport));
        ctx.send_id_hook = Some(Arc::new(|_| Ok("MENU-1".to_string())));
        reaction.handle(&ctx).unwrap();

        let editado: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let registro = editado.clone();
        let edit: EditFn = Arc::new(move |_jid: &Jid, id: &str, texto: &str| {
            registro.lock().unwrap().push(format!("{id}|{texto}"));
        });

        reaction.handle_reaction(
            &whatsbot_core::message::ReactionMessage {
                text: "👍".into(),
                target_id: "MENU-1".into(),
                participant: "584111@s.whatsapp.net".into(),
                ..Default::default()
            },
            &edit,
        );
        {
            let editado = editado.lock().unwrap();
            assert_eq!(editado.len(), 1);
            assert!(editado[0].contains("MENU-1|💫 Reacciones actuales"));
            assert!(editado[0].contains("👍 — 584111"), "{editado:?}");
        }

        // Retirar la reacción la elimina del listado.
        reaction.handle_reaction(
            &whatsbot_core::message::ReactionMessage {
                text: "".into(),
                target_id: "MENU-1".into(),
                participant: "584111@s.whatsapp.net".into(),
                ..Default::default()
            },
            &edit,
        );
        {
            let editado = editado.lock().unwrap();
            let ultimo = editado.last().unwrap();
            assert!(!ultimo.contains("👍"), "{editado:?}");
        }

        // Objetivo desconocido: no edita nada.
        reaction.handle_reaction(
            &whatsbot_core::message::ReactionMessage {
                text: "❤️".into(),
                target_id: "OTRO".into(),
                ..Default::default()
            },
            &edit,
        );
        assert_eq!(editado.lock().unwrap().len(), 2);
    }

    #[test]
    fn reaction_sin_cliente() {
        let c = Arc::new(Capture::default());
        Reaction::new().handle(&c.ctx("reaction", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["❌".to_string()]);
    }
}
