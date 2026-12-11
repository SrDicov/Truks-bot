//! Contexto que recibe cada addon al ejecutarse.

use std::sync::Arc;

use crate::error::Result;
use crate::jid::Jid;
use crate::message::{Message, ReceivedMessage};
use crate::store::Store;
use crate::transport::Transport;

/// Hook para capturar envíos en tests.
pub type SendHook = Arc<dyn Fn(&Message) -> Result<()> + Send + Sync>;
/// Hook para capturar reacciones en tests.
pub type ReactHook = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;
/// Hook para capturar IDs de mensajes enviados en tests.
pub type SendIdHook = Arc<dyn Fn(&Message) -> Result<String> + Send + Sync>;
/// Hook para capturar ediciones en tests.
pub type EditHook = Arc<dyn Fn(&str, &str) -> Result<()> + Send + Sync>;
/// Hook para capturar descargas en tests.
pub type DownloadHook = Arc<dyn Fn(&Message) -> Result<Vec<u8>> + Send + Sync>;
/// Hook para capturar stickers en tests.
pub type StickerHook = Arc<dyn Fn(&[u8], bool) -> Result<()> + Send + Sync>;
/// Hook para capturar stickers de audio en tests.
pub type AudioStickerHook =
    Arc<dyn Fn(&[u8], &[u8], u32, bool, bool, bool) -> Result<()> + Send + Sync>;
/// Hook para capturar revocaciones en tests.
pub type RevokeHook = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

/// Equivalente del `handler(sock, msg, args, store)` original.
#[derive(Clone, Default)]
pub struct Context {
    /// Cliente de WhatsApp, si existe.
    pub transport: Option<Arc<dyn Transport>>,
    /// Mensaje que disparó el comando.
    pub message: Option<Arc<ReceivedMessage>>,
    /// Caché de contactos.
    pub store: Option<Arc<Store>>,
    /// Argumentos ya parseados.
    pub args: Vec<String>,
    /// Comando normalizado.
    pub command: String,
    /// Prefijo usado.
    pub prefix: String,
    /// Texto original completo.
    pub raw_text: String,
    /// Hooks inyectables para tests.
    pub send_hook: Option<SendHook>,
    /// Hook de reacción para tests.
    pub react_hook: Option<ReactHook>,
    /// Hook de envío con ID para tests.
    pub send_id_hook: Option<SendIdHook>,
    /// Hook de edición para tests.
    pub edit_hook: Option<EditHook>,
    /// Hook de descarga para tests.
    pub download_hook: Option<DownloadHook>,
    /// Hook de stickers para tests.
    pub sticker_hook: Option<StickerHook>,
    /// Hook de stickers de audio para tests.
    pub audio_sticker_hook: Option<AudioStickerHook>,
    /// Hook de revocación para tests.
    pub revoke_hook: Option<RevokeHook>,
}

impl Context {
    /// JID del chat donde llegó el mensaje.
    pub fn chat_jid(&self) -> Jid {
        self.message
            .as_ref()
            .map(|m| m.info.chat.clone())
            .unwrap_or_default()
    }

    /// JID de quien envió el mensaje.
    pub fn sender_jid(&self) -> Jid {
        self.message
            .as_ref()
            .map(|m| m.info.sender.clone())
            .unwrap_or_default()
    }

    /// `true` si el chat es un grupo.
    pub fn is_group(&self) -> bool {
        self.chat_jid().server == crate::jid::GROUP_SERVER
    }

    /// Información del grupo actual.
    pub fn group_info(&self) -> Result<crate::transport::GroupInfo> {
        match &self.transport {
            Some(transport) => transport.group_info(&self.chat_jid()),
            None => Err(crate::CoreError::Message("cliente no disponible".into())),
        }
    }

    /// Envía un mensaje a otro chat.
    pub fn send_to(&self, jid: Jid, msg: &Message) -> Result<()> {
        if let Some(hook) = &self.send_hook {
            return hook(msg);
        }
        match &self.transport {
            Some(transport) => transport.send_message(&jid, msg).map(|_| ()),
            None => Ok(()),
        }
    }

    /// Comprueba si un número está en WhatsApp.
    pub fn is_on_whatsapp(&self, number: &str) -> Result<Option<Jid>> {
        match &self.transport {
            Some(transport) => transport.is_on_whatsapp(number),
            None => Ok(None),
        }
    }

