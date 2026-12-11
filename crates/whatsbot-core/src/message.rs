//! Modelo mínimo de mensajes, equivalente a `waE2E.Message` en lo que usa el bot.

use std::sync::Arc;

use crate::jid::Jid;

/// Carga opaca del transporte (p. ej. el protobuf crudo de `wa-rs`) para
/// operaciones que necesitan el mensaje original, como descargar multimedia.
#[derive(Clone, Default)]
pub struct RawPayload(pub Option<Arc<dyn std::any::Any + Send + Sync>>);

impl std::fmt::Debug for RawPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "<raw>" } else { "None" })
    }
}

impl PartialEq for RawPayload {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for RawPayload {}

/// Información contextual de un mensaje (citas, menciones).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextInfo {
    /// ID del mensaje citado.
    pub stanza_id: String,
    /// Participante que envió el mensaje citado.
    pub participant: String,
    /// JIDs mencionados, en crudo.
    pub mentioned_jid: Vec<String>,
    /// Mensaje citado, si lo hay.
    pub quoted_message: Option<Box<Message>>,
}

impl ContextInfo {
    /// Menciones ya parseadas, descartando las inválidas.
    pub fn mentioned_jids(&self) -> Vec<Jid> {
        self.mentioned_jid
            .iter()
            .filter_map(|raw| Jid::parse(raw).ok())
            .collect()
    }
}

/// Contacto compartido (vCard).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactMessage {
    /// vCard con el número.
    pub vcard: String,
}

/// Metadatos opcionales de un vídeo saliente.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoMeta {
    /// Miniatura JPEG.
    pub jpeg_thumbnail: Vec<u8>,
    /// Ancho.
    pub width: u32,
    /// Alto.
    pub height: u32,
    /// Duración en segundos.
    pub seconds: u32,
}

/// Contenido de un mensaje multimedia (imagen, vídeo, documento, audio, sticker).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaMessage {
    /// Pie de foto/texto opcional.
    pub caption: Option<String>,
    /// Vídeo enviado como GIF.
    pub is_gif: bool,
    /// Audio enviado como nota de voz.
    pub is_ptt: bool,
    /// Sticker animado.
    pub is_animated: bool,
    /// Duración en segundos (audio/vídeo).
    pub seconds: u32,
    /// Metadatos de vídeo saliente.
    pub meta: Option<VideoMeta>,
    /// Ancho declarado.
    pub width: u32,
    /// Alto declarado.
    pub height: u32,
    /// Clave de medios (secreta).
    pub media_key: Vec<u8>,
    /// URL del medio.
    pub url: String,
    /// Ruta directa de descarga.
    pub direct_path: String,
    /// SHA-256 del archivo.
    pub file_sha256: Vec<u8>,
    /// SHA-256 cifrado del archivo.
    pub file_enc_sha256: Vec<u8>,
    /// Sticker Lottie.
    pub is_lottie: bool,
    /// Sticker de avatar.
    pub is_avatar: bool,
    /// Sticker generado por IA.
    pub is_ai: bool,
    /// Emojis asociados.
    pub emojis: String,
    /// Etiqueta de accesibilidad.
    pub accessibility_label: String,
    /// Miniatura PNG.
    pub png_thumbnail: Vec<u8>,
    /// Forma de onda del audio.
    pub waveform: Vec<u8>,
    /// Sidecar de streaming del audio.
    pub streaming_sidecar: Vec<u8>,
    /// Mensaje de una sola vista.
    pub view_once: bool,
    /// Audio anidado (sticker con audio).
    pub nested_audio: Option<Box<MediaMessage>>,
    /// Tipo MIME, cuando aplica (audio/documento saliente).
    pub mimetype: Option<String>,
    /// Nombre de archivo (documentos).
    pub filename: Option<String>,
    /// Tamaño declarado en bytes (documentos entrantes).
    pub file_length: Option<u64>,
    /// Contexto (cita, menciones).
    pub context_info: Option<ContextInfo>,
}

/// Texto extendido (enlaces, citas, menciones).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtendedTextMessage {
    /// Texto del mensaje.
    pub text: Option<String>,
    /// Contexto (cita, menciones).
    pub context_info: Option<ContextInfo>,
}

