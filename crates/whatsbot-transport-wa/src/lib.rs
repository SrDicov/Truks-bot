//! Transporte real de WhatsApp Web sobre `wa-rs`.
//!
//! Es el adaptador que cierra el límite documentado del port: implementa
//! [`whatsbot_core::transport::Transport`] sobre un [`wa_rs::Client`] ya
//! conectado. Las llamadas de `wa-rs` son async y el contrato del núcleo es
//! síncrono, así que el adaptador guarda un [`tokio::runtime::Handle`] y hace
//! `block_on` desde los hilos de trabajo del bot (nunca desde dentro del
//! runtime).
//!
//! Límite conocido: `download_media` necesita el protobuf crudo del mensaje
//! entrante; el modelo del núcleo no lo conserva todavía. Se documenta aquí y
//! devuelve un error explícito en lugar de fingir una descarga.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use wa_rs::Jid as WaJid;
use wa_rs::wa_rs_proto::whatsapp as wa;
use whatsbot_core::message::{
    ContextInfo, MediaMessage, Message, MessageInfo, PinMessage, PinType, ReactionMessage,
    ReceivedMessage, RevokeMessage,
};
use whatsbot_core::transport::{GroupInfo, GroupParticipant, Transport};
use whatsbot_core::{CoreError, Jid, Result};

/// Transporte de WhatsApp Web sobre `wa-rs`.
pub struct WaTransport {
    client: Arc<wa_rs::Client>,
    handle: Handle,
}

impl WaTransport {
    /// Crea el adaptador sobre un cliente conectado y un runtime tokio.
    pub fn new(client: Arc<wa_rs::Client>, handle: Handle) -> Self {
        Self { client, handle }
    }

    fn block<F: Future>(&self, future: F) -> Result<F::Output> {
        Ok(self.handle.block_on(future))
    }

    fn err(err: impl std::fmt::Display) -> CoreError {
        CoreError::Message(err.to_string())
    }
}

/// Registra una línea de diagnóstico si `WA_LOG_MESSAGES=1`.
fn log_env(texto: impl FnOnce() -> String) {
    if std::env::var("WA_LOG_MESSAGES")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        println!("[envío] {}", texto());
    }
}

/// Desenvuelve el envoltorio 134 (audio sticker), que `get_base_message` no trata.
fn sin_envoltura_134(mut msg: &wa::Message) -> &wa::Message {
    while let Some(inner) = msg
        .audio_sticker_message
        .as_ref()
        .and_then(|f| f.message.as_deref())
    {
        msg = inner;
    }
    msg
}

/// Convierte un mensaje entrante de `wa-rs` al modelo del núcleo.
pub fn from_wa_message(
    msg: &wa::Message,
    info: &wa_rs_core::types::message::MessageInfo,
) -> ReceivedMessage {
    use wa_rs_core::proto_helpers::MessageExt;

    let base = sin_envoltura_134(msg).get_base_message();
    let mut message = Message::default();

    if let Some(text) = &base.conversation {
        message.conversation = Some(text.clone());
    }
    if let Some(ext) = &base.extended_text_message {
        message.extended_text = Some(whatsbot_core::message::ExtendedTextMessage {
            text: ext.text.clone(),
            context_info: ext.context_info.as_ref().map(|ci| ContextInfo {
                stanza_id: ci.stanza_id.clone().unwrap_or_default(),
                participant: ci.participant.clone().unwrap_or_default(),
                mentioned_jid: ci.mentioned_jid.clone(),
                quoted_message: ci
                    .quoted_message
                    .as_ref()
                    .map(|quoted| Box::new(from_wa_content(quoted))),
            }),
        });
    }
    if let Some(image) = &base.image_message {
        message.image = Some(media(
            image.mimetype.clone(),
            image.caption.clone(),
            image.file_length,
            None,
            None,
        ));
    }
    if let Some(video) = &base.video_message {
        message.video = Some(media(
            video.mimetype.clone(),
            video.caption.clone(),
            video.file_length,
            video.gif_playback,
            None,
        ));
    }
    if let Some(audio) = &base.audio_message {
        let mut m = media(audio.mimetype.clone(), None, audio.file_length, None, None);
        m.is_ptt = audio.ptt.unwrap_or(false);
        m.seconds = audio.seconds.unwrap_or(0);
        m.media_key = audio.media_key.clone().unwrap_or_default();
        m.direct_path = audio.direct_path.clone().unwrap_or_default();
        m.file_sha256 = audio.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = audio.file_enc_sha256.clone().unwrap_or_default();
        m.waveform = audio.waveform.clone().unwrap_or_default();
        m.streaming_sidecar = audio.streaming_sidecar.clone().unwrap_or_default();
        m.view_once = audio.view_once.unwrap_or(false);
        message.audio = Some(m);
    }
    if let Some(document) = &base.document_message {
        message.document = Some(media(
            document.mimetype.clone(),
            document.caption.clone(),
            document.file_length,
            None,
            document.file_name.clone(),
        ));
    }
    if let Some(sticker) = &base.sticker_message {
        let mut m = media(
            sticker.mimetype.clone(),
            None,
            sticker.file_length,
            None,
            None,
        );
        m.is_animated = sticker.is_animated.unwrap_or(false);
        m.width = sticker.width.unwrap_or(0);
        m.height = sticker.height.unwrap_or(0);
        m.media_key = sticker.media_key.clone().unwrap_or_default();
        m.direct_path = sticker.direct_path.clone().unwrap_or_default();
        m.file_sha256 = sticker.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = sticker.file_enc_sha256.clone().unwrap_or_default();
        m.is_lottie = sticker.is_lottie.unwrap_or(false);
        m.is_avatar = sticker.is_avatar.unwrap_or(false);
        m.is_ai = sticker.is_ai_sticker.unwrap_or(false);
        m.accessibility_label = sticker.accessibility_label.clone().unwrap_or_default();
        if let Some(nested) = &sticker.audio_message {
            let mut audio = media(
                nested.mimetype.clone(),
                None,
                nested.file_length,
                None,
                None,
            );
            audio.is_ptt = nested.ptt.unwrap_or(false);
            audio.seconds = nested.seconds.unwrap_or(0);
            m.nested_audio = Some(Box::new(audio));
        }
        message.sticker = Some(m);
    }
    if let Some(reaction) = &base.reaction_message {
        let key = reaction.key.clone().unwrap_or_default();
        message.reaction = Some(ReactionMessage {
            text: reaction.text.clone().unwrap_or_default(),
            target_id: key.id.clone().unwrap_or_default(),
            participant: key.participant.clone().unwrap_or_default(),
            remote_jid: key.remote_jid.clone().unwrap_or_default(),
            from_me: key.from_me.unwrap_or(false),
        });
    }
    if let Some(contact) = &base.contact_message {
        message.contact = Some(whatsbot_core::message::ContactMessage {
            vcard: contact.vcard.clone().unwrap_or_default(),
        });
    }
    if let Some(arr) = &base.contacts_array_message {
        message.contacts_array = arr
            .contacts
            .iter()
            .map(|c| whatsbot_core::message::ContactMessage {
                vcard: c.vcard.clone().unwrap_or_default(),
            })
            .collect();
    }
    if let Some(location) = &base.location_message {
        message.location = true;
        message.location_data = Some(whatsbot_core::message::LocationData {
            latitude: location.degrees_latitude.unwrap_or(0.0),
            longitude: location.degrees_longitude.unwrap_or(0.0),
            name: location.name.clone().unwrap_or_default(),
            address: location.address.clone().unwrap_or_default(),
            url: location.url.clone().unwrap_or_default(),
            is_live: location.is_live.unwrap_or(false),
            accuracy_m: location.accuracy_in_meters.unwrap_or(0),
            sequence: 0,
            // La compartición final de una ubicación en vivo llega así.
            is_final: location.is_live.unwrap_or(false),
        });
    }
    if let Some(live) = &base.live_location_message {
        message.live_location = true;
        let lat = live.degrees_latitude.unwrap_or(0.0);
        let lng = live.degrees_longitude.unwrap_or(0.0);
        message.location_data = Some(whatsbot_core::message::LocationData {
            latitude: lat,
            longitude: lng,
            is_live: true,
            accuracy_m: live.accuracy_in_meters.unwrap_or(0),
            sequence: live.sequence_number.unwrap_or(0),
            // Sin coordenadas = fin de la compartición.
            is_final: lat == 0.0 && lng == 0.0,
            ..Default::default()
        });
    }
    if let Some(pin) = &base.pin_in_chat_message {
        let key = pin.key.clone().unwrap_or_default();
        message.pin = Some(PinMessage {
            remote_jid: key.remote_jid.clone().unwrap_or_default(),
            id: key.id.clone().unwrap_or_default(),
            participant: key.participant.clone().unwrap_or_default(),
            from_me: key.from_me.unwrap_or(false),
            pin_type: match pin.r#type {
                Some(t) if t == wa::message::pin_in_chat_message::Type::UnpinForAll as i32 => {
                    PinType::UnpinForAll
                }
                _ => PinType::PinForAll,
            },
            sender_timestamp_ms: pin.sender_timestamp_ms.unwrap_or(0),
            duration_secs: msg
                .message_context_info
                .as_ref()
                .and_then(|i| i.message_add_on_duration_in_secs)
                .unwrap_or(0),
        });
    }
    if let Some(protocol) = &base.protocol_message {
        if protocol.r#type == Some(wa::message::protocol_message::Type::Revoke as i32) {
            if let Some(key) = &protocol.key {
                message.revoke = Some(RevokeMessage {
                    remote_jid: key.remote_jid.clone().unwrap_or_default(),
                    id: key.id.clone().unwrap_or_default(),
                    participant: key.participant.clone(),
                    from_me: key.from_me.unwrap_or(false),
                });
            }
        }
    }

    ReceivedMessage {
        info: MessageInfo {
            chat: from_wa_jid(&info.source.chat),
            sender: from_wa_jid(&info.source.sender),
            sender_alt: info
                .source
                .sender_alt
                .as_ref()
                .map(from_wa_jid)
                .unwrap_or_default(),
            push_name: info.push_name.clone(),
            id: info.id.clone(),
            is_from_me: info.source.is_from_me,
            is_group: info.source.is_group,
            timestamp_ms: info.timestamp.timestamp_millis(),
        },
        message: Message {
            raw: whatsbot_core::message::RawPayload(Some(Arc::new(msg.clone()))),
            ..message
        },
    }
}

