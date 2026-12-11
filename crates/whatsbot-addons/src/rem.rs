//! `.rem` / `.recordar`: recordatorios persistentes con múltiples formatos de
//! hora. Réplica de `addons/rem.go`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, TimeZone, Timelike};
use regex::Regex;
use serde::{Deserialize, Serialize};
use whatsbot_core::transport::Transport;
use whatsbot_core::{Addon, BackgroundFn, Context, Result, paths};

/// Regex compiladas una sola vez (evita recompilar en cada mensaje).
fn re(celda: &'static std::sync::OnceLock<Regex>, patron: &str) -> &'static Regex {
    celda.get_or_init(|| Regex::new(patron).expect("regex válida"))
}

static PREFIX_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
static UNIT_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
static DAY_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
static SPACE_TIME_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
static TIME_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
static PARTS_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();

const MIN_MS: i64 = 5 * 1000;
const MAX_MS: i64 = 5 * 365 * 24 * 60 * 60 * 1000;
const MAX_TEXT: usize = 500;
const MAX_PER_CHAT: usize = 50;
const LATE_GRACE: i64 = 48 * 60 * 60 * 1000;
const LATE_NOTIFY: i64 = 60 * 1000;

/// Un recordatorio persistido.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemItem {
    /// Identificador.
    #[serde(default)]
    pub id: i64,
    /// Chat.
    #[serde(default)]
    pub chat: String,
    /// Remitente.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sender: String,
    /// Si el chat es un grupo.
    #[serde(rename = "isGroup", default, skip_serializing_if = "is_false")]
    pub is_group: bool,
    /// Texto.
    #[serde(default)]
    pub text: String,
    /// Momento (epoch ms).
    #[serde(default)]
    pub at: i64,
    /// Creación (epoch ms).
    #[serde(default)]
    pub created: i64,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Estado persistido.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemData {
    /// Siguiente ID.
    #[serde(rename = "nextId", default)]
    pub next_id: i64,
    /// Recordatorios.
    #[serde(default)]
    pub items: Vec<RemItem>,
}

type NowFn = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;

struct Inner {
    state: Mutex<RemData>,
    path: PathBuf,
    legacy_path: PathBuf,
    now: NowFn,
}

/// Addon de recordatorios.
#[derive(Clone)]
pub struct Rem {
    inner: Arc<Inner>,
}

impl Rem {
    /// Addon con las rutas reales y el reloj del sistema.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(RemData {
                    next_id: 1,
                    items: Vec::new(),
                }),
                path: paths::data_path(&["assets", "reminders.json"]),
                legacy_path: paths::data_path(&["assets", "recordatorios.json"]),
                now: Arc::new(Local::now),
            }),
        }
    }

    /// Addon con rutas y reloj inyectados (tests).
    pub fn for_tests(
        path: impl Into<PathBuf>,
        legacy_path: impl Into<PathBuf>,
        now: impl Fn() -> DateTime<Local> + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(RemData {
                    next_id: 1,
                    items: Vec::new(),
                }),
                path: path.into(),
                legacy_path: legacy_path.into(),
                now: Arc::new(now),
            }),
        }
    }

    fn now(&self) -> DateTime<Local> {
        (self.inner.now)()
    }

    fn now_ms(&self) -> i64 {
        self.now().timestamp_millis()
    }

    /// Carga el almacén de disco (y migra alarmas viejas si hace falta).
    pub fn load_store(&self) {
        let raw = match std::fs::read(&self.inner.path) {
            Ok(raw) => raw,
            Err(err) => {
                *whatsbot_core::lock(&self.inner.state) = RemData {
                    next_id: 1,
                    items: Vec::new(),
                };
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::error!(error = %err, "rem: store corrupto, iniciando vacío");
                }
                self.migrate_legacy();
                return;
            }
        };

        let mut data = RemData {
            next_id: 1,
            items: Vec::new(),
        };
        match serde_json::from_slice::<RemData>(&raw) {
            Ok(parsed) => {
                if parsed.next_id != 0 {
                    data.next_id = parsed.next_id;
                }
                data.items = parsed.items;
            }
            Err(err) => {
                tracing::error!(error = %err, "rem: store corrupto, iniciando vacío");
            }
        }
        *whatsbot_core::lock(&self.inner.state) = data;
        self.migrate_legacy();
    }

    fn migrate_legacy(&self) {
        let raw = match std::fs::read(&self.inner.legacy_path) {
            Ok(raw) => raw,
            Err(_) => return,
        };
        #[derive(Deserialize)]
        struct Legacy {
            #[serde(rename = "chatId", default)]
            chat_id: String,
            #[serde(rename = "senderId", default)]
            sender_id: String,
            #[serde(rename = "isGroup", default)]
            is_group: bool,
            #[serde(rename = "targetTime", default)]
            target_time: i64,
            #[serde(default)]
            message: String,
        }
        let legacy: Vec<Legacy> = match serde_json::from_slice(&raw) {
            Ok(legacy) => legacy,
            Err(err) => {
                tracing::error!(error = %err, "rem: alarmas viejas corruptas, se ignoran");
                let _ = std::fs::rename(
                    &self.inner.legacy_path,
                    format!("{}.migrated", self.inner.legacy_path.display()),
                );
                return;
            }
        };

        let now = self.now_ms();
        let mut added = 0;
        {
            let mut state = whatsbot_core::lock(&self.inner.state);
            for old in legacy {
                if old.chat_id.is_empty() || old.target_time <= 0 {
                    continue;
                }
                let text = if old.message.trim().is_empty() {
                    "¡Es hora de tu recordatorio!".to_string()
                } else {
                    old.message.trim().to_string()
                };
                let id = state.next_id;
                state.items.push(RemItem {
                    id,
                    chat: old.chat_id,
                    sender: old.sender_id,
                    is_group: old.is_group,
                    text,
                    at: old.target_time,
                    created: now,
                });
                state.next_id += 1;
                added += 1;
            }
        }
        if added > 0 {
            self.save();
        }
        let migrated = format!("{}.migrated", self.inner.legacy_path.display());
        if std::fs::rename(&self.inner.legacy_path, &migrated).is_err() {
            let _ = std::fs::remove_file(&self.inner.legacy_path);
        }
        tracing::info!(
            total = added,
            "🔁 [rem] alarmas migradas al recordatorio unificado"
        );
    }

    /// Guarda una instantánea en disco.
    pub fn save(&self) {
        let snapshot = whatsbot_core::lock(&self.inner.state).clone();
        if let Err(err) = paths::write_json(&self.inner.path, &snapshot) {
            tracing::error!(error = %err, "rem: no se pudo guardar");
        }
    }

    /// Despacha los recordatorios vencidos usando `deliver`.
    pub fn tick(&self, deliver: &dyn Fn(&RemItem, bool) -> Result<()>) {
        let now = self.now_ms();
        let due = {
            let mut state = whatsbot_core::lock(&self.inner.state);
            let mut due = Vec::new();
            let mut kept = Vec::with_capacity(state.items.len());
            for item in state.items.drain(..) {
                if item.at <= now {
                    due.push(item);
                } else {
                    kept.push(item);
                }
            }
            if due.is_empty() {
                state.items = kept;
                return;
            }
            state.items = kept;
            due
        };
        self.save();
        for item in due {
            if now - item.at > LATE_GRACE {
                continue;
            }
            let late = now - item.at > LATE_NOTIFY;
            if let Err(err) = deliver(&item, late) {
                tracing::error!(error = %err, id = item.id, "rem: no se pudo entregar");
            }
        }
    }

    fn mine(&self, jid: &str) -> Vec<RemItem> {
        let state = whatsbot_core::lock(&self.inner.state);
        let mut mine: Vec<RemItem> = state
            .items
            .iter()
            .filter(|item| item.chat == jid)
            .cloned()
            .collect();
        mine.sort_by_key(|item| item.at);
        mine
    }

    fn handle_inner(&self, ctx: &Context) -> Result<()> {
        let jid = ctx.chat_jid().to_string();
        let args = &ctx.args;
        if args.is_empty() || args[0].to_lowercase() == "help" || args[0] == "?" {
            return ctx.send_quoted(&whatsbot_core::Message::text(HELP), ctx.message.as_deref());
        }
        match args[0].to_lowercase().as_str() {
            "list" | "ls" => self.list(ctx, &jid),
            "del" | "rm" | "delete" => self.del(ctx, &jid, args),
            "clear" => self.clear(ctx, &jid),
            _ => self.create(ctx, &jid, args),
        }
    }

    fn list(&self, ctx: &Context, jid: &str) -> Result<()> {
        let mine = self.mine(jid);
        if mine.is_empty() {
            return ctx.send_quoted(
                &whatsbot_core::Message::text("📭 No tienes recordatorios pendientes."),
                ctx.message.as_deref(),
            );
        }
        let now = self.now_ms();
        let lines: Vec<String> = mine
            .iter()
            .enumerate()
            .map(|(i, item)| {
                format!(
                    "*{}.* {} · en {}\n   {}",
                    i + 1,
                    fmt_date(item.at, &self.now()),
                    fmt_dur(item.at - now),
                    cut(&item.text, 120)
                )
            })
            .collect();
        let text = format!(
            "⏰ *Pendientes ({}):*\n\n{}",
            mine.len(),
            lines.join("\n\n")
        );
        ctx.send_quoted(&whatsbot_core::Message::text(text), ctx.message.as_deref())
    }

    fn del(&self, ctx: &Context, jid: &str, args: &[String]) -> Result<()> {
        let num = args.get(1).map(|s| parse_int_prefix(s)).unwrap_or(0);
        if num < 1 {
            let _ = ctx.react("⚠️");
            return ctx.send_quoted(
                &whatsbot_core::Message::text(
                    "Uso: `.rem del <número>` (ver la lista con `.rem list`)",
                ),
                ctx.message.as_deref(),
            );
        }
        let mine = self.mine(jid);
        if num as usize > mine.len() {
            let _ = ctx.react("❌");
            return ctx.send_quoted(
                &whatsbot_core::Message::text(format!(
                    "No existe el recordatorio #{num}. Mira la lista con `.rem list`."
                )),
                ctx.message.as_deref(),
            );
        }
        let target = mine[num as usize - 1].clone();
        {
            let mut state = whatsbot_core::lock(&self.inner.state);
            state.items.retain(|item| item.id != target.id);
        }
        self.save();
        let _ = ctx.react("🗑️");
        ctx.send_quoted(
            &whatsbot_core::Message::text(format!("🗑️ Eliminado: \"{}\"", cut(&target.text, 80))),
            ctx.message.as_deref(),
        )
    }

    fn clear(&self, ctx: &Context, jid: &str) -> Result<()> {
        let removed = {
            let mut state = whatsbot_core::lock(&self.inner.state);
            let before = state.items.len();
            state.items.retain(|item| item.chat != jid);
            before - state.items.len()
        };
        self.save();
        let text = if removed > 0 {
            format!("🗑️ {removed} recordatorio(s) eliminados.")
        } else {
            "No tenías recordatorios.".to_string()
        };
        ctx.send_quoted(&whatsbot_core::Message::text(text), ctx.message.as_deref())
    }

    fn create(&self, ctx: &Context, jid: &str, args: &[String]) -> Result<()> {
        let parsed = match parse_when(&args.join(" "), &self.now()) {
            Some(parsed) if !parsed.need_time => parsed,
            other => {
                let _ = ctx.react("⚠️");
                let motivo = match other {
                    Some(parsed) if parsed.need_time => {
                        "Falta la hora (ej: `.rem mañana 9am texto`)"
                    }
                    _ => "No entendí el tiempo",
                };
                return ctx.send_quoted(
                    &whatsbot_core::Message::text(format!("❌ {motivo}.\n\n{HELP}")),
                    ctx.message.as_deref(),
                );
            }
        };

        let mut text = cut(&parsed.text, MAX_TEXT);
        if text.is_empty() {
            text = "¡Es hora de tu recordatorio!".to_string();
        }
        let delta = parsed.at - self.now_ms();
        if !(MIN_MS..=MAX_MS).contains(&delta) {
            let _ = ctx.react("⚠️");
            return ctx.send_quoted(
                &whatsbot_core::Message::text("❌ El tiempo debe estar entre 5 segundos y 5 años."),
                ctx.message.as_deref(),
            );
        }

        let item = {
            let mut state = whatsbot_core::lock(&self.inner.state);
            let en_este_chat = state.items.iter().filter(|item| item.chat == jid).count();
            if en_este_chat >= MAX_PER_CHAT {
                drop(state);
                let _ = ctx.react("🚫");
                return ctx.send_quoted(
                    &whatsbot_core::Message::text(format!(
                        "Límite alcanzado ({MAX_PER_CHAT} por chat). Borra algunos con `.rem del N`."
                    )),
                    ctx.message.as_deref(),
                );
            }
            let (sender, is_group) = match &ctx.message {
                Some(_) => (ctx.sender_jid().to_string(), ctx.is_group()),
                None => (String::new(), false),
            };
            let item = RemItem {
                id: state.next_id,
                chat: jid.to_string(),
                sender,
                is_group,
                text: text.clone(),
                at: parsed.at,
                created: self.now_ms(),
            };
            state.next_id += 1;
            state.items.push(item.clone());
            item
        };
        self.save();

        ctx.send_quoted(
            &whatsbot_core::Message::text(format!(
                "⏰ Anotado para {} *(en {})*:\n\"{}\"",
                fmt_date(item.at, &self.now()),
                fmt_dur(delta),
                text
            )),
            ctx.message.as_deref(),
        )
    }
}

