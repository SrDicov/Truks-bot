//! `.info` / `.debug`: reporte de extracción de datos (LID → PN y nombres).
//! Réplica de `addons/debug-info.go`.

use whatsbot_core::message::MessageInfo;
use whatsbot_core::store::Contact;
use whatsbot_core::store::pure_pn;
use whatsbot_core::{Addon, Context, Result};

/// Addon de reporte de depuración.
pub struct DebugInfo;

fn field(contact: &Contact, key: &str) -> String {
    contact
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn participant(info: &MessageInfo) -> String {
    if !info.is_group {
        return String::new();
    }
    info.sender.to_string()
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
        let p = participant(&message.info);
        if !p.is_empty() {
            return p;
        }
    }
    ctx.chat_jid().to_string()
}

impl Addon for DebugInfo {
    fn commands(&self) -> Vec<String> {
        vec!["info".into(), "debug".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let Some(message) = &ctx.message else {
            return Ok(());
        };
        let jid = ctx.chat_jid().to_string();
        let mut reporte = String::from("🔍 *REPORTE DE EXTRACCIÓN DE DATOS*\n\n");
        let _ = ctx.react("📡");

        let target_id = target(ctx);
        reporte.push_str(&format!("🎯 *ID Objetivo crudo:* {target_id}\n\n"));

        let mut pure_jid = String::new();
        let tipo_id;
        let mut metodo = "❌ Bloqueo de Privacidad de WA (Comunidad/Anuncio/Ajustes)";

        if target_id.ends_with("@lid") {
            tipo_id = "LID (Identidad Oculta)";

            // MÉTODO 1: identidad propia del bot.
            if let Some(self_jid) = ctx.transport.as_ref().and_then(|t| t.self_jid()) {
                if target_id == self_jid.to_string() {
                    pure_jid = pure_pn(&self_jid.to_string());
                    if !pure_jid.is_empty() {
                        metodo = "✅ Resuelto (Identidad propia del Bot)";
                    }
                }
            }

            // MÉTODO 2: metadatos del grupo.
            if pure_jid.is_empty() && jid.ends_with("@g.us") && ctx.transport.is_some() {
                if let Ok(meta) = ctx.group_info() {
                    for p in &meta.participants {
                        if p.lid.to_string() != target_id && p.jid.to_string() != target_id {
                            continue;
                        }
                        let cand = if p.phone_number.is_empty() {
                            p.jid.clone()
                        } else {
                            p.phone_number.clone()
                        };
                        if cand.server == whatsbot_core::jid::DEFAULT_USER_SERVER {
                            pure_jid = cand.to_string();
                            metodo = "✅ Resuelto vía Metadatos del Grupo";
                            break;
                        }
                    }
                }
            }

            // MÉTODO 3: cruce exhaustivo en el caché de contactos.
            if pure_jid.is_empty() {
                if let Some(store) = &ctx.store {
                    let contacts = store.snapshot();
                    // Orden determinista (Go itera un mapa sin orden).
                    let mut keys: Vec<&String> = contacts.keys().collect();
                    keys.sort();
                    for key in keys {
                        let c = &contacts[key];
                        let cid = field(c, "id");
                        let clid = field(c, "lid");
                        if *key != target_id && cid != target_id && clid != target_id {
                            continue;
                        }
                        if key.ends_with("@s.whatsapp.net") {
                            pure_jid = key.clone();
                            metodo = "✅ Resuelto vía Llave Maestra en Store";
                            break;
                        } else if cid.ends_with("@s.whatsapp.net") {
                            pure_jid = cid;
                            metodo = "✅ Resuelto vía Propiedad ID en Store";
                            break;
                        } else if clid.ends_with("@s.whatsapp.net") {
                            pure_jid = clid;
                            metodo = "✅ Resuelto vía Cruce Anómalo en Store";
                            break;
                        }
                    }
                }
            }
        } else {
            tipo_id = "JID Estándar (Número Real)";
            pure_jid = pure_pn(&target_id);
            metodo = "✅ No requirió conversión (Es público)";
        }

        let final_number = if pure_jid.is_empty() {
            "No resuelto".to_string()
        } else {
            pure_jid.split('@').next().unwrap_or("").to_string()
        };

        reporte.push_str("📱 *MÉTODOS DE NÚMERO:*\n");
        reporte.push_str(&format!("🔹 *Tipo detectado:* {tipo_id}\n"));
        reporte.push_str(&format!("🔹 *Estado:* {metodo}\n"));
        reporte.push_str(if pure_jid.is_empty() { "❌" } else { "✅" });
        reporte.push_str(&format!(" *Número Real:* {final_number}\n"));
        let pure_jid_text = if pure_jid.is_empty() {
            "No disponible"
        } else {
            &pure_jid
        };
        reporte.push_str(&format!("   ↳ _JID Puro final: {pure_jid_text}_\n\n"));

        reporte.push_str("👤 *MÉTODOS DE NOMBRE:*\n");

        let mut participant_jid = participant(&message.info);
        if participant_jid.is_empty() {
            participant_jid = String::new();
        }
        let is_self_or_sender =
            target_id == participant_jid || (participant_jid.is_empty() && target_id == jid);
        if !message.info.push_name.is_empty() && is_self_or_sender {
            reporte.push_str(&format!("✅ *msg.pushName:* {}\n", message.info.push_name));
        } else {
            reporte.push_str("❌ *msg.pushName:* Indisponible\n");
            reporte
                .push_str("   ↳ _Falla: WhatsApp no adjunta el pushName en mensajes citados._\n");
        }

        let store_key = if pure_jid.is_empty() {
            target_id.clone()
        } else {
            pure_jid.clone()
        };
        let contact = ctx.store.as_ref().and_then(|store| store.get(&store_key));
        match contact {
            Some(contact) => {
                let verified_name = field(&contact, "verifiedName");
                let name = field(&contact, "name");
                let notify = field(&contact, "notify");
                let best_name = if !verified_name.is_empty() {
                    verified_name.clone()
                } else if !name.is_empty() {
                    name.clone()
                } else {
                    notify
                };
                if !best_name.is_empty() {
                    reporte.push_str(&format!("✅ *Store Caché:* {best_name}\n"));
                    let origen = if !verified_name.is_empty() {
                        "Verificado"
                    } else if !name.is_empty() {
                        "Agenda"
                    } else {
                        "Notificación"
                    };
                    reporte.push_str(&format!("   ↳ _Origen: {origen}_\n"));
                } else {
                    reporte.push_str(
                        "❌ *Store Caché:* Usuario encontrado en memoria pero sin nombre.\n",
                    );
                }
            }
            None => {
                reporte.push_str("❌ *Store Caché:* Indisponible.\n");
                reporte.push_str(
                    "   ↳ _Falla: No hay registros previos de interacción con esta entidad._\n",
                );
            }
        }

        if let Err(err) = ctx.send_quoted(
            &whatsbot_core::Message::text(reporte),
            ctx.message.as_deref(),
        ) {
            println!("❌ Error de depuración: {err}");
            return Ok(());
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
    use whatsbot_core::Jid;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, Message, MessageInfo, ReceivedMessage,
    };
    use whatsbot_core::store::Store;

    fn ctx_info(
        chat: &str,
        sender: &str,
        push_name: &str,
        is_group: bool,
        info: Option<ContextInfo>,
        store: Option<Arc<Store>>,
    ) -> (Context, Arc<Capture>) {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("info", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse(chat).unwrap(),
                sender: Jid::parse(sender).unwrap(),
                push_name: push_name.into(),
                id: "DBG1".into(),
                is_group,
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("info".into()),
                    context_info: info,
                }),
                ..Default::default()
            },
        }));
        ctx.store = store;
        (ctx, c)
    }

    #[test]
    fn debug_info_jid_estandar() {
        let (ctx, c) = ctx_info(
            "584111@s.whatsapp.net",
            "584111@s.whatsapp.net",
            "Luis",
            false,
            None,
            None,
        );
        DebugInfo.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["📡".to_string(), "✅".to_string()]);
        let texts = c.texts();
        let out = &texts[0];
        for want in [
            "🔍 *REPORTE DE EXTRACCIÓN DE DATOS*",
            "🎯 *ID Objetivo crudo:* 584111@s.whatsapp.net",
            "JID Estándar (Número Real)",
            "✅ No requirió conversión (Es público)",
            "✅ *Número Real:* 584111",
            "✅ *msg.pushName:* Luis",
            "❌ *Store Caché:* Indisponible.",
        ] {
            assert!(out.contains(want), "reporte sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn debug_info_lid_resuelto_por_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(dir.path().join("cache.json")));
        let mut fields = Contact::new();
        fields.insert("id".into(), serde_json::json!("584222@s.whatsapp.net"));
        fields.insert("lid".into(), serde_json::json!("999000@lid"));
        fields.insert("notify".into(), serde_json::json!("Contacto LID"));
        store.upsert("584222@s.whatsapp.net", fields);

        let info = ContextInfo {
            mentioned_jid: vec!["999000@lid".into()],
            ..Default::default()
        };
        let (ctx, c) = ctx_info(
            "1203@g.us",
            "584222@s.whatsapp.net",
            "Luis",
            true,
            Some(info),
            Some(store),
        );
        DebugInfo.handle(&ctx).unwrap();
        let texts = c.texts();
        let out = &texts[0];
        for want in [
            "LID (Identidad Oculta)",
            "✅ Resuelto vía Llave Maestra en Store",
            "✅ *Número Real:* 584222",
            "✅ *Store Caché:* Contacto LID",
            "Notificación",
        ] {
            assert!(out.contains(want), "reporte sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn debug_info_citado_participante() {
        let info = ContextInfo {
            participant: "584333@s.whatsapp.net".into(),
            quoted_message: Some(Box::new(Message::text("hola"))),
            ..Default::default()
        };
        let (ctx, c) = ctx_info(
            "1204@g.us",
            "584444@s.whatsapp.net",
            "Luis",
            true,
            Some(info),
            None,
        );
        DebugInfo.handle(&ctx).unwrap();
        let texts = c.texts();
        let out = &texts[0];
        assert!(out.contains("🎯 *ID Objetivo crudo:* 584333@s.whatsapp.net"));
        assert!(out.contains("❌ *msg.pushName:* Indisponible"));
    }

    #[test]
    fn debug_info_commands() {
        assert_eq!(
            DebugInfo.commands(),
            vec!["info".to_string(), "debug".to_string()]
        );
    }
}
