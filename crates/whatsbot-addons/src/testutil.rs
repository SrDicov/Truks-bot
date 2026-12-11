//! Utilidades compartidas por los tests de addons.

use std::sync::{Arc, Mutex};

use whatsbot_core::{Context, Message};

/// Captura envíos y reacciones de un `Context` sin red.
#[derive(Default)]
pub struct Capture {
    messages: Mutex<Vec<Message>>,
    reactions: Mutex<Vec<String>>,
}

impl Capture {
    /// Contexto con hooks que escriben en esta captura.
    pub fn ctx(self: &Arc<Self>, command: &str, args: &[&str]) -> Context {
        let mensajes = self.clone();
        let reacciones = self.clone();
        Context {
            command: command.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            send_hook: Some(Arc::new(move |msg: &Message| {
                mensajes.messages.lock().unwrap().push(msg.clone());
                Ok(())
            })),
            react_hook: Some(Arc::new(move |emoji: &str| {
                reacciones.reactions.lock().unwrap().push(emoji.to_string());
                Ok(())
            })),
            ..Default::default()
        }
    }

    /// Mensajes enviados.
    pub fn messages(&self) -> Vec<Message> {
        whatsbot_core::lock(&self.messages).clone()
    }

    /// Texto extraído de cada mensaje enviado.
    pub fn texts(&self) -> Vec<String> {
        self.messages().iter().map(Message::extract_text).collect()
    }

    /// Reacciones emitidas.
    pub fn reactions(&self) -> Vec<String> {
        whatsbot_core::lock(&self.reactions).clone()
    }

    /// Vacía la captura (fuzz en VPS de 93 MB: no acumular ~20k mensajes).
    pub fn clear(&self) {
        self.messages.lock().unwrap().clear();
        self.reactions.lock().unwrap().clear();
    }
}

/// Transporte falso con identidad fija, para tests.
pub struct FakeTransport;

impl whatsbot_core::transport::Transport for FakeTransport {
    fn send_message(
        &self,
        _chat: &whatsbot_core::Jid,
        _msg: &Message,
    ) -> whatsbot_core::Result<String> {
        Ok(String::new())
    }

