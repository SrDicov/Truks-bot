//! `.rm`: borrado masivo con filtros de tipo y usuario. Réplica de
//! `addons/rm.go`.
//!
//! El buffer de mensajes se llena desde el bucle de mensajes del binario con
//! [`Rm::remember`] (el original lo hacía con un event handler de whatsmeow).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::message::{Message, MessageInfo, ReceivedMessage, RevokeMessage};
use whatsbot_core::transport::GroupInfo;
use whatsbot_core::{Addon, Context, Jid, Result};

use crate::shared::{
    bot_identity_numbers, bot_is_admin_with, digits, owner_numbers, sender_is_admin_or_owner_with,
};

const MAX_BUFFER: usize = 250;
const MAX_COUNT: usize = 100;
const DELAY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Stored {
    info: MessageInfo,
    message: Message,
}

/// Addon de borrado masivo.
type OwnersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type BotsFn = Arc<dyn Fn(&Context) -> Vec<String> + Send + Sync>;
type GroupInfoFn = Arc<dyn Fn(&Context) -> Result<GroupInfo> + Send + Sync>;

pub struct Rm {
    buffers: Mutex<HashMap<String, Vec<Stored>>>,
    sleep: Arc<dyn Fn(Duration) + Send + Sync>,
    owners: OwnersFn,
    bots: BotsFn,
    group_info: GroupInfoFn,
}

impl Rm {
    /// Addon con el buffer vacío.
    pub fn new() -> Self {
        Self {
            buffers: Mutex::new(HashMap::new()),
            sleep: Arc::new(std::thread::sleep),
            owners: Arc::new(owner_numbers),
            bots: Arc::new(bot_identity_numbers),
            group_info: Arc::new(|ctx| ctx.group_info()),
        }
    }

    /// Addon con espera inyectada (tests).
    pub fn with_sleep(sleep: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self {
            buffers: Mutex::new(HashMap::new()),
            sleep: Arc::new(sleep),
            owners: Arc::new(owner_numbers),
            bots: Arc::new(bot_identity_numbers),
            group_info: Arc::new(|ctx| ctx.group_info()),
        }
    }

    /// Sustituye la info de grupo y las listas de dueños/bots (tests).
    pub fn with_context_sources(
        mut self,
        group_info: impl Fn(&Context) -> Result<GroupInfo> + Send + Sync + 'static,
        owners: Vec<String>,
        bots: Vec<String>,
    ) -> Self {
        self.group_info = Arc::new(group_info);
        self.owners = Arc::new(move || owners.clone());
        self.bots = Arc::new(move |_| bots.clone());
        self
    }

    /// Guarda un mensaje en el buffer del chat (tope de 250).
    pub fn remember(&self, msg: &ReceivedMessage) {
        let chat = msg.info.chat.to_string();
        if chat.is_empty() {
            return;
        }
        let mut buffers = whatsbot_core::lock(&self.buffers);
        let arr = buffers.entry(chat).or_default();
        arr.push(Stored {
            info: msg.info.clone(),
            message: msg.message.clone(),
        });
        if arr.len() > MAX_BUFFER {
            let excess = arr.len() - MAX_BUFFER;
            arr.drain(0..excess);
        }
    }

    fn buffer_get(&self, chat: &str) -> Vec<Stored> {
        self.buffers
            .lock()
            .unwrap()
            .get(chat)
            .cloned()
            .unwrap_or_default()
    }

    fn delete(
        &self,
        ctx: &Context,
        chat: &Jid,
        id: &str,
        participant: &str,
        from_me: bool,
    ) -> Result<()> {
        let msg = delete_message(chat, id, participant, from_me);
        ctx.send_message(&msg)
    }
}

impl Default for Rm {
    fn default() -> Self {
        Self::new()
    }
}

/// Equivalente a `jidNormalizedUser`: quita el dispositivo y conserva server.
pub fn normalize(jid: &str) -> String {
    if jid.is_empty() {
        return String::new();
    }
    let server = jid
        .split_once('@')
        .map(|(_, server)| server)
        .unwrap_or("s.whatsapp.net");
    let user = jid.split_once('@').map(|(user, _)| user).unwrap_or(jid);
    let user = user.split_once(':').map(|(user, _)| user).unwrap_or(user);
    format!("{user}@{server}")
}

/// Parte usuario de un JID.
pub fn user(jid: &str) -> String {
    let base = jid.split_once('@').map(|(base, _)| base).unwrap_or(jid);
    base.split_once(':')
        .map(|(user, _)| user)
        .unwrap_or(base)
        .to_string()
}

