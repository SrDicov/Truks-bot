//! `.pf` / `.perfil`: envía la foto de perfil del objetivo resolviendo
//! LID → PN con el store. Réplica de `addons/perfil.go`.

use std::sync::Arc;

use whatsbot_core::{Addon, Context, CoreError, Jid, Result};

type PhotoFn = Arc<dyn Fn(&Jid, bool) -> Result<Vec<u8>> + Send + Sync>;

/// Addon de foto de perfil.
pub struct Perfil {
    photo: PhotoFn,
}

impl Perfil {
    /// Addon con el transporte real.
    pub fn new() -> Self {
        Self {
            photo: Arc::new(|jid, _preview| Err(CoreError::Message(format!("sin foto: {jid}")))),
        }
    }

    /// Addon con obtención de foto inyectada (tests).
    pub fn with_photo(
        photo: impl Fn(&Jid, bool) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            photo: Arc::new(photo),
        }
    }

    /// Addon que usa la foto del transporte dado.
    pub fn from_transport(transport: Arc<dyn whatsbot_core::transport::Transport>) -> Self {
        Self {
            photo: Arc::new(move |jid, _preview| {
                transport
                    .profile_picture(jid)?
                    .ok_or_else(|| CoreError::Message("sin foto".into()))
            }),
        }
    }
}

impl Default for Perfil {
    fn default() -> Self {
        Self::new()
    }
}

/// `usuario@s.whatsapp.net` sin dispositivo.
pub fn pure_jid(raw: &str) -> String {
    let base = raw.split('@').next().unwrap_or(raw);
    let base = base.split(':').next().unwrap_or(base);
    format!("{base}@s.whatsapp.net")
}

/// JID parseado o vacío.
pub fn parse_jid(raw: &str) -> Jid {
    Jid::parse(raw).unwrap_or_default()
}

fn bot_id(ctx: &Context) -> String {
    ctx.transport
        .as_ref()
        .and_then(|t| t.self_jid())
        .map(|jid| jid.to_string())
        .unwrap_or_else(|| ctx.chat_jid().to_string())
}