    fn edit_message(
        &self,
        _chat: &whatsbot_core::Jid,
        _message_id: &str,
        _text: &str,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_image(
        &self,
        _chat: &whatsbot_core::Jid,
        _data: &[u8],
        _caption: &str,
        _mentions: &[whatsbot_core::Jid],
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_audio(
        &self,
        _chat: &whatsbot_core::Jid,
        _data: &[u8],
        _mimetype: &str,
        _ptt: bool,
        _seconds: u32,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_video(
        &self,
        _chat: &whatsbot_core::Jid,
        _data: &[u8],
        _caption: &str,
        _gif: bool,
        _meta: &whatsbot_core::message::VideoMeta,
        _mentions: &[whatsbot_core::Jid],
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_document(
        &self,
        _chat: &whatsbot_core::Jid,
        _filename: &str,
        _data: &[u8],
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn react(
        &self,
        _chat: &whatsbot_core::Jid,
        _message_id: &str,
        _sender: &whatsbot_core::Jid,
        _emoji: &str,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn download_media(&self, _msg: &Message) -> whatsbot_core::Result<Vec<u8>> {
        Err(whatsbot_core::CoreError::Message("sin multimedia".into()))
    }

    fn ping(&self) -> whatsbot_core::Result<std::time::Duration> {
        Ok(std::time::Duration::ZERO)
    }

    fn profile_picture(&self, _jid: &whatsbot_core::Jid) -> whatsbot_core::Result<Option<Vec<u8>>> {
        Ok(None)
    }

    fn group_info(
        &self,
        _chat: &whatsbot_core::Jid,
    ) -> whatsbot_core::Result<whatsbot_core::transport::GroupInfo> {
        Err(whatsbot_core::CoreError::Message("sin grupos".into()))
    }

    fn joined_groups(&self) -> whatsbot_core::Result<Vec<whatsbot_core::transport::GroupInfo>> {
        Ok(Vec::new())
    }

    fn self_jid(&self) -> Option<whatsbot_core::Jid> {
        whatsbot_core::Jid::parse("58412345678@s.whatsapp.net").ok()
    }

    fn set_group_announce(
        &self,
        _chat: &whatsbot_core::Jid,
        _announce: bool,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn update_group_participants(
        &self,
        _chat: &whatsbot_core::Jid,
        _participant: &whatsbot_core::Jid,
        _add: bool,
    ) -> whatsbot_core::Result<()> {
        Err(whatsbot_core::CoreError::Message("sin grupos".into()))
    }

    fn is_on_whatsapp(&self, _number: &str) -> whatsbot_core::Result<Option<whatsbot_core::Jid>> {
        Ok(None)
    }

    fn get_group_invite_link(&self, _chat: &whatsbot_core::Jid) -> whatsbot_core::Result<String> {
        Err(whatsbot_core::CoreError::Message("sin grupos".into()))
    }
}

/// Transporte falso que registra los mensajes enviados y permite forzar errores.
pub struct RecordingTransport {
    /// Mensajes enviados con su chat de destino.
    pub sent: Mutex<Vec<(whatsbot_core::Jid, Message)>>,
    /// Imágenes enviadas: (chat, datos, caption).
    pub images: Mutex<Vec<(whatsbot_core::Jid, Vec<u8>, String)>>,
    /// Identidad de la cuenta, si la hay.
    pub self_jid: Option<whatsbot_core::Jid>,
    /// Información de grupo que devuelve `group_info`.
    pub grupo: whatsbot_core::transport::GroupInfo,
    /// Resultado de `is_on_whatsapp`.
    pub en_whatsapp: Option<whatsbot_core::Jid>,
    /// Foto de perfil devuelta por `profile_picture`.
    pub foto: Option<Vec<u8>>,
    /// Si es `true`, añadir/expulsar participantes falla.
    pub falla_participantes: bool,
    /// Si es `true`, el enlace de invitación falla.
    pub falla_enlace: bool,
    /// Si es `true`, `send_message` falla.
    pub fail_send: bool,
}

impl RecordingTransport {
    /// Transporte con la identidad indicada y envíos correctos.
    pub fn new(self_jid: Option<whatsbot_core::Jid>) -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            images: Mutex::new(Vec::new()),
            self_jid,
            grupo: Default::default(),
            en_whatsapp: None,
            foto: None,
            falla_participantes: false,
            falla_enlace: false,
            fail_send: false,
        }
    }

    /// Mensajes enviados hasta ahora.
    pub fn enviados(&self) -> Vec<(whatsbot_core::Jid, Message)> {
        whatsbot_core::lock(&self.sent).clone()
    }

    /// Imágenes enviadas hasta ahora.
    pub fn imagenes(&self) -> Vec<(whatsbot_core::Jid, Vec<u8>, String)> {
        whatsbot_core::lock(&self.images).clone()
    }
}

impl whatsbot_core::transport::Transport for RecordingTransport {
    fn send_message(
        &self,
        chat: &whatsbot_core::Jid,
        msg: &Message,
    ) -> whatsbot_core::Result<String> {
        if self.fail_send {
            return Err(whatsbot_core::CoreError::Message("envío fallido".into()));
        }
        whatsbot_core::lock(&self.sent).push((chat.clone(), msg.clone()));
        Ok("ID".into())
    }

    fn edit_message(
        &self,
        _chat: &whatsbot_core::Jid,
        _message_id: &str,
        _text: &str,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_image(
        &self,
        chat: &whatsbot_core::Jid,
        data: &[u8],
        caption: &str,
        _mentions: &[whatsbot_core::Jid],
    ) -> whatsbot_core::Result<()> {
        self.images
            .lock()
            .unwrap()
            .push((chat.clone(), data.to_vec(), caption.to_string()));
        Ok(())
    }

    fn send_audio(
        &self,
        _chat: &whatsbot_core::Jid,
        _data: &[u8],
        _mimetype: &str,
        _ptt: bool,
        _seconds: u32,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_document(
        &self,
        _chat: &whatsbot_core::Jid,
        _filename: &str,
        _data: &[u8],
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn send_video(
        &self,
        _chat: &whatsbot_core::Jid,
        _data: &[u8],
        _caption: &str,
        _gif: bool,
        _meta: &whatsbot_core::message::VideoMeta,
        _mentions: &[whatsbot_core::Jid],
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn react(
        &self,
        _chat: &whatsbot_core::Jid,
        _message_id: &str,
        _sender: &whatsbot_core::Jid,
        _emoji: &str,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn download_media(&self, _msg: &Message) -> whatsbot_core::Result<Vec<u8>> {
        Ok(Vec::new())
    }

    fn ping(&self) -> whatsbot_core::Result<std::time::Duration> {
        Ok(std::time::Duration::ZERO)
    }

    fn profile_picture(&self, _jid: &whatsbot_core::Jid) -> whatsbot_core::Result<Option<Vec<u8>>> {
        Ok(self.foto.clone())
    }

    fn group_info(
        &self,
        _chat: &whatsbot_core::Jid,
    ) -> whatsbot_core::Result<whatsbot_core::transport::GroupInfo> {
        Ok(self.grupo.clone())
    }

    fn joined_groups(&self) -> whatsbot_core::Result<Vec<whatsbot_core::transport::GroupInfo>> {
        Ok(Vec::new())
    }

    fn self_jid(&self) -> Option<whatsbot_core::Jid> {
        self.self_jid.clone()
    }

    fn set_group_announce(
        &self,
        _chat: &whatsbot_core::Jid,
        _announce: bool,
    ) -> whatsbot_core::Result<()> {
        Ok(())
    }

    fn update_group_participants(
        &self,
        _chat: &whatsbot_core::Jid,
        _participant: &whatsbot_core::Jid,
        _add: bool,
    ) -> whatsbot_core::Result<()> {
        if self.falla_participantes {
            return Err(whatsbot_core::CoreError::Message("sin permisos".into()));
        }
        Ok(())
    }

    fn is_on_whatsapp(&self, _number: &str) -> whatsbot_core::Result<Option<whatsbot_core::Jid>> {
        Ok(self.en_whatsapp.clone())
    }

    fn get_group_invite_link(&self, _chat: &whatsbot_core::Jid) -> whatsbot_core::Result<String> {
        if self.falla_enlace {
            return Err(whatsbot_core::CoreError::Message("sin enlace".into()));
        }
        Ok("https://chat.whatsapp.com/x".into())
    }
}
