//! `.mute` / `.unmute`: cierra o abre el chat de un grupo. Réplica de
//! `addons/mute.go`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use whatsbot_core::transport::{GroupInfo, Transport};
use whatsbot_core::{Addon, BackgroundFn, Context, Jid, Result, paths};

use crate::shared::{
    append_log, bot_identity_numbers, bot_is_admin_with, owner_numbers,
    sender_is_admin_or_owner_with,
};

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Estado de mute de un grupo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuteInfo {
    /// Fin del mute temporal (epoch ms); `None` = indefinido.
    #[serde(default)]
    pub until: Option<i64>,
    /// Quién lo activó.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// Momento del mute (epoch ms).
    #[serde(default, rename = "mutedAt", skip_serializing_if = "is_zero")]
    pub muted_at: i64,
    /// Nombre del chat.
    #[serde(default, rename = "chatName", skip_serializing_if = "String::is_empty")]
    pub chat_name: String,
}

/// Datos persistidos de mutes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuteData {
    /// Grupos muteados por JID.
    #[serde(default)]
    pub groups: HashMap<String, MuteInfo>,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Addon de mute.
type OwnersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type BotsFn = Arc<dyn Fn(&Context) -> Vec<String> + Send + Sync>;
type GroupInfoFn = Arc<dyn Fn(&Context) -> Result<GroupInfo> + Send + Sync>;

pub struct Mute {
    path: PathBuf,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    mu: Mutex<()>,
    owners: OwnersFn,
    bots: BotsFn,
    group_info: GroupInfoFn,
}

impl Mute {
    /// Addon con la ruta real de `assets/mutes.json`.
    pub fn new() -> Self {
        Self::with_path(paths::data_path(&["assets", "mutes.json"]))
    }

    /// Addon con ruta y reloj inyectables (tests).
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            now: Arc::new(now_millis),
            mu: Mutex::new(()),
            owners: Arc::new(owner_numbers),
            bots: Arc::new(bot_identity_numbers),
            group_info: Arc::new(|ctx| ctx.group_info()),
        }
    }

    /// Sustituye grupo, dueños y bots (tests).
    pub fn with_context_sources(
        mut self,
        group_info: impl Fn(&Context) -> Result<GroupInfo> + Send + Sync + 'static,
        owners: Vec<String>,
        bots: Vec<String>,
    ) -> Self {
        self.group_info = Arc::new(group_info);
        self.owners = Arc::new(move || owners.clone());
        self.bots = Arc::new(move |_| bots.clone());
        self
    }

    /// Addon con reloj inyectado (tests).
    pub fn with_clock(
        path: impl Into<PathBuf>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            path: path.into(),
            now: Arc::new(now),
            mu: Mutex::new(()),
            owners: Arc::new(owner_numbers),
            bots: Arc::new(bot_identity_numbers),
            group_info: Arc::new(|ctx| ctx.group_info()),
        }
    }

    fn load(&self) -> MuteData {
        paths::read_json::<MuteData>(&self.path).unwrap_or_default()
    }

    fn save(&self, data: &MuteData) -> Result<()> {
        let _guard = whatsbot_core::lock(&self.mu);
        paths::write_json(&self.path, data)
    }

    fn now(&self) -> i64 {
        (self.now)()
    }
}

impl Default for Mute {
    fn default() -> Self {
        Self::new()
    }
}

/// `parseFloat` + `round`. Devuelve `ok=false` si no es un número positivo.
pub fn parse_minutes(args: &[String]) -> (i64, bool) {
    let Some(first) = args.first() else {
        return (0, true);
    };
    let first = first.trim();
    if first.is_empty() {
        return (0, true);
    }
    match first.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => (v.round() as i64, true),
        _ => (0, false),
    }
}

/// Grupos cuyo mute temporal ya venció (ordenados).
pub fn expired(data: &MuteData, now: i64) -> Vec<String> {
    let mut out: Vec<String> = data
        .groups
        .iter()
        .filter(|(_, info)| info.until.is_some_and(|until| now >= until))
        .map(|(group, _)| group.clone())
        .collect();
    out.sort();
    out
}

impl Addon for Mute {
    fn commands(&self) -> Vec<String> {
        vec!["mute".into(), "unmute".into()]
    }