impl Default for Rem {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Rem {
    fn commands(&self) -> Vec<String> {
        vec!["rem".into(), "recordar".into()]
    }

    fn init(&self) -> Option<BackgroundFn> {
        let inner = self.inner.clone();
        Some(Arc::new(move |transport, _| {
            let Some(transport) = transport else {
                return Ok(());
            };
            let rem = Rem {
                inner: inner.clone(),
            };
            rem.load_store();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    rem.tick(&|item, late| entregar(transport.as_ref(), item, late));
                }
            });
            Ok(())
        }))
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if let Err(err) = self.handle_inner(ctx) {
            tracing::error!(error = %err, "❌ [rem]");
            let _ = ctx.react("❌");
        }
        Ok(())
    }
}

fn entregar(transport: &dyn Transport, item: &RemItem, late: bool) -> Result<()> {
    let mut text = format!("⏰ *Recordatorio:* {}", item.text);
    if late {
        text.push_str(&format!("\n_(atrasado {})_", fmt_dur(now_ms() - item.at)));
    }
    let mut mentions: Vec<Jid> = Vec::new();
    if item.is_group && !item.sender.is_empty() {
        text.push_str(&format!(
            "\n\n🔔 @{}",
            item.sender.split('@').next().unwrap_or("")
        ));
        if let Ok(jid) = Jid::parse(&item.sender) {
            mentions.push(jid);
        }
    }
    let mut msg = Message::text(text);
    if !mentions.is_empty() {
        msg.extended_text = Some(whatsbot_core::message::ExtendedTextMessage {
            text: msg.conversation.take(),
            context_info: Some(ContextInfo {
                mentioned_jid: mentions.iter().map(ToString::to_string).collect(),
                ..Default::default()
            }),
        });
    }
    let chat = Jid::parse(&item.chat).map_err(|err| CoreError::Message(err.to_string()))?;
    transport.send_message(&chat, &msg).map(|_| ())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Hora interpretada.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemWhen {
    /// Momento (epoch ms).
    pub at: i64,
    /// Texto restante.
    pub text: String,
    /// Falta la hora (p. ej. `mañana`).
    pub need_time: bool,
}

/// Milisegundos de una unidad (`d`, `h`, `m`, `s`).
pub fn unit_ms(unit: &str) -> Option<i64> {
    match unit.chars().next()?.to_ascii_lowercase() {
        'd' => Some(24 * 60 * 60 * 1000),
        'h' => Some(60 * 60 * 1000),
        'm' => Some(60 * 1000),
        's' => Some(1000),
        _ => None,
    }
}

/// Interpreta `raw` como tiempo relativo o absoluto, como `parseWhen()`.
pub fn parse_when(raw: &str, now: &DateTime<Local>) -> Option<RemWhen> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let now_ms = now.timestamp_millis();

    // 1) Relativo.
    let prefix_re = re(&PREFIX_RE, r"(?i)^\s*(?:en\s+)?");
    let unit_re = re(
        &UNIT_RE,
        r"(?i)^(\d{1,6})\s*(d(?:[ií]as?)?|h(?:rs?|oras?)?|m(?:ins?|inutos?)?|s(?:egs?|egundos?)?)",
    );
    if let Some(prefix) = prefix_re.find(raw) {
        let mut pos = prefix.end();
        let mut total: i64 = 0;
        let mut count = 0;
        let mut boundary = false;
        while pos < raw.len() {
            let Some(caps) = unit_re.captures(&raw[pos..]) else {
                break;
            };
            let m = caps.get(0).unwrap();
            if m.start() != 0 {
                break;
            }
            let n: i64 = caps
                .get(1)
                .map(|g| g.as_str())
                .unwrap_or("")
                .parse()
                .unwrap_or(0);
            let unit = caps.get(2).map(|g| g.as_str()).unwrap_or("");
            if n <= 0 {
                return None;
            }
            let factor = unit_ms(unit)?;
            total += n * factor;
            pos += m.end();
            count += 1;

            let mut spaces = 0;
            while pos < raw.len() && raw.as_bytes()[pos].is_ascii_whitespace() {
                pos += 1;
                spaces += 1;
            }
            if spaces > 0 {
                boundary = true;
            }
        }
        if count > 0 && (pos == raw.len() || boundary) {
            if total <= 0 {
                return None;
            }
            return Some(RemWhen {
                at: now_ms + total,
                text: raw[pos..].trim().to_string(),
                need_time: false,
            });
        }
    }

    // 2) Absoluto.
    let mut rest = raw.to_string();
    let mut day_offset = 0i64;
    let day_re = re(&DAY_RE, r"(?i)^\s*(ma[ñn]ana|tmr|hoy|today)\b");
    let day_match = day_re.find(&rest).map(|m| {
        let word = rest[m.start()..m.end()].trim().to_lowercase();
        if word == "hoy" || word == "today" {
            day_offset = 0;
        } else {
            day_offset = 1;
        }
        m.end()
    });
    if let Some(end) = day_match {
        rest = rest[end..].to_string();
    }

    let space_time_re = re(&SPACE_TIME_RE, r"^\s*(\d{1,2})\s+(\d{1,2})(?:\s+|$)");
    if let Some(caps) = space_time_re.captures(&rest) {
        let m = caps.get(0).unwrap();
        let hh: i64 = caps.get(1).unwrap().as_str().parse().unwrap_or(0);
        let mm: i64 = caps.get(2).unwrap().as_str().parse().unwrap_or(0);
        if (0..=23).contains(&hh) && (0..=59).contains(&mm) {
            let mut d = fecha_con(now, hh as u32, mm as u32);
            d += ChronoDuration::days(day_offset);
            if day_offset == 0 && d.timestamp_millis() <= now_ms {
                d += ChronoDuration::days(1);
            }
            return Some(RemWhen {
                at: d.timestamp_millis(),
                text: rest[m.end()..].trim().to_string(),
                need_time: false,
            });
        }
    }

    let time_re = re(
        &TIME_RE,
        r"(?i)^\s*(\d{1,2}(?:[:.]\d{1,2})?\s*(?:am|pm)?)(?:\s+|$)",
    );
    let Some(caps) = time_re.captures(&rest) else {
        if day_match.is_some() {
            return Some(RemWhen {
                at: 0,
                text: rest.trim().to_string(),
                need_time: true,
            });
        }
        return None;
    };
    let m = caps.get(0).unwrap();
    let time_expr = caps.get(1).unwrap().as_str().to_string();
    let after = m.end();

    let parts_re = re(
        &PARTS_RE,
        r"(?i)^(\d{1,2})(?:[:.](\d{1,2}))?(?:\s*(am|pm))?$",
    );
    let caps = parts_re.captures(time_expr.trim())?;
    let mut hh: i64 = caps.get(1).unwrap().as_str().parse().unwrap_or(0);
    let mm: i64 = caps
        .get(2)
        .map(|g| g.as_str().parse().unwrap_or(0))
        .unwrap_or(0);
    let mer = caps
        .get(3)
        .map(|g| g.as_str().to_lowercase())
        .unwrap_or_default();

    if !mer.is_empty() {
        if !(1..=12).contains(&hh) {
            return None;
        }
        if hh == 12 {
            hh = 0;
        }
        if mer == "pm" {
            hh += 12;
        }
    } else if hh > 23 {
        return None;
    }
    if mm > 59 {
        return None;
    }

    let mut d = fecha_con(now, hh as u32, mm as u32);
    d += ChronoDuration::days(day_offset);
    if day_offset == 0 && d.timestamp_millis() <= now_ms {
        d += ChronoDuration::days(1);
    }
    Some(RemWhen {
        at: d.timestamp_millis(),
        text: rest[after..].trim().to_string(),
        need_time: false,
    })
}