    /// Enlace de invitación del grupo.
    pub fn group_invite_link(&self, chat: &Jid) -> Result<String> {
        match &self.transport {
            Some(transport) => transport.get_group_invite_link(chat),
            None => Err(crate::CoreError::Message("cliente no disponible".into())),
        }
    }

    /// Añade o expulsa un participante de un grupo.
    pub fn update_group_participants(
        &self,
        chat: &Jid,
        participant: &Jid,
        add: bool,
    ) -> Result<()> {
        match &self.transport {
            Some(transport) => transport.update_group_participants(chat, participant, add),
            None => Err(crate::CoreError::Message("cliente no disponible".into())),
        }
    }

    /// Cierra o abre el chat de un grupo (solo admins).
    pub fn set_group_announce(&self, chat: &Jid, announce: bool) -> Result<()> {
        match &self.transport {
            Some(transport) => transport.set_group_announce(chat, announce),
            None => Err(crate::CoreError::Message("cliente no disponible".into())),
        }
    }

    /// Grupos a los que pertenece la cuenta.
    pub fn joined_groups(&self) -> Result<Vec<crate::transport::GroupInfo>> {
        match &self.transport {
            Some(transport) => transport.joined_groups(),
            None => Err(crate::CoreError::Message("cliente no disponible".into())),
        }
    }

    /// Envía texto plano al chat.
    pub fn send_text(&self, text: &str) -> Result<()> {
        self.send_message(&Message::text(text))
    }

    /// Responde citando el mensaje original.
    pub fn reply(&self, text: &str) -> Result<()> {
        self.send_quoted(&Message::text(text), self.message.as_deref())
    }

    /// Envía un mensaje citando otro, si se indica.
    pub fn send_quoted(&self, msg: &Message, quoted: Option<&ReceivedMessage>) -> Result<()> {
        let mut out = msg.clone();
        if let Some(quoted) = quoted {
            let info = crate::message::ContextInfo {
                stanza_id: quoted.info.id.clone(),
                participant: quoted.info.sender.to_string(),
                quoted_message: Some(Box::new(quoted.message.clone())),
                ..Default::default()
            };
            match &mut out.extended_text {
                Some(ext) => ext.context_info = Some(info),
                None => {
                    out.extended_text = Some(crate::message::ExtendedTextMessage {
                        text: out.conversation.take(),
                        context_info: Some(info),
                    });
                }
            }
        }
        self.send_message(&out)
    }

    /// Envía un mensaje arbitrario al chat actual.
    pub fn send_message(&self, msg: &Message) -> Result<()> {
        if let Some(hook) = &self.send_hook {
            return hook(msg);
        }
        match (&self.transport, &self.message) {
            (Some(transport), Some(message)) => {
                transport.send_message(&message.info.chat, msg).map(|_| ())
            }
            _ => Ok(()),
        }
    }

    /// Envía texto y devuelve el ID del mensaje creado ("" si no hay cliente).
    pub fn send_text_id(&self, text: &str) -> Result<String> {
        let msg = Message::text(text);
        if let Some(hook) = &self.send_id_hook {
            return hook(&msg);
        }
        if let Some(hook) = &self.send_hook {
            hook(&msg)?;
            return Ok(String::new());
        }
        match (&self.transport, &self.message) {
            (Some(transport), Some(message)) => transport.send_message(&message.info.chat, &msg),
            _ => Ok(String::new()),
        }
    }

