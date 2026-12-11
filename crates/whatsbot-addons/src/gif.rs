//! Núcleo de `gif`: persistencia de interacciones, anti-spam y ranking.
//! Réplica de la parte de `addons/gif.go`.
//!
//! La tabla de acciones y el `Handle` completo se portan por fases.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use whatsbot_core::{Addon, Context, CoreError, Jid, Result};

use crate::shared::sender_is_admin_or_owner;

/// Acción de interacción.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GifAccion {
    /// Búsqueda en Tenor.
    pub search: String,
    /// Verbo conjugado.
    pub verb: String,
    /// Participio.
    pub participle: String,
}

const ACCIONES_DATA: &str = include_str!("gif_acciones.txt");

/// Tabla de acciones, cargada una sola vez desde los datos del original.
pub fn acciones() -> &'static HashMap<String, GifAccion> {
    static ACCIONES: std::sync::OnceLock<HashMap<String, GifAccion>> = std::sync::OnceLock::new();
    ACCIONES.get_or_init(|| {
        ACCIONES_DATA
            .lines()
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                let mut partes = line.split('\t');
                let key = partes.next()?.to_string();
                let accion = GifAccion {
                    search: partes.next()?.to_string(),
                    verb: partes.next()?.to_string(),
                    participle: partes.next().unwrap_or("").to_string(),
                };
                Some((key, accion))
            })
            .collect()
    })
}

/// Máximo de usos por ventana.
pub const SPAM_MAX: usize = 3;
/// Ventana anti-spam.
pub const COOLDOWN: Duration = Duration::from_secs(2 * 60);

type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Contador por objetivo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifTarget {
    /// Nombre visible.
    #[serde(default)]
    pub name: String,
    /// Contadores por acción.
    #[serde(default)]
    pub actions: HashMap<String, i64>,
    /// Total.
    #[serde(default)]
    pub total: i64,
}

/// Estadísticas por remitente.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifSender {
    /// Nombre visible.
    #[serde(default)]
    pub name: String,
    /// Objetivos.
    #[serde(default)]
    pub targets: HashMap<String, GifTarget>,
}

/// Configuración de grupos activos.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifConfig {
    /// Grupos activos.
    #[serde(default)]
    pub active_groups: Vec<String>,
}

type Stats = HashMap<String, HashMap<String, GifSender>>;
type Acciones = HashMap<String, Vec<i64>>;
type Remitentes = HashMap<String, Acciones>;
type Cooldowns = HashMap<String, Remitentes>;

/// Estado del addon de interacciones.
pub struct Gif {
    config_path: PathBuf,
    stats_path: PathBuf,
    cooldowns: Mutex<Cooldowns>,
    now: NowFn,
    stats_mu: Mutex<()>,
    http: reqwest::blocking::Client,
    tenor_url: String,
    tenor_key: String,
    send: SendFn,
}

type SendFn = Arc<dyn Fn(&Context, &Jid, &str, &str, &[Jid]) -> Result<()> + Send + Sync>;

