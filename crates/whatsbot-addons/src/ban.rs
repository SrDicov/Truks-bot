//! `.ban`: expulsa del grupo con reincorporación temporal. Réplica de
//! `addons/ban.go`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use whatsbot_core::transport::{GroupInfo, Transport};
use whatsbot_core::{Addon, BackgroundFn, Context, Jid, Result, paths};

use crate::shared::{
    append_log, bot_identity_numbers, is_admin_in, owner_numbers, same_user, sanitize_phone,
    sender_is_admin_or_owner_with,
};

type UpdateFn = Arc<dyn Fn(&Context, &Jid, &Jid, bool) -> Result<()> + Send + Sync>;
type GroupInfoFn = Arc<dyn Fn(&Context) -> Result<GroupInfo> + Send + Sync>;
type OwnersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type BotsFn = Arc<dyn Fn(&Context) -> Vec<String> + Send + Sync>;

/// Entrada de la lista de baneos temporales.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanEntry {
    /// Grupo.
    #[serde(rename = "chatId", default)]
    pub chat_id: String,
    /// Número.
    #[serde(default)]
    pub number: String,
    /// JID completo.
    #[serde(rename = "fullJid", default, skip_serializing_if = "Option::is_none")]
    pub full_jid: Option<String>,
    /// Fin del ban (epoch ms).
    #[serde(default)]
    pub until: i64,
}

