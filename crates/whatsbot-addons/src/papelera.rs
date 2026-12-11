//! Papelera: si un mensaje del bot recibe la reacción 🗑 o 🚮, se elimina.
//! Réplica de `addons/papelera.go`. No tiene comandos.

use whatsbot_core::message::ReactionMessage;
use whatsbot_core::transport::Transport;
use whatsbot_core::{Addon, Context, Jid, Message, Result};

use crate::shared::digits;

/// Addon sin comandos: solo expone el procesado de reacciones.
pub struct Papelera;

impl Addon for Papelera {
    fn commands(&self) -> Vec<String> {
        Vec::new()
    }

    fn handle(&self, _ctx: &Context) -> Result<()> {
        Ok(())
    }
}

/// `true` si el texto es el emoji de papelera (ignora U+FE0F).
pub fn es_basura(texto: &str) -> bool {
    let t = texto.replace('\u{FE0F}', "");
    t == "🗑" || t == "🚮"
}

/// `true` si el mensaje reaccionado es del bot.
pub fn es_del_bot(key: &ReactionMessage, bot_nums: &[String]) -> bool {
    if key.target_id.is_empty() {
        return false;
    }
    if key.from_me {
        if key.participant.is_empty() {
            return true;
        }
        let p = digits(key.participant.split('@').next().unwrap_or(""));
        return p.is_empty() || bot_nums.contains(&p);
    }
    let author = if !key.participant.is_empty() {
        digits(key.participant.split('@').next().unwrap_or(""))
    } else {
        digits(key.remote_jid.split('@').next().unwrap_or(""))
    };
    !author.is_empty() && bot_nums.contains(&author)
}