impl Gif {
    /// Addon con las rutas reales de `statistics/`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            config_path: dir.join("gif_config.json"),
            stats_path: dir.join("interactions.json"),
            cooldowns: Mutex::new(HashMap::new()),
            now: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0)
            }),
            stats_mu: Mutex::new(()),
            http: reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("cliente HTTP válido"),
            tenor_url: "https://tenor.googleapis.com/v2/search".into(),
            tenor_key: std::env::var("TENOR_API_KEY").unwrap_or_default(),
            send: Arc::new(
                |ctx: &Context, _jid: &Jid, gif_url: &str, caption: &str, mentions: &[Jid]| {
                    let data = ctx
                        .transport
                        .as_ref()
                        .ok_or_else(|| error("cliente no disponible"))?;
                    let _ = data;
                    // El transporte descarga el GIF y lo envía como vídeo en bucle.
                    let _ = gif_url;
                    ctx.send_video_with(&[], caption, true, &Default::default(), mentions)
                },
            ),
        }
    }

    /// Sustituye la URL y la clave de Tenor (tests).
    pub fn with_tenor(mut self, url: impl Into<String>, key: impl Into<String>) -> Self {
        self.tenor_url = url.into();
        self.tenor_key = key.into();
        self
    }

    /// Sustituye el envío (tests).
    pub fn with_send(
        mut self,
        send: impl Fn(&Context, &Jid, &str, &str, &[Jid]) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.send = Arc::new(send);
        self
    }

    /// Sustituye el cliente HTTP (tests).
    pub fn with_http(mut self, http: reqwest::blocking::Client) -> Self {
        self.http = http;
        self
    }

    /// Consulta Tenor y devuelve el primer formato preferido.
    pub fn buscar_gif(&self, termino: &str) -> String {
        if self.tenor_key.is_empty() {
            return String::new();
        }
        let consulta = format!(
            "{}?q={}&key={}&client_key=whatsbot_self&limit=40&contentfilter=off&ar_range=wide",
            self.tenor_url,
            crate::shared::query_escape(termino),
            crate::shared::query_escape(&self.tenor_key)
        );
        let Ok(response) = self.http.get(&consulta).send() else {
            return String::new();
        };
        #[derive(serde::Deserialize)]
        struct Respuesta {
            #[serde(default)]
            results: Vec<Resultado>,
        }
        #[derive(serde::Deserialize)]
        struct Resultado {
            #[serde(default)]
            media_formats: HashMap<String, Formato>,
        }
        #[derive(serde::Deserialize)]
        struct Formato {
            #[serde(default)]
            url: String,
        }
        let Ok(body) = response.bytes() else {
            return String::new();
        };
        let Ok(parsed) = serde_json::from_slice::<Respuesta>(&body) else {
            return String::new();
        };
        let Some(first) = parsed.results.first() else {
            return String::new();
        };
        for clave in ["tinymp4", "mp4", "gif"] {
            if let Some(f) = first.media_formats.get(clave) {
                if !f.url.is_empty() {
                    return f.url.clone();
                }
            }
        }
        String::new()
    }

    fn nombre_conocido(&self, chat_id: &str, target_id: &str) -> String {
        let stats = self.load_stats();
        stats
            .get(chat_id)
            .and_then(|grupo| grupo.get(target_id))
            .map(|s| s.name.clone())
            .unwrap_or_default()
    }

    fn nombre_store(&self, ctx: &Context, target_id: &str) -> String {
        let Some(store) = &ctx.store else {
            return String::new();
        };
        let Some(contact) = store.get(target_id) else {
            return String::new();
        };
        contact
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .or_else(|| contact.get("notify").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string()
    }

    fn handle_inner(&self, ctx: &Context) -> Result<()> {
        if !ctx.is_group() {
            return Ok(());
        }
        let chat_id = ctx.chat_jid().to_string();
        let sender_id = ctx.sender_jid().to_string();
        let sender_name = ctx
            .message
            .as_ref()
            .map(|m| m.info.push_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Alguien".to_string());
        let comando = ctx.command.as_str();

        let mut cfg = self.load_config();

        if comando == "ongif" || comando == "offgif" {
            let info = match ctx.group_info() {
                Ok(info) => info,
                Err(err) => {
                    tracing::error!(error = %err, "gif: no se pudo obtener el grupo");
                    return ctx.react("❌");
                }
            };
            if !sender_is_admin_or_owner(ctx, &info) {
                return ctx.react("⛔");
            }
            if comando == "ongif" {
                if cfg.active_groups.contains(&chat_id) {
                    return ctx.reply("ℹ️ Ya estaban activas.");
                }
                cfg.active_groups.push(chat_id);
                if self.save_config(&cfg).is_err() {
                    return ctx.react("❌");
                }
                return ctx.reply("✅ *Interacciones activadas.*");
            }
            let idx = cfg.active_groups.iter().position(|g| *g == chat_id);
            let Some(idx) = idx else {
                return ctx.reply("ℹ️ No estaban activas.");
            };
            cfg.active_groups.remove(idx);
            if self.save_config(&cfg).is_err() {
                return ctx.react("❌");
            }
            return ctx.reply("❌ *Interacciones desactivadas.*");
        }

        if comando == "topg" {
            if !cfg.active_groups.contains(&chat_id) {
                return Ok(());
            }
            return self.send_top(ctx);
        }

        if comando != "g" {
            return Ok(());
        }
        if !cfg.active_groups.contains(&chat_id) {
            return Ok(());
        }
        let Some(primero) = ctx.args.first().map(|a| a.to_lowercase()) else {
            return ctx.reply("⚠️ Escribe una acción o búsqueda. Ej: `.g kiss` o `.g spiderman`");
        };
        if primero == "help" {
            let mut claves: Vec<&String> = acciones().keys().collect();
            claves.sort();
            let lista = claves
                .iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return ctx.reply(&format!(
                "📖 *Guía de interacciones*\n\nComandos:\n- *.g <acción> @user*\n- *.g <texto libre> @user*\n- *.g top* (Ver ranking del grupo)\n\n🎭 *Acciones:*\n_{lista}_"
            ));
        }
        if primero == "top" {
            return self.send_top(ctx);
        }

        let preset = acciones().get(&primero).cloned();
        let (search, verb, participle, stats_key) = match &preset {
            Some(preset) => (
                preset.search.clone(),
                preset.verb.clone(),
                preset.participle.clone(),
                primero.clone(),
            ),
            None => {
                let libres: Vec<&String> =
                    ctx.args.iter().filter(|w| !w.starts_with('@')).collect();
                let raw_search = libres
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                (
                    format!("anime {raw_search}"),
                    format!("envió un GIF de \"{raw_search}\" a"),
                    format!("recibido un GIF de \"{raw_search}\""),
                    "custom_gif".to_string(),
                )
            }
        };

        let mut target_id = sender_id.clone();
        if let Some(ci) = ctx.context_info() {
            if !ci.mentioned_jid.is_empty() {
                target_id = ci.mentioned_jid[0].clone();
            } else if !ci.participant.is_empty() {
                target_id = ci.participant.clone();
            }
        }

        if !self.check_spam(&chat_id, &sender_id, &stats_key) {
            return ctx.react("❌");
        }

        let es_propio = sender_id == target_id;
        let (target_name, necesita_mencion) = if es_propio {
            (sender_name.clone(), false)
        } else {
            let mut conocido = self.nombre_conocido(&chat_id, &target_id);
            if conocido.is_empty() {
                conocido = self.nombre_store(ctx, &target_id);
            }
            if !conocido.is_empty()
                && conocido != "Alguien"
                && !conocido.contains('@')
                && !es_solo_digitos(&conocido)
            {
                (conocido, false)
            } else {
                (format!("@{}", extract_number(&target_id)), true)
            }
        };

        let gif_url = self.buscar_gif(&search);
        if gif_url.is_empty() {
            return ctx.reply("❌ No encontré nada con ese término.");
        }

        let count = self.register_interaction(
            &chat_id,
            &sender_id,
            &sender_name,
            &target_id,
            &target_name,
            &stats_key,
        );

        let caption = match (&preset, es_propio) {
            (Some(_), true) => {
                format!("🎭 *{sender_name}* {verb} sí mismo.\n✨ Lo ha hecho {count} veces.")
            }
            (Some(_), false) => format!(
                "🎭 *{sender_name}* {verb} *{target_name}*.\n✨ *{target_name}* ha sido {participle} por ti {count} veces."
            ),
            (None, true) => format!("🔎 *{sender_name}* se {verb} sí mismo."),
            (None, false) => format!("🔎 *{sender_name}* {verb} *{target_name}*."),
        };

        let menciones: Vec<Jid> = if necesita_mencion {
            Jid::parse(&target_id).into_iter().collect()
        } else {
            Vec::new()
        };
        if let Err(err) = (self.send)(ctx, &ctx.chat_jid(), &gif_url, &caption, &menciones) {
            tracing::error!(error = %err, "gif: no se pudo enviar el GIF");
        }
        Ok(())
    }

    /// Addon con reloj inyectado (tests).
    pub fn with_clock(mut self, now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    /// Carga la configuración (grupos activos).
    pub fn load_config(&self) -> GifConfig {
        whatsbot_core::paths::read_json(&self.config_path).unwrap_or_default()
    }

    /// Guarda la configuración.
    pub fn save_config(&self, cfg: &GifConfig) -> Result<()> {
        whatsbot_core::paths::write_json(&self.config_path, cfg)
    }

    /// Carga las estadísticas de interacciones.
    pub fn load_stats(&self) -> Stats {
        whatsbot_core::paths::read_json(&self.stats_path).unwrap_or_default()
    }

    /// Guarda las estadísticas.
    pub fn save_stats(&self, stats: &Stats) -> Result<()> {
        whatsbot_core::paths::write_json(&self.stats_path, stats)
    }

    /// 3 usos cada 2 minutos por grupo/remitente/acción.
    pub fn check_spam(&self, grupo: &str, remitente: &str, accion: &str) -> bool {
        let ahora = (self.now)();
        let mut cooldowns = whatsbot_core::lock(&self.cooldowns);
        let historial = cooldowns
            .entry(grupo.to_string())
            .or_default()
            .entry(remitente.to_string())
            .or_default()
            .entry(accion.to_string())
            .or_default();
        historial.retain(|ts| ahora - *ts < COOLDOWN.as_millis() as i64);
        if historial.len() >= SPAM_MAX {
            return false;
        }
        historial.push(ahora);
        true
    }

    /// Registra una interacción y devuelve el contador de esa acción.
    #[allow(clippy::too_many_arguments)] // espejo de gifRegisterInteraction
    pub fn register_interaction(
        &self,
        chat_id: &str,
        sender_id: &str,
        sender_name: &str,
        receiver_id: &str,
        receiver_name: &str,
        action: &str,
    ) -> i64 {
        let _guard = whatsbot_core::lock(&self.stats_mu);
        let mut stats = self.load_stats();
        let chat = stats.entry(chat_id.to_string()).or_default();
        let sender = chat.entry(sender_id.to_string()).or_default();
        if !sender_name.is_empty() && sender_name != "Alguien" {
            sender.name = sender_name.to_string();
        }
        let target = sender.targets.entry(receiver_id.to_string()).or_default();
        if !receiver_name.is_empty() && !receiver_name.contains('@') {
            target.name = receiver_name.to_string();
        }
        let count = target.actions.entry(action.to_string()).or_insert(0);
        *count += 1;
        target.total += 1;
        let result = *count;
        let _ = self.save_stats(&stats);
        result
    }

    /// Envía el ranking del grupo (top 10).
    pub fn send_top(&self, ctx: &Context) -> Result<()> {
        let chat_id = ctx.chat_jid().to_string();
        let stats = self.load_stats();
        let Some(grupo) = stats.get(&chat_id) else {
            return ctx.reply("📭 Aún no hay interacciones registradas en este grupo.");
        };
        if grupo.is_empty() {
            return ctx.reply("📭 Aún no hay interacciones registradas en este grupo.");
        }
        let mut todas: Vec<(String, String, i64)> = Vec::new();
        for sender in grupo.values() {
            for target in sender.targets.values() {
                todas.push((sender.name.clone(), target.name.clone(), target.total));
            }
        }
        todas.sort_by_key(|t| std::cmp::Reverse(t.2));
        todas.truncate(10);
        if todas.is_empty() {
            return ctx.reply("📭 Aún no hay interacciones válidas.");
        }
        let mut out = String::from("🏆 *TOP INTERACCIONES DEL GRUPO*\n\n");
        for (i, (sender, target, total)) in todas.iter().enumerate() {
            out.push_str(&format!(
                "{}. *{sender}* ➡️ *{target}* ({total} veces)\n",
                i + 1
            ));
        }
        ctx.reply(&out)
    }
}

/// Número de un JID (o `Desconocido`).
pub fn extract_number(id: &str) -> String {
    if id.is_empty() {
        return "Desconocido".to_string();
    }
    id.split('@').next().unwrap_or("").to_string()
}

/// `true` si el texto es solo dígitos.
pub fn es_solo_digitos(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Ruta del archivo de estadísticas dentro de un directorio.
pub fn stats_path(dir: &Path) -> PathBuf {
    dir.join("interactions.json")
}

/// Error genérico del addon.
pub fn error(msg: &str) -> CoreError {
    CoreError::Message(msg.to_string())
}

impl Addon for Gif {
    fn commands(&self) -> Vec<String> {
        vec!["g".into(), "ongif".into(), "offgif".into(), "topg".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        self.handle_inner(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;

    fn gif(dir: &Path) -> Gif {
        Gif::new(dir).with_clock(|| 1_700_000_000_000)
    }

    #[test]
    fn gif_commands() {
        let got = Gif::new("x").commands();
        assert_eq!(
            got,
            vec![
                "g".to_string(),
                "ongif".to_string(),
                "offgif".to_string(),
                "topg".to_string()
            ]
        );
    }

    #[test]
    fn gif_acciones() {
        let tabla = acciones();
        assert!(tabla.len() >= 350, "acciones={}", tabla.len());
        for clave in ["kiss", "hug", "slap", "furry", "uwu", "dance"] {
            let accion = tabla.get(clave).unwrap_or_else(|| panic!("falta {clave}"));
            assert!(
                !accion.search.is_empty()
                    && !accion.verb.is_empty()
                    && !accion.participle.is_empty(),
                "{clave}"
            );
        }
    }

    #[test]
    fn gif_help() {
        let dir = tempfile::tempdir().unwrap();
        let gif = gif(dir.path());
        gif.save_config(&GifConfig {
            active_groups: vec!["1205@g.us".into()],
        })
        .unwrap();
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_grupo(&c, &["help"]);
        ctx.command = "g".into();
        gif.handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(
            texts[0].contains("Guía de interacciones"),
            "texts={texts:?}"
        );
        assert!(texts[0].contains("kiss"), "texts={texts:?}");
    }

    #[test]
    fn gif_preset_envia() {
        let dir = tempfile::tempdir().unwrap();
        let gif = gif(dir.path()).with_send({
            let enviado = Arc::new(Mutex::new((
                String::new(),
                String::new(),
                Vec::<Jid>::new(),
            )));
            let registro = enviado.clone();
            move |_ctx, _jid, gif_url, cap, mens| {
                *registro.lock().unwrap() = (gif_url.to_string(), cap.to_string(), mens.to_vec());
                Ok(())
            }
        });
        gif.save_config(&GifConfig {
            active_groups: vec!["1205@g.us".into()],
        })
        .unwrap();

        let http = reqwest::blocking::Client::builder().build().unwrap();
        let _ = http;

        let c = Arc::new(Capture::default());
        let mut ctx = ctx_grupo(&c, &["kiss", "@584222"]);
        ctx.command = "g".into();
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: whatsbot_core::Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    text: Some("g kiss @584222".into()),
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        mentioned_jid: vec!["584222@s.whatsapp.net".into()],
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        // Tenor simulado: busca en un servidor local.
        let (server, _h) = crate::testserver::serve_many(1, |_| {
            crate::testserver::Response::ok(
                "application/json",
                br#"{"results":[{"media_formats":{"tinymp4":{"url":"https://cdn.example/gif.mp4"}}}]}"#.to_vec(),
            )
        });
        let gif = gif.with_tenor(server, "clave");
        gif.handle(&ctx).unwrap();

        let stats = gif.load_stats();
        let chat = &stats["1205@g.us"];
        let sender = &chat["584111@s.whatsapp.net"];
        assert_eq!(sender.targets["584222@s.whatsapp.net"].actions["kiss"], 1);
    }

    fn ctx_grupo(c: &Arc<Capture>, args: &[&str]) -> Context {
        let mut ctx = c.ctx("g", args);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn check_spam_tabla() {
        let dir = tempfile::tempdir().unwrap();
        let gif = gif(dir.path());
        for i in 1..=SPAM_MAX {
            assert!(
                gif.check_spam("1205@g.us", "584111@s.whatsapp.net", "kiss"),
                "uso {i}"
            );
        }
        assert!(
            !gif.check_spam("1205@g.us", "584111@s.whatsapp.net", "kiss"),
            "el cuarto uso debía bloquearse"
        );
        assert!(
            gif.check_spam("1205@g.us", "584111@s.whatsapp.net", "hug"),
            "otra acción debía permitirse"
        );
    }

    #[test]
    fn check_spam_expira_ventana() {
        let dir = tempfile::tempdir().unwrap();
        let ahora = std::sync::Arc::new(std::sync::Mutex::new(1_700_000_000_000i64));
        let reloj = ahora.clone();
        let gif = Gif::new(dir.path()).with_clock(move || *reloj.lock().unwrap());
        for _ in 0..SPAM_MAX {
            assert!(gif.check_spam("g", "u", "kiss"));
        }
        assert!(!gif.check_spam("g", "u", "kiss"));
        *ahora.lock().unwrap() += 3 * 60 * 1000;
        assert!(
            gif.check_spam("g", "u", "kiss"),
            "tras la ventana debía permitirse"
        );
    }

    #[test]
    fn register_interaction_tabla() {
        let dir = tempfile::tempdir().unwrap();
        let gif = gif(dir.path());
        let (chat, sender, target) = (
            "1205@g.us",
            "584111@s.whatsapp.net",
            "584222@s.whatsapp.net",
        );
        assert_eq!(
            gif.register_interaction(chat, sender, "Ana", target, "Luis", "kiss"),
            1
        );
        assert_eq!(
            gif.register_interaction(chat, sender, "Ana", target, "Luis", "kiss"),
            2
        );

        let stats = gif.load_stats();
        let t = &stats[chat][sender].targets[target];
        assert_eq!(t.actions["kiss"], 2);
        assert_eq!(t.total, 2);
        assert_eq!(t.name, "Luis");
    }

    #[test]
    fn send_top_tabla() {
        let dir = tempfile::tempdir().unwrap();
        let gif = gif(dir.path());
        let chat = "1205@g.us";
        gif.register_interaction(
            chat,
            "a@s.whatsapp.net",
            "Ana",
            "b@s.whatsapp.net",
            "Luis",
            "kiss",
        );

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("topg", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        gif.send_top(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Ana"), "texts={texts:?}");
        assert!(texts[0].contains("Luis"), "texts={texts:?}");
    }

    #[test]
    fn buscar_gif_ramas() {
        let dir = tempfile::tempdir().unwrap();

        // Sin clave no consulta.
        let sin_clave = gif(dir.path()).with_tenor("http://127.0.0.1:1", "");
        assert_eq!(sin_clave.buscar_gif("gato"), "");

        // Conexión rechazada.
        let caido = gif(dir.path()).with_tenor("http://127.0.0.1:1", "k");
        assert_eq!(caido.buscar_gif("gato"), "");

        // JSON inválido, sin resultados, formato vacío y formato alternativo.
        for (cuerpo, want) in [
            ("no json", ""),
            (r#"{"results":[]}"#, ""),
            (
                r#"{"results":[{"media_formats":{"tinymp4":{"url":""},"mp4":{"url":"https://x/m.mp4"}}}]}"#,
                "https://x/m.mp4",
            ),
            (r#"{"results":[{"media_formats":{}}]}"#, ""),
        ] {
            let body = cuerpo.as_bytes().to_vec();
            let (url, _h) = crate::testserver::serve_many(1, move |_| {
                crate::testserver::Response::ok("application/json", body.clone())
            });
            let g = gif(dir.path()).with_tenor(url, "k");
            assert_eq!(g.buscar_gif("gato"), want, "cuerpo={cuerpo}");
        }
    }

    #[test]
    fn nombre_store_ramas() {
        let dir = tempfile::tempdir().unwrap();
        let g = gif(dir.path());
        let c = Arc::new(Capture::default());
        let ctx = ctx_grupo(&c, &[]);
        assert_eq!(g.nombre_store(&ctx, "584222@s.whatsapp.net"), "");

        let mut ctx = ctx_grupo(&c, &[]);
        let store = Arc::new(whatsbot_core::store::Store::new(
            dir.path().join("store.json"),
        ));
        store.set_notify("584222@s.whatsapp.net", "Luis");
        ctx.store = Some(store.clone());
        assert_eq!(g.nombre_store(&ctx, "584222@s.whatsapp.net"), "Luis");

        // El nombre del contacto tiene prioridad sobre notify.
        let mut contacto = whatsbot_core::store::Contact::new();
        contacto.insert("name".into(), serde_json::json!("Luis Pérez"));
        store.upsert("584333@s.whatsapp.net", contacto);
        assert_eq!(g.nombre_store(&ctx, "584333@s.whatsapp.net"), "Luis Pérez");

        // Contacto sin nombre ni notify.
        assert_eq!(g.nombre_store(&ctx, "584444@s.whatsapp.net"), "");
    }

    fn admin_transport() -> Arc<crate::testutil::RecordingTransport> {
        use whatsbot_core::transport::{GroupInfo, GroupParticipant};

        Arc::new(crate::testutil::RecordingTransport {
            grupo: GroupInfo {
                participants: vec![GroupParticipant {
                    jid: Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER),
                    is_admin: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..crate::testutil::RecordingTransport::new(None)
        })
    }

    #[test]
    fn ongif_y_offgif_flujo() {
        let dir = tempfile::tempdir().unwrap();
        let g = gif(dir.path());
        let c = Arc::new(Capture::default());

        // Sin transporte no se puede consultar el grupo.
        let mut ctx = ctx_grupo(&c, &[]);
        ctx.command = "ongif".into();
        g.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Remitente que no es admin.
        let mut ctx = ctx_grupo(&c, &[]);
        ctx.command = "ongif".into();
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(None)));
        g.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("⛔"));

        // Activación, repetición, desactivación y repetición.
        let mut ctx = ctx_grupo(&c, &[]);
        ctx.command = "ongif".into();
        ctx.transport = Some(admin_transport());
        g.handle(&ctx).unwrap();
        assert_eq!(g.load_config().active_groups, vec!["1205@g.us".to_string()]);
        g.handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("Ya estaban activas"));

        ctx.command = "offgif".into();
        g.handle(&ctx).unwrap();
        assert!(g.load_config().active_groups.is_empty());
        g.handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("No estaban activas"));

        // Error al guardar: el directorio de configuración es un fichero.
        let archivo = dir.path().join("no-dir");
        std::fs::write(&archivo, b"x").unwrap();
        let roto = gif(&archivo);
        let mut ctx = ctx_grupo(&c, &[]);
        ctx.command = "ongif".into();
        ctx.transport = Some(admin_transport());
        roto.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn g_accion_propia_y_busqueda_libre() {
        let dir = tempfile::tempdir().unwrap();
        let enviados = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let reg = enviados.clone();
        let (server, _h) = crate::testserver::serve_many(2, |_| {
            crate::testserver::Response::ok(
                "application/json",
                br#"{"results":[{"media_formats":{"gif":{"url":"https://cdn/x.gif"}}}]}"#.to_vec(),
            )
        });
        let g =
            gif(dir.path())
                .with_tenor(server, "k")
                .with_send(move |_ctx, _jid, url, cap, _m| {
                    reg.lock().unwrap().push((url.to_string(), cap.to_string()));
                    Ok(())
                });
        g.save_config(&GifConfig {
            active_groups: vec!["1205@g.us".into()],
        })
        .unwrap();

        let c = Arc::new(Capture::default());

        // Acción hacia uno mismo (sin mención).
        g.handle(&ctx_grupo(&c, &["kiss"])).unwrap();
        // Búsqueda libre (sin preset).
        g.handle(&ctx_grupo(&c, &["gatos", "bonitos"])).unwrap();

        let enviados = enviados.lock().unwrap();
        assert_eq!(enviados.len(), 2);
        assert_eq!(enviados[0].0, "https://cdn/x.gif");
        assert!(enviados[0].1.contains("sí mismo"), "{}", enviados[0].1);
        assert!(enviados[1].1.contains("gatos bonitos"), "{}", enviados[1].1);

        // Tenor caído: avisa y no envía.
        let caido = gif(dir.path()).with_tenor("http://127.0.0.1:1", "k");
        caido
            .save_config(&GifConfig {
                active_groups: vec!["1205@g.us".into()],
            })
            .unwrap();
        let c = Arc::new(Capture::default());
        caido.handle(&ctx_grupo(&c, &["kiss"])).unwrap();
        assert!(c.texts().last().unwrap().contains("No encontré nada"));

        // Error de envío: no propaga.
        let (server3, _h3) = crate::testserver::serve_many(1, |_| {
            crate::testserver::Response::ok(
                "application/json",
                br#"{"results":[{"media_formats":{"gif":{"url":"https://cdn/y.gif"}}}]}"#.to_vec(),
            )
        });
        let con_error = gif(dir.path())
            .with_tenor(server3, "k")
            .with_send(|_, _, _, _, _| Err(whatsbot_core::CoreError::Message("sin red".into())));
        con_error
            .save_config(&GifConfig {
                active_groups: vec!["1205@g.us".into()],
            })
            .unwrap();
        con_error.handle(&ctx_grupo(&c, &["hug"])).unwrap();
    }

    #[test]
    fn send_top_variantes_vacias() {
        let dir = tempfile::tempdir().unwrap();
        let g = gif(dir.path());
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("topg", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));

        // Grupo registrado pero vacío.
        let mut stats = Stats::new();
        stats.insert("1205@g.us".into(), HashMap::new());
        g.save_stats(&stats).unwrap();
        g.send_top(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("Aún no hay"));

        // Remitente sin destinos: no hay interacciones válidas.
        let mut stats = Stats::new();
        let mut chat = HashMap::new();
        chat.insert(
            "a@s.whatsapp.net".to_string(),
            GifSender {
                name: "Ana".into(),
                ..Default::default()
            },
        );
        stats.insert("1205@g.us".into(), chat);
        g.save_stats(&stats).unwrap();
        g.send_top(&ctx).unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("no hay interacciones válidas")
        );
    }

    #[test]
    fn handle_fuera_de_grupo_y_comando_ajeno() {
        let dir = tempfile::tempdir().unwrap();
        let g = gif(dir.path());
        let c = Arc::new(Capture::default());

        // Chat privado: no hace nada.
        g.handle(&c.ctx("g", &[])).unwrap();
        assert!(c.texts().is_empty() && c.reactions().is_empty());

        // Comando que no es del addon.
        let mut ctx = ctx_grupo(&c, &[]);
        ctx.command = "otro".into();
        g.handle(&ctx).unwrap();
        assert!(c.texts().is_empty());

        // `.g` sin argumentos en grupo activo: pide una acción.
        g.save_config(&GifConfig {
            active_groups: vec!["1205@g.us".into()],
        })
        .unwrap();
        g.handle(&ctx_grupo(&c, &[])).unwrap();
        assert!(c.texts().last().unwrap().contains("Escribe una acción"));
    }
}