/// Construye el mensaje de sticker con audio (envoltura 134 opcional).
pub fn build_audio_sticker_message(
    webp: &wa_rs::upload::UploadResponse,
    ogg: &wa_rs::upload::UploadResponse,
    seconds: u32,
    animated: bool,
    ptt: bool,
    wrap: bool,
) -> wa::Message {
    let audio = wa::message::AudioMessage {
        url: Some(ogg.url.clone()),
        mimetype: Some("audio/ogg; codecs=opus".into()),
        file_sha256: Some(ogg.file_sha256.clone()),
        file_length: Some(ogg.file_length),
        seconds: Some(seconds.max(1)),
        ptt: Some(ptt),
        media_key: Some(ogg.media_key.clone()),
        file_enc_sha256: Some(ogg.file_enc_sha256.clone()),
        direct_path: Some(ogg.direct_path.clone()),
        ..Default::default()
    };
    let sticker = wa::message::StickerMessage {
        url: Some(webp.url.clone()),
        mimetype: Some("image/webp".into()),
        file_sha256: Some(webp.file_sha256.clone()),
        file_enc_sha256: Some(webp.file_enc_sha256.clone()),
        media_key: Some(webp.media_key.clone()),
        height: Some(512),
        width: Some(512),
        direct_path: Some(webp.direct_path.clone()),
        file_length: Some(webp.file_length),
        is_animated: Some(animated),
        audio_message: Some(Box::new(audio)),
        ..Default::default()
    };
    let inner = wa::Message {
        sticker_message: Some(Box::new(sticker)),
        ..Default::default()
    };
    if wrap {
        wa::Message {
            audio_sticker_message: Some(Box::new(wa::message::FutureProofMessage {
                message: Some(Box::new(inner)),
            })),
            ..Default::default()
        }
    } else {
        inner
    }
}

/// Sub-mensaje descargable (imagen, vídeo, audio, documento o sticker).
fn downloadable(msg: &wa::Message) -> Option<&dyn wa_rs::download::Downloadable> {
    use wa_rs_core::proto_helpers::MessageExt;
    let base = sin_envoltura_134(msg).get_base_message();
    if let Some(media) = &base.image_message {
        return Some(&**media);
    }
    if let Some(media) = &base.video_message {
        return Some(&**media);
    }
    if let Some(media) = &base.audio_message {
        return Some(&**media);
    }
    if let Some(media) = &base.document_message {
        return Some(&**media);
    }
    if let Some(media) = &base.sticker_message {
        return Some(&**media);
    }
    None
}

fn media(
    mimetype: Option<String>,
    caption: Option<String>,
    file_length: Option<u64>,
    is_gif: Option<bool>,
    filename: Option<String>,
) -> MediaMessage {
    MediaMessage {
        mimetype,
        caption,
        file_length,
        is_gif: is_gif.unwrap_or(false),
        filename,
        ..Default::default()
    }
}

fn from_wa_content(msg: &wa::Message) -> Message {
    let info = wa_rs_core::types::message::MessageInfo {
        ..Default::default()
    };
    let recibido = from_wa_message(msg, &info);
    recibido.message
}