fn fecha_con(now: &DateTime<Local>, hh: u32, mm: u32) -> DateTime<Local> {
    let fecha = now.date_naive();
    let naive = fecha
        .and_hms_opt(hh, mm, 0)
        .unwrap_or_else(|| fecha.and_hms_opt(0, 0, 0).unwrap());
    Local.from_local_datetime(&naive).earliest().unwrap_or(*now)
}

const DIAS: [&str; 7] = ["dom", "lun", "mar", "mié", "jue", "vie", "sáb"];
const MESES: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
];

/// Fecha legible (`hoy a las 12:00`, `mañana …`, `sáb 20 jun …`).
pub fn fmt_date(ms: i64, now: &DateTime<Local>) -> String {
    let Some(d) = Local.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    let hoy = now.date_naive();
    let manana = hoy + ChronoDuration::days(1);
    let dia = d.date_naive();
    let prefijo = if dia == hoy {
        "hoy".to_string()
    } else if dia == manana {
        "mañana".to_string()
    } else {
        format!(
            "{} {} {}",
            DIAS[d.weekday().num_days_from_sunday() as usize],
            d.day(),
            MESES[d.month0() as usize]
        )
    };
    format!("{prefijo} a las {:02}:{:02}", d.hour(), d.minute())
}

/// Duración legible (`1d 1h`, `1m 30s`, `0s`).
pub fn fmt_dur(ms: i64) -> String {
    let s = ms / 1000;
    let d = s / 86400;
    let h = (s % 86400) / 3600;
    let m = (s % 3600) / 60;
    let seg = s % 60;
    let mut parts = Vec::new();
    if d != 0 {
        parts.push(format!("{d}d"));
    }
    if h != 0 {
        parts.push(format!("{h}h"));
    }
    if m != 0 {
        parts.push(format!("{m}m"));
    }
    if seg != 0 && d == 0 && h == 0 {
        parts.push(format!("{seg}s"));
    }
    if parts.is_empty() {
        "0s".to_string()
    } else {
        parts.join(" ")
    }
}