    fn init(&self) -> Option<BackgroundFn> {
        let path = self.path.clone();
        Some(Arc::new(move |transport, _| {
            let Some(transport) = transport else {
                return Ok(());
            };
            let path = path.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                    process_expired(&path, transport.as_ref());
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
                tracing::error!(error = %err, "mute: no se pudo obtener el grupo");
                return ctx.react("❌");
            }
        };
        if !sender_is_admin_or_owner_with(ctx, &info, &(self.owners)()) {
            return ctx.react("⛔");
        }
        if !bot_is_admin_with(ctx, &info, &(self.bots)(ctx)) {
            return ctx.reply("❌ El bot no es Admin aquí.");
        }

        let mut data = self.load();
        let chat_id = ctx.chat_jid().to_string();

        match ctx.command.as_str() {
            "mute" => {
                let (minutes, ok) = parse_minutes(&ctx.args);
                if !ok {
                    return ctx.react("❓");
                }
                let until = if ctx
                    .args
                    .first()
                    .map(|a| !a.trim().is_empty())
                    .unwrap_or(false)
                {
                    Some(self.now() + minutes * 60_000)
                } else {
                    None
                };
                if ctx.transport.is_some() {
                    if let Err(err) = ctx.set_group_announce(&ctx.chat_jid(), true) {
                        tracing::error!(error = %err, "mute: no se pudo cerrar el grupo");
                        return ctx.react("❌");
                    }
                }
                data.groups.insert(
                    chat_id.clone(),
                    MuteInfo {
                        until,
                        by: ctx.sender_jid().user,
                        muted_at: self.now(),
                        chat_name: info.name,
                    },
                );
                let _ = self.save(&data);
                append_log("mute.log", &format!("Mute en {chat_id}"));
                if until.is_none() {
                    return ctx.react("🔇");
                }
                ctx.react("⏱️")?;
                return ctx.reply(&format!("🔒 Chat cerrado por {minutes} minutos."));
            }
            "unmute" => {
                if ctx.transport.is_some() {
                    if let Err(err) = ctx.set_group_announce(&ctx.chat_jid(), false) {
                        tracing::error!(error = %err, "mute: no se pudo abrir el grupo");
                        return ctx.react("❌");
                    }
                }
                data.groups.remove(&chat_id);
                let _ = self.save(&data);
                append_log("mute.log", &format!("Unmute en {chat_id}"));
                return ctx.react("🔊");
            }
            _ => {}
        }
        Ok(())
    }
}

/// Reabre los grupos cuyo mute temporal venció.
fn process_expired(path: &std::path::Path, transport: &dyn Transport) {
    let mute = Mute::with_path(path);
    let data = mute.load();
    let now = now_millis();
    for group_id in expired(&data, now) {
        if let Ok(jid) = Jid::parse(&group_id) {
            if transport.set_group_announce(&jid, false).is_ok() {
                let _ = transport.send_message(
                    &jid,
                    &whatsbot_core::Message::text("🔓 Tiempo cumplido. Chat abierto."),
                );
                append_log("mute.log", &format!("🔓 Auto-Unmute en {group_id}"));
            }
        }
        let mut data = mute.load();
        data.groups.remove(&group_id);
        let _ = mute.save(&data);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    #[test]
    fn mute_commands() {
        assert_eq!(
            Mute::new().commands(),
            vec!["mute".to_string(), "unmute".to_string()]
        );
    }

    #[test]
    fn mute_parse_minutes() {
        let casos: Vec<(Vec<&str>, i64, bool)> = vec![
            (vec![], 0, true),
            (vec![""], 0, true),
            (vec!["15"], 15, true),
            (vec!["2.6"], 3, true),
            (vec!["0"], 0, false),
            (vec!["-3"], 0, false),
            (vec!["abc"], 0, false),
        ];
        for (args, want, ok) in casos {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert_eq!(parse_minutes(&args), (want, ok), "args={args:?}");
        }
    }

    #[test]
    fn mute_store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mute = Mute::with_path(dir.path().join("mutes.json"));

        let until = 1_700_000_000_000i64;
        let mut groups = HashMap::new();
        groups.insert(
            "1205@g.us".to_string(),
            MuteInfo {
                until: Some(until),
                by: "584141234567".into(),
                chat_name: "Grupo".into(),
                ..Default::default()
            },
        );
        mute.save(&MuteData { groups }).unwrap();

        let cargado = mute.load();
        let info = &cargado.groups["1205@g.us"];
        assert_eq!(info.until, Some(until));
        assert_eq!(info.chat_name, "Grupo");
        assert_eq!(mute.load().groups.len(), 1);
    }

    #[test]
    fn mute_y_unmute_en_grupo() {
        use crate::testutil::FakeTransport;
        use whatsbot_core::transport::GroupParticipant;

        let dir = tempfile::tempdir().unwrap();
        let mute = Mute::with_clock(dir.path().join("mutes.json"), || 1_000_000)
            .with_context_sources(
                |_| {
                    Ok(GroupInfo {
                        participants: vec![GroupParticipant {
                            jid: Jid::new("2", whatsbot_core::jid::DEFAULT_USER_SERVER),
                            is_admin: true,
                            ..Default::default()
                        }],
                        ..Default::default()
                    })
                },
                vec!["1".to_string()],
                vec!["2".to_string()],
            );

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("mute", &["15"]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx.transport = Some(Arc::new(FakeTransport));

        mute.handle(&ctx).unwrap();
        let data = mute.load();
        let info = &data.groups["1205@g.us"];
        assert_eq!(info.until, Some(1_000_000 + 15 * 60_000));
        assert_eq!(info.by, "1");
        assert_eq!(c.reactions().last().map(String::as_str), Some("⏱️"));
        assert!(c.texts()[0].contains("15 minutos"), "{:?}", c.texts());

        let mut ctx2 = c.ctx("mute", &[]);
        ctx2.message = ctx.message.clone();
        ctx2.transport = Some(Arc::new(FakeTransport));
        mute.handle(&ctx2).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("🔇"));

        let mut ctx3 = c.ctx("unmute", &[]);
        ctx3.message = ctx.message.clone();
        ctx3.transport = Some(Arc::new(FakeTransport));
        mute.handle(&ctx3).unwrap();
        assert!(mute.load().groups.is_empty());
        assert_eq!(c.reactions().last().map(String::as_str), Some("🔊"));
    }

    #[test]
    fn mute_expired() {
        let mut groups = HashMap::new();
        groups.insert(
            "a@g.us".to_string(),
            MuteInfo {
                until: Some(1000),
                ..Default::default()
            },
        );
        groups.insert(
            "b@g.us".to_string(),
            MuteInfo {
                until: Some(5000),
                ..Default::default()
            },
        );
        groups.insert(
            "c@g.us".to_string(),
            MuteInfo {
                until: None,
                ..Default::default()
            },
        );
        let got = expired(&MuteData { groups }, 2000);
        assert_eq!(got, vec!["a@g.us".to_string()]);
    }

    #[test]
    fn mute_fuera_de_grupo() {
        let c = Arc::new(Capture::default());
        Mute::new().handle(&c.ctx("mute", &[])).unwrap();
        assert!(c.reactions().is_empty());
    }
}
