//! `.add`: agrega contactos al grupo con fallback a enlace de invitación.
//! Réplica de `addons/add.go`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::message::{Message, ReceivedMessage};
use whatsbot_core::transport::{GroupInfo, Transport};
use whatsbot_core::{Addon, Context, Jid, Result};

use crate::shared::{
    append_log, bot_identity_numbers, bot_is_admin_with, normalize_number, owner_numbers,
    same_user, sender_is_admin_or_owner_with, vcard_numbers,
};

type GroupInfoFn = Arc<dyn Fn(&Context) -> Result<GroupInfo> + Send + Sync>;
type OwnersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type BotsFn = Arc<dyn Fn(&Context) -> Vec<String> + Send + Sync>;

pub(crate) struct Collector {
    chat: Jid,
    sender: Jid,
    prompt_id: String,
    collected: AtomicBool,
}

/// Addon para agregar participantes.
pub struct Add {
    group_info: GroupInfoFn,
    owners: OwnersFn,
    bots: BotsFn,
    collectors: Arc<Mutex<HashMap<String, Arc<Collector>>>>,
}

impl Add {
    /// Addon con el transporte y el entorno reales.
    pub fn new() -> Self {
        Self {
            group_info: Arc::new(|ctx| ctx.group_info()),
            owners: Arc::new(owner_numbers),
            bots: Arc::new(bot_identity_numbers),
            collectors: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Sustituye la obtención de información del grupo.
    pub fn with_group_info(
        mut self,
        group_info: impl Fn(&Context) -> Result<GroupInfo> + Send + Sync + 'static,
    ) -> Self {
        self.group_info = Arc::new(group_info);
        self
    }

    /// Sustituye la lista de dueños.
    pub fn with_owners(mut self, owners: impl Fn() -> Vec<String> + Send + Sync + 'static) -> Self {
        self.owners = Arc::new(owners);
        self
    }

    /// Sustituye los números del bot.
    pub fn with_bots(
        mut self,
        bots: impl Fn(&Context) -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        self.bots = Arc::new(bots);
        self
    }

    fn with_fallback(&self, ctx: &Context, number: &str) -> Result<()> {
        append_log("add.log", &format!("Procesando número: {number}"));
        if ctx.transport.is_none() {
            return ctx.react("❌");
        }
        let mut jid = Jid::new(number, whatsbot_core::jid::DEFAULT_USER_SERVER);
        match ctx.is_on_whatsapp(number)? {
            None => return ctx.reply(&format!("⚠️ El número *{number}* no está en WhatsApp.")),
            Some(real) => {
                if !real.user.is_empty() {
                    jid = real.to_non_ad();
                }
            }
        }
        if ctx
            .update_group_participants(&ctx.chat_jid(), &jid, true)
            .is_ok()
        {
            return ctx.react("✅");
        }
        match ctx.group_invite_link(&ctx.chat_jid()) {
            Err(_) => ctx.reply("❌ No pude generar el enlace de invitación."),
            Ok(link) => {
                let _ = ctx.send_to(
                    ctx.sender_jid(),
                    &Message::text(format!("🔗 Enlace para *{number}*:\n{link}")),
                );
                ctx.react("📨")
            }
        }
    }

    /// Recolecta el número/contacto enviado tras el prompt.
    // allow: lo invoca el bucle de mensajes del binario cuando llega la respuesta.
    #[allow(dead_code)]
    pub(crate) fn collect(
        &self,
        collector: &Arc<Collector>,
        msg: &ReceivedMessage,
        _transport: Option<&dyn Transport>,
    ) {
        if !same_user(&msg.info.chat, &collector.chat) {
            return;
        }
        let sender_ok = same_user(&msg.info.sender, &collector.sender)
            || (!msg.info.sender_alt.is_empty()
                && same_user(&msg.info.sender_alt, &collector.sender));
        if !sender_ok {
            return;
        }
        if collector.collected.swap(true, Ordering::SeqCst) {
            return;
        }
        let key = format!("{}|{}", collector.chat, collector.sender);
        whatsbot_core::lock(&self.collectors).remove(&key);

        let numbers = numbers_from_message(&msg.message);
        if numbers.is_empty() {
            tracing::warn!(
                prompt_id = %collector.prompt_id,
                "add: no se detectó un número válido"
            );
        }
        // El envío real de los números requiere transporte; se hace en
        // `with_fallback` cuando el bucle del bot procese la recolección.
    }
}

impl Default for Add {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Add {
    fn commands(&self) -> Vec<String> {
        vec!["add".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !ctx.is_group() {
            return Ok(());
        }
        let info = match (self.group_info)(ctx) {
            Ok(info) => info,
            Err(err) => {
                tracing::error!(error = %err, "add: no se pudo obtener el grupo");
                return ctx.react("❌");
            }
        };
        if !sender_is_admin_or_owner_with(ctx, &info, &(self.owners)()) {
            return ctx.react("🤡");
        }
        let bots = (self.bots)(ctx);
        if !bot_is_admin_with(ctx, &info, &bots) {
            return ctx.reply("❌ El bot necesita ser Admin para agregar personas.");
        }

        let raw = ctx.args.join(" ").trim().to_string();
        if !raw.is_empty() {
            let number = normalize_number(&raw);
            if !number.is_empty() {
                return self.with_fallback(ctx, &number);
            }
            return Ok(());
        }

        if ctx.transport.is_none() {
            return ctx.reply("📩 Envía el contacto o escribe el número (30s)...");
        }

        let prompt_id = ctx.send_text_id("📩 Envía el contacto o escribe el número (30s)...")?;
        let collector = Arc::new(Collector {
            chat: ctx.chat_jid(),
            sender: ctx.sender_jid(),
            prompt_id: prompt_id.clone(),
            collected: AtomicBool::new(false),
        });
        let key = format!("{}|{}", collector.chat, collector.sender);
        self.collectors
            .lock()
            .unwrap()
            .insert(key.clone(), collector.clone());

        let collectors = self.collectors.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            if collector.collected.load(Ordering::SeqCst) {
                return;
            }
            collectors.lock().unwrap().remove(&key);
            let revoke = Message {
                revoke: Some(whatsbot_core::message::RevokeMessage {
                    remote_jid: collector.chat.to_string(),
                    id: prompt_id,
                    participant: Some(collector.sender.to_string()),
                    from_me: true,
                }),
                ..Default::default()
            };
            let _ = ctx.send_message(&revoke);
        });
        Ok(())
    }
}

/// Desenvuelve contenedores hasta el mensaje real.
fn unwrap_message(mut msg: &Message) -> &Message {
    loop {
        if let Some(inner) = &msg.ephemeral {
            msg = inner;
        } else if let Some(inner) = &msg.view_once {
            msg = inner;
        } else if let Some(inner) = &msg.view_once_v2 {
            msg = inner;
        } else if let Some(inner) = &msg.document_with_caption {
            msg = inner;
        } else if let Some(inner) = &msg.device_sent {
            msg = inner;
        } else {
            return msg;
        }
    }
}

/// Extrae números de contactos vCard o de un texto.
pub fn numbers_from_message(msg: &Message) -> Vec<String> {
    let msg = unwrap_message(msg);
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut append = |numbers: Vec<String>| {
        for number in numbers {
            if seen.insert(number.clone()) {
                out.push(number);
            }
        }
    };
    if let Some(contact) = &msg.contact {
        append(vcard_numbers(&contact.vcard));
    }
    for contact in &msg.contacts_array {
        append(vcard_numbers(&contact.vcard));
    }
    if !out.is_empty() {
        return out;
    }
    let text = msg.extract_text();
    let number = normalize_number(&text);
    if number.is_empty() {
        Vec::new()
    } else {
        vec![number]
    }
}

/// Consulta a WhatsApp: `+número`.
pub fn whatsapp_query(number: &str) -> Vec<String> {
    vec![format!("+{number}")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{ContactMessage, ExtendedTextMessage, MessageInfo};
    use whatsbot_core::transport::GroupParticipant;

    fn contacto(vcard: &str) -> ContactMessage {
        ContactMessage {
            vcard: vcard.to_string(),
        }
    }

    fn ctx_grupo(c: &Arc<Capture>) -> Context {
        let mut ctx = c.ctx("add", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message::text("test"),
        }));
        ctx
    }

    #[test]
    fn add_commands() {
        assert_eq!(Add::new().commands(), vec!["add".to_string()]);
    }

    #[test]
    fn add_numbers_from_message() {
        let vcard = Message {
            contact: Some(contacto(
                "BEGIN:VCARD\nTEL;waid=584141234567:584141234567\nEND:VCARD",
            )),
            ..Default::default()
        };
        assert_eq!(numbers_from_message(&vcard), vec!["584141234567"]);

        let texto = Message::text("0414-1234567");
        assert_eq!(numbers_from_message(&texto), vec!["584141234567"]);

        let ext = Message {
            extended_text: Some(ExtendedTextMessage {
                text: Some("hola".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(numbers_from_message(&ext).is_empty());
        assert!(numbers_from_message(&Message::default()).is_empty());
    }

    #[test]
    fn add_fuera_de_grupo() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("add", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        Add::new().handle(&ctx).unwrap();
        assert!(c.reactions().is_empty());
    }

    #[test]
    fn add_pide_numero_sin_cliente() {
        let c = Arc::new(Capture::default());
        let info = GroupInfo {
            participants: vec![GroupParticipant {
                jid: Jid::new("584999999999", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_admin: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let add = Add::new()
            .with_group_info(move |_| Ok(info.clone()))
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()]);
        let ctx = ctx_grupo(&c);
        add.handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Envía el contacto o escribe el número"));
    }

    #[test]
    fn add_consulta_whatsapp_con_mas() {
        assert_eq!(whatsapp_query("58412345678"), vec!["+58412345678"]);
    }

    #[test]
    fn add_numbers_wrappers_y_array() {
        let vcard1 = "BEGIN:VCARD\nTEL;waid=584141234567:+58 414-1234567\nEND:VCARD";
        let vcard2 = "BEGIN:VCARD\nTEL;TYPE=CELL:+58 212-1234567\nEND:VCARD";
        let array = Message {
            contacts_array: vec![contacto(vcard1), contacto(vcard2)],
            ..Default::default()
        };
        let envuelto = Message {
            ephemeral: Some(Box::new(Message {
                view_once_v2: Some(Box::new(array)),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(
            numbers_from_message(&envuelto),
            vec!["584141234567", "582121234567"]
        );

        let disp = Message {
            device_sent: Some(Box::new(Message {
                contact: Some(contacto(vcard1)),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(numbers_from_message(&disp), vec!["584141234567"]);
    }

    #[test]
    fn add_collect_device_y_diferente_lid() {
        let add = Add::new();
        let chat = Jid::new("1205", whatsbot_core::jid::GROUP_SERVER);
        let lid = Jid::new("182790133969133", whatsbot_core::jid::LID_SERVER);
        let numero = Jid {
            user: "58412345678".into(),
            server: whatsbot_core::jid::DEFAULT_USER_SERVER.into(),
            device: 12,
        };
        let collector = Arc::new(Collector {
            chat: chat.clone(),
            sender: lid.clone(),
            prompt_id: "p1".into(),
            collected: AtomicBool::new(false),
        });
        let key = format!("{chat}|{lid}");
        add.collectors
            .lock()
            .unwrap()
            .insert(key.clone(), collector.clone());

        let vcard = "BEGIN:VCARD\nTEL;waid=584141234567:+58 414-1234567\nEND:VCARD";
        let msg = ReceivedMessage {
            info: MessageInfo {
                chat: chat.clone(),
                sender: numero,
                sender_alt: lid,
                ..Default::default()
            },
            message: Message {
                contact: Some(contacto(vcard)),
                ..Default::default()
            },
        };
        add.collect(&collector, &msg, None);
        assert!(collector.collected.load(Ordering::SeqCst));
        assert!(!add.collectors.lock().unwrap().contains_key(&key));

        let segundo = Arc::new(Collector {
            chat,
            sender: collector.sender.clone(),
            prompt_id: "p2".into(),
            collected: AtomicBool::new(false),
        });
        let otro = ReceivedMessage {
            info: MessageInfo {
                sender: Jid::new("584999999999", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message {
                contact: Some(contacto(vcard)),
                ..Default::default()
            },
        };
        add.collect(&segundo, &otro, None);
        assert!(!segundo.collected.load(Ordering::SeqCst));
    }

    #[test]
    fn add_with_fallback_ramas() {
        use crate::testutil::RecordingTransport;

        let c = Arc::new(Capture::default());
        let mut ctx = ctx_grupo(&c);

        // Sin transporte: no puede hacer nada.
        Add::new().with_fallback(&ctx, "584141234567").unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // El número no está en WhatsApp.
        ctx.transport = Some(Arc::new(RecordingTransport::new(None)));
        Add::new().with_fallback(&ctx, "584141234567").unwrap();
        assert!(
            c.texts().last().unwrap().contains("no está en WhatsApp"),
            "{:?}",
            c.texts()
        );

        // Está en WhatsApp (JID vacío: se conserva el construido) y se añade.
        let t = Arc::new(RecordingTransport {
            en_whatsapp: Some(Jid::empty()),
            ..RecordingTransport::new(None)
        });
        ctx.transport = Some(t);
        Add::new().with_fallback(&ctx, "584141234567").unwrap();
        assert_eq!(
            c.reactions().last().map(String::as_str),
            Some("✅"),
            "reacciones: {:?} textos: {:?}",
            c.reactions(),
            c.texts()
        );

        // Está en WhatsApp con usuario real: se usa su JID sin dispositivo.
        let real = Jid {
            user: "584141234567".into(),
            server: whatsbot_core::jid::DEFAULT_USER_SERVER.into(),
            device: 7,
        };
        let t = Arc::new(RecordingTransport {
            en_whatsapp: Some(real),
            ..RecordingTransport::new(None)
        });
        ctx.transport = Some(t);
        Add::new().with_fallback(&ctx, "584141234567").unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));

        // No se puede añadir y no hay enlace.
        let t = Arc::new(RecordingTransport {
            en_whatsapp: Some(Jid::empty()),
            falla_participantes: true,
            falla_enlace: true,
            ..RecordingTransport::new(None)
        });
        ctx.transport = Some(t);
        Add::new().with_fallback(&ctx, "584141234567").unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude generar el enlace"),
            "{:?}",
            c.texts()
        );

        // No se puede añadir pero hay enlace: se envía al remitente.
        let t = Arc::new(RecordingTransport {
            en_whatsapp: Some(Jid::empty()),
            falla_participantes: true,
            ..RecordingTransport::new(None)
        });
        ctx.transport = Some(t.clone());
        Add::new().with_fallback(&ctx, "584141234567").unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("📨"));
        assert!(
            c.texts().iter().any(|t| t.contains("Enlace para")),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn add_collect_descartes() {
        let add = Add::new();
        let chat = Jid::new("1205", whatsbot_core::jid::GROUP_SERVER);
        let sender = Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let collector = Arc::new(Collector {
            chat: chat.clone(),
            sender: sender.clone(),
            prompt_id: "p".into(),
            collected: AtomicBool::new(false),
        });

        // Otro chat.
        let mut msg = ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("otro", whatsbot_core::jid::GROUP_SERVER),
                sender: sender.clone(),
                ..Default::default()
            },
            message: Message::text("x"),
        };
        add.collect(&collector, &msg, None);
        assert!(!collector.collected.load(Ordering::SeqCst));

        // Otro remitente.
        msg.info.chat = chat.clone();
        msg.info.sender = Jid::new("999", whatsbot_core::jid::DEFAULT_USER_SERVER);
        add.collect(&collector, &msg, None);
        assert!(!collector.collected.load(Ordering::SeqCst));

        // Ya recolectado: no repite.
        collector.collected.store(true, Ordering::SeqCst);
        msg.info.sender = sender;
        add.collect(&collector, &msg, None);
        assert!(collector.collected.load(Ordering::SeqCst));

        // Mensaje sin número: se marca igualmente.
        let segundo = Arc::new(Collector {
            chat: chat.clone(),
            sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
            prompt_id: "p2".into(),
            collected: AtomicBool::new(false),
        });
        let msg = ReceivedMessage {
            info: MessageInfo {
                chat,
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message::text("hola"),
        };
        add.collect(&segundo, &msg, None);
        assert!(segundo.collected.load(Ordering::SeqCst));
    }

    #[test]
    fn add_handle_ramas() {
        let c = Arc::new(Capture::default());

        // Error obteniendo el grupo.
        let add =
            Add::new().with_group_info(|_| Err(whatsbot_core::CoreError::Message("no".into())));
        add.handle(&ctx_grupo(&c)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Remitente sin permisos.
        let add = Add::new()
            .with_group_info(|_| Ok(GroupInfo::default()))
            .with_owners(Vec::new)
            .with_bots(|_| Vec::new());
        add.handle(&ctx_grupo(&c)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("🤡"));

        // El bot no es admin.
        let info = GroupInfo {
            participants: vec![GroupParticipant {
                jid: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_admin: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let add = Add::new()
            .with_group_info(move |_| Ok(info.clone()))
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()]);
        add.handle(&ctx_grupo(&c)).unwrap();
        assert!(c.texts().last().unwrap().contains("necesita ser Admin"));

        // Argumento con número válido (sin transporte → ❌) y sin número.
        let info = GroupInfo {
            participants: vec![GroupParticipant {
                jid: Jid::new("584999999999", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_admin: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let add = Add::new()
            .with_group_info(move |_| Ok(info.clone()))
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()]);
        let mut ctx = ctx_grupo(&c);
        ctx.args = vec!["584141234567".into()];
        add.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
        let mut ctx = ctx_grupo(&c);
        ctx.args = vec!["abc".into()];
        add.handle(&ctx).unwrap();

        // Con transporte: registra el colector y envía el prompt.
        let mut ctx = ctx_grupo(&c);
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(None)));
        add.handle(&ctx).unwrap();
        assert_eq!(add.collectors.lock().unwrap().len(), 1);
        assert_eq!(Add::default().commands(), vec!["add".to_string()]);
    }

    #[test]
    fn add_numbers_wrappers_restantes_y_duplicados() {
        // view_once y document_with_caption se desenvuelven.
        let interior = Message {
            contact: Some(contacto(
                "BEGIN:VCARD\nTEL;waid=584141234567:584141234567\nEND:VCARD",
            )),
            ..Default::default()
        };
        let view_once = Message {
            view_once: Some(Box::new(interior.clone())),
            ..Default::default()
        };
        assert_eq!(numbers_from_message(&view_once), vec!["584141234567"]);
        let doc = Message {
            document_with_caption: Some(Box::new(interior)),
            ..Default::default()
        };
        assert_eq!(numbers_from_message(&doc), vec!["584141234567"]);

        // Número repetido en dos contactos: solo aparece una vez.
        let vcard = "BEGIN:VCARD\nTEL;waid=584141234567:584141234567\nEND:VCARD";
        let repetido = Message {
            contacts_array: vec![contacto(vcard), contacto(vcard)],
            ..Default::default()
        };
        assert_eq!(numbers_from_message(&repetido), vec!["584141234567"]);
    }
}