impl Addon for Perfil {
    fn commands(&self) -> Vec<String> {
        vec!["pf".into(), "perfil".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let Some(message) = &ctx.message else {
            return Ok(());
        };
        let jid = ctx.chat_jid().to_string();
        let _ = ctx.react("⏳");
        let info = ctx.context_info().cloned();
        let is_group = ctx.chat_jid().server == whatsbot_core::jid::GROUP_SERVER;

        let mut target_id = match &info {
            Some(ci) if !ci.mentioned_jid.is_empty() => ci.mentioned_jid[0].clone(),
            Some(ci) if ci.quoted_message.is_some() => {
                if !ci.participant.is_empty() {
                    ci.participant.clone()
                } else if is_group {
                    message.info.sender.to_string()
                } else {
                    jid.clone()
                }
            }
            _ => {
                let sender = message.info.sender.to_string();
                if !sender.is_empty() {
                    sender
                } else if message.info.is_from_me {
                    bot_id(ctx)
                } else {
                    jid.clone()
                }
            }
        };

        // Traductor de @lid a JID si existe en memoria.
        if target_id.contains("@lid") {
            if let Some(store) = &ctx.store {
                if let Some(contact) = store.get(&target_id) {
                    if let Some(pn) = contact.get("pn").and_then(|v| v.as_str()) {
                        if !pn.is_empty() {
                            target_id = if pn.contains('@') {
                                pn.to_string()
                            } else {
                                format!("{pn}@s.whatsapp.net")
                            };
                        }
                    }
                }
            }
        }

        let pure = pure_jid(&target_id);
        let attempts = [parse_jid(&target_id), parse_jid(&pure), parse_jid(&pure)];
        let previews = [false, false, true];
        let mut photo: Option<Vec<u8>> = None;
        for (jid, preview) in attempts.into_iter().zip(previews) {
            if let Ok(data) = (self.photo)(&jid, preview) {
                photo = Some(data);
                break;
            }
        }

        let Some(data) = photo else {
            let _ = ctx.react("🤷‍♂️");
            return ctx.send_quoted(
                &whatsbot_core::Message::text(
                    "❌ El bot no tiene acceso a la foto de perfil (Oculta por privacidad o sin foto configurada).",
                ),
                ctx.message.as_deref(),
            );
        };

        if ctx.send_image(&data, "📸").is_err() {
            let _ = ctx.react("❌");
            return Ok(());
        }
        let _ = ctx.react("✅");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, Message, MessageInfo, ReceivedMessage,
    };
    use whatsbot_core::store::Store;

    fn ctx(
        c: &Arc<Capture>,
        jid: &str,
        from_me: bool,
        info: Option<ContextInfo>,
        store: Option<Arc<Store>>,
    ) -> Context {
        let mut ctx = c.ctx("pf", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse(jid).unwrap(),
                sender: Jid::parse(jid).unwrap(),
                is_from_me: from_me,
                id: "PP1".into(),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("perfil".into()),
                    context_info: info,
                }),
                ..Default::default()
            },
        }));
        ctx.store = store;
        ctx
    }

    #[test]
    fn perfil_sin_foto() {
        let c = Arc::new(Capture::default());
        Perfil::with_photo(|_, _| Err(CoreError::Message("sin foto".into())))
            .handle(&ctx(&c, "584111@s.whatsapp.net", false, None, None))
            .unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "🤷‍♂️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("❌ El bot no tiene acceso a la foto de perfil"));
    }

    #[test]
    fn perfil_envia_foto() {
        let c = Arc::new(Capture::default());
        let info = ContextInfo {
            mentioned_jid: vec!["584222@s.whatsapp.net".into()],
            ..Default::default()
        };
        Perfil::with_photo(|jid, preview| {
            if jid.to_string() == "584222@s.whatsapp.net" && !preview {
                Ok(b"imagen".to_vec())
            } else {
                Err(CoreError::Message("no".into()))
            }
        })
        .handle(&ctx(&c, "1206@g.us", false, Some(info), None))
        .unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].image.as_ref().unwrap().caption.as_deref(),
            Some("📸")
        );
    }

    #[test]
    fn perfil_resuelve_lid_con_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(dir.path().join("cache.json")));
        let mut fields = whatsbot_core::store::Contact::new();
        fields.insert("id".into(), serde_json::json!("999111@lid"));
        fields.insert("pn".into(), serde_json::json!("584333"));
        store.upsert("999111@lid", fields);

        let consultados = Arc::new(Mutex::new(Vec::<String>::new()));
        let registrados = consultados.clone();
        let info = ContextInfo {
            mentioned_jid: vec!["999111@lid".into()],
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let _ = Perfil::with_photo(move |jid, _| {
            registrados.lock().unwrap().push(jid.to_string());
            Err(CoreError::Message("no".into()))
        })
        .handle(&ctx(&c, "1207@g.us", false, Some(info), Some(store)));

        let consultados = consultados.lock().unwrap();
        assert!(
            consultados.iter().any(|j| j == "584333@s.whatsapp.net"),
            "no se resolvió LID→PN, consultas: {consultados:?}"
        );
    }

    #[test]
    fn perfil_commands() {
        assert_eq!(
            Perfil::new().commands(),
            vec!["pf".to_string(), "perfil".to_string()]
        );
    }

    fn consultas(
        ctx: Context,
        foto: impl Fn(&Jid, bool) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Vec<String> {
        let vistos = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = vistos.clone();
        let perfil = Perfil::with_photo(move |jid, preview| {
            registro.lock().unwrap().push(format!("{jid}|{preview}"));
            foto(jid, preview)
        });
        perfil.handle(&ctx).unwrap();
        vistos.lock().unwrap().clone()
    }

    #[test]
    fn perfil_from_transport_y_bot_id() {
        use crate::testutil::RecordingTransport;

        let jid = Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let con_foto = Perfil::from_transport(Arc::new(RecordingTransport {
            foto: Some(b"f".to_vec()),
            ..RecordingTransport::new(None)
        }));
        assert_eq!((con_foto.photo)(&jid, false).unwrap(), b"f");

        let sin_foto = Perfil::from_transport(Arc::new(RecordingTransport::new(None)));
        assert!((sin_foto.photo)(&jid, false).is_err());

        // bot_id: chat si no hay transporte, self jid si lo hay.
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("pf", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                ..Default::default()
            },
            ..Default::default()
        }));
        assert_eq!(bot_id(&ctx), "1205@g.us");
        ctx.transport = Some(Arc::new(RecordingTransport::new(Some(Jid::new(
            "584000",
            whatsbot_core::jid::DEFAULT_USER_SERVER,
        )))));
        assert_eq!(bot_id(&ctx), "584000@s.whatsapp.net");

        assert_eq!(pure_jid("584:15@s.whatsapp.net"), "584@s.whatsapp.net");
        assert_eq!(parse_jid("malo"), Jid::empty());
    }

    #[test]
    fn perfil_traduce_lid_segun_pn() {
        let dir = tempfile::tempdir().unwrap();

        // Sin `pn`: se queda en el lid.
        let store = Arc::new(Store::new(dir.path().join("a.json")));
        let mut fields = whatsbot_core::store::Contact::new();
        fields.insert("id".into(), serde_json::json!("888@lid"));
        store.upsert("888@lid", fields);
        let info = ContextInfo {
            mentioned_jid: vec!["888@lid".into()],
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let vistas = consultas(
            ctx(&c, "1207@g.us", false, Some(info), Some(store)),
            |_, _| Err(CoreError::Message("no".into())),
        );
        assert!(
            vistas.iter().any(|v| v.starts_with("888@lid|")),
            "{vistas:?}"
        );

        // `pn` que ya incluye servidor: se usa tal cual.
        let store = Arc::new(Store::new(dir.path().join("b.json")));
        let mut fields = whatsbot_core::store::Contact::new();
        fields.insert("pn".into(), serde_json::json!("584333@s.whatsapp.net"));
        store.upsert("777@lid", fields);
        let info = ContextInfo {
            mentioned_jid: vec!["777@lid".into()],
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let vistas = consultas(
            ctx(&c, "1207@g.us", false, Some(info), Some(store)),
            |_, _| Err(CoreError::Message("no".into())),
        );
        assert!(
            vistas
                .iter()
                .any(|v| v.starts_with("584333@s.whatsapp.net|")),
            "{vistas:?}"
        );

        // `pn` numérico: se le añade el servidor.
        let store = Arc::new(Store::new(dir.path().join("c.json")));
        let mut fields = whatsbot_core::store::Contact::new();
        fields.insert("pn".into(), serde_json::json!("584444"));
        store.upsert("666@lid", fields);
        let info = ContextInfo {
            mentioned_jid: vec!["666@lid".into()],
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let vistas = consultas(
            ctx(&c, "1207@g.us", false, Some(info), Some(store)),
            |_, _| Err(CoreError::Message("no".into())),
        );
        assert!(
            vistas
                .iter()
                .any(|v| v.starts_with("584444@s.whatsapp.net|")),
            "{vistas:?}"
        );
    }

    #[test]
    fn perfil_objetivos_de_cita_y_remitente() {
        // Cita con participante en grupo.
        let info = ContextInfo {
            participant: "584222@s.whatsapp.net".into(),
            quoted_message: Some(Box::new(Message::text("x"))),
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let vistas = consultas(ctx(&c, "1205@g.us", false, Some(info), None), |_, _| {
            Err(CoreError::Message("no".into()))
        });
        assert!(
            vistas[0].starts_with("584222@s.whatsapp.net|"),
            "{vistas:?}"
        );

        // Cita sin participante en grupo → remitente.
        let info = ContextInfo {
            quoted_message: Some(Box::new(Message::text("x"))),
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let vistas = consultas(ctx(&c, "1205@g.us", false, Some(info), None), |_, _| {
            Err(CoreError::Message("no".into()))
        });
        assert!(vistas[0].starts_with("1205@g.us|"), "{vistas:?}");

        // Cita sin participante en privado → chat.
        let info = ContextInfo {
            quoted_message: Some(Box::new(Message::text("x"))),
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        let vistas = consultas(
            ctx(&c, "584555@s.whatsapp.net", false, Some(info), None),
            |_, _| Err(CoreError::Message("no".into())),
        );
        assert!(
            vistas[0].starts_with("584555@s.whatsapp.net|"),
            "{vistas:?}"
        );

        // Remitente vacío y mensaje propio → identidad del bot (chat sin transporte).
        let c = Arc::new(Capture::default());
        let mut ctx_propio = ctx(&c, "1205@g.us", true, None, None);
        ctx_propio.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                is_from_me: true,
                ..Default::default()
            },
            ..Default::default()
        }));
        let vistas = consultas(ctx_propio, |_, _| Err(CoreError::Message("no".into())));
        assert!(vistas[0].starts_with("1205@g.us|"), "{vistas:?}");

        // Error al enviar la imagen.
        let c = Arc::new(Capture::default());
        let mut ctx = ctx(&c, "584555@s.whatsapp.net", false, None, None);
        ctx.send_hook = Some(Arc::new(|_| Err(CoreError::Message("sin envío".into()))));
        Perfil::with_photo(|_, _| Ok(b"img".to_vec()))
            .handle(&ctx)
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }
}