/// Tipo de operación de fijado.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PinType {
    /// Fijar para todos.
    #[default]
    PinForAll,
    /// Desfijar para todos.
    UnpinForAll,
}

/// Operación de fijar/desfijar un mensaje en el chat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinMessage {
    /// Chat del mensaje fijado.
    pub remote_jid: String,
    /// ID del mensaje fijado.
    pub id: String,
    /// Autor del mensaje fijado.
    pub participant: String,
    /// Si lo envió la propia cuenta.
    pub from_me: bool,
    /// Fijar o desfijar.
    pub pin_type: PinType,
    /// Marca temporal del emisor (epoch ms).
    pub sender_timestamp_ms: i64,
    /// Duración del fijado en segundos.
    pub duration_secs: u32,
}

/// Mensaje entrante ya modelado.
/// Ubicación compartida (normal o en vivo).
///
/// `Eq` se implementa a mano porque las coordenadas son `f64`: los tipos que
/// la contienen ya derivaban `Eq` y nunca se usan como clave de colecciones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocationData {
    /// Latitud.
    pub latitude: f64,
    /// Longitud.
    pub longitude: f64,
    /// Nombre del lugar.
    pub name: String,
    /// Dirección.
    pub address: String,
    /// URL adjunta.
    pub url: String,
    /// Es una ubicación en vivo (o una de sus actualizaciones).
    pub is_live: bool,
    /// Precisión en metros.
    pub accuracy_m: u32,
    /// Número de secuencia (solo en vivo).
    pub sequence: i64,
    /// Actualización final de una ubicación en vivo (sin coordenadas útiles).
    pub is_final: bool,
}

impl Eq for LocationData {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    /// Texto simple.
    pub conversation: Option<String>,
    /// Texto extendido.
    pub extended_text: Option<ExtendedTextMessage>,
    /// Imagen.
    pub image: Option<MediaMessage>,
    /// Vídeo.
    pub video: Option<MediaMessage>,
    /// Documento.
    pub document: Option<MediaMessage>,
    /// Audio.
    pub audio: Option<MediaMessage>,
    /// Sticker.
    pub sticker: Option<MediaMessage>,
    /// Reacción recibida, si el mensaje es una reacción.
    pub reaction: Option<ReactionMessage>,
    /// Operación de fijado/desfijado saliente.
    pub pin: Option<PinMessage>,
    /// Contacto compartido.
    pub contact: Option<ContactMessage>,
    /// Lista de contactos compartida.
    pub contacts_array: Vec<ContactMessage>,
    /// Ubicación.
    pub location: bool,
    /// Ubicación en vivo.
    pub live_location: bool,
    /// Datos de la ubicación compartida (normal o en vivo).
    pub location_data: Option<LocationData>,
    /// Mensaje efímero envolviendo otro.
    pub ephemeral: Option<Box<Message>>,
    /// Mensaje de una sola vista envolviendo otro.
    pub view_once: Option<Box<Message>>,
    /// Mensaje de una sola vista v2 envolviendo otro.
    pub view_once_v2: Option<Box<Message>>,
    /// Documento con caption envolviendo otro.
    pub document_with_caption: Option<Box<Message>>,
    /// Mensaje enviado desde otro dispositivo envolviendo otro.
    pub device_sent: Option<Box<Message>>,
    /// Audio sticker envolviendo otro.
    pub audio_sticker: Option<Box<Message>>,
    /// Lottie sticker envolviendo otro.
    pub lottie_sticker: Option<Box<Message>>,
    /// Operación de borrado (revoke) saliente.
    pub revoke: Option<RevokeMessage>,
    /// Mensaje original del transporte, opaco para el núcleo.
    pub raw: RawPayload,
}

/// Reacción a un mensaje.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReactionMessage {
    /// Emoji (vacío = retirar reacción).
    pub text: String,
    /// ID del mensaje reaccionado.
    pub target_id: String,
    /// Quien reacciona.
    pub participant: String,
    /// Chat del mensaje reaccionado.
    pub remote_jid: String,
    /// Si el mensaje reaccionado lo envió la propia cuenta.
    pub from_me: bool,
}

