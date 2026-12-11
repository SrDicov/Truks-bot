//! Frontera con WhatsApp: lo único que el port no puede reproducir sin una
//! implementación del protocolo.

use std::time::Duration;

use crate::error::Result;
use crate::jid::Jid;
use crate::message::{Message, VideoMeta as MessageMeta};

/// Participante de un grupo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupParticipant {
    /// JID principal.
    pub jid: Jid,
    /// JID LID alternativo.
    pub lid: Jid,
    /// Número de teléfono alternativo.
    pub phone_number: Jid,
    /// Es administrador.
    pub is_admin: bool,
    /// Es superadministrador.
    pub is_super_admin: bool,
}

/// Información mínima de un grupo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupInfo {
    /// JID del grupo.
    pub jid: Jid,
    /// Nombre del grupo.
    pub name: String,
    /// Participantes del grupo.
    pub participants: Vec<GroupParticipant>,
}

/// Operaciones del cliente de WhatsApp que usan los addons.
///
/// Es el único límite no portable: `whatsmeow` no tiene equivalente Rust con
/// paridad demostrada. El resto del bot se prueba contra implementaciones
/// falsas de este trait.
pub trait Transport: Send + Sync {
    /// Envía un mensaje a un chat y devuelve el ID del mensaje creado.
    fn send_message(&self, chat: &Jid, msg: &Message) -> Result<String>;

    /// Edita un mensaje propio.
    fn edit_message(&self, chat: &Jid, message_id: &str, text: &str) -> Result<()>;

    /// Envía una imagen con caption opcional y menciones.
    fn send_image(&self, chat: &Jid, data: &[u8], caption: &str, mentions: &[Jid]) -> Result<()>;

    /// Envía audio; `ptt` indica nota de voz.
    fn send_audio(
        &self,
        chat: &Jid,
        data: &[u8],
        mimetype: &str,
        ptt: bool,
        seconds: u32,
    ) -> Result<()>;

    /// Envía un documento con nombre de archivo.
    fn send_document(&self, chat: &Jid, filename: &str, data: &[u8]) -> Result<()>;

    /// Envía un vídeo; `gif` lo reproduce en bucle.
    fn send_video(
        &self,
        chat: &Jid,
        data: &[u8],
        caption: &str,
        gif: bool,
        meta: &MessageMeta,
        mentions: &[Jid],
    ) -> Result<()>;

    /// Reacciona a un mensaje con un emoji.
    fn react(&self, chat: &Jid, message_id: &str, sender: &Jid, emoji: &str) -> Result<()>;

    /// Descarga el multimedia de un mensaje.
    fn download_media(&self, msg: &Message) -> Result<Vec<u8>>;

    /// Mide el round-trip contra los servidores de WhatsApp.
    fn ping(&self) -> Result<Duration>;

    /// URL de la foto de perfil del JID, si tiene.
    fn profile_picture(&self, jid: &Jid) -> Result<Option<Vec<u8>>>;

    /// Información de un grupo.
    fn group_info(&self, chat: &Jid) -> Result<GroupInfo>;

    /// Grupos a los que pertenece la cuenta.
    fn joined_groups(&self) -> Result<Vec<GroupInfo>>;

    /// JID de la propia cuenta, si hay sesión.
    fn self_jid(&self) -> Option<Jid>;

    /// Cierra o abre el chat (solo admins) en un grupo.
    fn set_group_announce(&self, chat: &Jid, announce: bool) -> Result<()>;

    /// Añade (`add=true`) o expulsa un participante de un grupo.
    fn update_group_participants(&self, chat: &Jid, participant: &Jid, add: bool) -> Result<()>;

    /// Envía un sticker WebP.
    fn send_sticker(&self, _chat: &Jid, _webp: &[u8], _animated: bool) -> Result<()> {
        Err(crate::CoreError::Message(
            "transporte sin soporte de stickers".into(),
        ))
    }

    /// Envía un sticker con audio (y la envoltura 134 opcional).
    #[allow(clippy::too_many_arguments)] // campos del protocolo
    fn send_audio_sticker(
        &self,
        _chat: &Jid,
        _webp: &[u8],
        _ogg: &[u8],
        _seconds: u32,
        _animated: bool,
        _ptt: bool,
        _wrap: bool,
    ) -> Result<()> {
        Err(crate::CoreError::Message(
            "transporte sin soporte de stickers de audio".into(),
        ))
    }