/// Addon de baneo.
pub struct Ban {
    path: PathBuf,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    update: UpdateFn,
    group_info: GroupInfoFn,
    owners: OwnersFn,
    bots: BotsFn,
    mu: Mutex<()>,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Ban {
    /// Addon con el entorno y el transporte reales.
    pub fn new() -> Self {
        Self {
            path: paths::data_path(&["assets", "banlist.json"]),
            now: Arc::new(now_millis),
            update: Arc::new(|ctx, chat, participant, add| {
                ctx.update_group_participants(chat, participant, add)
            }),
            group_info: Arc::new(|ctx| ctx.group_info()),
            owners: Arc::new(owner_numbers),
            bots: Arc::new(bot_identity_numbers),
            mu: Mutex::new(()),
        }
    }

    /// Sustituye la ruta de la lista.
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = path.into();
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

    /// Sustituye la obtención de información del grupo.
    pub fn with_group_info(
        mut self,
        group_info: impl Fn(&Context) -> Result<GroupInfo> + Send + Sync + 'static,
    ) -> Self {
        self.group_info = Arc::new(group_info);
        self
    }

    /// Sustituye la actualización de participantes.
    pub fn with_update(
        mut self,
        update: impl Fn(&Context, &Jid, &Jid, bool) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.update = Arc::new(update);
        self
    }

    /// Sustituye el reloj.
    pub fn with_clock(mut self, now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    fn read(&self) -> Vec<BanEntry> {
        paths::read_json(&self.path).unwrap_or_default()
    }

    fn write(&self, list: &[BanEntry]) -> Result<()> {
        let _guard = whatsbot_core::lock(&self.mu);
        paths::write_json(&self.path, &list.to_vec())
    }
}

impl Default for Ban {
    fn default() -> Self {
        Self::new()
    }
}

/// Conserva el servidor original (@lid o @s.whatsapp.net) y quita `:AD`.
pub fn parse_jid(raw: &str) -> String {
    match Jid::parse(raw.trim()) {
        Ok(jid) if !jid.is_empty() => jid.to_non_ad().to_string(),
        _ => String::new(),
    }
}

/// Normaliza a `usuario@s.whatsapp.net` (solo para entradas numéricas antiguas).
pub fn normalize_jid(jid: &str) -> String {
    let base = jid.split_once('@').map(|(b, _)| b).unwrap_or(jid);
    let base = base.split_once(':').map(|(b, _)| b).unwrap_or(base);
    format!("{base}@s.whatsapp.net")
}

/// Extrae objetivos y minutos de los argumentos.
pub fn parse_request(
    args: &[String],
    mentioned: &[String],
    quoted_participant: &str,
) -> (Vec<String>, i64) {
    let raw = args.join(" ").trim().to_string();
    let mut minutes: i64 = 0;

    let mut targets = Vec::new();
    if !mentioned.is_empty() {
        if let Some(last) = args.last() {
            if let Ok(n) = last.parse::<i64>() {
                minutes = n;
            }
        }
        for mention in mentioned {
            let parsed = parse_jid(mention);
            if !parsed.is_empty() {
                targets.push(parsed);
            }
        }
        return (targets, minutes);
    }
    if !quoted_participant.is_empty() {
        if let Some(first) = args.first() {
            if let Ok(n) = first.parse::<i64>() {
                minutes = n;
            }
        }
        let parsed = parse_jid(quoted_participant);
        if !parsed.is_empty() {
            return (vec![parsed], minutes);
        }
        return (Vec::new(), minutes);
    }
    if !raw.is_empty() {
        let mut number_part = raw.clone();
        if let Some((head, tail)) = raw.rsplit_once(char::is_whitespace) {
            if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
                minutes = tail.parse().unwrap_or(0);
                number_part = head.to_string();
            }
        }
        let clean = sanitize_phone(&number_part);
        if clean.len() >= 10 {
            return (vec![format!("{clean}@s.whatsapp.net")], minutes);
        }
    }
    (Vec::new(), minutes)
}

/// Resuelve un JID contra los participantes del grupo (JID, LID o teléfono).
pub fn resolve_participant(info: &GroupInfo, raw: &str) -> Jid {
    let Ok(jid) = Jid::parse(raw.trim()) else {
        return Jid::empty();
    };
    let jid = jid.to_non_ad();
    if jid.is_empty() {
        return Jid::empty();
    }
    for participant in &info.participants {
        if !same_user(&participant.jid, &jid)
            && !same_user(&participant.lid, &jid)
            && !same_user(&participant.phone_number, &jid)
        {
            continue;
        }
        for candidate in [
            &participant.jid,
            &participant.lid,
            &participant.phone_number,
        ] {
            if !candidate.is_empty() {
                return candidate.to_non_ad();
            }
        }
        return jid;
    }
    jid
}

/// Resuelve cada objetivo contra el grupo.
pub fn resolve_targets(info: &GroupInfo, targets: &[String]) -> Vec<Jid> {
    targets
        .iter()
        .map(|target| resolve_participant(info, target))
        .filter(|jid| !jid.is_empty())
        .collect()
}

impl Ban {
    fn readd(&self, transport: &dyn Transport) {
        let bans = self.read();
        if bans.is_empty() {
            return;
        }
        let now = (self.now)();
        let mut remaining = Vec::new();
        for ban in bans {
            if ban.until > now {
                remaining.push(ban);
                continue;
            }
            let Ok(chat) = Jid::parse(&ban.chat_id) else {
                continue;
            };
            let full = ban
                .full_jid
                .clone()
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| format!("{}@s.whatsapp.net", ban.number));
            let Ok(target) = Jid::parse(&full) else {
                continue;
            };
            let target = target.to_non_ad();
            if target.is_empty() {
                continue;
            }
            if let Err(err) = transport.update_group_participants(&chat, &target, true) {
                tracing::warn!(error = %err, "ban: no se pudo reincorporar");
                remaining.push(ban);
                continue;
            }
            append_log(
                "ban.log",
                &format!("♻️ Usuario {} reincorporado.", ban.number),
            );
        }
        let _ = self.write(&remaining);
    }
}

impl Addon for Ban {
    fn commands(&self) -> Vec<String> {
        vec!["ban".into()]
    }

