//! Logger de mensajes: imprime un bloque por mensaje. Réplica de
//! `addons/looger.go`.

use std::sync::Arc;

use chrono::{DateTime, Local};
use whatsbot_core::{Addon, BackgroundFn, Context, Message, ReceivedMessage, Result};

type OutFn = Arc<dyn Fn(&str) + Send + Sync>;
type NowFn = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;

/// Addon de logging.
pub struct Looger {
    out: OutFn,
    now: NowFn,
}

impl Looger {
    /// Logger que escribe en stdout con el reloj real.
    pub fn new() -> Self {
        Self {
            out: Arc::new(|text| print!("{text}")),
            now: Arc::new(Local::now),
        }
    }

    /// Logger con salida y reloj inyectados (tests).
    pub fn with(
        out: impl Fn(&str) + Send + Sync + 'static,
        now: impl Fn() -> DateTime<Local> + Send + Sync + 'static,
    ) -> Self {
        Self {
            out: Arc::new(out),
            now: Arc::new(now),
        }
    }

    /// Procesa un mensaje y emite su bloque de log.
    pub fn process(&self, msg: &ReceivedMessage) {
        let jid = msg.info.chat.to_string();
        let time_str = (self.now)().format("%H:%M:%S").to_string();
        let msg_type = msg_type(&msg.message);
        let is_from_me = msg.info.is_from_me;

        let (tipo_chat, mut color) = if jid.ends_with("@g.us") {
            ("👥 GRUPO", "\x1b[33m")
        } else if jid.ends_with("@newsletter") {
            ("📢 CANAL", "\x1b[35m")
        } else {
            ("👤 DM", "\x1b[36m")
        };
        if is_from_me {
            color = "\x1b[32m";
        }

        let sender_name = if is_from_me {
            "🤖 (Bot)".to_string()
        } else if !msg.info.push_name.is_empty() {
            msg.info.push_name.clone()
        } else {
            "Anónimo".to_string()
        };

        let mut sender_jid = msg.info.sender.to_string();
        if sender_jid.is_empty() {
            sender_jid = jid.clone();
        }
        let sender_num = sender_jid.split('@').next().unwrap_or("").to_string();

        let mut content = msg.message.extract_text();

        let mut media_details = String::new();
        let (file_length, mimetype, caption, animated) = media_of(&msg.message, msg_type);
        if file_length > 0 {
            let mimetype = if mimetype.is_empty() {
                "Desconocido".to_string()
            } else {
                mimetype
            };
            media_details = format!(
                "\n📦 \x1b[1mArchivo:\x1b[0m {} | {mimetype}",
                format_bytes(file_length)
            );
            if msg_type == "stickerMessage" {
                media_details.push_str(if animated {
                    " (Animado)"
                } else {
                    " (Estático)"
                });
            }
            if content.is_empty() {
                content = if !caption.is_empty() {
                    caption
                } else {
                    format!("[Adjunto: {msg_type}]")
                };
            }
        }

        let mut reaction_details = String::new();
        if let Some(reaction) = &msg.message.reaction {
            let emoji = &reaction.text;
            let target_id = if reaction.target_id.is_empty() {
                "Desconocido".to_string()
            } else {
                reaction.target_id.clone()
            };
            if !emoji.is_empty() {
                content = "[Reaccionó con Emoji]".to_string();
                reaction_details = format!(
                    "\n🎭 \x1b[1mEmoji:\x1b[0m {emoji}\n🎯 \x1b[1mAl Mensaje ID:\x1b[0m {target_id}"
                );
            } else {
                content = "[Eliminó su reacción]".to_string();
                reaction_details = format!("\n🗑️ \x1b[1mAl Mensaje ID:\x1b[0m {target_id}");
            }
        }

        if content.is_empty() {
            content = format!("[Evento del sistema: {msg_type}]");
        }

        let mut text = String::new();
        text.push_str(&format!(
            "\n{color}╭─── [{tipo_chat}] ⏱️ {time_str}\x1b[0m\n"
        ));
        text.push_str(&format!(
            "{color}│\x1b[0m 🆔 \x1b[1mID Chat:\x1b[0m {jid}\n"
        ));
        text.push_str(&format!(
            "{color}│\x1b[0m 👤 \x1b[1mDe:\x1b[0m {sender_name} (+{sender_num})\n"
        ));
        text.push_str(&format!(
            "{color}│\x1b[0m 💬 \x1b[1mMensaje:\x1b[0m {content}{media_details}{reaction_details}\n"
        ));
        text.push_str(&format!(
            "{color}╰───────────────────────────────────────\x1b[0m\n"
        ));
        (self.out)(&text);
    }
}

impl Default for Looger {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Looger {
    fn commands(&self) -> Vec<String> {
        Vec::new()
    }

    fn handle(&self, _ctx: &Context) -> Result<()> {
        Ok(())
    }

