//! `.ongrup` / `.top`: estadísticas de grupo. Réplica de `addons/top.go`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, Months, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use whatsbot_core::transport::Transport;
use whatsbot_core::{Addon, BackgroundFn, Context, Jid, ReceivedMessage, Result, paths};

const TOP_HEARTBEAT_MINUTOS: i64 = 5;
const TOP_MAX_CHARS: usize = 4000;

/// Contadores por usuario.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopUsuario {
    /// Nombre visible.
    #[serde(default)]
    pub name: String,
    /// Mensajes.
    #[serde(default)]
    pub msg: i64,
    /// Stickers.
    #[serde(default)]
    pub sticker: i64,
    /// Imágenes.
    #[serde(default)]
    pub image: i64,
    /// Vídeos.
    #[serde(default)]
    pub video: i64,
    /// Audios.
    #[serde(default)]
    pub audio: i64,
    /// Reacciones.
    #[serde(default)]
    pub reaction: i64,
    /// Caracteres.
    #[serde(default)]
    pub char: i64,
}

/// Estadísticas mensuales de un grupo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopStats {
    /// Minutos con el bot activo.
    #[serde(default)]
    pub uptime_minutos: i64,
    /// Usuarios indexados por JID.
    #[serde(default)]
    pub users: HashMap<String, TopUsuario>,
}

#[derive(Debug, Default)]
struct Spam {
    last_user: String,
    count: i64,
}

/// Addon de estadísticas.
pub struct Top {
    stats_dir: PathBuf,
    now: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    stats_mu: Mutex<()>,
    spam: Mutex<HashMap<String, Spam>>,
}

impl Top {
    /// Addon con el directorio real de estadísticas.
    pub fn new() -> Self {
        Self::with(paths::data_path(&["assets", "statistics"]), Local::now)
    }

    /// Addon con directorio y reloj inyectados (tests).
    pub fn with(
        stats_dir: impl Into<PathBuf>,
        now: impl Fn() -> DateTime<Local> + Send + Sync + 'static,
    ) -> Self {
        Self {
            stats_dir: stats_dir.into(),
            now: Arc::new(now),
            stats_mu: Mutex::new(()),
            spam: Mutex::new(HashMap::new()),
        }
    }

    fn active_path(&self) -> PathBuf {
        self.stats_dir.join("active_groups.json")
    }

    fn stats_path(&self, chat_id: &str, mes: &str) -> PathBuf {
        let mes = if mes.is_empty() {
            (self.now)().format("%Y-%m").to_string()
        } else {
            mes.to_string()
        };
        self.stats_dir.join(format!("{chat_id}_{mes}.json"))
    }

    fn active_groups(&self) -> Vec<String> {
        paths::read_json(&self.active_path()).unwrap_or_default()
    }

    fn guardar_activos(&self, grupos: &[String]) -> Result<()> {
        paths::write_json(&self.active_path(), &grupos.to_vec())
    }

    fn cargar_stats(&self, chat_id: &str, mes: &str) -> Option<TopStats> {
        paths::read_json(&self.stats_path(chat_id, mes)).ok()
    }

    fn guardar_stats(&self, chat_id: &str, stats: &TopStats) -> Result<()> {
        paths::write_json(&self.stats_path(chat_id, ""), stats)
    }

    fn update_stats(&self, chat_id: &str, user_id: &str, tipo: &str, nombre: &str, amount: i64) {
        if !self.active_groups().iter().any(|g| g == chat_id) {
            return;
        }
        let _guard = whatsbot_core::lock(&self.stats_mu);

        let mut stats = self.cargar_stats(chat_id, "").unwrap_or_default();
        let usuario = stats.users.entry(user_id.to_string()).or_default();
        if !nombre_generico(nombre) {
            usuario.name = nombre.to_string();
        }
        match tipo {
            "msg" => usuario.msg += amount,
            "sticker" => usuario.sticker += amount,
            "image" => usuario.image += amount,
            "video" => usuario.video += amount,
            "audio" => usuario.audio += amount,
            "reaction" => usuario.reaction += amount,
            "char" => usuario.char += amount,
            _ => {}
        }
        let _ = self.guardar_stats(chat_id, &stats);
    }