    fn init(&self) -> Option<BackgroundFn> {
        let path = self.path.clone();
        Some(Arc::new(move |transport, _| {
            let Some(transport) = transport else {
                return Ok(());
            };
            let ban = Ban::new().with_path(path.clone());
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                    ban.readd(transport.as_ref());
                }
            });
            Ok(())
        }))
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !ctx.is_group() {
            return Ok(());
        }
        let info = match (self.group_info)(ctx) {
            Ok(info) => info,
            Err(err) => {
                tracing::error!(error = %err, "ban: no se pudo obtener el grupo");
                return ctx.react("❌");
            }
        };
        ctx.react("⏳")?;
        if !sender_is_admin_or_owner_with(ctx, &info, &(self.owners)()) {
            return ctx.react("🤡");
        }

        let (mentioned, quoted) = match ctx.context_info() {
            Some(ci) => (ci.mentioned_jid.clone(), ci.participant.clone()),
            None => (Vec::new(), String::new()),
        };
        let (targets, minutes) = parse_request(&ctx.args, &mentioned, &quoted);
        if targets.is_empty() {
            return ctx.react("❓");
        }
        let bots = (self.bots)(ctx);
        if !crate::shared::bot_is_admin_with(ctx, &info, &bots) {
            let _ = ctx.reply("❌ Necesito ser administrador del grupo para esto.");
            return ctx.react("❌");
        }

        let mut bans = self.read();
        let mut protected = (self.owners)();
        protected.extend(bots);

        let mut success = 0;
        for target in resolve_targets(&info, &targets) {
            let number = target.user.clone();
            if protected.contains(&number) || is_admin_in(&info, &target) {
                continue;
            }
            if let Err(err) = (self.update)(ctx, &ctx.chat_jid(), &target, false) {
                tracing::warn!(error = %err, "ban: no se pudo expulsar");
                append_log(
                    "ban.log",
                    &format!("❌ Error al expulsar {}: {err}", target),
                );
                continue;
            }
            success += 1;
            if minutes > 0 {
                bans.push(BanEntry {
                    chat_id: ctx.chat_jid().to_string(),
                    number,
                    full_jid: Some(target.to_string()),
                    until: (self.now)() + minutes * 60_000,
                });
            }
        }

        if minutes > 0 {
            let _ = self.write(&bans);
        }
        if success > 0 {
            ctx.react("✅")
        } else {
            ctx.react("⚠️")
        }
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
    use whatsbot_core::transport::GroupParticipant;

    fn grupo(user: &str) -> Jid {
        Jid::new(user, whatsbot_core::jid::GROUP_SERVER)
    }

    fn ctx_grupo(c: &Arc<Capture>, command: &str, args: &[&str], sender: &str) -> Context {
        let mut ctx = c.ctx(command, args);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: grupo("1205"),
                sender: Jid::new(sender, whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    fn ban_temp() -> (Ban, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let ban = Ban::new().with_path(dir.path().join("banlist.json"));
        (ban, dir)
    }

    #[test]
    fn ban_commands() {
        assert_eq!(Ban::new().commands(), vec!["ban".to_string()]);
    }

    #[test]
    fn ban_parse_request() {
        let (targets, minutes) =
            parse_request(&["10".into()], &["584141234567@s.whatsapp.net".into()], "");
        assert_eq!(targets, vec!["584141234567@s.whatsapp.net"]);
        assert_eq!(minutes, 10);

        let (targets, minutes) = parse_request(&["5".into()], &[], "584222333444@s.whatsapp.net");
        assert_eq!(targets, vec!["584222333444@s.whatsapp.net"]);
        assert_eq!(minutes, 5);

        let (targets, minutes) = parse_request(&["0414-1234567".into(), "30".into()], &[], "");
        assert_eq!(targets, vec!["584141234567@s.whatsapp.net"]);
        assert_eq!(minutes, 30);

        let (targets, _) = parse_request(&["hola".into()], &[], "");
        assert!(targets.is_empty());
    }

    #[test]
    fn ban_jid_normalize() {
        let casos = [
            ("584141234567@s.whatsapp.net", "584141234567@s.whatsapp.net"),
            (
                "584141234567:12@s.whatsapp.net",
                "584141234567@s.whatsapp.net",
            ),
            ("584141234567@lid", "584141234567@s.whatsapp.net"),
        ];
        for (entrada, want) in casos {
            assert_eq!(normalize_jid(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn ban_store_roundtrip() {
        let (ban, _dir) = ban_temp();
        let lista = vec![BanEntry {
            chat_id: "1205@g.us".into(),
            number: "584141234567".into(),
            full_jid: Some("584141234567@s.whatsapp.net".into()),
            until: 123,
        }];
        ban.write(&lista).unwrap();
        let got = ban.read();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].number, "584141234567");
        assert_eq!(got[0].until, 123);
    }

    #[test]
    fn ban_fuera_de_grupo() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_grupo(&c, "ban", &[], "58412345678");
        let mut ctx = ctx;
        if let Some(message) = ctx.message.clone() {
            ctx.message = Some(Arc::new(ReceivedMessage {
                info: MessageInfo {
                    chat: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                    ..message.info.clone()
                },
                ..Default::default()
            }));
        }
        Ban::new().handle(&ctx).unwrap();
        assert!(c.reactions().is_empty());
    }

    #[test]
    fn ban_parse_conserva_lid() {
        let (targets, _) = parse_request(&["5".into()], &["182790133969133@lid".into()], "");
        assert_eq!(targets, vec!["182790133969133@lid"]);
        let (targets, _) = parse_request(&["5".into()], &[], "182790133969133:12@lid");
        assert_eq!(targets, vec!["182790133969133@lid"]);
    }

    fn info_con_numero_y_lid() -> (GroupInfo, Jid, Jid) {
        let numero = Jid::new("584141234567", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let lid = Jid::new("182790133969133", whatsbot_core::jid::LID_SERVER);
        let info = GroupInfo {
            participants: vec![GroupParticipant {
                jid: numero.clone(),
                phone_number: numero.clone(),
                lid: lid.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        (info, numero, lid)
    }

    #[test]
    fn ban_resuelve_lid_contra_grupo() {
        let (info, numero, lid) = info_con_numero_y_lid();
        let (targets, minutes) = parse_request(&["5".into()], &[lid.to_string()], "");
        assert_eq!(minutes, 5);
        let resueltos = resolve_targets(&info, &targets);
        assert_eq!(resueltos, vec![numero]);
    }

    #[test]
    fn ban_handle_expulsa_lid_resuelto() {
        let (mut info, numero, lid) = info_con_numero_y_lid();
        info.participants.push(GroupParticipant {
            jid: Jid::new("584999999999", whatsbot_core::jid::DEFAULT_USER_SERVER),
            phone_number: Jid::new("584999999999", whatsbot_core::jid::DEFAULT_USER_SERVER),
            is_admin: true,
            ..Default::default()
        });

        let expulsados = Arc::new(Mutex::new(Vec::<Jid>::new()));
        let (ban, _dir) = ban_temp();
        let ban = ban
            .with_owners(|| vec!["584111111111".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()])
            .with_group_info({
                let info = info.clone();
                move |_| Ok(info.clone())
            })
            .with_update({
                let expulsados = expulsados.clone();
                move |_, _, jid, _| {
                    expulsados.lock().unwrap().push(jid.clone());
                    Ok(())
                }
            });

        let c = Arc::new(Capture::default());
        let mut ctx = ctx_grupo(&c, "ban", &["5"], "584111111111");
        if let Some(message) = ctx.message.clone() {
            ctx.message = Some(Arc::new(ReceivedMessage {
                info: message.info.clone(),
                message: Message {
                    extended_text: Some(ExtendedTextMessage {
                        text: Some("ban @lid".into()),
                        context_info: Some(ContextInfo {
                            mentioned_jid: vec![lid.to_string()],
                            ..Default::default()
                        }),
                    }),
                    ..Default::default()
                },
            }));
        }

        ban.handle(&ctx).unwrap();
        assert_eq!(*expulsados.lock().unwrap(), vec![numero.clone()]);
        let lista = ban.read();
        assert_eq!(lista.len(), 1);
        assert_eq!(
            lista[0].full_jid.as_deref(),
            Some(numero.to_string().as_str())
        );
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn ban_parse_jid_y_request_bordes() {
        assert_eq!(parse_jid("malo"), "");
        assert_eq!(parse_jid("584:12@s.whatsapp.net"), "584@s.whatsapp.net");

        // Mención inválida: no añade objetivo.
        let (targets, _) = parse_request(&["5".into()], &["sin-arroba".into()], "");
        assert!(targets.is_empty());
        // Participante citado inválido.
        let (targets, minutes) = parse_request(&["7".into()], &[], "sin-arroba");
        assert!(targets.is_empty());
        assert_eq!(
            minutes, 7,
            "los minutos se leen antes de resolver el citado"
        );
        // Texto sin dígitos suficientes.
        let (targets, _) = parse_request(&["hola".into()], &[], "");
        assert!(targets.is_empty());
        // Cola no numérica: no se toma como minutos.
        let (targets, minutes) = parse_request(&["584141234567".into(), "x".into()], &[], "");
        assert_eq!(targets, vec!["584141234567@s.whatsapp.net"]);
        assert_eq!(minutes, 0);
    }

    #[test]
    fn ban_resolve_participant_bordes() {
        let info = GroupInfo::default();
        assert_eq!(resolve_participant(&info, "malo"), Jid::empty());
        // Sin coincidencia: devuelve el JID pedido.
        assert_eq!(
            resolve_participant(&info, "584@s.whatsapp.net"),
            Jid::new("584", whatsbot_core::jid::DEFAULT_USER_SERVER)
        );

        // Coincide por lid; el jid principal vacío → usa el lid.
        let info = GroupInfo {
            participants: vec![GroupParticipant {
                lid: Jid::new("182", whatsbot_core::jid::LID_SERVER),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            resolve_participant(&info, "182@lid"),
            Jid::new("182", whatsbot_core::jid::LID_SERVER)
        );
        // Si todos los candidatos están vacíos, devuelve el pedido.
        let info = GroupInfo {
            participants: vec![GroupParticipant {
                phone_number: Jid::new("584", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            resolve_participant(&info, "184@lid"),
            Jid::new("184", whatsbot_core::jid::LID_SERVER)
        );
        // resolve_targets filtra los no resolubles.
        assert!(resolve_targets(&GroupInfo::default(), &["malo".to_string()]).is_empty());
    }

    #[test]
    fn ban_readd_limpia_y_conserva() {
        use crate::testutil::RecordingTransport;

        let (ban, _dir) = ban_temp();
        ban.readd(&RecordingTransport::new(None));

        let ahora = 1_000_000i64;
        let ban = ban.with_clock(move || ahora);
        let lista = vec![
            BanEntry {
                chat_id: "1205@g.us".into(),
                number: "1".into(),
                full_jid: Some("1@s.whatsapp.net".into()),
                until: ahora + 10_000,
            },
            BanEntry {
                chat_id: "malo".into(),
                number: "2".into(),
                full_jid: None,
                until: 0,
            },
            BanEntry {
                chat_id: "1205@g.us".into(),
                number: "3".into(),
                full_jid: Some("malo".into()),
                until: 0,
            },
        ];
        ban.write(&lista).unwrap();
        ban.readd(&RecordingTransport::new(None));
        let restantes = ban.read();
        assert_eq!(restantes.len(), 1, "solo se conserva el ban futuro");
        assert_eq!(restantes[0].number, "1");

        // Fallo al reincorporar: se conserva para el siguiente intento.
        let lista = vec![BanEntry {
            chat_id: "1205@g.us".into(),
            number: "5".into(),
            full_jid: Some("5@s.whatsapp.net".into()),
            until: 0,
        }];
        ban.write(&lista).unwrap();
        let t = RecordingTransport {
            falla_participantes: true,
            ..RecordingTransport::new(None)
        };
        ban.readd(&t);
        assert_eq!(ban.read().len(), 1);

        // Éxito: se elimina de la lista.
        ban.readd(&RecordingTransport::new(None));
        assert!(ban.read().is_empty());
    }

    #[test]
    fn ban_init_sin_transporte() {
        let (ban, _dir) = ban_temp();
        let bg = ban.init().expect("tarea de fondo");
        bg(None, None).unwrap();
    }

    #[test]
    fn ban_handle_ramas() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        let sender = Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let bot = Jid::new("584999999999", whatsbot_core::jid::DEFAULT_USER_SERVER);

        // Error obteniendo el grupo.
        Ban::new()
            .with_path(dir.path().join("b0.json"))
            .with_group_info(|_| Err(whatsbot_core::CoreError::Message("no".into())))
            .handle(&ctx_grupo(&c, "ban", &[], "58412345678"))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Remitente sin permisos.
        let c = Arc::new(Capture::default());
        Ban::new()
            .with_path(dir.path().join("b1.json"))
            .with_group_info(|_| Ok(GroupInfo::default()))
            .with_owners(Vec::new)
            .with_bots(|_| Vec::new())
            .handle(&ctx_grupo(&c, "ban", &[], "58412345678"))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("🤡"));

        let info = || GroupInfo {
            participants: vec![
                GroupParticipant {
                    jid: sender.clone(),
                    is_admin: true,
                    ..Default::default()
                },
                GroupParticipant {
                    jid: bot.clone(),
                    is_admin: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // Sin objetivos.
        let c = Arc::new(Capture::default());
        Ban::new()
            .with_path(dir.path().join("b2.json"))
            .with_group_info({
                let info = info();
                move |_| Ok(info.clone())
            })
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()])
            .handle(&ctx_grupo(&c, "ban", &[], "58412345678"))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❓"));

        // El bot no es admin.
        let info_sin_bot_admin = GroupInfo {
            participants: vec![GroupParticipant {
                jid: sender.clone(),
                is_admin: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let c = Arc::new(Capture::default());
        Ban::new()
            .with_path(dir.path().join("b3.json"))
            .with_group_info(move |_| Ok(info_sin_bot_admin.clone()))
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()])
            .handle(&ctx_grupo(&c, "ban", &["584141234567"], "58412345678"))
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("Necesito ser administrador"),
            "{:?}",
            c.texts()
        );

        // Objetivo protegido (admin): no se expulsa → ⚠️.
        let c = Arc::new(Capture::default());
        Ban::new()
            .with_path(dir.path().join("b4.json"))
            .with_group_info({
                let info = info();
                move |_| Ok(info.clone())
            })
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()])
            .handle(&ctx_grupo(&c, "ban", &["584999999999"], "58412345678"))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("⚠️"));

        // Error al expulsar → ⚠️.
        let c = Arc::new(Capture::default());
        Ban::new()
            .with_path(dir.path().join("b5.json"))
            .with_group_info({
                let info = info();
                move |_| Ok(info.clone())
            })
            .with_owners(|| vec!["58412345678".to_string()])
            .with_bots(|_| vec!["584999999999".to_string()])
            .with_update(|_, _, _, _| Err(whatsbot_core::CoreError::Message("sin permiso".into())))
            .handle(&ctx_grupo(&c, "ban", &["584141234567"], "58412345678"))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("⚠️"));
        assert_eq!(Ban::default().commands().len(), 1);
    }
}