/// Operación de borrado de un mensaje.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RevokeMessage {
    /// Chat del mensaje.
    pub remote_jid: String,
    /// ID del mensaje.
    pub id: String,
    /// Autor del mensaje.
    pub participant: Option<String>,
    /// Si lo envió la propia cuenta.
    pub from_me: bool,
}

impl Message {
    /// Mensaje de texto plano.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            conversation: Some(text.into()),
            ..Self::default()
        }
    }

    /// Extrae el texto como lo hacía `ExtractText` en Go: conversación, texto
    /// extendido y después captions de imagen, vídeo y documento.
    pub fn extract_text(&self) -> String {
        if let Some(txt) = &self.conversation {
            if !txt.is_empty() {
                return txt.clone();
            }
        }
        if let Some(ext) = &self.extended_text {
            if let Some(txt) = &ext.text {
                if !txt.is_empty() {
                    return txt.clone();
                }
            }
        }
        for media in [&self.image, &self.video, &self.document] {
            if let Some(caption) = media.as_ref().and_then(|m| m.caption.as_ref()) {
                if !caption.is_empty() {
                    return caption.clone();
                }
            }
        }
        String::new()
    }

    /// Contexto del mensaje con la misma prioridad que `contextInfoOf` en Go.
    pub fn context_info(&self) -> Option<&ContextInfo> {
        if let Some(ext) = &self.extended_text {
            if let Some(info) = &ext.context_info {
                return Some(info);
            }
        }
        for media in [
            &self.image,
            &self.video,
            &self.document,
            &self.audio,
            &self.sticker,
        ] {
            if let Some(info) = media.as_ref().and_then(|m| m.context_info.as_ref()) {
                return Some(info);
            }
        }
        None
    }
}

/// Metadatos de un mensaje recibido.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageInfo {
    /// Chat donde llegó.
    pub chat: Jid,
    /// Quien lo envió.
    pub sender: Jid,
    /// Nombre visible del remitente.
    pub push_name: String,
    /// ID del mensaje.
    pub id: String,
    /// `true` si lo envió la propia cuenta.
    pub is_from_me: bool,
    /// JID alternativo del remitente (@lid o número).
    pub sender_alt: Jid,
    /// `true` si el chat es un grupo.
    pub is_group: bool,
    /// Marca temporal (epoch ms, 0 = desconocida).
    pub timestamp_ms: i64,
}

/// Mensaje recibido con sus metadatos.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceivedMessage {
    /// Metadatos.
    pub info: MessageInfo,
    /// Contenido.
    pub message: Message,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_text_tabla() {
        let casos: Vec<(Message, &str)> = vec![
            (Message::text(",dado"), ",dado"),
            (
                Message {
                    extended_text: Some(ExtendedTextMessage {
                        text: Some("!moneda".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                "!moneda",
            ),
            (
                Message {
                    image: Some(MediaMessage {
                        caption: Some("/ping".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                "/ping",
            ),
            (
                Message {
                    video: Some(MediaMessage {
                        caption: Some(",ayuda".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                ",ayuda",
            ),
            (
                Message {
                    document: Some(MediaMessage {
                        caption: Some(",lista".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                ",lista",
            ),
            (
                Message {
                    image: Some(MediaMessage::default()),
                    ..Default::default()
                },
                "",
            ),
        ];
        for (msg, want) in casos {
            assert_eq!(msg.extract_text(), want);
        }
        assert_eq!(Message::default().extract_text(), "");
    }

    #[test]
    fn text_message_helper() {
        let msg = Message::text("hola");
        assert_eq!(msg.conversation.as_deref(), Some("hola"));
        assert!(format!("{msg:?}").contains("hola"));
    }

    #[test]
    fn menciones_se_filtran() {
        let info = ContextInfo {
            mentioned_jid: vec!["58412345678@s.whatsapp.net".into(), "malo".into()],
            ..Default::default()
        };
        let jids = info.mentioned_jids();
        assert_eq!(jids.len(), 1);
        assert_eq!(jids[0].user, "58412345678");
    }
}