    fn prefijos(&self) -> Vec<String> {
        prefijos_desde(&paths::data_path(&["assets", "config.json"]))
    }

    fn es_comando_stats(&self, texto: &str) -> bool {
        let t = texto.trim().to_lowercase();
        for p in self.prefijos() {
            let p = p.to_lowercase();
            if p.is_empty() || !t.starts_with(&p) {
                continue;
            }
            let resto: Vec<&str> = t[p.len()..].split_whitespace().collect();
            let Some(primero) = resto.first() else {
                continue;
            };
            if *primero == "ongrup" || *primero == "top" {
                return true;
            }
        }
        false
    }

    fn uptime_texto(&self, stats: &TopStats, target_month: &str, ahora: DateTime<Local>) -> String {
        if stats.uptime_minutos == 0 {
            return String::new();
        }
        let mut posibles: i64 = 1;
        if !target_month.is_empty() {
            if let Some(t) = parse_mes(target_month) {
                let siguiente = t.checked_add_months(Months::new(1)).unwrap_or(t);
                posibles = (siguiente - t).num_days() * 24 * 60;
            }
        } else {
            let inicio = Local
                .with_ymd_and_hms(ahora.year(), ahora.month(), 1, 0, 0, 0)
                .earliest()
                .unwrap_or(ahora);
            posibles = ahora.signed_duration_since(inicio).num_minutes();
        }
        if posibles < 1 {
            posibles = 1;
        }
        let mut porcentaje = stats.uptime_minutos as f64 / posibles as f64 * 100.0;
        if porcentaje > 100.0 {
            porcentaje = 100.0;
        }
        let texto = format!("{porcentaje:.2}");
        let mut llenos = (porcentaje / 10.0).round() as i64;
        llenos = llenos.clamp(0, 10);
        let barra = format!(
            "{}{}",
            "🟩".repeat(llenos as usize),
            "⬛".repeat((10 - llenos) as usize)
        );
        format!(
            "\n⚡ *Uptime Bot:* {texto}%\n{barra} ({} min activos)\n",
            stats.uptime_minutos
        )
    }

    fn limite(&self, ctx: &Context) -> usize {
        match ctx.group_info() {
            Ok(info) if !info.participants.is_empty() => {
                (info.participants.len() as f64 / 2.0).ceil() as usize
            }
            _ => 10,
        }
    }

    /// Procesa un mensaje entrante para las estadísticas.
    pub fn procesar_mensaje(&self, transport: Option<&dyn Transport>, msg: &ReceivedMessage) {
        let chat_id = msg.info.chat.to_string();
        if msg.info.chat.server != whatsbot_core::jid::GROUP_SERVER
            || !self.active_groups().contains(&chat_id)
        {
            return;
        }
        let mut user_id = msg.info.sender.to_non_ad().to_string();
        let mut nombre = msg.info.push_name.clone();
        if msg.info.is_from_me {
            let own = transport
                .and_then(|t| t.self_jid())
                .map(|j| j.user)
                .unwrap_or_default();
            user_id = format!("{own}@s.whatsapp.net");
            nombre = "Bot".into();
        } else if nombre.is_empty() {
            nombre = "Usuario".into();
        }

        if msg.message.reaction.is_some() {
            self.update_stats(&chat_id, &user_id, "reaction", &nombre, 1);
            return;
        }

        let texto = msg.message.extract_text();
        if self.es_comando_stats(&texto) {
            return;
        }

        let tipo = if msg.message.sticker.is_some() {
            "sticker"
        } else if msg.message.image.is_some() {
            "image"
        } else if msg.message.video.is_some() {
            "video"
        } else if msg.message.audio.is_some() {
            "audio"
        } else {
            "msg"
        };
        if texto.chars().count() > TOP_MAX_CHARS {
            return;
        }

        {
            let mut spam = whatsbot_core::lock(&self.spam);
            let tracker = spam.entry(chat_id.clone()).or_default();
            if tracker.last_user == user_id {
                tracker.count += 1;
                if tracker.count > 5 {
                    return;
                }
            } else {
                tracker.last_user = user_id.clone();
                tracker.count = 1;
            }
        }

        self.update_stats(&chat_id, &user_id, tipo, &nombre, 1);
        if tipo == "msg" && !texto.is_empty() {
            let chars = texto.encode_utf16().count() as i64;
            self.update_stats(&chat_id, &user_id, "char", &nombre, chars);
        }
    }
}