/// Prefijo entero con signo (equivalente a `parseInt`).
pub fn parse_int_prefix(s: &str) -> i64 {
    let s = s.trim();
    let mut chars = s.chars().peekable();
    let mut sign = 1i64;
    if let Some(c) = chars.peek() {
        if *c == '+' || *c == '-' {
            if *c == '-' {
                sign = -1;
            }
            chars.next();
        }
    }
    let digits: String = chars.take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        0
    } else {
        digits.parse::<i64>().map(|n| n * sign).unwrap_or(0)
    }
}

/// Recorta a `max` caracteres.
pub fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

const HELP: &str = "⏰ *Recordatorios*

*Crear:*
• `.rem 30m llamar a mamá`
• `.rem 2h tomar agua`
• `.rem 1h45m sacar la comida`
• `.rem 17:36 reunión` (hora fija; si ya pasó → mañana)
• `.rem 13 45 formato viejo` (equivale a 13:45)
• `.rem 9pm serie nueva`
• `.rem mañana 8am gym`

*Gestionar:*
• `.rem list` — ver pendientes
• `.rem del N` — borrar el #N
• `.rem clear` — borrar todos";

use whatsbot_core::message::{ContextInfo, Message};
use whatsbot_core::{CoreError, Jid};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;

    fn ahora() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap()
    }

    fn rem(dir: &std::path::Path) -> Rem {
        Rem::for_tests(
            dir.join("reminders.json"),
            dir.join("recordatorios.json"),
            ahora,
        )
    }

    fn ctx_rem(c: &Arc<Capture>, jid: &str, args: &[&str]) -> Context {
        let mut ctx = c.ctx("rem", args);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::parse(jid).unwrap(),
                sender: Jid::parse(jid).unwrap(),
                id: "REM1".into(),
                ..Default::default()
            },
            message: Message::text("rem"),
        }));
        ctx
    }

    #[test]
    fn rem_commands() {
        assert_eq!(
            Rem::new().commands(),
            vec!["rem".to_string(), "recordar".to_string()]
        );
    }

    #[test]
    fn rem_parse_when() {
        let now = ahora();
        let base = now.timestamp_millis();
        let casos = [
            ("30m llamar a mamá", "llamar a mamá", 30 * 60 * 1000),
            ("1h45m sacar la comida", "sacar la comida", 105 * 60 * 1000),
            (
                "2 dias 4 horas revisar",
                "revisar",
                (2 * 24 + 4) * 3600 * 1000,
            ),
            ("en 15 min café", "café", 15 * 60 * 1000),
            ("10s prueba", "prueba", 10 * 1000),
        ];
        for (input, text, ms) in casos {
            let got = parse_when(input, &now).unwrap_or_else(|| panic!("{input:?} no parseó"));
            assert_eq!(got.at, base + ms, "input={input:?}");
            assert_eq!(got.text, text, "input={input:?}");
        }
    }

    #[test]
    fn rem_parse_when_absoluto() {
        let now = ahora();
        let got = parse_when("17:30 reunión", &now).unwrap();
        assert_eq!(got.text, "reunión");
        assert_eq!(
            got.at,
            Local
                .with_ymd_and_hms(2026, 6, 15, 17, 30, 0)
                .unwrap()
                .timestamp_millis()
        );

        let got = parse_when("9pm serie nueva", &now).unwrap();
        assert_eq!(got.text, "serie nueva");
        assert_eq!(
            got.at,
            Local
                .with_ymd_and_hms(2026, 6, 15, 21, 0, 0)
                .unwrap()
                .timestamp_millis()
        );

        let got = parse_when("11:00 ya pasó", &now).unwrap();
        assert_eq!(
            got.at,
            Local
                .with_ymd_and_hms(2026, 6, 16, 11, 0, 0)
                .unwrap()
                .timestamp_millis()
        );

        let got = parse_when("mañana 8am gym", &now).unwrap();
        assert_eq!(got.text, "gym");
        assert_eq!(
            got.at,
            Local
                .with_ymd_and_hms(2026, 6, 16, 8, 0, 0)
                .unwrap()
                .timestamp_millis()
        );

        let got = parse_when("mañana gym", &now).unwrap();
        assert!(got.need_time);
        assert_eq!(got.text, "gym");
    }

    #[test]
    fn rem_parse_when_invalido() {
        let now = ahora();
        for input in ["", "abc", "0s cero", "25:00 tarde", "13pm raro", "1h:30m"] {
            assert!(parse_when(input, &now).is_none(), "{input:?} debió fallar");
        }
    }

    #[test]
    fn rem_fmt_dur_y_fecha() {
        let now = ahora();
        let casos = [
            (0, "0s"),
            (30 * 1000, "30s"),
            (90 * 1000, "1m 30s"),
            (3600 * 1000, "1h"),
            ((24 * 3600 + 3600) * 1000, "1d 1h"),
            ((72 * 3600) * 1000, "3d"),
        ];
        for (ms, want) in casos {
            assert_eq!(fmt_dur(ms), want, "ms={ms}");
        }

        assert!(fmt_date(now.timestamp_millis(), &now).starts_with("hoy a las 12:00"));
        assert!(
            fmt_date((now + ChronoDuration::days(1)).timestamp_millis(), &now)
                .starts_with("mañana a las 12:00")
        );
        let veinte = Local.with_ymd_and_hms(2026, 6, 20, 9, 5, 0).unwrap();
        assert!(fmt_date(veinte.timestamp_millis(), &now).contains("sáb 20 jun"));
    }

    #[test]
    fn rem_comando_help() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        rem(dir.path())
            .handle(&ctx_rem(&c, "111@s.whatsapp.net", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("⏰ *Recordatorios*"));
    }

    #[test]
    fn rem_comando_crear_y_listar() {
        let dir = tempfile::tempdir().unwrap();
        let rem = rem(dir.path());
        let c = Arc::new(Capture::default());
        rem.handle(&ctx_rem(
            &c,
            "222@s.whatsapp.net",
            &["30m", "llamar", "a", "mamá"],
        ))
        .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(
            texts[0].contains("⏰ Anotado para hoy a las 12:30"),
            "texts={texts:?}"
        );
        assert!(texts[0].contains("*(en 30m)*"), "texts={texts:?}");

        let list = Arc::new(Capture::default());
        rem.handle(&ctx_rem(&list, "222@s.whatsapp.net", &["list"]))
            .unwrap();
        let texts = list.texts();
        assert!(texts[0].contains("⏰ *Pendientes (1):*"));
        assert!(texts[0].contains("llamar a mamá"));
    }

    #[test]
    fn rem_comando_del_y_clear() {
        let dir = tempfile::tempdir().unwrap();
        let rem = rem(dir.path());
        let jid = "333@s.whatsapp.net";
        for args in [vec!["30m", "uno"], vec!["1h", "dos"]] {
            rem.handle(&ctx_rem(&Arc::new(Capture::default()), jid, &args))
                .unwrap();
        }

        let bad = Arc::new(Capture::default());
        let _ = rem.handle(&ctx_rem(&bad, jid, &["del", "x"]));
        assert_eq!(bad.reactions(), vec!["⚠️".to_string()]);

        let del = Arc::new(Capture::default());
        let _ = rem.handle(&ctx_rem(&del, jid, &["del", "1"]));
        assert_eq!(del.reactions()[0], "🗑️");
        assert!(del.texts()[0].contains("🗑️ Eliminado: \"uno\""));

        let clear = Arc::new(Capture::default());
        let _ = rem.handle(&ctx_rem(&clear, jid, &["clear"]));
        assert!(clear.texts()[0].contains("🗑️ 1 recordatorio(s) eliminados."));
    }

    #[test]
    fn rem_comando_errores() {
        let dir = tempfile::tempdir().unwrap();
        let rem = rem(dir.path());
        let c = Arc::new(Capture::default());
        let _ = rem.handle(&ctx_rem(&c, "444@s.whatsapp.net", &["cuando", "sea"]));
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        assert!(c.texts()[0].contains("No entendí el tiempo"));

        let no_text = Arc::new(Capture::default());
        let _ = rem.handle(&ctx_rem(&no_text, "444@s.whatsapp.net", &["30m"]));
        assert!(no_text.texts()[0].contains("¡Es hora de tu recordatorio!"));
    }

    #[test]
    fn rem_persistencia_esquema() {
        let dir = tempfile::tempdir().unwrap();
        let rem = rem(dir.path());
        let jid = "555@s.whatsapp.net";
        let _ = rem.handle(&ctx_rem(
            &Arc::new(Capture::default()),
            jid,
            &["2h", "persistir"],
        ));

        let raw: serde_json::Value = paths::read_json(&dir.path().join("reminders.json")).unwrap();
        assert!(raw.get("nextId").is_some(), "falta nextId");
        let items = raw["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        for key in ["id", "chat", "text", "at", "created"] {
            assert!(items[0].get(key).is_some(), "falta la clave {key:?}");
        }

        rem.load_store();
        let list = Arc::new(Capture::default());
        let _ = rem.handle(&ctx_rem(&list, jid, &["list"]));
        assert!(list.texts()[0].contains("persistir"));
    }

    #[test]
    fn rem_parse_hora_sin_dos_puntos() {
        let now = ahora();
        let got = parse_when("13 45 reunión", &now).unwrap();
        assert_eq!(got.text, "reunión");
        assert_eq!(
            got.at,
            Local
                .with_ymd_and_hms(2026, 6, 15, 13, 45, 0)
                .unwrap()
                .timestamp_millis()
        );
    }

    #[test]
    fn rem_tick_despacha_vencidos() {
        let dir = tempfile::tempdir().unwrap();
        let rem = rem(dir.path());
        let now = rem.now_ms();
        {
            let mut state = rem.inner.state.lock().unwrap();
            state.next_id = 3;
            state.items = vec![
                RemItem {
                    id: 1,
                    chat: "111@s.whatsapp.net".into(),
                    text: "vencido".into(),
                    at: now - 1000,
                    ..Default::default()
                },
                RemItem {
                    id: 2,
                    chat: "111@s.whatsapp.net".into(),
                    text: "futuro".into(),
                    at: now + 60000,
                    ..Default::default()
                },
            ];
        }
        let entregados = Arc::new(Mutex::new(Vec::<RemItem>::new()));
        let registro = entregados.clone();
        rem.tick(&move |item, _late| {
            registro.lock().unwrap().push(item.clone());
            Ok(())
        });
        let entregados = entregados.lock().unwrap();
        assert_eq!(entregados.len(), 1);
        assert_eq!(entregados[0].text, "vencido");
        drop(entregados);
        let pending = rem.inner.state.lock().unwrap().items.clone();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].text, "futuro");
    }

    #[test]
    fn rem_migra_alarmas_viejas() {
        let dir = tempfile::tempdir().unwrap();
        let legacy_path = dir.path().join("recordatorios.json");
        let legacy = r#"[{"id":"1","chatId":"1205@g.us","senderId":"111@s.whatsapp.net","isGroup":true,"targetTime":123456789,"message":"nota"}]"#;
        std::fs::write(&legacy_path, legacy).unwrap();

        let rem = rem(dir.path());
        rem.load_store();

        let state = rem.inner.state.lock().unwrap();
        assert_eq!(state.items.len(), 1);
        let item = &state.items[0];
        assert_eq!(item.text, "nota");
        assert_eq!(item.chat, "1205@g.us");
        assert!(item.is_group);
        assert_eq!(item.sender, "111@s.whatsapp.net");
        drop(state);
        assert!(!legacy_path.exists(), "el archivo viejo debía renombrarse");
    }
}