/// Convierte un JID del núcleo al de `wa-rs`.
pub fn to_wa_jid(jid: &Jid) -> Result<WaJid> {
    let raw = if jid.device != 0 {
        format!("{}:{}@{}", jid.user, jid.device, jid.server)
    } else {
        format!("{}@{}", jid.user, jid.server)
    };
    raw.parse()
        .map_err(|err| CoreError::Message(format!("JID inválido {raw}: {err}")))
}

/// Convierte un JID de `wa-rs` al del núcleo.
pub fn from_wa_jid(jid: &WaJid) -> Jid {
    Jid::parse(&jid.to_string()).unwrap_or_default()
}

fn context_info(info: &ContextInfo) -> wa::ContextInfo {
    wa::ContextInfo {
        stanza_id: (!info.stanza_id.is_empty()).then(|| info.stanza_id.clone()),
        participant: (!info.participant.is_empty()).then(|| info.participant.clone()),
        mentioned_jid: info.mentioned_jid.clone(),
        ..Default::default()
    }
}

fn text_message(msg: &Message) -> Option<wa::Message> {
    if let Some(text) = &msg.conversation {
        return Some(wa::Message {
            conversation: Some(text.clone()),
            ..Default::default()
        });
    }
    let ext = msg.extended_text.as_ref()?;
    Some(wa::Message {
        extended_text_message: Some(Box::new(wa::message::ExtendedTextMessage {
            text: ext.text.clone(),
            context_info: ext
                .context_info
                .as_ref()
                .map(|ci| Box::new(context_info(ci))),
            ..Default::default()
        })),
        ..Default::default()
    })
}