impl Default for Top {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Top {
    fn commands(&self) -> Vec<String> {
        vec!["ongrup".into(), "top".into()]
    }

    fn init(&self) -> Option<BackgroundFn> {
        let stats_dir = self.stats_dir.clone();
        Some(Arc::new(move |_, _| {
            let top = Top::with(stats_dir.clone(), Local::now);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs((TOP_HEARTBEAT_MINUTOS * 60) as u64));
                    top.heartbeat();
                }
            });
            Ok(())
        }))
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !ctx.is_group() {
            return Ok(());
        }
        let chat_id = ctx.chat_jid().to_string();

        if ctx.command == "ongrup" {
            let mut activos = self.active_groups();
            if activos.contains(&chat_id) {
                return ctx.reply("ℹ️ Las estadísticas ya están activas.");
            }
            activos.push(chat_id);
            if let Err(err) = self.guardar_activos(&activos) {
                tracing::error!(error = %err, "top: no se pudieron guardar los grupos activos");
                return ctx.react("❌");
            }
            return ctx.reply("✅ *Estadísticas activadas.*");
        }

        let mut target_month = String::new();
        let mut categoria = "msg";
        for arg in &ctx.args {
            let a = arg.to_lowercase();
            if a.len() == 7 && a.as_bytes()[4] == b'-' && parse_mes(&a).is_some() {
                target_month = a;
                continue;
            }
            if let Some(cat) = categoria_de(&a) {
                categoria = cat;
            }
        }

        let Some(stats) = self.cargar_stats(&chat_id, &target_month) else {
            let mes = if target_month.is_empty() {
                "este mes"
            } else {
                &target_month
            };
            return ctx.reply(&format!("📂 No hay datos para {mes}."));
        };

        let uptime = self.uptime_texto(&stats, &target_month, (self.now)());
        let limite = self.limite(ctx);
        let titulo = titulo_de(categoria);
        let mes = if target_month.is_empty() {
            "Mes Actual".to_string()
        } else {
            target_month.clone()
        };

        let mut entradas: Vec<(String, TopUsuario, i64)> = stats
            .users
            .iter()
            .map(|(id, user)| (id.clone(), user.clone(), valor(user, categoria)))
            .collect();
        entradas.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        entradas.truncate(limite);

        let mut b = format!(
            "📊 *{titulo}*\n👥 Mostrando top {limite} (50% del grupo)\n📅 Fecha: {mes}{uptime}\n\n"
        );
        let mut pos = 1;
        for (_, user, v) in &entradas {
            if *v <= 0 {
                continue;
            }
            let medalla = match pos {
                1 => "🥇".to_string(),
                2 => "🥈".to_string(),
                3 => "🥉".to_string(),
                n => format!("{n}."),
            };
            b.push_str(&format!("{medalla} {}: {}\n", user.name, formato_miles(*v)));
            pos += 1;
        }
        ctx.reply(&b)
    }
}