    /// Comprueba si un número está en WhatsApp; devuelve su JID si existe.
    fn is_on_whatsapp(&self, number: &str) -> Result<Option<Jid>>;

    /// Enlace de invitación de un grupo.
    fn get_group_invite_link(&self, chat: &Jid) -> Result<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Transporte que solo implementa lo obligatorio: usa los métodos por defecto.
    struct Minima;

    impl Transport for Minima {
        fn send_message(&self, _chat: &Jid, _msg: &Message) -> Result<String> {
            Ok(String::new())
        }
        fn edit_message(&self, _chat: &Jid, _message_id: &str, _text: &str) -> Result<()> {
            Ok(())
        }
        fn send_image(
            &self,
            _chat: &Jid,
            _data: &[u8],
            _caption: &str,
            _mentions: &[Jid],
        ) -> Result<()> {
            Ok(())
        }
        fn send_audio(
            &self,
            _chat: &Jid,
            _data: &[u8],
            _mimetype: &str,
            _ptt: bool,
            _seconds: u32,
        ) -> Result<()> {
            Ok(())
        }
        fn send_document(&self, _chat: &Jid, _filename: &str, _data: &[u8]) -> Result<()> {
            Ok(())
        }
        fn react(&self, _chat: &Jid, _message_id: &str, _sender: &Jid, _emoji: &str) -> Result<()> {
            Ok(())
        }
        fn download_media(&self, _msg: &Message) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn ping(&self) -> Result<Duration> {
            Ok(Duration::ZERO)
        }
        fn profile_picture(&self, _jid: &Jid) -> Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn group_info(&self, _chat: &Jid) -> Result<GroupInfo> {
            Ok(GroupInfo::default())
        }
        fn joined_groups(&self) -> Result<Vec<GroupInfo>> {
            Ok(Vec::new())
        }
        fn self_jid(&self) -> Option<Jid> {
            None
        }
        fn set_group_announce(&self, _chat: &Jid, _announce: bool) -> Result<()> {
            Ok(())
        }
        fn update_group_participants(
            &self,
            _chat: &Jid,
            _participant: &Jid,
            _add: bool,
        ) -> Result<()> {
            Ok(())
        }
        fn is_on_whatsapp(&self, _number: &str) -> Result<Option<Jid>> {
            Ok(None)
        }
        fn get_group_invite_link(&self, _chat: &Jid) -> Result<String> {
            Ok(String::new())
        }
        fn send_video(
            &self,
            _chat: &Jid,
            _data: &[u8],
            _caption: &str,
            _gif: bool,
            _meta: &crate::message::VideoMeta,
            _mentions: &[Jid],
        ) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn grupos_y_contactos_del_transporte_minimo() {
        let t = Minima;
        let jid = Jid::empty();
        assert!(t.group_info(&jid).is_ok());
        assert!(t.joined_groups().unwrap().is_empty());
        assert!(t.self_jid().is_none());
        assert!(t.set_group_announce(&jid, true).is_ok());
        assert!(t.update_group_participants(&jid, &jid, true).is_ok());
        assert!(t.is_on_whatsapp("584").unwrap().is_none());
        assert!(t.get_group_invite_link(&jid).unwrap().is_empty());
        assert!(t.profile_picture(&jid).unwrap().is_none());
        assert!(t.download_media(&Message::default()).unwrap().is_empty());
        // Resto de métodos obligatorios del trait.
        assert_eq!(t.send_message(&jid, &Message::text("x")).unwrap(), "");
        assert!(t.edit_message(&jid, "ID", "x").is_ok());
        assert!(t.send_image(&jid, b"p", "c", &[]).is_ok());
        assert!(t.send_audio(&jid, b"o", "audio/ogg", true, 1).is_ok());
        assert!(t.send_document(&jid, "d", b"x").is_ok());
        assert!(t.react(&jid, "ID", &jid, "👍").is_ok());
        assert_eq!(t.ping().unwrap(), Duration::ZERO);
        assert!(
            t.send_video(
                &jid,
                b"mp4",
                "",
                false,
                &crate::message::VideoMeta::default(),
                &[]
            )
            .is_ok()
        );
    }

    #[test]
    fn transporte_minimo_usa_los_defaults() {
        let t = Minima;
        let jid = Jid::empty();
        assert!(t.send_sticker(&jid, b"webp", false).is_err());
        assert!(
            t.send_audio_sticker(&jid, b"webp", b"ogg", 1, false, false, true)
                .is_err()
        );
    }
}