    /// Envía una imagen y devuelve el ID si el transporte lo conoce.
    pub fn send_image_id(&self, data: &[u8], caption: &str) -> Result<String> {
        if let Some(hook) = &self.send_id_hook {
            let msg = Message {
                image: Some(crate::message::MediaMessage {
                    caption: Some(caption.to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            return hook(&msg);
        }
        self.send_image(data, caption)?;
        Ok(String::new())
    }

    /// Revoca un mensaje propio por ID.
    pub fn revoke_message(&self, message_id: &str) -> Result<()> {
        if let Some(hook) = &self.revoke_hook {
            return hook(message_id);
        }
        if message_id.is_empty() {
            return Ok(());
        }
        let chat = self.chat_jid();
        let msg = Message {
            revoke: Some(crate::message::RevokeMessage {
                remote_jid: chat.to_string(),
                id: message_id.to_string(),
                participant: None,
                from_me: true,
            }),
            ..Default::default()
        };
        match &self.transport {
            Some(transport) => transport.send_message(&chat, &msg).map(|_| ()),
            None => Ok(()),
        }
    }

    /// Edita un mensaje propio; si no es posible, responde con el texto.
    pub fn edit(&self, message_id: &str, text: &str) -> Result<()> {
        if !message_id.is_empty() {
            if let Some(hook) = &self.edit_hook {
                if hook(message_id, text).is_ok() {
                    return Ok(());
                }
            } else if let (Some(transport), Some(message)) = (&self.transport, &self.message) {
                if transport
                    .edit_message(&message.info.chat, message_id, text)
                    .is_ok()
                {
                    return Ok(());
                }
            }
        }
        self.reply(text)
    }

    /// Envía una imagen con caption.
    pub fn send_image(&self, data: &[u8], caption: &str) -> Result<()> {
        self.send_image_with_mentions(data, caption, &[])
    }

    /// Envía una imagen con caption y menciones.
    pub fn send_image_with_mentions(
        &self,
        data: &[u8],
        caption: &str,
        mentions: &[Jid],
    ) -> Result<()> {
        if let Some(hook) = &self.send_hook {
            let context_info = if mentions.is_empty() {
                None
            } else {
                Some(crate::message::ContextInfo {
                    mentioned_jid: mentions.iter().map(ToString::to_string).collect(),
                    ..Default::default()
                })
            };
            let msg = Message {
                image: Some(crate::message::MediaMessage {
                    caption: Some(caption.to_string()),
                    context_info,
                    ..Default::default()
                }),
                ..Default::default()
            };
            return hook(&msg);
        }
        match (&self.transport, &self.message) {
            (Some(transport), Some(message)) => {
                transport.send_image(&message.info.chat, data, caption, mentions)
            }
            _ => Ok(()),
        }
    }

    /// Envía un sticker WebP.
    pub fn send_sticker(&self, webp: &[u8], animated: bool) -> Result<()> {
        if let Some(hook) = &self.sticker_hook {
            return hook(webp, animated);
        }
        match &self.transport {
            Some(transport) => transport.send_sticker(&self.chat_jid(), webp, animated),
            None => Ok(()),
        }
    }

    /// Envía un sticker con audio.
    #[allow(clippy::too_many_arguments)] // campos del protocolo
    pub fn send_audio_sticker(
        &self,
        webp: &[u8],
        ogg: &[u8],
        seconds: u32,
        animated: bool,
        ptt: bool,
        wrap: bool,
    ) -> Result<()> {
        if let Some(hook) = &self.audio_sticker_hook {
            return hook(webp, ogg, seconds, animated, ptt, wrap);
        }
        match &self.transport {
            Some(transport) => transport.send_audio_sticker(
                &self.chat_jid(),
                webp,
                ogg,
                seconds,
                animated,
                ptt,
                wrap,
            ),
            None => Ok(()),
        }
    }

    /// Envía un vídeo; `gif` lo reproduce en bucle.
    pub fn send_video(&self, data: &[u8], caption: &str, gif: bool) -> Result<()> {
        self.send_video_with_meta(data, caption, gif, &crate::message::VideoMeta::default())
    }

    /// Envía un vídeo con miniatura, dimensiones y duración.
    pub fn send_video_with_meta(
        &self,
        data: &[u8],
        caption: &str,
        gif: bool,
        meta: &crate::message::VideoMeta,
    ) -> Result<()> {
        self.send_video_with(data, caption, gif, meta, &[])
    }

    /// Envía un vídeo con metadatos y menciones.
    pub fn send_video_with(
        &self,
        data: &[u8],
        caption: &str,
        gif: bool,
        meta: &crate::message::VideoMeta,
        mentions: &[Jid],
    ) -> Result<()> {
        if let Some(hook) = &self.send_hook {
            let context_info = if mentions.is_empty() {
                None
            } else {
                Some(crate::message::ContextInfo {
                    mentioned_jid: mentions.iter().map(ToString::to_string).collect(),
                    ..Default::default()
                })
            };
            let msg = Message {
                video: Some(crate::message::MediaMessage {
                    caption: Some(caption.to_string()),
                    is_gif: gif,
                    meta: Some(meta.clone()),
                    context_info,
                    ..Default::default()
                }),
                ..Default::default()
            };
            return hook(&msg);
        }
        match (&self.transport, &self.message) {
            (Some(transport), Some(message)) => {
                transport.send_video(&message.info.chat, data, caption, gif, meta, mentions)
            }
            _ => Ok(()),
        }
    }

    /// Envía audio; `ptt` indica nota de voz.
    pub fn send_audio(&self, data: &[u8], mimetype: &str, ptt: bool, seconds: u32) -> Result<()> {
        if let Some(hook) = &self.send_hook {
            let msg = Message {
                audio: Some(crate::message::MediaMessage {
                    mimetype: Some(mimetype.to_string()),
                    is_ptt: ptt,
                    seconds,
                    ..Default::default()
                }),
                ..Default::default()
            };
            return hook(&msg);
        }
        match (&self.transport, &self.message) {
            (Some(transport), Some(message)) => {
                transport.send_audio(&message.info.chat, data, mimetype, ptt, seconds)
            }
            _ => Ok(()),
        }
    }

    /// Reacciona con un emoji al mensaje que disparó el addon.
    pub fn react(&self, emoji: &str) -> Result<()> {
        if emoji.is_empty() {
            return Ok(());
        }
        if let Some(hook) = &self.react_hook {
            return hook(emoji);
        }
        match (&self.transport, &self.message) {
            (Some(transport), Some(message)) => transport.react(
                &message.info.chat,
                &message.info.id,
                &message.info.sender,
                emoji,
            ),
            _ => Ok(()),
        }
    }

    /// Mensaje citado, si lo hay.
    pub fn quoted_message(&self) -> Option<&Message> {
        self.message
            .as_ref()?
            .message
            .context_info()?
            .quoted_message
            .as_deref()
    }

    /// Descarga el multimedia de un mensaje.
    pub fn download(&self, msg: &Message) -> Result<Vec<u8>> {
        if let Some(hook) = &self.download_hook {
            return hook(msg);
        }
        match &self.transport {
            Some(transport) => transport.download_media(msg),
            None => Err(crate::CoreError::Message("cliente no disponible".into())),
        }
    }

    /// Descarga el multimedia del mensaje citado.
    pub fn download_quoted(&self) -> Result<Vec<u8>> {
        let quoted = self.quoted_message().ok_or_else(|| {
            crate::CoreError::Message("el mensaje citado no tiene multimedia".into())
        })?;
        self.download(quoted)
    }

    /// Envía un documento a un chat, citando opcionalmente.
    pub fn send_document_to(
        &self,
        jid: Jid,
        filename: &str,
        data: &[u8],
        quoted: Option<&ReceivedMessage>,
    ) -> Result<()> {
        if let Some(hook) = &self.send_hook {
            let context_info = quoted.map(|quoted| crate::message::ContextInfo {
                stanza_id: quoted.info.id.clone(),
                participant: quoted.info.sender.to_string(),
                quoted_message: Some(Box::new(quoted.message.clone())),
                ..Default::default()
            });
            let msg = Message {
                document: Some(crate::message::MediaMessage {
                    filename: Some(filename.to_string()),
                    mimetype: Some("application/octet-stream".into()),
                    context_info,
                    ..Default::default()
                }),
                ..Default::default()
            };
            return hook(&msg);
        }
        match &self.transport {
            Some(transport) => transport.send_document(&jid, filename, data),
            None => Ok(()),
        }
    }

    /// Contexto (cita, menciones) del mensaje actual.
    pub fn context_info(&self) -> Option<&crate::message::ContextInfo> {
        self.message.as_ref()?.message.context_info()
    }

    /// Menciones del mensaje actual ya parseadas.
    pub fn mentioned_jids(&self) -> Vec<Jid> {
        self.context_info()
            .map(|info| info.mentioned_jids())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_sticker_usa_el_hook() {
        let visto = Arc::new(std::sync::Mutex::new(Vec::<(usize, bool)>::new()));
        let registro = visto.clone();
        let ctx = Context {
            sticker_hook: Some(Arc::new(move |data: &[u8], animated: bool| {
                registro.lock().unwrap().push((data.len(), animated));
                Ok(())
            })),
            ..Default::default()
        };
        ctx.send_sticker(b"webp", true).unwrap();
        assert_eq!(*visto.lock().unwrap(), vec![(4, true)]);
    }

    #[test]
    fn hooks_de_los_metodos_de_envio() {
        use std::sync::Mutex;

        let enviados: Arc<Mutex<Vec<Message>>> = Arc::new(Mutex::new(Vec::new()));
        let registro = enviados.clone();
        let ctx = Context {
            message: Some(Arc::new(crate::message::ReceivedMessage {
                info: crate::message::MessageInfo {
                    chat: crate::Jid::new("1205", crate::jid::GROUP_SERVER),
                    id: "ID1".into(),
                    ..Default::default()
                },
                ..Default::default()
            })),
            send_hook: Some(Arc::new(move |msg: &Message| {
                registro.lock().unwrap().push(msg.clone());
                Ok(())
            })),
            ..Default::default()
        };

        ctx.send_audio(b"ogg", "audio/ogg", true, 3).unwrap();
        ctx.send_image_with_mentions(
            b"png",
            "foto",
            &[crate::Jid::new("1", crate::jid::DEFAULT_USER_SERVER)],
        )
        .unwrap();
        ctx.send_document_to(
            crate::Jid::new("2", crate::jid::DEFAULT_USER_SERVER),
            "doc.pdf",
            b"pdf",
            None,
        )
        .unwrap();
        ctx.send_text("hola").unwrap();
        ctx.send_to(
            crate::Jid::new("3", crate::jid::DEFAULT_USER_SERVER),
            &Message::text("otro"),
        )
        .unwrap();

        let enviados = enviados.lock().unwrap();
        assert_eq!(enviados.len(), 5);
        let audio = enviados[0].audio.as_ref().unwrap();
        assert!(audio.is_ptt);
        assert_eq!(audio.seconds, 3);
        let imagen = enviados[1].image.as_ref().unwrap();
        assert_eq!(
            imagen.context_info.as_ref().unwrap().mentioned_jid,
            vec!["1@s.whatsapp.net".to_string()]
        );
        assert_eq!(
            enviados[2].document.as_ref().unwrap().filename.as_deref(),
            Some("doc.pdf")
        );
        assert_eq!(enviados[3].conversation.as_deref(), Some("hola"));
        assert_eq!(enviados[4].conversation.as_deref(), Some("otro"));
    }

    #[test]
    fn ramas_restantes_de_context() {
        use std::sync::Mutex;

        let enviados: Arc<Mutex<Vec<Message>>> = Arc::new(Mutex::new(Vec::new()));
        let registro = enviados.clone();
        let ctx = Context {
            message: Some(Arc::new(crate::message::ReceivedMessage {
                info: crate::message::MessageInfo {
                    chat: crate::Jid::new("1205", crate::jid::GROUP_SERVER),
                    sender: crate::Jid::new("1", crate::jid::DEFAULT_USER_SERVER),
                    id: "ID1".into(),
                    ..Default::default()
                },
                ..Default::default()
            })),
            send_hook: Some(Arc::new(move |msg: &Message| {
                registro.lock().unwrap().push(msg.clone());
                Ok(())
            })),
            ..Default::default()
        };
        let citado = ctx.message.clone().unwrap();

        // Reacción vacía no envía nada.
        ctx.react("").unwrap();

        // Respuesta citada: el mensaje sale como texto extendido con la cita.
        ctx.send_quoted(&Message::text("respuesta"), Some(&citado))
            .unwrap();
        {
            let enviados = enviados.lock().unwrap();
            let ext = enviados[0].extended_text.as_ref().unwrap();
            let ci = ext.context_info.as_ref().unwrap();
            assert_eq!(ci.stanza_id, "ID1");
            assert_eq!(ci.quoted_message.as_deref(), Some(&Message::default()));
        }

        // Sin multimedia en el citado → error.
        assert!(ctx.download_quoted().is_err());

        // Documento citado.
        ctx.send_document_to(
            crate::Jid::new("2", crate::jid::DEFAULT_USER_SERVER),
            "doc.pdf",
            b"pdf",
            Some(&citado),
        )
        .unwrap();
        assert_eq!(
            enviados.lock().unwrap()[1]
                .document
                .as_ref()
                .unwrap()
                .context_info
                .as_ref()
                .unwrap()
                .stanza_id,
            "ID1"
        );

        // send_text_id con hook de envío devuelve "".
        assert_eq!(ctx.send_text_id("hola").unwrap(), "");

        // edit sin hook de edición cae a respuesta.
        ctx.edit("IDX", "texto editado").unwrap();
        let enviados = enviados.lock().unwrap();
        assert_eq!(enviados.last().unwrap().extract_text(), "texto editado");
    }

    #[test]
    fn send_audio_sticker_usa_el_hook() {
        let visto = Arc::new(std::sync::Mutex::new(String::new()));
        let registro = visto.clone();
        let ctx = Context {
            audio_sticker_hook: Some(Arc::new(
                move |_webp: &[u8],
                      ogg: &[u8],
                      seconds: u32,
                      animated: bool,
                      ptt: bool,
                      wrap: bool| {
                    *registro.lock().unwrap() =
                        format!("{} {seconds} {animated} {ptt} {wrap}", ogg.len());
                    Ok(())
                },
            )),
            ..Default::default()
        };
        ctx.send_audio_sticker(b"webp", b"ogg", 3, true, true, true)
            .unwrap();
        assert_eq!(*visto.lock().unwrap(), "3 3 true true true");
    }

    #[test]
    fn contexto_sin_transporte_y_hooks_restantes() {
        use std::sync::Mutex;

        // Sin transporte: los métodos que lo requieren fallan o no hacen nada.
        let ctx = Context::default();
        assert!(ctx.is_on_whatsapp("1").unwrap().is_none());
        assert!(ctx.group_invite_link(&Jid::empty()).is_err());
        assert!(
            ctx.update_group_participants(&Jid::empty(), &Jid::empty(), true)
                .is_err()
        );
        assert!(ctx.set_group_announce(&Jid::empty(), true).is_err());
        assert!(ctx.joined_groups().is_err());
        assert!(ctx.download(&Message::default()).is_err());
        ctx.send_sticker(b"x", false).unwrap();
        ctx.send_audio_sticker(b"w", b"o", 1, false, false, false)
            .unwrap();
        ctx.react("👍").unwrap();
        ctx.revoke_message("ID").unwrap();
        ctx.send_to(Jid::empty(), &Message::text("x")).unwrap();
        assert!(ctx.send_video(b"mp4", "cap", true).is_ok());
        assert!(ctx.send_audio(b"ogg", "audio/ogg", true, 1).is_ok());
        assert!(ctx.send_image(b"png", "cap").is_ok());
        assert!(
            ctx.send_document_to(Jid::empty(), "d.pdf", b"x", None)
                .is_ok()
        );

        // Hook de revocación.
        let visto = Arc::new(Mutex::new(String::new()));
        let registro = visto.clone();
        let ctx = Context {
            revoke_hook: Some(Arc::new(move |id: &str| {
                *registro.lock().unwrap() = id.to_string();
                Ok(())
            })),
            ..Default::default()
        };
        ctx.revoke_message("ABC").unwrap();
        assert_eq!(*visto.lock().unwrap(), "ABC");

        // send_image_id sin hook de id: usa el envío normal.
        let enviados: Arc<Mutex<Vec<Message>>> = Arc::new(Mutex::new(Vec::new()));
        let registro = enviados.clone();
        let ctx = Context {
            send_hook: Some(Arc::new(move |msg: &Message| {
                registro.lock().unwrap().push(msg.clone());
                Ok(())
            })),
            ..Default::default()
        };
        assert_eq!(ctx.send_image_id(b"png", "cap").unwrap(), "");
        assert!(enviados.lock().unwrap()[0].image.is_some());

        // send_quoted sobre un mensaje que ya es extended_text.
        let citado = crate::message::ReceivedMessage {
            info: crate::message::MessageInfo {
                id: "Q1".into(),
                sender: Jid::new("1", crate::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        };
        let msg = Message {
            extended_text: Some(crate::message::ExtendedTextMessage {
                text: Some("hola".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        ctx.send_quoted(&msg, Some(&citado)).unwrap();
        {
            let enviados = enviados.lock().unwrap();
            let ext = enviados.last().unwrap().extended_text.as_ref().unwrap();
            assert_eq!(ext.context_info.as_ref().unwrap().stanza_id, "Q1");
        }

        // Vídeo con menciones por hook.
        ctx.send_video_with(
            b"mp4",
            "cap",
            true,
            &Default::default(),
            &[Jid::new("1", crate::jid::DEFAULT_USER_SERVER)],
        )
        .unwrap();
        let enviados = enviados.lock().unwrap();
        assert!(
            enviados
                .last()
                .unwrap()
                .video
                .as_ref()
                .unwrap()
                .context_info
                .is_some()
        );
    }

    #[test]
    fn mentioned_jids_desde_el_contexto() {
        let ctx = Context {
            message: Some(Arc::new(crate::message::ReceivedMessage {
                message: Message {
                    extended_text: Some(crate::message::ExtendedTextMessage {
                        context_info: Some(crate::message::ContextInfo {
                            mentioned_jid: vec!["1@s.whatsapp.net".into()],
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(
            ctx.mentioned_jids(),
            vec![Jid::new("1", crate::jid::DEFAULT_USER_SERVER)]
        );
    }
}