fn reaction_message(reaction: &ReactionMessage) -> wa::Message {
    wa::Message {
        reaction_message: Some(wa::message::ReactionMessage {
            key: Some(wa::MessageKey {
                remote_jid: (!reaction.remote_jid.is_empty()).then(|| reaction.remote_jid.clone()),
                id: (!reaction.target_id.is_empty()).then(|| reaction.target_id.clone()),
                from_me: Some(reaction.from_me),
                participant: (!reaction.participant.is_empty())
                    .then(|| reaction.participant.clone()),
            }),
            text: Some(reaction.text.clone()),
            sender_timestamp_ms: Some(now_millis()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn revoke_message(revoke: &RevokeMessage) -> wa::Message {
    wa::Message {
        protocol_message: Some(Box::new(wa::message::ProtocolMessage {
            key: Some(wa::MessageKey {
                remote_jid: Some(revoke.remote_jid.clone()),
                id: Some(revoke.id.clone()),
                from_me: Some(revoke.from_me),
                participant: revoke.participant.clone(),
            }),
            r#type: Some(wa::message::protocol_message::Type::Revoke as i32),
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn pin_message(pin: &PinMessage) -> wa::Message {
    let pin_type = match pin.pin_type {
        PinType::PinForAll => wa::message::pin_in_chat_message::Type::PinForAll,
        PinType::UnpinForAll => wa::message::pin_in_chat_message::Type::UnpinForAll,
    };
    wa::Message {
        pin_in_chat_message: Some(wa::message::PinInChatMessage {
            key: Some(wa::MessageKey {
                remote_jid: Some(pin.remote_jid.clone()),
                id: Some(pin.id.clone()),
                from_me: Some(pin.from_me),
                participant: (!pin.participant.is_empty()).then(|| pin.participant.clone()),
            }),
            r#type: Some(pin_type as i32),
            sender_timestamp_ms: Some(pin.sender_timestamp_ms),
        }),
        message_context_info: Some(wa::MessageContextInfo {
            message_add_on_duration_in_secs: Some(pin.duration_secs),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Transport for WaTransport {
    fn send_message(&self, chat: &Jid, msg: &Message) -> Result<String> {
        log_env(|| format!("texto a {chat}: {:?}", msg.extract_text()));
        let to = to_wa_jid(chat)?;
        if let Some(pin) = &msg.pin {
            let wa_msg = pin_message(pin);
            return self
                .block(self.client.send_message(to, wa_msg))?
                .map_err(Self::err);
        }
        if let Some(revoke) = &msg.revoke {
            let wa_msg = revoke_message(revoke);
            return self
                .block(self.client.send_message(to, wa_msg))?
                .map_err(Self::err);
        }
        if let Some(reaction) = &msg.reaction {
            let wa_msg = reaction_message(reaction);
            return self
                .block(self.client.send_message(to, wa_msg))?
                .map_err(Self::err);
        }
        let wa_msg = text_message(msg)
            .ok_or_else(|| CoreError::Message("mensaje sin contenido de texto".into()))?;
        self.block(self.client.send_message(to, wa_msg))?
            .map_err(Self::err)
    }

    fn edit_message(&self, chat: &Jid, message_id: &str, text: &str) -> Result<()> {
        let to = to_wa_jid(chat)?;
        let content = wa::Message {
            conversation: Some(text.to_string()),
            ..Default::default()
        };
        self.block(
            self.client
                .edit_message(to, message_id.to_string(), content),
        )?
        .map(|_| ())
        .map_err(Self::err)
    }

    fn send_image(&self, chat: &Jid, data: &[u8], caption: &str, mentions: &[Jid]) -> Result<()> {
        log_env(|| format!("imagen a {chat} ({} B): {caption:?}", data.len()));
        let to = to_wa_jid(chat)?;
        let data = data.to_vec();
        let caption = caption.to_string();
        let mentions: Vec<String> = mentions.iter().map(ToString::to_string).collect();
        self.block(async {
            let upload = self
                .client
                .upload(data, wa_rs_core::download::MediaType::Image)
                .await
                .map_err(Self::err)?;
            let msg = wa::Message {
                image_message: Some(Box::new(wa::message::ImageMessage {
                    mimetype: Some("image/jpeg".into()),
                    caption: (!caption.is_empty()).then(|| caption.clone()),
                    url: Some(upload.url),
                    direct_path: Some(upload.direct_path),
                    media_key: Some(upload.media_key),
                    file_enc_sha256: Some(upload.file_enc_sha256),
                    file_sha256: Some(upload.file_sha256),
                    file_length: Some(upload.file_length),
                    context_info: (!mentions.is_empty()).then(|| {
                        Box::new(wa::ContextInfo {
                            mentioned_jid: mentions.clone(),
                            ..Default::default()
                        })
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            };
            self.client
                .send_message(to, msg)
                .await
                .map(|_| ())
                .map_err(Self::err)
        })?
    }

    fn send_audio(
        &self,
        chat: &Jid,
        data: &[u8],
        mimetype: &str,
        ptt: bool,
        seconds: u32,
    ) -> Result<()> {
        log_env(|| {
            format!(
                "audio a {chat} ({} B, {seconds}s, ptt={ptt}, {mimetype})",
                data.len()
            )
        });
        let to = to_wa_jid(chat)?;
        let data = data.to_vec();
        let mimetype = mimetype.to_string();
        self.block(async {
            let upload = self
                .client
                .upload(data, wa_rs_core::download::MediaType::Audio)
                .await
                .map_err(Self::err)?;
            let msg = wa::Message {
                audio_message: Some(Box::new(wa::message::AudioMessage {
                    mimetype: Some(mimetype),
                    ptt: Some(ptt),
                    seconds: Some(seconds),
                    url: Some(upload.url),
                    direct_path: Some(upload.direct_path),
                    media_key: Some(upload.media_key),
                    file_enc_sha256: Some(upload.file_enc_sha256),
                    file_sha256: Some(upload.file_sha256),
                    file_length: Some(upload.file_length),
                    ..Default::default()
                })),
                ..Default::default()
            };
            self.client
                .send_message(to, msg)
                .await
                .map(|_| ())
                .map_err(Self::err)
        })?
    }

    fn send_video(
        &self,
        chat: &Jid,
        data: &[u8],
        caption: &str,
        gif: bool,
        meta: &whatsbot_core::message::VideoMeta,
        mentions: &[Jid],
    ) -> Result<()> {
        let to = to_wa_jid(chat)?;
        let data = data.to_vec();
        let caption = caption.to_string();
        self.block(async {
            let upload = self
                .client
                .upload(data, wa_rs_core::download::MediaType::Video)
                .await
                .map_err(Self::err)?;
            let msg = wa::Message {
                video_message: Some(Box::new(wa::message::VideoMessage {
                    mimetype: Some("video/mp4".into()),
                    caption: (!caption.is_empty()).then(|| caption.clone()),
                    gif_playback: Some(gif),
                    jpeg_thumbnail: (!meta.jpeg_thumbnail.is_empty())
                        .then(|| meta.jpeg_thumbnail.clone()),
                    width: Some(meta.width),
                    height: Some(meta.height),
                    seconds: Some(meta.seconds),
                    context_info: (!mentions.is_empty()).then(|| {
                        Box::new(wa::ContextInfo {
                            mentioned_jid: mentions.iter().map(ToString::to_string).collect(),
                            ..Default::default()
                        })
                    }),
                    url: Some(upload.url),
                    direct_path: Some(upload.direct_path),
                    media_key: Some(upload.media_key),
                    file_enc_sha256: Some(upload.file_enc_sha256),
                    file_sha256: Some(upload.file_sha256),
                    file_length: Some(upload.file_length),
                    ..Default::default()
                })),
                ..Default::default()
            };
            self.client
                .send_message(to, msg)
                .await
                .map(|_| ())
                .map_err(Self::err)
        })?
    }

    fn send_document(&self, chat: &Jid, filename: &str, data: &[u8]) -> Result<()> {
        let to = to_wa_jid(chat)?;
        let data = data.to_vec();
        let filename = filename.to_string();
        self.block(async {
            let upload = self
                .client
                .upload(data, wa_rs_core::download::MediaType::Document)
                .await
                .map_err(Self::err)?;
            let msg = wa::Message {
                document_message: Some(Box::new(wa::message::DocumentMessage {
                    mimetype: Some("application/octet-stream".into()),
                    file_name: Some(filename),
                    url: Some(upload.url),
                    direct_path: Some(upload.direct_path),
                    media_key: Some(upload.media_key),
                    file_enc_sha256: Some(upload.file_enc_sha256),
                    file_sha256: Some(upload.file_sha256),
                    file_length: Some(upload.file_length),
                    ..Default::default()
                })),
                ..Default::default()
            };
            self.client
                .send_message(to, msg)
                .await
                .map(|_| ())
                .map_err(Self::err)
        })?
    }

    fn react(&self, chat: &Jid, message_id: &str, sender: &Jid, emoji: &str) -> Result<()> {
        log_env(|| format!("reacción {emoji} a {chat}"));
        let reaction = ReactionMessage {
            text: emoji.to_string(),
            target_id: message_id.to_string(),
            participant: sender.to_string(),
            remote_jid: chat.to_string(),
            from_me: false,
        };
        self.send_message(
            chat,
            &Message {
                reaction: Some(reaction),
                ..Default::default()
            },
        )
        .map(|_| ())
    }

    fn download_media(&self, msg: &Message) -> Result<Vec<u8>> {
        let raw = msg
            .raw
            .0
            .as_ref()
            .ok_or_else(|| CoreError::Message("mensaje sin carga del transporte".into()))?;
        let wa_msg = raw
            .downcast_ref::<wa::Message>()
            .ok_or_else(|| CoreError::Message("carga del transporte inesperada".into()))?;
        let downloadable = downloadable(wa_msg)
            .ok_or_else(|| CoreError::Message("el mensaje no tiene multimedia".into()))?;
        self.block(self.client.download(downloadable))?
            .map_err(Self::err)
    }

    fn ping(&self) -> Result<Duration> {
        let start = Instant::now();
        let phone = self
            .block(async { self.client.get_pn().await })?
            .ok_or_else(|| CoreError::Message("sin sesión de WhatsApp para medir latencia".into()))?
            .user
            .clone();
        self.block(self.client.contacts().get_info(&[&phone]))?
            .map_err(Self::err)?;
        Ok(start.elapsed())
    }

    fn profile_picture(&self, jid: &Jid) -> Result<Option<Vec<u8>>> {
        let jid = to_wa_jid(jid)?;
        let picture = self
            .block(self.client.contacts().get_profile_picture(&jid, false))?
            .map_err(Self::err)?;
        if picture.is_none() {
            return Ok(None);
        }
        Err(CoreError::Message(
            "foto de perfil localizada pero la descarga de su URL aún no está integrada".into(),
        ))
    }

    fn group_info(&self, chat: &Jid) -> Result<GroupInfo> {
        let jid = to_wa_jid(chat)?;
        let meta = self
            .block(self.client.groups().get_metadata(&jid))?
            .map_err(Self::err)?;
        Ok(GroupInfo {
            jid: from_wa_jid(&meta.id),
            name: meta.subject,
            participants: meta
                .participants
                .into_iter()
                .map(|p| GroupParticipant {
                    jid: from_wa_jid(&p.jid),
                    phone_number: p.phone_number.as_ref().map(from_wa_jid).unwrap_or_default(),
                    is_admin: p.is_admin,
                    ..Default::default()
                })
                .collect(),
        })
    }

    fn joined_groups(&self) -> Result<Vec<GroupInfo>> {
        let groups = self
            .block(self.client.groups().get_participating())?
            .map_err(Self::err)?;
        let mut out: Vec<GroupInfo> = groups
            .into_values()
            .map(|meta| GroupInfo {
                jid: from_wa_jid(&meta.id),
                name: meta.subject,
                participants: meta
                    .participants
                    .into_iter()
                    .map(|p| GroupParticipant {
                        jid: from_wa_jid(&p.jid),
                        phone_number: p.phone_number.as_ref().map(from_wa_jid).unwrap_or_default(),
                        is_admin: p.is_admin,
                        ..Default::default()
                    })
                    .collect(),
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn self_jid(&self) -> Option<Jid> {
        self.block(async { self.client.get_pn().await })
            .ok()
            .flatten()
            .as_ref()
            .map(from_wa_jid)
    }

    fn set_group_announce(&self, _chat: &Jid, _announce: bool) -> Result<()> {
        Err(CoreError::Message(
            "wa-rs 0.2 no expone el ajuste announce del grupo".into(),
        ))
    }

    fn update_group_participants(&self, chat: &Jid, participant: &Jid, add: bool) -> Result<()> {
        let chat = to_wa_jid(chat)?;
        let participant = to_wa_jid(participant)?;
        if add {
            self.block(self.client.groups().add_participants(&chat, &[participant]))?
                .map_err(Self::err)?;
        } else {
            self.block(
                self.client
                    .groups()
                    .remove_participants(&chat, &[participant]),
            )?
            .map_err(Self::err)?;
        }
        Ok(())
    }

    fn send_sticker(&self, chat: &Jid, webp: &[u8], animated: bool) -> Result<()> {
        let to = to_wa_jid(chat)?;
        let webp = webp.to_vec();
        self.block(async {
            let upload = self
                .client
                .upload(webp, wa_rs_core::download::MediaType::Image)
                .await
                .map_err(Self::err)?;
            let msg = wa::Message {
                sticker_message: Some(Box::new(wa::message::StickerMessage {
                    url: Some(upload.url),
                    direct_path: Some(upload.direct_path),
                    media_key: Some(upload.media_key),
                    file_enc_sha256: Some(upload.file_enc_sha256),
                    file_sha256: Some(upload.file_sha256),
                    file_length: Some(upload.file_length),
                    mimetype: Some("image/webp".into()),
                    width: Some(512),
                    height: Some(512),
                    is_animated: Some(animated),
                    ..Default::default()
                })),
                ..Default::default()
            };
            self.client
                .send_message(to, msg)
                .await
                .map(|_| ())
                .map_err(Self::err)
        })?
    }

    fn send_audio_sticker(
        &self,
        chat: &Jid,
        webp: &[u8],
        ogg: &[u8],
        seconds: u32,
        animated: bool,
        ptt: bool,
        wrap: bool,
    ) -> Result<()> {
        log_env(|| {
            format!(
                "audio-sticker a {chat} (webp {} B, ogg {} B, {seconds}s, wrap={wrap})",
                webp.len(),
                ogg.len()
            )
        });
        let to = to_wa_jid(chat)?;
        let webp = webp.to_vec();
        let ogg = ogg.to_vec();
        self.block(async {
            let webp_up = self
                .client
                .upload(webp, wa_rs_core::download::MediaType::Image)
                .await
                .map_err(Self::err)?;
            let ogg_up = self
                .client
                .upload(ogg, wa_rs_core::download::MediaType::Audio)
                .await
                .map_err(Self::err)?;
            let msg = build_audio_sticker_message(&webp_up, &ogg_up, seconds, animated, ptt, wrap);
            self.client
                .send_message(to, msg)
                .await
                .map(|_| ())
                .map_err(Self::err)
        })?
    }

    fn is_on_whatsapp(&self, number: &str) -> Result<Option<Jid>> {
        let phone = format!("+{number}");
        let results = self
            .block(self.client.contacts().is_on_whatsapp(&[phone.as_str()]))?
            .map_err(Self::err)?;
        Ok(results
            .into_iter()
            .next()
            .filter(|r| r.is_registered)
            .map(|r| from_wa_jid(&r.jid)))
    }

    fn get_group_invite_link(&self, chat: &Jid) -> Result<String> {
        let chat = to_wa_jid(chat)?;
        self.block(self.client.groups().get_invite_link(&chat, false))?
            .map_err(Self::err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jid_redondea_con_wa() {
        let jid = Jid::parse("120363000000000000@g.us").unwrap();
        let wa = to_wa_jid(&jid).unwrap();
        assert_eq!(from_wa_jid(&wa), jid);
    }

    #[test]
    fn convierte_mensaje_entrante() {
        let info = wa_rs_core::types::message::MessageInfo {
            source: wa_rs_core::types::message::MessageSource {
                chat: "1205@g.us".parse().unwrap(),
                sender: "58412345678@s.whatsapp.net".parse().unwrap(),
                is_group: true,
                ..Default::default()
            },
            id: "ABC".into(),
            push_name: "Luis".into(),
            ..Default::default()
        };

        let msg = wa::Message {
            conversation: Some("hola".into()),
            ..Default::default()
        };
        let recibido = from_wa_message(&msg, &info);
        assert_eq!(recibido.message.extract_text(), "hola");
        assert_eq!(recibido.info.chat.to_string(), "1205@g.us");
        assert_eq!(
            recibido.info.sender.to_string(),
            "58412345678@s.whatsapp.net"
        );
        assert!(recibido.info.is_group);
        assert_eq!(recibido.info.push_name, "Luis");

        let msg = wa::Message {
            image_message: Some(Box::new(wa::message::ImageMessage {
                caption: Some("foto".into()),
                mimetype: Some("image/png".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let recibido = from_wa_message(&msg, &info);
        assert_eq!(recibido.message.extract_text(), "foto");
        assert_eq!(
            recibido.message.image.unwrap().mimetype.as_deref(),
            Some("image/png")
        );
    }

    #[test]
    fn construye_sticker_de_audio() {
        let webp = wa_rs::upload::UploadResponse {
            url: "https://mmg/w".into(),
            direct_path: "/w".into(),
            media_key: vec![1],
            file_enc_sha256: vec![2],
            file_sha256: vec![3],
            file_length: 10,
        };
        let ogg = wa_rs::upload::UploadResponse {
            url: "https://mmg/o".into(),
            direct_path: "/o".into(),
            media_key: vec![4],
            file_enc_sha256: vec![5],
            file_sha256: vec![6],
            file_length: 20,
        };

        let msg = build_audio_sticker_message(&webp, &ogg, 0, true, true, true);
        let wrap = msg.audio_sticker_message.expect("envoltura 134");
        let inner = wrap.message.expect("mensaje interno");
        let sticker = inner.sticker_message.expect("sticker");
        assert_eq!(sticker.width, Some(512));
        assert_eq!(sticker.height, Some(512));
        assert_eq!(sticker.is_animated, Some(true));
        assert_eq!(sticker.url.as_deref(), Some("https://mmg/w"));
        let audio = sticker.audio_message.expect("audio anidado");
        assert_eq!(audio.seconds, Some(1), "segundos mínimos");
        assert_eq!(audio.ptt, Some(true));
        assert_eq!(audio.url.as_deref(), Some("https://mmg/o"));
        assert_eq!(audio.mimetype.as_deref(), Some("audio/ogg; codecs=opus"));

        let directo = build_audio_sticker_message(&webp, &ogg, 2, false, false, false);
        assert!(directo.audio_sticker_message.is_none());
        let sticker = directo.sticker_message.expect("sticker directo");
        assert_eq!(sticker.audio_message.unwrap().seconds, Some(2));
    }

    #[test]
    fn conserva_carga_cruda_para_descargas() {
        let info = wa_rs_core::types::message::MessageInfo::default();
        let msg = wa::Message {
            image_message: Some(Box::new(wa::message::ImageMessage::default())),
            ..Default::default()
        };
        let recibido = from_wa_message(&msg, &info);
        let raw = recibido.message.raw.0.as_ref().expect("carga cruda");
        let original = raw.downcast_ref::<wa::Message>().expect("tipo original");
        assert!(downloadable(original).is_some());
        assert!(downloadable(&wa::Message::default()).is_none());
    }

    #[test]
    fn convierte_todos_los_tipos_de_medio() {
        let info = wa_rs_core::types::message::MessageInfo::default();

        let msg = wa::Message {
            video_message: Some(Box::new(wa::message::VideoMessage {
                caption: Some("clip".into()),
                gif_playback: Some(true),
                file_length: Some(123),
                ..Default::default()
            })),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let video = r.message.video.unwrap();
        assert!(video.is_gif);
        assert_eq!(video.caption.as_deref(), Some("clip"));
        assert_eq!(video.file_length, Some(123));

        let msg = wa::Message {
            audio_message: Some(Box::new(wa::message::AudioMessage {
                ptt: Some(true),
                seconds: Some(9),
                ..Default::default()
            })),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let audio = r.message.audio.unwrap();
        assert!(audio.is_ptt);
        assert_eq!(audio.seconds, 9);

        let msg = wa::Message {
            document_message: Some(Box::new(wa::message::DocumentMessage {
                file_name: Some("doc.pdf".into()),
                caption: Some("pdf".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let doc = r.message.document.unwrap();
        assert_eq!(doc.filename.as_deref(), Some("doc.pdf"));
        assert_eq!(doc.caption.as_deref(), Some("pdf"));

        let msg = wa::Message {
            sticker_message: Some(Box::new(wa::message::StickerMessage {
                is_animated: Some(true),
                width: Some(512),
                height: Some(512),
                audio_message: Some(Box::new(wa::message::AudioMessage {
                    seconds: Some(4),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let sticker = r.message.sticker.unwrap();
        assert!(sticker.is_animated);
        assert_eq!(sticker.width, 512);
        assert_eq!(sticker.nested_audio.unwrap().seconds, 4);
    }

    #[test]
    fn convierte_reaccion_y_revoked() {
        let info = wa_rs_core::types::message::MessageInfo::default();
        let msg = wa::Message {
            reaction_message: Some(wa::message::ReactionMessage {
                key: Some(wa::MessageKey {
                    id: Some("ID1".into()),
                    participant: Some("1@s.whatsapp.net".into()),
                    remote_jid: Some("2@g.us".into()),
                    from_me: Some(true),
                }),
                text: Some("👍".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let reaccion = r.message.reaction.unwrap();
        assert_eq!(reaccion.text, "👍");
        assert_eq!(reaccion.target_id, "ID1");
        assert!(reaccion.from_me);

        let msg = wa::Message {
            protocol_message: Some(Box::new(wa::message::ProtocolMessage {
                key: Some(wa::MessageKey {
                    remote_jid: Some("2@g.us".into()),
                    id: Some("ID2".into()),
                    from_me: Some(true),
                    ..Default::default()
                }),
                r#type: Some(wa::message::protocol_message::Type::Revoke as i32),
                ..Default::default()
            })),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let revoke = r.message.revoke.unwrap();
        assert_eq!(revoke.id, "ID2");
        assert!(revoke.from_me);
    }

    #[test]
    fn convierte_contacto_ubicacion_y_pin() {
        let info = wa_rs_core::types::message::MessageInfo::default();

        let msg = wa::Message {
            contact_message: Some(Box::new(wa::message::ContactMessage {
                vcard: Some("BEGIN:VCARD".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(
            from_wa_message(&msg, &info).message.contact.unwrap().vcard,
            "BEGIN:VCARD"
        );

        let msg = wa::Message {
            contacts_array_message: Some(Box::new(wa::message::ContactsArrayMessage {
                contacts: vec![wa::message::ContactMessage {
                    vcard: Some("A".into()),
                    ..Default::default()
                }],
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(from_wa_message(&msg, &info).message.contacts_array.len(), 1);

        let msg = wa::Message {
            location_message: Some(Box::new(wa::message::LocationMessage::default())),
            ..Default::default()
        };
        assert!(from_wa_message(&msg, &info).message.location);

        let msg = wa::Message {
            live_location_message: Some(Box::new(wa::message::LiveLocationMessage::default())),
            ..Default::default()
        };
        assert!(from_wa_message(&msg, &info).message.live_location);

        let msg = wa::Message {
            pin_in_chat_message: Some(wa::message::PinInChatMessage {
                key: Some(wa::MessageKey {
                    remote_jid: Some("2@g.us".into()),
                    id: Some("ID9".into()),
                    from_me: Some(true),
                    ..Default::default()
                }),
                r#type: Some(wa::message::pin_in_chat_message::Type::UnpinForAll as i32),
                sender_timestamp_ms: Some(123),
            }),
            message_context_info: Some(wa::MessageContextInfo {
                message_add_on_duration_in_secs: Some(86400),
                ..Default::default()
            }),
            ..Default::default()
        };
        let pin = from_wa_message(&msg, &info).message.pin.unwrap();
        assert_eq!(pin.id, "ID9");
        assert_eq!(pin.pin_type, PinType::UnpinForAll);
        assert_eq!(pin.sender_timestamp_ms, 123);
        assert_eq!(pin.duration_secs, 86400);
        assert!(pin.from_me);
    }

    #[test]
    fn cita_anidada_y_reaccion_sin_clave() {
        let info = wa_rs_core::types::message::MessageInfo::default();
        let msg = wa::Message {
            extended_text_message: Some(Box::new(wa::message::ExtendedTextMessage {
                text: Some("respuesta".into()),
                context_info: Some(Box::new(wa::ContextInfo {
                    stanza_id: Some("Q1".into()),
                    quoted_message: Some(Box::new(wa::Message {
                        conversation: Some("original".into()),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let ci = r.message.extended_text.unwrap().context_info.unwrap();
        assert_eq!(ci.stanza_id, "Q1");
        assert_eq!(
            ci.quoted_message.unwrap().conversation.as_deref(),
            Some("original")
        );

        let msg = wa::Message {
            reaction_message: Some(wa::message::ReactionMessage {
                text: Some("👍".into()),
                key: None,
                ..Default::default()
            }),
            ..Default::default()
        };
        let r = from_wa_message(&msg, &info);
        let reaccion = r.message.reaction.unwrap();
        assert_eq!(reaccion.text, "👍");
        assert!(reaccion.target_id.is_empty());
    }

    #[test]
    fn jid_con_dispositivo_y_descargables() {
        let jid = Jid::parse("58412345678:12@s.whatsapp.net").unwrap();
        let wa = to_wa_jid(&jid).unwrap();
        assert_eq!(wa.to_string(), "58412345678:12@s.whatsapp.net");

        assert!(
            downloadable(&wa::Message {
                image_message: Some(Box::new(wa::message::ImageMessage::default())),
                ..Default::default()
            })
            .is_some()
        );
        assert!(
            downloadable(&wa::Message {
                video_message: Some(Box::new(wa::message::VideoMessage::default())),
                ..Default::default()
            })
            .is_some()
        );
        assert!(
            downloadable(&wa::Message {
                audio_message: Some(Box::new(wa::message::AudioMessage::default())),
                ..Default::default()
            })
            .is_some()
        );
        assert!(
            downloadable(&wa::Message {
                document_message: Some(Box::new(wa::message::DocumentMessage::default())),
                ..Default::default()
            })
            .is_some()
        );
        assert!(
            downloadable(&wa::Message {
                sticker_message: Some(Box::new(wa::message::StickerMessage::default())),
                ..Default::default()
            })
            .is_some()
        );
        assert!(downloadable(&wa::Message::default()).is_none());
    }

    #[test]
    fn constructores_de_mensajes_y_media() {
        let m = text_message(&Message::text("hola")).unwrap();
        assert_eq!(m.conversation.as_deref(), Some("hola"));

        let citado = Message {
            extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                text: Some("respuesta".into()),
                context_info: Some(ContextInfo {
                    stanza_id: "ABC".into(),
                    participant: "1@s.whatsapp.net".into(),
                    mentioned_jid: vec!["2@s.whatsapp.net".into()],
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let m = text_message(&citado).unwrap();
        let ext = m.extended_text_message.unwrap();
        assert_eq!(ext.text.as_deref(), Some("respuesta"));
        let ci = ext.context_info.unwrap();
        assert_eq!(ci.stanza_id.as_deref(), Some("ABC"));
        assert_eq!(ci.mentioned_jid, vec!["2@s.whatsapp.net".to_string()]);

        let r = reaction_message(&ReactionMessage {
            text: "👍".into(),
            target_id: "ID".into(),
            participant: "1@s.whatsapp.net".into(),
            remote_jid: "2@g.us".into(),
            from_me: true,
        });
        let react = r.reaction_message.unwrap();
        assert_eq!(react.text.as_deref(), Some("👍"));
        let key = react.key.unwrap();
        assert_eq!(key.id.as_deref(), Some("ID"));
        assert_eq!(key.from_me, Some(true));

        let rev = revoke_message(&RevokeMessage {
            remote_jid: "2@g.us".into(),
            id: "ID2".into(),
            participant: Some("1@s.whatsapp.net".into()),
            from_me: true,
        });
        let protocol = rev.protocol_message.unwrap();
        assert_eq!(
            protocol.r#type,
            Some(wa::message::protocol_message::Type::Revoke as i32)
        );
        assert_eq!(protocol.key.unwrap().id.as_deref(), Some("ID2"));

        let m = media(
            Some("image/png".into()),
            Some("cap".into()),
            Some(5),
            Some(true),
            Some("f.png".into()),
        );
        assert_eq!(m.mimetype.as_deref(), Some("image/png"));
        assert_eq!(m.caption.as_deref(), Some("cap"));
        assert_eq!(m.file_length, Some(5));
        assert!(m.is_gif);
        assert_eq!(m.filename.as_deref(), Some("f.png"));

        assert!(to_wa_jid(&Jid::empty()).is_err());
        let vacio: wa_rs::Jid = "".parse().unwrap_or_default();
        assert_eq!(from_wa_jid(&vacio), Jid::empty());
    }

    #[test]
    fn texto_simple_y_citado() {
        let msg = text_message(&Message::text("hola")).unwrap();
        assert_eq!(msg.conversation.as_deref(), Some("hola"));

        let citado = Message {
            extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                text: Some("respuesta".into()),
                context_info: Some(ContextInfo {
                    stanza_id: "ABC".into(),
                    participant: "1@s.whatsapp.net".into(),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let msg = text_message(&citado).unwrap();
        let ext = msg.extended_text_message.unwrap();
        assert_eq!(ext.text.as_deref(), Some("respuesta"));
        assert_eq!(ext.context_info.unwrap().stanza_id.as_deref(), Some("ABC"));
    }

    #[test]
    fn reaccion_y_revoke() {
        let msg = reaction_message(&ReactionMessage {
            text: "👍".into(),
            target_id: "ID1".into(),
            participant: "1@s.whatsapp.net".into(),
            remote_jid: "2@g.us".into(),
            from_me: false,
        });
        let reaction = msg.reaction_message.unwrap();
        assert_eq!(reaction.text.as_deref(), Some("👍"));
        assert_eq!(reaction.key.unwrap().id.as_deref(), Some("ID1"));

        let msg = revoke_message(&RevokeMessage {
            remote_jid: "2@g.us".into(),
            id: "ID2".into(),
            participant: Some("1@s.whatsapp.net".into()),
            from_me: true,
        });
        let protocol = msg.protocol_message.unwrap();
        assert_eq!(
            protocol.r#type,
            Some(wa::message::protocol_message::Type::Revoke as i32)
        );
    }

    #[test]
    fn ubicaciones_se_convierten() {
        let info = wa_rs_core::types::message::MessageInfo::default();
        let msg = wa::Message {
            location_message: Some(Box::new(wa::message::LocationMessage {
                degrees_latitude: Some(10.2),
                degrees_longitude: Some(-68.0),
                name: Some("Casa".into()),
                address: Some("Calle 1".into()),
                url: Some("https://maps/x".into()),
                is_live: Some(false),
                accuracy_in_meters: Some(15),
                ..Default::default()
            })),
            ..Default::default()
        };
        let recibido = from_wa_message(&msg, &info);
        assert!(recibido.message.location);
        let loc = recibido.message.location_data.unwrap();
        assert_eq!((loc.latitude, loc.longitude), (10.2, -68.0));
        assert_eq!(loc.name, "Casa");
        assert_eq!(loc.address, "Calle 1");
        assert!(!loc.is_live);

        // En vivo: actualización intermedia y final (sin coordenadas).
        let live = |lat: f64, lng: f64| wa::Message {
            live_location_message: Some(Box::new(wa::message::LiveLocationMessage {
                degrees_latitude: Some(lat),
                degrees_longitude: Some(lng),
                sequence_number: Some(3),
                accuracy_in_meters: Some(10),
                ..Default::default()
            })),
            ..Default::default()
        };
        let recibido = from_wa_message(&live(10.1, -67.9), &info);
        assert!(recibido.message.live_location);
        let loc = recibido.message.location_data.unwrap();
        assert!(loc.is_live && !loc.is_final);
        assert_eq!(loc.sequence, 3);
        assert_eq!(loc.accuracy_m, 10);

        let recibido = from_wa_message(&live(0.0, 0.0), &info);
        assert!(recibido.message.location_data.unwrap().is_final);
    }

    #[test]
    fn pin_con_duracion() {
        let msg = pin_message(&PinMessage {
            remote_jid: "2@g.us".into(),
            id: "ID3".into(),
            pin_type: PinType::PinForAll,
            duration_secs: 86400,
            ..Default::default()
        });
        assert!(msg.pin_in_chat_message.is_some());
        assert_eq!(
            msg.message_context_info
                .unwrap()
                .message_add_on_duration_in_secs,
            Some(86400)
        );
    }

    #[test]
    fn sticker_con_audio_y_pin_sin_clave() {
        let info = wa_rs_core::types::message::MessageInfo::default();
        let msg = wa::Message {
            sticker_message: Some(Box::new(wa::message::StickerMessage {
                mimetype: Some("image/webp".into()),
                audio_message: Some(Box::new(wa::message::AudioMessage {
                    mimetype: Some("audio/ogg".into()),
                    seconds: Some(3),
                    ptt: Some(true),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        let sticker = from_wa_message(&msg, &info).message.sticker.unwrap();
        let audio = sticker.nested_audio.unwrap();
        assert_eq!(audio.seconds, 3);
        assert!(audio.is_ptt);

        // Pin sin tipo explícito → PinForAll.
        let msg = wa::Message {
            pin_in_chat_message: Some(wa::message::PinInChatMessage::default()),
            ..Default::default()
        };
        let pin = from_wa_message(&msg, &info).message.pin.unwrap();
        assert_eq!(pin.pin_type, PinType::PinForAll);

        // Revoke sin clave: no hay mensaje que revocar.
        let msg = wa::Message {
            protocol_message: Some(Box::new(wa::message::ProtocolMessage {
                r#type: Some(wa::message::protocol_message::Type::Revoke as i32),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert!(from_wa_message(&msg, &info).message.revoke.is_none());

        // Pin de salida para todos y unpin.
        for (tipo, want) in [
            (
                PinType::PinForAll,
                wa::message::pin_in_chat_message::Type::PinForAll,
            ),
            (
                PinType::UnpinForAll,
                wa::message::pin_in_chat_message::Type::UnpinForAll,
            ),
        ] {
            let msg = pin_message(&PinMessage {
                pin_type: tipo,
                ..Default::default()
            });
            assert_eq!(msg.pin_in_chat_message.unwrap().r#type, Some(want as i32));
        }

        // `err` envuelve cualquier Display en CoreError.
        assert!(WaTransport::err("fallo").to_string().contains("fallo"));
    }

    #[test]
    fn transporte_sin_conectar_ejercita_las_operaciones() {
        use std::sync::Arc;
        use wa_rs::bot::Bot;
        use wa_rs::store::SqliteStore;
        use wa_rs_tokio_transport::TokioWebSocketTransportFactory;
        use wa_rs_ureq_http::UreqHttpClient;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sesion.db");
        let (client, handle) = rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                let backend = Arc::new(SqliteStore::new(db.to_str().unwrap()).await.unwrap());
                let bot = Bot::builder()
                    .with_backend(backend)
                    .with_transport_factory(TokioWebSocketTransportFactory::new())
                    .with_http_client(UreqHttpClient::new())
                    .build()
                    .await
                    .unwrap();
                (bot.client(), tokio::runtime::Handle::current())
            })
            .await
            .expect("la construcción del cliente no debe bloquearse")
        });
        let t = WaTransport::new(client, handle);
        let jid = Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let msg = whatsbot_core::Message::text("hola");

        // Sin conexión, todas las operaciones fallan de forma controlada.
        assert!(t.send_message(&jid, &msg).is_err());
        assert!(t.edit_message(&jid, "ID", "x").is_err());
        assert!(t.send_image(&jid, b"png", "cap", &[]).is_err());
        assert!(t.send_audio(&jid, b"ogg", "audio/ogg", true, 1).is_err());
        assert!(
            t.send_video(&jid, b"mp4", "cap", false, &Default::default(), &[])
                .is_err()
        );
        assert!(t.send_document(&jid, "d.pdf", b"pdf").is_err());
        assert!(t.react(&jid, "ID", &jid, "👍").is_err());
        assert!(t.send_sticker(&jid, b"webp", false).is_err());
        assert!(
            t.send_audio_sticker(&jid, b"webp", b"ogg", 1, false, true, true)
                .is_err()
        );
        assert!(
            t.download_media(&whatsbot_core::Message::default())
                .is_err()
        );
        assert!(t.ping().is_err());
        let _ = t.profile_picture(&jid);
        assert!(t.group_info(&jid).is_err());
        let _ = t.joined_groups();
        let _ = t.self_jid();
        assert!(t.set_group_announce(&jid, true).is_err());
        assert!(t.update_group_participants(&jid, &jid, true).is_err());
        assert!(t.is_on_whatsapp("584").is_err());
        assert!(t.get_group_invite_link(&jid).is_err());
    }

    #[test]
    fn audio_sticker_entrante_se_desenvuelve() {
        let info = wa_rs_core::types::message::MessageInfo::default();
        let sticker = wa::message::StickerMessage {
            mimetype: Some("image/webp".into()),
            is_animated: Some(true),
            audio_message: Some(Box::new(wa::message::AudioMessage {
                mimetype: Some("audio/ogg".into()),
                seconds: Some(4),
                ptt: Some(true),
                ..Default::default()
            })),
            ..Default::default()
        };
        let msg = wa::Message {
            audio_sticker_message: Some(Box::new(wa::message::FutureProofMessage {
                message: Some(Box::new(wa::Message {
                    sticker_message: Some(Box::new(sticker)),
                    ..Default::default()
                })),
            })),
            ..Default::default()
        };
        let recibido = from_wa_message(&msg, &info);
        let sticker = recibido.message.sticker.expect("sticker desenvolvuelto");
        assert!(sticker.is_animated);
        let audio = sticker.nested_audio.expect("audio anidado");
        assert_eq!(audio.seconds, 4);
        assert!(audio.is_ptt);
        // La carga cruda conserva el original y sigue siendo descargable.
        assert!(downloadable(&msg).is_some());
    }
}