/// Procesa una reacción concreta (expuesta para tests).
pub fn procesar(
    transport: Option<&dyn Transport>,
    key: &ReactionMessage,
    texto: &str,
    bot_nums: &[String],
) {
    let Some(transport) = transport else {
        return;
    };
    if key.target_id.is_empty() || !es_basura(texto) {
        return;
    }
    let jid = &key.remote_jid;
    if jid.is_empty() || jid.starts_with("status@") {
        return;
    }
    if !es_del_bot(key, bot_nums) {
        return;
    }
    let Ok(chat) = Jid::parse(jid) else {
        return;
    };

    let mut revoke = whatsbot_core::message::RevokeMessage {
        remote_jid: jid.clone(),
        id: key.target_id.clone(),
        participant: None,
        from_me: true,
    };
    if chat.server == whatsbot_core::jid::GROUP_SERVER {
        let mut participant = key.participant.clone();
        if participant.is_empty() {
            if let Some(id) = transport.self_jid() {
                participant = id.to_string();
            }
        }
        if !participant.is_empty() {
            revoke.participant = Some(participant);
        }
    }

    let msg = Message {
        revoke: Some(revoke),
        ..Default::default()
    };
    if let Err(err) = transport.send_message(&chat, &msg) {
        tracing::error!(error = %err, id = %key.target_id, "🗑️ papelera: no se pudo borrar");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(from_me: bool, participant: &str, remote: &str) -> ReactionMessage {
        ReactionMessage {
            text: String::new(),
            target_id: "ABC".into(),
            participant: participant.into(),
            remote_jid: remote.into(),
            from_me,
        }
    }

    #[test]
    fn papelera_sin_comandos() {
        assert!(Papelera.commands().is_empty());
    }

    #[test]
    fn papelera_es_basura() {
        let casos = [
            ("🗑", true),
            ("🗑️", true),
            ("🚮", true),
            ("🚮️", true),
            ("👍", false),
            ("", false),
            ("🗑️x", false),
        ];
        for (entrada, want) in casos {
            assert_eq!(es_basura(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn papelera_es_del_bot() {
        let bots = vec!["58412345678".to_string()];

        assert!(es_del_bot(&key(true, "", "1205@g.us"), &bots));
        assert!(es_del_bot(
            &key(true, "58412345678@s.whatsapp.net", "1205@g.us"),
            &bots
        ));
        assert!(!es_del_bot(
            &key(true, "58499999999@s.whatsapp.net", "1205@g.us"),
            &bots
        ));
        assert!(es_del_bot(
            &key(false, "58412345678@s.whatsapp.net", "1205@g.us"),
            &bots
        ));
        assert!(!es_del_bot(
            &key(false, "", "58499999999@s.whatsapp.net"),
            &bots
        ));

        let mut vacia = key(false, "", "");
        vacia.target_id = String::new();
        assert!(!es_del_bot(&vacia, &bots));
    }

    #[test]
    fn papelera_procesar_sin_cliente() {
        procesar(None, &key(true, "", "1205@g.us"), "🗑", &[]);
    }

    #[test]
    fn papelera_handle_no_hace_nada() {
        let c = std::sync::Arc::new(crate::testutil::Capture::default());
        Papelera.handle(&c.ctx("papelera", &[])).unwrap();
    }

    #[test]
    fn papelera_procesar_grupo_usa_participante_y_self() {
        use crate::testutil::RecordingTransport;
        use whatsbot_core::Jid;

        let propio = Jid::parse("58412345678@s.whatsapp.net").unwrap();
        let t = RecordingTransport::new(Some(propio.clone()));
        procesar(
            Some(&t),
            &key(true, "", "1205@g.us"),
            "🗑️",
            &["58412345678".to_string()],
        );
        let enviados = t.enviados();
        assert_eq!(enviados.len(), 1);
        assert_eq!(enviados[0].0.to_string(), "1205@g.us");
        let revoke = enviados[0].1.revoke.clone().unwrap();
        assert_eq!(revoke.id, "ABC");
        assert_eq!(revoke.remote_jid, "1205@g.us");
        assert_eq!(
            revoke.participant.as_deref(),
            Some(propio.to_string().as_str())
        );
        assert!(revoke.from_me);

        // Participante explícito: se conserva tal cual.
        let t = RecordingTransport::new(None);
        procesar(
            Some(&t),
            &key(true, "58412345678@s.whatsapp.net", "1205@g.us"),
            "🚮",
            &["58412345678".to_string()],
        );
        assert_eq!(
            t.enviados()[0]
                .1
                .revoke
                .as_ref()
                .unwrap()
                .participant
                .as_deref(),
            Some("58412345678@s.whatsapp.net")
        );

        // Sin self_jid ni participante, el revoke va sin participante.
        let t = RecordingTransport::new(None);
        procesar(Some(&t), &key(true, "", "1205@g.us"), "🗑", &[]);
        assert!(
            t.enviados()[0]
                .1
                .revoke
                .as_ref()
                .unwrap()
                .participant
                .is_none()
        );
    }

    #[test]
    fn papelera_procesar_chat_privado_sin_participante() {
        use crate::testutil::RecordingTransport;

        let t = RecordingTransport::new(Some("58412345678@s.whatsapp.net".parse().unwrap()));
        procesar(
            Some(&t),
            &key(
                false,
                "58412345678@s.whatsapp.net",
                "58499999999@s.whatsapp.net",
            ),
            "🗑",
            &["58412345678".to_string()],
        );
        let enviados = t.enviados();
        assert_eq!(enviados.len(), 1);
        assert!(enviados[0].1.revoke.as_ref().unwrap().participant.is_none());
    }

    #[test]
    fn papelera_procesar_descarta_casos_invalidos() {
        use crate::testutil::RecordingTransport;

        let t = RecordingTransport::new(Some("58412345678@s.whatsapp.net".parse().unwrap()));
        let bots = vec!["58412345678".to_string()];

        let mut sin_id = key(true, "", "1205@g.us");
        sin_id.target_id = String::new();
        procesar(Some(&t), &sin_id, "🗑", &bots); // sin id
        procesar(Some(&t), &key(true, "", "1205@g.us"), "👍", &bots); // no es basura
        procesar(Some(&t), &key(true, "", ""), "🗑", &bots); // jid vacío
        procesar(Some(&t), &key(true, "", "status@broadcast"), "🗑", &bots); // estado
        procesar(
            Some(&t),
            &key(false, "58499999999@s.whatsapp.net", "1205@g.us"),
            "🗑",
            &bots,
        ); // no es del bot
        procesar(Some(&t), &key(true, "", "sin-arroba"), "🗑", &bots); // jid inválido

        assert!(t.enviados().is_empty());
    }

    #[test]
    fn papelera_procesar_error_de_envio_no_panica() {
        use crate::testutil::RecordingTransport;

        let mut t = RecordingTransport::new(None);
        t.fail_send = true;
        procesar(Some(&t), &key(true, "", "1205@g.us"), "🗑", &[]);
        assert!(t.enviados().is_empty());
    }
}