impl Top {
    fn heartbeat(&self) {
        let grupos = self.active_groups();
        if grupos.is_empty() {
            return;
        }
        let _guard = whatsbot_core::lock(&self.stats_mu);
        for chat_id in grupos {
            let mut stats = self.cargar_stats(&chat_id, "").unwrap_or_default();
            stats.uptime_minutos += TOP_HEARTBEAT_MINUTOS;
            let _ = self.guardar_stats(&chat_id, &stats);
        }
    }
}

fn parse_mes(mes: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&format!("{mes}-01"), "%Y-%m-%d").ok()
}

/// Prefijos leídos de un `config.json` (o los por defecto).
fn prefijos_desde(ruta: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Cfg {
        #[serde(default)]
        prefixes: Vec<String>,
    }
    let mut prefijos = vec![",".to_string(), "!".to_string(), "/".to_string()];
    if let Ok(cfg) = paths::read_json::<Cfg>(ruta) {
        if !cfg.prefixes.is_empty() {
            prefijos = cfg.prefixes;
        }
    }
    prefijos
}

fn nombre_generico(nombre: &str) -> bool {
    nombre.is_empty() || nombre == "Usuario" || nombre == "Anónimo"
}

fn valor(u: &TopUsuario, categoria: &str) -> i64 {
    match categoria {
        "sticker" => u.sticker,
        "image" => u.image,
        "video" => u.video,
        "audio" => u.audio,
        "reaction" => u.reaction,
        "char" => u.char,
        _ => u.msg,
    }
}

fn categoria_de(arg: &str) -> Option<&'static str> {
    Some(match arg {
        "mensajes" | "msg" => "msg",
        "stickers" | "sticker" => "sticker",
        "imagenes" | "imagen" | "fotos" => "image",
        "videos" | "video" => "video",
        "reacciones" | "reaccion" => "reaction",
        "caracteres" | "letras" | "char" | "texto" => "char",
        "audios" | "audio" | "notas" | "vn" => "audio",
        _ => return None,
    })
}

fn titulo_de(categoria: &str) -> &'static str {
    match categoria {
        "sticker" => "👾 Top Stickers",
        "image" => "📸 Top Imágenes",
        "video" => "🎥 Top Videos",
        "audio" => "🎤 Top Audios",
        "reaction" => "❤️ Top Reacciones",
        "char" => "📝 Top Caracteres",
        "msg" => "💬 Top Mensajes",
        _ => "Top",
    }
}

pub(crate) fn formato_miles(n: i64) -> String {
    let s = n.to_string();
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest.to_string()),
        None => (false, s),
    };
    let mut partes = Vec::new();
    let mut resto = s.as_str();
    while resto.len() > 3 {
        partes.insert(0, resto[resto.len() - 3..].to_string());
        resto = &resto[..resto.len() - 3];
    }
    partes.insert(0, resto.to_string());
    let out = partes.join(".");
    if neg { format!("-{out}") } else { out }
}

/// Directorio de estadísticas (para el binario).
pub fn stats_dir() -> PathBuf {
    paths::data_path(&["assets", "statistics"])
}

/// Ruta de un archivo de estadísticas mensual (para el binario y tests).
pub fn stats_path_for(dir: &Path, chat_id: &str, mes: &str) -> PathBuf {
    dir.join(format!("{chat_id}_{mes}.json"))
}

