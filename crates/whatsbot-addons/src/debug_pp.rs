//! `.getpp` / `.debugpp`: reporte de foto de perfil con cascada de intentos.
//! Réplica de `addons/debug-pp.go`.

use std::sync::Arc;

use whatsbot_core::{Addon, Context, CoreError, Jid, Result};

type UrlFn = Arc<dyn Fn(&Jid, bool) -> Result<String> + Send + Sync>;
type FetchFn = Arc<dyn Fn(&str) -> Result<Vec<u8>> + Send + Sync>;

/// Addon de reporte de foto de perfil.
pub struct DebugPp {
    profile_url: UrlFn,
    fetch: FetchFn,
}

impl DebugPp {
    /// Addon con transporte real.
    pub fn new() -> Self {
        Self {
            profile_url: Arc::new(|_jid, _preview| Err(CoreError::Message("sin foto".into()))),
            fetch: Arc::new(|url| {
                if url.starts_with("whatsapp://pp/") {
                    return Err(CoreError::Message("sin transporte".into()));
                }
                let response = reqwest::blocking::get(url)
                    .map_err(|err| CoreError::Message(err.to_string()))?;
                if !response.status().is_success() {
                    return Err(CoreError::Message(format!("HTTP {}", response.status())));
                }
                response
                    .bytes()
                    .map(|b| b.to_vec())
                    .map_err(|err| CoreError::Message(err.to_string()))
            }),
        }
    }

    /// Addon con URL y descarga inyectadas (tests).
    pub fn with(
        profile_url: impl Fn(&Jid, bool) -> Result<String> + Send + Sync + 'static,
        fetch: impl Fn(&str) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            profile_url: Arc::new(profile_url),
            fetch: Arc::new(fetch),
        }
    }
}

impl Default for DebugPp {
    fn default() -> Self {
        Self::new()
    }
}

/// JID puro `usuario@s.whatsapp.net`.
pub fn pure_jid(raw: &str) -> String {
    let base = raw.split('@').next().unwrap_or(raw);
    let base = base.split(':').next().unwrap_or(base);
    format!("{base}@s.whatsapp.net")
}

/// JID parseado o vacío.
pub fn parse_jid(raw: &str) -> Jid {
    Jid::parse(raw).unwrap_or_default()
}

fn err_text(err: &CoreError) -> String {
    err.to_string()
}

fn target(ctx: &Context) -> String {
    if let Some(info) = ctx.context_info() {
        if !info.participant.is_empty() {
            return info.participant.clone();
        }
        if !info.mentioned_jid.is_empty() {
            return info.mentioned_jid[0].clone();
        }
    }
    if let Some(message) = &ctx.message {
        let sender = message.info.sender.to_string();
        if !sender.is_empty() {
            return sender;
        }
    }
    ctx.chat_jid().to_string()
}