/// Interpreta los argumentos: cantidad, formato y objetivo.
pub fn parse_args(args: &[String], mentados: &[String]) -> (usize, String, String) {
    let mut count = 1usize;
    let mut formato = "all".to_string();
    let mut objetivo = mentados.first().cloned().unwrap_or_default();

    for arg in args {
        if let Ok(n) = arg.trim().parse::<i64>() {
            count = n.max(0) as usize;
            continue;
        }
        if arg.starts_with('@') {
            if objetivo.is_empty() {
                let num = digits(arg);
                if !num.is_empty() {
                    objetivo = format!("{num}@s.whatsapp.net");
                }
            }
            continue;
        }
        if !arg.trim().is_empty() {
            formato = arg.trim().to_lowercase();
        }
    }

    (count.clamp(1, MAX_COUNT), formato, objetivo)
}

/// Tipo detallado del mensaje (desenvuelve contenedores).
pub fn detailed_type(msg: &Message) -> &'static str {
    let mut content = msg;
    loop {
        if let Some(inner) = &content.ephemeral {
            content = inner;
        } else if let Some(inner) = &content.view_once {
            content = inner;
        } else if let Some(inner) = &content.view_once_v2 {
            content = inner;
        } else if let Some(inner) = &content.document_with_caption {
            content = inner;
        } else {
            break;
        }
    }
    if content.image.is_some() {
        return "img";
    }
    if let Some(video) = &content.video {
        return if video.is_gif { "gif" } else { "video" };
    }
    if let Some(audio) = &content.audio {
        return if audio.is_ptt { "ptt" } else { "audio" };
    }
    if content.sticker.is_some() {
        return "sticker";
    }
    if content.document.is_some() {
        return "doc";
    }
    if content.contact.is_some() || !content.contacts_array.is_empty() {
        return "contact";
    }
    if content.location || content.live_location {
        return "location";
    }
    "text"
}

/// `true` si el formato pedido abarca el tipo del mensaje.
pub fn tipo_coincide(formato: &str, tipo: &str) -> bool {
    match formato {
        "all" => true,
        "audio" => tipo == "audio" || tipo == "ptt",
        "media" => matches!(
            tipo,
            "img" | "video" | "gif" | "audio" | "ptt" | "sticker" | "doc"
        ),
        other => other == tipo,
    }
}

/// Construye el protocolo REVOKE con la clave exacta.
fn delete_message(chat: &Jid, id: &str, participant: &str, from_me: bool) -> Message {
    Message {
        revoke: Some(RevokeMessage {
            remote_jid: chat.to_string(),
            id: id.to_string(),
            participant: if participant.is_empty() {
                None
            } else {
                Some(participant.to_string())
            },
            from_me,
        }),
        ..Default::default()
    }
}

fn es_del_bot(info: &MessageInfo, bot_nums: &[String]) -> bool {
    if info.is_from_me {
        return true;
    }
    !info.sender.user.is_empty() && bot_nums.contains(&info.sender.user)
}