/// JID de grupo mínimo para tests.
pub fn group_jid(user: &str) -> Jid {
    Jid::new(user, whatsbot_core::jid::GROUP_SERVER)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use chrono::TimeZone;

    fn ahora_fijo() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap()
    }

    fn ctx_grupo(c: &Arc<Capture>, command: &str, args: &[&str]) -> Context {
        let mut ctx = c.ctx(command, args);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: group_jid("1205"),
                sender: whatsbot_core::Jid::new(
                    "584141234567",
                    whatsbot_core::jid::DEFAULT_USER_SERVER,
                ),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn top_commands() {
        assert_eq!(
            Top::new().commands(),
            vec!["ongrup".to_string(), "top".to_string()]
        );
    }

    #[test]
    fn top_formato_miles() {
        for (entrada, want) in [
            (0, "0"),
            (999, "999"),
            (1000, "1.000"),
            (1234567, "1.234.567"),
        ] {
            assert_eq!(formato_miles(entrada), want, "entrada={entrada}");
        }
    }

    #[test]
    fn top_stats_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = "1205@g.us";
        top.guardar_activos(&[chat.to_string()]).unwrap();
        assert!(top.active_groups().iter().any(|g| g == chat));

        top.update_stats(chat, "584141234567@s.whatsapp.net", "msg", "Ana", 3);
        top.update_stats(chat, "584141234567@s.whatsapp.net", "char", "Ana", 10);
        let stats = top.cargar_stats(chat, "").expect("stats cargadas");
        let user = &stats.users["584141234567@s.whatsapp.net"];
        assert_eq!(user.msg, 3);
        assert_eq!(user.char, 10);
        assert_eq!(user.name, "Ana");
    }

    #[test]
    fn top_activar() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let c = Arc::new(Capture::default());
        top.handle(&ctx_grupo(&c, "ongrup", &[])).unwrap();
        assert!(c.texts()[0].contains("Estadísticas activadas"));
        assert!(top.active_groups().iter().any(|g| g == "1205@g.us"));

        let c2 = Arc::new(Capture::default());
        top.handle(&ctx_grupo(&c2, "ongrup", &[])).unwrap();
        assert!(c2.texts()[0].contains("ya están activas"));
    }

    #[test]
    fn top_ranking() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = "1205@g.us";
        let mut stats = TopStats {
            uptime_minutos: 60,
            ..Default::default()
        };
        stats.users.insert(
            "a@s.whatsapp.net".into(),
            TopUsuario {
                name: "Ana".into(),
                msg: 1234,
                ..Default::default()
            },
        );
        stats.users.insert(
            "b@s.whatsapp.net".into(),
            TopUsuario {
                name: "Luis".into(),
                msg: 50,
                ..Default::default()
            },
        );
        paths::write_json(&stats_path_for(dir.path(), chat, "2026-01"), &stats).unwrap();

        let c = Arc::new(Capture::default());
        top.handle(&ctx_grupo(&c, "top", &["2026-01", "mensajes"]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        for want in [
            "Top Mensajes",
            "2026-01",
            "🥇 Ana: 1.234",
            "🥈 Luis: 50",
            "Uptime Bot",
        ] {
            assert!(texts[0].contains(want), "texto sin {want:?}:\n{}", texts[0]);
        }
    }

    #[test]
    fn top_sin_datos() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let c = Arc::new(Capture::default());
        top.handle(&ctx_grupo(&c, "top", &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No hay datos"));
    }

    #[test]
    fn top_es_comando_stats() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        for (texto, want) in [
            (",top", true),
            (",ongrup", true),
            ("!top mensajes", true),
            ("hola", false),
            (",otro", false),
        ] {
            assert_eq!(top.es_comando_stats(texto), want, "texto={texto:?}");
        }
    }

    #[test]
    fn top_stats_path() {
        let dir = std::path::Path::new("/tmp/stats");
        assert_eq!(
            stats_path_for(dir, "1205@g.us", "2026-11"),
            std::path::Path::new("/tmp/stats").join("1205@g.us_2026-11.json")
        );
    }

    use whatsbot_core::Message;
    use whatsbot_core::message::{MediaMessage, ReactionMessage};

    fn recibido(chat: Jid, sender: Jid, message: Message) -> ReceivedMessage {
        ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat,
                sender,
                ..Default::default()
            },
            message,
        }
    }

    #[test]
    fn top_default_y_stats_dir() {
        assert_eq!(Top::default().commands().len(), 2);
        assert!(stats_dir().ends_with("statistics"));
    }

    #[test]
    fn top_prefijos_desde_config() {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("config.json");
        let por_defecto = vec![",".to_string(), "!".to_string(), "/".to_string()];
        assert_eq!(prefijos_desde(&ruta), por_defecto);
        std::fs::write(&ruta, br#"{"prefixes": ["$"]}"#).unwrap();
        assert_eq!(prefijos_desde(&ruta), vec!["$".to_string()]);
        std::fs::write(&ruta, br#"{"prefixes": []}"#).unwrap();
        assert_eq!(prefijos_desde(&ruta), por_defecto);
        std::fs::write(&ruta, b"no json").unwrap();
        assert_eq!(prefijos_desde(&ruta), por_defecto);
    }

    #[test]
    fn top_uptime_texto_bordes() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        assert_eq!(top.uptime_texto(&TopStats::default(), "", (top.now)()), "");

        let stats = TopStats {
            uptime_minutos: 60,
            ..Default::default()
        };
        let t = top.uptime_texto(&stats, "2026-01", (top.now)());
        assert!(
            t.contains("Uptime Bot") && t.contains("60 min activos"),
            "{t}"
        );

        // Mes irreconocible: minutos posibles = 1 → se recorta al 100 %.
        let t = top.uptime_texto(&stats, "nope", (top.now)());
        assert!(t.contains("100.00%"), "{t}");

        // Sin mes y justo al inicio del mes: posibles = 0 → mínimo 1.
        let inicio = Local.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let top0 = Top::with(dir.path(), move || inicio);
        let t = top0.uptime_texto(&stats, "", (top0.now)());
        assert!(t.contains("100.00%"), "{t}");
    }

    #[test]
    fn top_update_stats_tipos_y_grupo_inactivo() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        top.update_stats("1205@g.us", "u@s.whatsapp.net", "msg", "N", 1);
        assert!(
            top.cargar_stats("1205@g.us", "").is_none(),
            "grupo inactivo"
        );

        top.guardar_activos(&["1205@g.us".to_string()]).unwrap();
        for tipo in [
            "msg", "sticker", "image", "video", "audio", "reaction", "char", "otro",
        ] {
            top.update_stats("1205@g.us", "u@s.whatsapp.net", tipo, "N", 2);
        }
        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        let u = &stats.users["u@s.whatsapp.net"];
        assert_eq!(
            (
                u.msg, u.sticker, u.image, u.video, u.audio, u.reaction, u.char
            ),
            (2, 2, 2, 2, 2, 2, 2)
        );
        assert_eq!(u.name, "N");

        // Nombre genérico no pisa el existente.
        top.update_stats("1205@g.us", "u@s.whatsapp.net", "msg", "Usuario", 1);
        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        assert_eq!(stats.users["u@s.whatsapp.net"].name, "N");
    }

    #[test]
    fn top_procesar_mensaje_tipos() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = group_jid("1205");
        let a = Jid::new("111", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let b = Jid::new("222", whatsbot_core::jid::DEFAULT_USER_SERVER);

        // No es grupo / grupo no activo.
        top.procesar_mensaje(
            None,
            &recibido(
                Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                a.clone(),
                Message::text("x"),
            ),
        );
        top.procesar_mensaje(None, &recibido(chat.clone(), a.clone(), Message::text("x")));
        assert!(top.cargar_stats("1205@g.us", "").is_none());

        top.guardar_activos(&[chat.to_string()]).unwrap();
        let mut r = recibido(chat.clone(), a.clone(), Message::text("hola"));
        r.info.push_name = "Ana".into();
        top.procesar_mensaje(None, &r);
        top.procesar_mensaje(
            None,
            &recibido(chat.clone(), b.clone(), Message::text("ey")),
        );
        for message in [
            Message {
                sticker: Some(MediaMessage::default()),
                ..Default::default()
            },
            Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            },
            Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            },
            Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            },
            Message {
                reaction: Some(ReactionMessage::default()),
                ..Default::default()
            },
        ] {
            top.procesar_mensaje(None, &recibido(chat.clone(), a.clone(), message));
        }

        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        let ua = &stats.users["111@s.whatsapp.net"];
        assert_eq!(ua.name, "Ana");
        assert_eq!((ua.msg, ua.char), (1, 4));
        assert_eq!(
            (ua.sticker, ua.image, ua.video, ua.audio, ua.reaction),
            (1, 1, 1, 1, 1)
        );
        let ub = &stats.users["222@s.whatsapp.net"];
        // El nombre genérico "Usuario" no se persiste.
        assert_eq!((ub.msg, ub.name.as_str()), (1, ""));
    }

    #[test]
    fn top_procesar_mensaje_comandos_y_largos() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = group_jid("1205");
        let a = Jid::new("111", whatsbot_core::jid::DEFAULT_USER_SERVER);
        top.guardar_activos(&[chat.to_string()]).unwrap();

        top.procesar_mensaje(
            None,
            &recibido(chat.clone(), a.clone(), Message::text(",top")),
        );
        top.procesar_mensaje(
            None,
            &recibido(chat, a, Message::text("x".repeat(TOP_MAX_CHARS + 1))),
        );
        assert!(
            top.cargar_stats("1205@g.us", "").is_none(),
            "nada se contabilizó"
        );
    }

    #[test]
    fn top_procesar_mensaje_spam() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = group_jid("1205");
        top.guardar_activos(&[chat.to_string()]).unwrap();
        let d = Jid::new("999", whatsbot_core::jid::DEFAULT_USER_SERVER);
        for _ in 0..7 {
            top.procesar_mensaje(None, &recibido(chat.clone(), d.clone(), Message::text("")));
        }
        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        assert_eq!(
            stats.users["999@s.whatsapp.net"].msg, 5,
            "corta desde el sexto"
        );

        // Otro usuario reinicia el contador.
        let otro = Jid::new("888", whatsbot_core::jid::DEFAULT_USER_SERVER);
        top.procesar_mensaje(None, &recibido(chat, otro, Message::text("")));
        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        assert_eq!(stats.users["888@s.whatsapp.net"].msg, 1);
    }

    #[test]
    fn top_procesar_mensaje_from_me() {
        use crate::testutil::RecordingTransport;

        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = group_jid("1205");
        top.guardar_activos(&[chat.to_string()]).unwrap();
        let mut r = recibido(
            chat,
            Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
            Message::text("hola"),
        );
        r.info.is_from_me = true;

        let propio = Jid::new("584000000000", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let t = RecordingTransport::new(Some(propio));
        top.procesar_mensaje(Some(&t), &r);
        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        assert_eq!(stats.users["584000000000@s.whatsapp.net"].name, "Bot");

        // Sin transporte no hay identidad propia conocida.
        top.procesar_mensaje(None, &r);
        let stats = top.cargar_stats("1205@g.us", "").unwrap();
        assert!(stats.users.contains_key("@s.whatsapp.net"));
    }

    #[test]
    fn top_limite_por_participantes() {
        use crate::testutil::RecordingTransport;

        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_grupo(&c, "top", &[]);
        assert_eq!(top.limite(&ctx), 10, "sin transporte");

        let t = RecordingTransport {
            grupo: whatsbot_core::transport::GroupInfo {
                participants: vec![Default::default(); 5],
                ..Default::default()
            },
            ..RecordingTransport::new(None)
        };
        ctx.transport = Some(Arc::new(t));
        assert_eq!(top.limite(&ctx), 3);
    }

    #[test]
    fn top_handle_bordes() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let c = Arc::new(Capture::default());

        // Chat privado: no hace nada.
        let mut ctx = ctx_grupo(&c, "top", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        top.handle(&ctx).unwrap();
        assert!(c.texts().is_empty() && c.reactions().is_empty());

        // Mes pedido sin datos.
        top.handle(&ctx_grupo(&c, "top", &["2026-02"])).unwrap();
        assert!(c.texts()[0].contains("No hay datos para 2026-02"));

        // Error al guardar la activación (el directorio es un fichero).
        let archivo = dir.path().join("no-dir");
        std::fs::write(&archivo, b"x").unwrap();
        let top_roto = Top::with(&archivo, ahora_fijo);
        let c2 = Arc::new(Capture::default());
        top_roto.handle(&ctx_grupo(&c2, "ongrup", &[])).unwrap();
        assert_eq!(c2.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn top_ranking_medallas_y_ceros() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        let chat = "1205@g.us";
        let mut stats = TopStats::default();
        for (i, (nombre, msg)) in [
            ("Ana", 40),
            ("Luis", 30),
            ("Eva", 20),
            ("Sol", 10),
            ("Cero", 0),
        ]
        .into_iter()
        .enumerate()
        {
            stats.users.insert(
                format!("{i}@s.whatsapp.net"),
                TopUsuario {
                    name: nombre.into(),
                    msg,
                    ..Default::default()
                },
            );
        }
        paths::write_json(&stats_path_for(dir.path(), chat, "2026-01"), &stats).unwrap();

        let c = Arc::new(Capture::default());
        top.handle(&ctx_grupo(&c, "top", &["2026-01", "mensajes"]))
            .unwrap();
        let texto = &c.texts()[0];
        for want in ["🥇 Ana", "🥈 Luis", "🥉 Eva", "4. Sol"] {
            assert!(texto.contains(want), "texto sin {want:?}:\n{texto}");
        }
        assert!(!texto.contains("Cero"), "los ceros no aparecen:\n{texto}");

        // Categoría sin datos: responde igualmente con el título.
        let c = Arc::new(Capture::default());
        top.handle(&ctx_grupo(&c, "top", &["2026-01", "stickers"]))
            .unwrap();
        assert!(c.texts()[0].contains("Top Stickers"));
    }

    #[test]
    fn top_heartbeat() {
        let dir = tempfile::tempdir().unwrap();
        let top = Top::with(dir.path(), ahora_fijo);
        top.heartbeat();
        assert!(!dir.path().join("active_groups.json").exists());

        top.guardar_activos(&["1205@g.us".to_string()]).unwrap();
        top.heartbeat();
        assert_eq!(
            top.cargar_stats("1205@g.us", "").unwrap().uptime_minutos,
            TOP_HEARTBEAT_MINUTOS
        );
    }

    #[test]
    fn top_valor_titulo_y_categoria() {
        let u = TopUsuario {
            msg: 1,
            sticker: 2,
            image: 3,
            video: 4,
            audio: 5,
            reaction: 6,
            char: 7,
            ..Default::default()
        };
        assert_eq!(valor(&u, "sticker"), 2);
        assert_eq!(valor(&u, "image"), 3);
        assert_eq!(valor(&u, "video"), 4);
        assert_eq!(valor(&u, "audio"), 5);
        assert_eq!(valor(&u, "reaction"), 6);
        assert_eq!(valor(&u, "char"), 7);
        assert_eq!(valor(&u, "otro"), 1);
        for (cat, titulo) in [
            ("sticker", "👾 Top Stickers"),
            ("image", "📸 Top Imágenes"),
            ("video", "🎥 Top Videos"),
            ("audio", "🎤 Top Audios"),
            ("reaction", "❤️ Top Reacciones"),
            ("char", "📝 Top Caracteres"),
            ("msg", "💬 Top Mensajes"),
            ("x", "Top"),
        ] {
            assert_eq!(titulo_de(cat), titulo);
        }
        for (arg, cat) in [
            ("mensajes", "msg"),
            ("stickers", "sticker"),
            ("fotos", "image"),
            ("videos", "video"),
            ("reaccion", "reaction"),
            ("texto", "char"),
            ("vn", "audio"),
        ] {
            assert_eq!(categoria_de(arg), Some(cat));
        }
        assert_eq!(categoria_de("nada"), None);
        assert_eq!(formato_miles(-1234), "-1.234");
    }
}