impl Addon for DebugPp {
    fn commands(&self) -> Vec<String> {
        vec!["getpp".into(), "debugpp".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if ctx.message.is_none() {
            return Ok(());
        }
        let mut reporte = String::from("🖼️ *REPORTE DE FOTO DE PERFIL*\n\n");
        let _ = ctx.react("📸");

        let target_id = target(ctx);
        let pure = pure_jid(&target_id);
        reporte.push_str(&format!("🎯 *Objetivo:* {pure}\n\n"));

        let mut final_url = String::new();

        // Método 1: JID crudo, alta resolución.
        match (self.profile_url)(&parse_jid(&target_id), false) {
            Ok(url) if !url.is_empty() => {
                final_url = url;
                reporte.push_str("✅ *Método 1 (Crudo/Alta):* ¡Éxito!\n");
            }
            Err(err) => {
                reporte.push_str(&format!("❌ *Método 1 (Crudo/Alta):* {}\n", err_text(&err)));
                reporte.push_str("   ↳ _Falla común si targetId tiene un ':15' al final._\n");
            }
            Ok(_) => reporte.push_str("❌ *Método 1 (Crudo/Alta):* 401/404 Unauthorized\n"),
        }

        // Método 2: JID puro, alta resolución.
        if final_url.is_empty() {
            match (self.profile_url)(&parse_jid(&pure), false) {
                Ok(url) if !url.is_empty() => {
                    final_url = url;
                    reporte.push_str("✅ *Método 2 (Puro/Alta):* ¡Éxito!\n");
                }
                Err(err) => {
                    reporte.push_str(&format!("❌ *Método 2 (Puro/Alta):* {}\n", err_text(&err)))
                }
                Ok(_) => reporte.push_str("❌ *Método 2 (Puro/Alta):* 401/404 Unauthorized\n"),
            }
        }

        // Método 3: JID puro, vista previa.
        if final_url.is_empty() {
            match (self.profile_url)(&parse_jid(&pure), true) {
                Ok(url) if !url.is_empty() => {
                    final_url = url;
                    reporte.push_str("✅ *Método 3 (Puro/Baja):* ¡Éxito!\n");
                }
                Err(_) | Ok(_) => {
                    reporte.push_str("❌ *Método 3 (Puro/Baja):* Privacidad estricta o sin foto.\n")
                }
            }
        }

        if !final_url.is_empty() {
            reporte.push_str(&format!("\n🔗 *URL Obtenida:* {final_url}\n"));
            let data = match (self.fetch)(&final_url) {
                Ok(data) => data,
                Err(_) => {
                    let _ = ctx.react("❌");
                    return Ok(());
                }
            };
            if ctx.send_image(&data, &reporte).is_err() {
                let _ = ctx.react("❌");
                return Ok(());
            }
        } else {
            reporte.push_str("\n💀 *Conclusión:* Es imposible obtener la foto. El usuario la tiene restringida a \"Mis Contactos\" o no tiene foto.");
            let _ = ctx.send_quoted(
                &whatsbot_core::Message::text(reporte),
                ctx.message.as_deref(),
            );
        }

        let _ = ctx.react("✅");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, Message, MessageInfo, ReceivedMessage,
    };

    fn ctx(c: &Arc<Capture>, jid: &str, info: Option<ContextInfo>) -> Context {
        let mut ctx = c.ctx("getpp", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse(jid).unwrap(),
                sender: Jid::parse(jid).unwrap(),
                id: "PP1".into(),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("getpp".into()),
                    context_info: info,
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn debug_pp_sin_foto() {
        let c = Arc::new(Capture::default());
        DebugPp::with(
            |_, _| Err(CoreError::Message("401 no autorizado".into())),
            |_| Ok(b"imagen".to_vec()),
        )
        .handle(&ctx(&c, "584111@s.whatsapp.net", None))
        .unwrap();

        assert_eq!(c.reactions(), vec!["📸".to_string(), "✅".to_string()]);
        let texts = c.texts();
        let out = &texts[0];
        for want in [
            "🖼️ *REPORTE DE FOTO DE PERFIL*",
            "🎯 *Objetivo:* 584111@s.whatsapp.net",
            "❌ *Método 1 (Crudo/Alta):* 401 no autorizado",
            "❌ *Método 2 (Puro/Alta):* 401 no autorizado",
            "❌ *Método 3 (Puro/Baja):* Privacidad estricta o sin foto.",
            "💀 *Conclusión:*",
        ] {
            assert!(out.contains(want), "reporte sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn debug_pp_con_foto() {
        let c = Arc::new(Capture::default());
        let info = ContextInfo {
            mentioned_jid: vec!["584222@s.whatsapp.net".into()],
            ..Default::default()
        };
        DebugPp::with(
            |jid, preview| {
                if jid.to_string() == "584222@s.whatsapp.net" && !preview {
                    Ok("https://example.test/pp.jpg".to_string())
                } else {
                    Err(CoreError::Message("privacidad".into()))
                }
            },
            |_| Ok(b"imagen".to_vec()),
        )
        .handle(&ctx(&c, "1205@g.us", Some(info)))
        .unwrap();

        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let caption = messages[0]
            .image
            .as_ref()
            .and_then(|img| img.caption.clone())
            .unwrap_or_default();
        assert!(
            caption.contains("✅ *Método 1 (Crudo/Alta):* ¡Éxito!"),
            "caption={caption}"
        );
        assert!(caption.contains("🔗 *URL Obtenida:* https://example.test/pp.jpg"));
        let reactions = c.reactions();
        assert_eq!(reactions.len(), 2);
        assert_eq!(reactions[1], "✅");
    }

    #[test]
    fn debug_pp_commands() {
        assert_eq!(
            DebugPp::new().commands(),
            vec!["getpp".to_string(), "debugpp".to_string()]
        );
    }

    #[test]
    fn debug_pp_fetch_real() {
        let (url, handle) = crate::testserver::serve_many(2, |request| {
            if request.contains("roto") {
                crate::testserver::Response {
                    status: 500,
                    content_type: "text/plain",
                    body: Vec::new(),
                }
            } else {
                crate::testserver::Response::ok("image/jpeg", b"jpg".to_vec())
            }
        });
        let addon = DebugPp::new();
        assert!((addon.fetch)("whatsapp://pp/1").is_err());
        assert_eq!((addon.fetch)(&format!("{url}/ok")).unwrap(), b"jpg");
        assert!((addon.fetch)(&format!("{url}/roto")).is_err());
        handle.join().unwrap();
        // Conexión rechazada.
        assert!((addon.fetch)("http://127.0.0.1:1/x").is_err());
        assert_eq!(DebugPp::default().commands().len(), 2);
    }

    #[test]
    fn debug_pp_handle_bordes() {
        let c = Arc::new(Capture::default());

        // Sin mensaje no hace nada.
        DebugPp::new().handle(&c.ctx("getpp", &[])).unwrap();
        assert!(c.texts().is_empty() && c.reactions().is_empty());

        // Método 1 con URL vacía → 401/404.
        DebugPp::with(|_, _| Ok(String::new()), |_| Ok(b"x".to_vec()))
            .handle(&ctx(&c, "584111@s.whatsapp.net", None))
            .unwrap();
        assert!(c.texts()[0].contains("401/404"), "{:?}", c.texts());

        // URL obtenida pero falla la descarga.
        DebugPp::with(
            |_, _| Ok("https://x/pp.jpg".to_string()),
            |_| Err(CoreError::Message("sin red".into())),
        )
        .handle(&ctx(&c, "584111@s.whatsapp.net", None))
        .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Falla al enviar la imagen.
        let mut ctx = ctx(&c, "584111@s.whatsapp.net", None);
        ctx.send_hook = Some(Arc::new(|_| Err(CoreError::Message("sin envío".into()))));
        DebugPp::with(
            |_, _| Ok("https://x/pp.jpg".to_string()),
            |_| Ok(b"x".to_vec()),
        )
        .handle(&ctx)
        .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn debug_pp_jids_y_target() {
        assert_eq!(pure_jid("584:15@s.whatsapp.net"), "584@s.whatsapp.net");
        assert_eq!(pure_jid("584"), "584@s.whatsapp.net");
        assert_eq!(parse_jid("malo"), Jid::empty());
        assert_eq!(parse_jid("584@s.whatsapp.net").user, "584");

        let c = Arc::new(Capture::default());
        // Sin mensaje: cae al chat (vacío).
        assert_eq!(target(&c.ctx("getpp", &[])), "");
        // Con mensaje pero sin remitente: chat.
        let mut ctx = c.ctx("getpp", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                ..Default::default()
            },
            ..Default::default()
        }));
        assert_eq!(target(&ctx), "1205@g.us");
        // Participante de la cita tiene prioridad.
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    context_info: Some(ContextInfo {
                        participant: "584222@s.whatsapp.net".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        assert_eq!(target(&ctx), "584222@s.whatsapp.net");
    }
}