    fn init(&self) -> Option<BackgroundFn> {
        Some(Arc::new(|_transport, _store| Ok(())))
    }
}

/// `(file_length, mimetype, caption, animated)` del tipo de mensaje.
fn media_of(msg: &Message, msg_type: &str) -> (u64, String, String, bool) {
    let media = match msg_type {
        "imageMessage" => msg.image.as_ref(),
        "videoMessage" => msg.video.as_ref(),
        "audioMessage" => msg.audio.as_ref(),
        "documentMessage" => msg.document.as_ref(),
        "stickerMessage" => msg.sticker.as_ref(),
        _ => None,
    };
    match media {
        Some(media) => (
            media.file_length.unwrap_or(0),
            media.mimetype.clone().unwrap_or_default(),
            media.caption.clone().unwrap_or_default(),
            media.is_animated,
        ),
        None => (0, String::new(), String::new(), false),
    }
}

/// Aproxima `Object.keys(msg.message)[0]`.
pub fn msg_type(msg: &Message) -> &'static str {
    if !msg.conversation.as_deref().unwrap_or("").is_empty() {
        return "conversation";
    }
    if msg.extended_text.is_some() {
        return "extendedTextMessage";
    }
    if msg.image.is_some() {
        return "imageMessage";
    }
    if msg.video.is_some() {
        return "videoMessage";
    }
    if msg.audio.is_some() {
        return "audioMessage";
    }
    if msg.document.is_some() {
        return "documentMessage";
    }
    if msg.sticker.is_some() {
        return "stickerMessage";
    }
    if msg.reaction.is_some() {
        return "reactionMessage";
    }
    if msg.contact.is_some() {
        return "contactMessage";
    }
    if msg.location || msg.live_location {
        return "locationMessage";
    }
    if msg.revoke.is_some() || msg.pin.is_some() {
        return "protocolMessage";
    }
    "desconocido"
}

/// Tamaño legible (equivalente a `loogerFormatBytes`).
pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 Bytes".to_string();
    }
    const SIZES: [&str; 4] = ["Bytes", "KB", "MB", "GB"];
    let mut i = 0;
    let mut v = bytes as f64;
    while v >= 1024.0 && i < SIZES.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let rounded = ((v * 100.0 + 0.5) as i64) as f64 / 100.0;
    format!("{rounded} {}", SIZES[i])
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::TimeZone;

    use super::*;
    use whatsbot_core::Jid;
    use whatsbot_core::message::{ContactMessage, MediaMessage, MessageInfo, ReactionMessage};

    struct Setup {
        out: Arc<Mutex<String>>,
    }

    impl Setup {
        fn looger(&self) -> Looger {
            let out = self.out.clone();
            Looger::with(
                move |text| out.lock().unwrap().push_str(text),
                || Local.with_ymd_and_hms(2026, 6, 15, 14, 3, 5).unwrap(),
            )
        }

        fn output(&self) -> String {
            whatsbot_core::lock(&self.out).clone()
        }
    }

    fn setup() -> Setup {
        Setup {
            out: Arc::new(Mutex::new(String::new())),
        }
    }

    fn mensaje(chat: &str, sender: &str, from_me: bool, message: Message) -> ReceivedMessage {
        ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse(chat).unwrap(),
                sender: Jid::parse(sender).unwrap(),
                push_name: "Luis".into(),
                id: "LOG1".into(),
                is_from_me: from_me,
                ..Default::default()
            },
            message,
        }
    }

    #[test]
    fn looger_dm() {
        let setup = setup();
        setup.looger().process(&mensaje(
            "584111@s.whatsapp.net",
            "584111@s.whatsapp.net",
            false,
            Message::text("hola mundo"),
        ));
        let out = setup.output();
        for want in [
            "👤 DM",
            "⏱️ 14:03:05",
            "ID Chat:\x1b[0m 584111@s.whatsapp.net",
            "De:\x1b[0m Luis (+584111)",
            "Mensaje:\x1b[0m hola mundo",
        ] {
            assert!(out.contains(want), "log sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn looger_grupo_desde_bot() {
        let setup = setup();
        setup.looger().process(&mensaje(
            "1203@g.us",
            "584222@s.whatsapp.net",
            true,
            Message::text("respuesta"),
        ));
        let out = setup.output();
        for want in ["👥 GRUPO", "\x1b[32m", "🤖 (Bot) (+584222)", "respuesta"] {
            assert!(out.contains(want), "log sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn looger_sticker() {
        let setup = setup();
        setup.looger().process(&mensaje(
            "1204@g.us",
            "584333@s.whatsapp.net",
            false,
            Message {
                sticker: Some(MediaMessage {
                    file_length: Some(2048),
                    mimetype: Some("image/webp".into()),
                    is_animated: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
        ));
        let out = setup.output();
        for want in [
            "Archivo:\x1b[0m 2 KB | image/webp (Animado)",
            "[Adjunto: stickerMessage]",
        ] {
            assert!(out.contains(want), "log sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn looger_reaccion() {
        let setup = setup();
        setup.looger().process(&mensaje(
            "1205@g.us",
            "584444@s.whatsapp.net",
            false,
            Message {
                reaction: Some(ReactionMessage {
                    text: "👍".into(),
                    target_id: "ABC123".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ));
        let out = setup.output();
        for want in [
            "[Reaccionó con Emoji]",
            "Emoji:\x1b[0m 👍",
            "Al Mensaje ID:\x1b[0m ABC123",
        ] {
            assert!(out.contains(want), "log sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn looger_format_bytes() {
        let casos = [
            (0, "0 Bytes"),
            (1023, "1023 Bytes"),
            (1024, "1 KB"),
            (1536, "1.5 KB"),
            (1048576, "1 MB"),
            (1572864, "1.5 MB"),
        ];
        for (n, want) in casos {
            assert_eq!(format_bytes(n), want, "format_bytes({n})");
        }
    }

    #[test]
    fn looger_msg_type() {
        assert_eq!(msg_type(&Message::text("x")), "conversation");
        assert_eq!(
            msg_type(&Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            }),
            "imageMessage"
        );
        assert_eq!(msg_type(&Message::default()), "desconocido");
    }

    #[test]
    fn looger_init_nil() {
        let init = Looger::new().init().expect("logger con init");
        init(None, None).unwrap();
        let _ = ContactMessage::default();
    }
}