impl Addon for Rm {
    fn commands(&self) -> Vec<String> {
        vec!["rm".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !ctx.is_group() {
            return Ok(());
        }
        let info = match (self.group_info)(ctx) {
            Ok(info) => info,
            Err(err) => {
                tracing::error!(error = %err, "rm: no se pudo obtener el grupo");
                return ctx.react("❌");
            }
        };
        if !sender_is_admin_or_owner_with(ctx, &info, &(self.owners)()) {
            return ctx.reply("⛔ Comando de moderación: Requiere Admin.");
        }
        let bot_nums = (self.bots)(ctx);
        if !bot_is_admin_with(ctx, &info, &bot_nums) {
            return ctx.reply("❌ No puedo borrar mensajes de otros si no soy Administrador.");
        }

        let quoted_info = ctx.context_info().cloned();
        let mentados = quoted_info
            .as_ref()
            .map(|ci| ci.mentioned_jid.clone())
            .unwrap_or_default();
        let (count, formato, objetivo) = parse_args(&ctx.args, &mentados);

        if count == 1 && formato == "all" && objetivo.is_empty() {
            if let Some(qi) = &quoted_info {
                if !qi.stanza_id.is_empty() {
                    let from_me =
                        qi.participant.is_empty() || bot_nums.contains(&user(&qi.participant));
                    if ctx.transport.is_some() {
                        if let Err(err) = self.delete(
                            ctx,
                            &ctx.chat_jid(),
                            &qi.stanza_id,
                            &qi.participant,
                            from_me,
                        ) {
                            tracing::error!(error = %err, "rm: no se pudo borrar el mensaje citado");
                            return ctx.react("❌");
                        }
                    }
                    return ctx.react("✅");
                }
            }
        }

        let msgs = self.buffer_get(&ctx.chat_jid().to_string());
        if msgs.is_empty() {
            return ctx.reply("❌ No tengo un registro de mensajes en memoria para este chat.");
        }

        let citando = quoted_info
            .as_ref()
            .map(|qi| !qi.stanza_id.is_empty())
            .unwrap_or(false);
        let mut anchor_id = quoted_info
            .as_ref()
            .map(|qi| qi.stanza_id.clone())
            .unwrap_or_default();
        if anchor_id.is_empty() {
            if let Some(message) = &ctx.message {
                anchor_id = message.info.id.clone();
            }
        }
        let mut anchor_index = msgs
            .iter()
            .position(|m| m.info.id == anchor_id)
            .map(|i| i as i64)
            .unwrap_or(-1);
        if citando && anchor_index == -1 {
            return ctx.reply(&format!(
                "❌ El mensaje citado es muy antiguo y ya no está en mi memoria reciente (límite: {MAX_BUFFER} mensajes)."
            ));
        }
        if anchor_index == -1 {
            anchor_index = msgs.len() as i64 - 1;
        }

        let target_norm = if objetivo.is_empty() {
            String::new()
        } else {
            normalize(&objetivo)
        };
        let propio = ctx
            .message
            .as_ref()
            .map(|m| m.info.id.clone())
            .unwrap_or_default();

        let mut a_borrar = Vec::new();
        let mut i = anchor_index;
        while i >= 0 && a_borrar.len() < count {
            let m = &msgs[i as usize];
            i -= 1;
            if m.info.id == propio {
                continue;
            }
            let tipo = detailed_type(&m.message);
            if !tipo_coincide(&formato, tipo) {
                continue;
            }
            if target_norm.is_empty() {
                a_borrar.push(m.clone());
                continue;
            }
            let mut participante = m.info.sender.to_string();
            if participante.is_empty() && !m.info.is_from_me {
                participante = ctx.chat_jid().to_string();
            }
            let es_bot = m.info.is_from_me || participante.is_empty();
            if es_bot {
                if normalize(&target_norm) == normalize(&participante)
                    || bot_nums.contains(&user(&target_norm))
                {
                    a_borrar.push(m.clone());
                }
                continue;
            }
            if normalize(&participante) == target_norm {
                a_borrar.push(m.clone());
            }
        }

        if a_borrar.is_empty() {
            let detalle = if objetivo.is_empty() {
                ""
            } else {
                " de ese usuario"
            };
            return ctx.reply(&format!(
                "🤷‍♂️ No encontré mensajes de tipo '{formato}'{detalle} por encima de ese punto en mi memoria actual."
            ));
        }

        ctx.react("⏳")?;

        let mut borrados = 0;
        for m in a_borrar {
            let es_bot = es_del_bot(&m.info, &bot_nums);
            let mut participante = m.info.sender.to_string();
            if es_bot && participante.is_empty() {
                if let Some(id) = ctx.transport.as_ref().and_then(|t| t.self_jid()) {
                    participante = id.to_string();
                }
            }
            if ctx.transport.is_some() {
                if let Err(err) =
                    self.delete(ctx, &ctx.chat_jid(), &m.info.id, &participante, es_bot)
                {
                    tracing::error!(error = %err, "rm: error borrando mensaje en bucle");
                    continue;
                }
            }
            borrados += 1;
            (self.sleep)(DELAY);
        }

        if borrados > 1 {
            return ctx.send_text(&format!("🧹 Se eliminaron {borrados} mensajes."));
        }
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{ContactMessage, MediaMessage};

    #[test]
    fn rm_commands() {
        assert_eq!(Rm::new().commands(), vec!["rm".to_string()]);
    }

    #[test]
    fn rm_normalize() {
        let casos = [
            ("584141234567@s.whatsapp.net", "584141234567@s.whatsapp.net"),
            (
                "584141234567:12@s.whatsapp.net",
                "584141234567@s.whatsapp.net",
            ),
            ("584141234567@lid", "584141234567@lid"),
            ("", ""),
        ];
        for (entrada, want) in casos {
            assert_eq!(normalize(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn rm_parse_args() {
        let (count, formato, objetivo) = parse_args(&["5".into(), "audio".into()], &[]);
        assert_eq!(
            (count, formato.as_str(), objetivo.as_str()),
            (5, "audio", "")
        );

        let (count, formato, objetivo) =
            parse_args(&["img".into()], &["584141234567@s.whatsapp.net".into()]);
        assert_eq!(
            (count, formato.as_str(), objetivo.as_str()),
            (1, "img", "584141234567@s.whatsapp.net")
        );

        let (count, _, objetivo) = parse_args(&["@584141234567".into()], &[]);
        assert_eq!(count, 1);
        assert_eq!(objetivo, "584141234567@s.whatsapp.net");

        assert_eq!(parse_args(&["9999".into()], &[]).0, MAX_COUNT);
        assert_eq!(parse_args(&["0".into()], &[]).0, 1);
    }

    #[test]
    fn rm_detailed_type() {
        let casos: Vec<(Message, &str)> = vec![
            (
                Message {
                    image: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "img",
            ),
            (
                Message {
                    video: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "video",
            ),
            (
                Message {
                    video: Some(MediaMessage {
                        is_gif: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                "gif",
            ),
            (
                Message {
                    audio: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "audio",
            ),
            (
                Message {
                    audio: Some(MediaMessage {
                        is_ptt: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                "ptt",
            ),
            (
                Message {
                    sticker: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "sticker",
            ),
            (
                Message {
                    document: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "doc",
            ),
            (
                Message {
                    contact: Some(ContactMessage::default()),
                    ..Default::default()
                },
                "contact",
            ),
            (
                Message {
                    location: true,
                    ..Default::default()
                },
                "location",
            ),
            (Message::text("hola"), "text"),
        ];
        for (msg, want) in casos {
            assert_eq!(detailed_type(&msg), want);
        }

        let envuelto = Message {
            ephemeral: Some(Box::new(Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(detailed_type(&envuelto), "img");
    }

    #[test]
    fn rm_tipo_coincide() {
        assert!(tipo_coincide("audio", "ptt"));
        assert!(tipo_coincide("media", "sticker"));
        assert!(tipo_coincide("all", "text"));
        assert!(!tipo_coincide("img", "video"));
        assert!(!tipo_coincide("doc", "text"));
    }

    #[test]
    fn rm_buffer_tope() {
        let rm = Rm::new();
        for _ in 0..(MAX_BUFFER + 10) {
            rm.remember(&ReceivedMessage::default());
        }
        // El chat vacío se ignora; se usa un chat real.
        let rm = Rm::new();
        for _ in 0..(MAX_BUFFER + 10) {
            rm.remember(&ReceivedMessage {
                info: MessageInfo {
                    chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    ..Default::default()
                },
                ..Default::default()
            });
        }
        assert_eq!(rm.buffer_get("1205@g.us").len(), MAX_BUFFER);
    }

    #[test]
    fn rm_borra_del_buffer() {
        let rm = Rm::new().with_context_sources(
            |_| {
                Ok(GroupInfo {
                    participants: vec![whatsbot_core::transport::GroupParticipant {
                        jid: Jid::new("2", whatsbot_core::jid::DEFAULT_USER_SERVER),
                        is_admin: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                })
            },
            vec!["1".to_string()],
            vec!["2".to_string()],
        );
        let chat = Jid::new("1205", whatsbot_core::jid::GROUP_SERVER);
        for i in 0..4 {
            rm.remember(&ReceivedMessage {
                info: MessageInfo {
                    chat: chat.clone(),
                    sender: Jid::new("9", whatsbot_core::jid::DEFAULT_USER_SERVER),
                    id: format!("A{i}"),
                    ..Default::default()
                },
                message: Message::text(format!("m{i}")),
            });
        }

        let borrados: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let registro = borrados.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("rm", &["3"]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat,
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                id: "PROPIO".into(),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx.send_hook = Some(Arc::new(move |msg: &Message| {
            if let Some(revoke) = &msg.revoke {
                registro.lock().unwrap().push(revoke.id.clone());
            } else {
                registro
                    .lock()
                    .unwrap()
                    .push(format!("TEXTO: {}", msg.extract_text()));
            }
            Ok(())
        }));
        ctx.transport = Some(Arc::new(crate::testutil::FakeTransport));

        assert_eq!(rm.buffer_get("1205@g.us").len(), 4);
        rm.handle(&ctx).unwrap();
        let borrados = borrados.lock().unwrap();
        let ids: Vec<&String> = borrados.iter().filter(|b| b.starts_with('A')).collect();
        assert_eq!(ids, vec!["A3", "A2", "A1"], "{borrados:?}");
        assert!(
            borrados
                .last()
                .unwrap()
                .contains("Se eliminaron 3 mensajes"),
            "{borrados:?}"
        );
        assert_eq!(c.reactions(), vec!["⏳".to_string()]);
    }

    #[test]
    fn rm_fuera_de_grupo() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("rm", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        Rm::new().handle(&ctx).unwrap();
        assert!(c.reactions().is_empty());
    }
}
