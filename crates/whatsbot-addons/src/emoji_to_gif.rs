//! `.onreaccion` / `.offreaccion`: activa la reacción con GIF de corazón en
//! grupos. Réplica de `addons/emoji_to_gif.go`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use reqwest::blocking::Client;
use whatsbot_core::message::ReactionMessage;
use whatsbot_core::store::Store;
use whatsbot_core::{Addon, Context, CoreError, ReceivedMessage, Result};

const HEART_EMOJIS: [&str; 7] = ["❤️", "💖", "💕", "💓", "💗", "💘", "💝"];

type PathFn = Arc<dyn Fn() -> PathBuf + Send + Sync>;
type RngFn = Arc<dyn Fn(usize) -> usize + Send + Sync>;

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct EmojiConfig {
    #[serde(default)]
    active_groups: Vec<String>,
}

/// Estadísticas: grupo → remitente → objetivo → veces.
type EmojiStats = std::collections::HashMap<
    String,
    std::collections::HashMap<String, std::collections::HashMap<String, i64>>,
>;

/// Addon de reacciones con GIF.
pub struct EmojiToGif {
    config_path: PathFn,
    stats_path: PathFn,
    http: Client,
    tenor_url: String,
    tenor_key: String,
    rand_int: RngFn,
}

impl EmojiToGif {
    /// Addon con rutas y servicios reales.
    pub fn new() -> Self {
        Self {
            config_path: Arc::new(|| {
                whatsbot_core::paths::data_path(&["statistics", "reacciones_config.json"])
            }),
            stats_path: Arc::new(|| {
                whatsbot_core::paths::data_path(&["statistics", "reacciones_stats.json"])
            }),
            http: Client::builder()
                .timeout(Duration::from_secs(8))
                .build()
                .expect("cliente HTTP válido"),
            tenor_url: "https://tenor.googleapis.com/v2/search".into(),
            tenor_key: std::env::var("TENOR_API_KEY").unwrap_or_default(),
            rand_int: Arc::new(|n| {
                use rand::Rng;
                if n == 0 {
                    0
                } else {
                    rand::rng().random_range(0..n)
                }
            }),
        }
    }

    /// Addon con rutas de configuración y estadísticas inyectadas (tests).
    pub fn with_paths(config: impl Into<PathBuf>, stats: impl Into<PathBuf>) -> Self {
        let config = config.into();
        let stats = stats.into();
        let mut addon = Self::new();
        addon.config_path = Arc::new(move || config.clone());
        addon.stats_path = Arc::new(move || stats.clone());
        addon
    }

    fn load_config(&self) -> EmojiConfig {
        whatsbot_core::paths::read_json(&(self.config_path)()).unwrap_or_default()
    }

    fn save_config(&self, cfg: &EmojiConfig) -> Result<()> {
        whatsbot_core::paths::write_json(&(self.config_path)(), cfg)
    }

    fn load_stats(&self) -> EmojiStats {
        whatsbot_core::paths::read_json(&(self.stats_path)()).unwrap_or_default()
    }

    fn save_stats(&self, stats: &EmojiStats) -> Result<()> {
        whatsbot_core::paths::write_json(&(self.stats_path)(), stats)
    }

    /// Crea los archivos de configuración y estadísticas si faltan.
    pub fn ensure_files(&self) -> Result<()> {
        if let Some(dir) = (self.config_path)().parent() {
            std::fs::create_dir_all(dir)?;
        }
        if !(self.config_path)().exists() {
            self.save_config(&EmojiConfig::default())?;
        }
        if !(self.stats_path)().exists() {
            self.save_stats(&EmojiStats::default())?;
        }
        Ok(())
    }

    /// Procesa una reacción de corazón: acumula estadísticas y envía el GIF.
    pub fn handle_reaction(
        &self,
        ctx: &Context,
        msg: &ReceivedMessage,
        reaction: &ReactionMessage,
        store: Option<&Store>,
    ) {
        let emoji = &reaction.text;
        if emoji.is_empty() {
            return;
        }
        let jid = msg.info.chat.to_string();
        let sender_id = if msg.info.sender.to_string().is_empty() {
            jid.clone()
        } else {
            msg.info.sender.to_string()
        };
        let target_id = if reaction.participant.is_empty() {
            jid.clone()
        } else {
            reaction.participant.clone()
        };

        let cfg = self.load_config();
        let authorized = is_contains(&cfg.active_groups, &jid);
        if !authorized && !msg.info.is_from_me {
            return;
        }
        if !is_heart(emoji) || sender_id == target_id {
            return;
        }

        let mut stats = self.load_stats();
        let grupo = stats.entry(jid.clone()).or_default();
        let remitente = grupo.entry(sender_id).or_default();
        let total = {
            let contador = remitente.entry(target_id.clone()).or_insert(0);
            *contador += 1;
            *contador
        };
        if let Err(err) = self.save_stats(&stats) {
            tracing::warn!(error = %err, "emoji-to-gif: no se pudieron guardar las estadísticas");
        }

        let sender_name = if msg.info.push_name.is_empty() {
            "Alguien".to_string()
        } else {
            msg.info.push_name.clone()
        };
        let mut target_name = "alguien".to_string();
        if let Some(store) = store {
            let name = store.name(&target_id);
            if !name.is_empty() {
                target_name = name;
            }
        }
        if target_name == "alguien" && reaction.from_me {
            target_name = "ti".to_string();
        }

        let Ok(gif_url) = self.roleplay_gif() else {
            return;
        };
        if gif_url.is_empty() {
            return;
        }
        let Ok(data) = self.download(&gif_url) else {
            return;
        };
        if data.is_empty() {
            return;
        }
        let caption = format!(
            "💖 *{sender_name}* se sintió lleno de afecto y le mandó un corazón a *{target_name}*.\n\n✨ (Le ha enviado amor {total} veces)"
        );
        if let Err(err) = ctx.send_video(&data, &caption, true) {
            tracing::warn!(error = %err, "emoji-to-gif: no se pudo enviar el video");
        }
    }

    /// Busca un GIF de rol en Tenor.
    pub fn roleplay_gif(&self) -> Result<String> {
        let url = format!(
            "{}?q={}&key={}&limit=20&contentfilter=low",
            self.tenor_url,
            whatsbot_core::url_encode("genshin wuthering anime cute hug love"),
            whatsbot_core::url_encode(&self.tenor_key)
        );
        let response = self
            .http
            .get(&url)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CoreError::Message(format!("Tenor HTTP {status}")));
        }
        let raw = response
            .bytes()
            .map_err(|err| CoreError::Message(err.to_string()))?;

        #[derive(serde::Deserialize)]
        struct Parsed {
            #[serde(default)]
            results: Vec<Resultado>,
        }
        #[derive(serde::Deserialize)]
        struct Resultado {
            #[serde(default)]
            media_formats: std::collections::HashMap<String, Formato>,
        }
        #[derive(serde::Deserialize)]
        struct Formato {
            #[serde(default)]
            url: String,
        }

        let parsed: Parsed =
            serde_json::from_slice(&raw).map_err(|err| CoreError::Message(err.to_string()))?;
        if parsed.results.is_empty() {
            return Ok(String::new());
        }
        let selected = &parsed.results[(self.rand_int)(parsed.results.len())];
        for name in ["tinymp4", "mp4", "gif"] {
            if let Some(f) = selected.media_formats.get(name) {
                if !f.url.is_empty() {
                    return Ok(f.url.clone());
                }
            }
        }
        Ok(String::new())
    }

    /// Descarga el GIF con límite de tamaño.
    pub fn download(&self, raw_url: &str) -> Result<Vec<u8>> {
        use std::io::Read;
        let response = self
            .http
            .get(raw_url)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!("HTTP {}", response.status())));
        }
        let mut out = Vec::new();
        response
            .take(32 * 1024 * 1024)
            .read_to_end(&mut out)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        Ok(out)
    }
}

impl Default for EmojiToGif {
    fn default() -> Self {
        Self::new()
    }
}

fn index(list: &[String], v: &str) -> Option<usize> {
    list.iter().position(|item| item == v)
}

fn is_contains(list: &[String], v: &str) -> bool {
    index(list, v).is_some()
}

/// `true` si el emoji es un corazón.
pub fn is_heart(emoji: &str) -> bool {
    HEART_EMOJIS.contains(&emoji)
}

impl Addon for EmojiToGif {
    fn commands(&self) -> Vec<String> {
        vec!["onreaccion".into(), "offreaccion".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let jid = ctx.chat_jid().to_string();
        let mut cfg = self.load_config();

        match ctx.command.as_str() {
            "onreaccion" => {
                if !is_contains(&cfg.active_groups, &jid) {
                    cfg.active_groups.push(jid);
                    self.save_config(&cfg)?;
                    return ctx.react("✅");
                }
                ctx.react("👍")
            }
            "offreaccion" => {
                if let Some(idx) = index(&cfg.active_groups, &jid) {
                    cfg.active_groups.remove(idx);
                    self.save_config(&cfg)?;
                    return ctx.react("❌");
                }
                ctx.react("👍")
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    fn ctx_reaccion(c: &Arc<Capture>, command: &str) -> Context {
        let mut ctx = c.ctx(command, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("12345", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("12345", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    fn addon(dir: &std::path::Path) -> EmojiToGif {
        EmojiToGif::with_paths(
            dir.join("reacciones_config.json"),
            dir.join("reacciones_stats.json"),
        )
    }

    #[test]
    fn emoji_commands() {
        assert_eq!(
            EmojiToGif::new().commands(),
            vec!["onreaccion".to_string(), "offreaccion".to_string()]
        );
    }

    #[test]
    fn emoji_on_off() {
        let dir = tempfile::tempdir().unwrap();
        let addon = addon(dir.path());
        let c = Arc::new(Capture::default());
        addon.handle(&ctx_reaccion(&c, "onreaccion")).unwrap();
        let cfg = addon.load_config();
        assert!(is_contains(&cfg.active_groups, "12345@g.us"));

        addon.handle(&ctx_reaccion(&c, "offreaccion")).unwrap();
        let cfg = addon.load_config();
        assert!(!is_contains(&cfg.active_groups, "12345@g.us"));
        assert_eq!(c.reactions(), vec!["✅".to_string(), "❌".to_string()]);
    }

    #[test]
    fn emoji_on_repetido() {
        let dir = tempfile::tempdir().unwrap();
        let addon = addon(dir.path());
        let c = Arc::new(Capture::default());
        addon.handle(&ctx_reaccion(&c, "onreaccion")).unwrap();
        addon.handle(&ctx_reaccion(&c, "onreaccion")).unwrap();
        assert_eq!(c.reactions(), vec!["✅".to_string(), "👍".to_string()]);
    }

    #[test]
    fn emoji_off_sin_sesion() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        addon(dir.path())
            .handle(&ctx_reaccion(&c, "offreaccion"))
            .unwrap();
        assert_eq!(c.reactions(), vec!["👍".to_string()]);
    }

    #[test]
    fn emoji_ensure_files() {
        let dir = tempfile::tempdir().unwrap();
        let addon = EmojiToGif::with_paths(
            dir.path().join("statistics").join("reacciones_config.json"),
            dir.path().join("statistics").join("reacciones_stats.json"),
        );
        addon.ensure_files().unwrap();
        let cfg = addon.load_config();
        assert!(cfg.active_groups.is_empty());
        assert!((addon.stats_path)().exists());
    }

    #[test]
    fn roleplay_gif_elige_formato() {
        use crate::testserver::{Response, serve_many};
        let (server, _h) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"results":[{"media_formats":{"tinymp4":{"url":"https://cdn/a.mp4"},"gif":{"url":"https://cdn/a.gif"}}}]}"#.to_vec(),
            )
        });
        let mut addon = EmojiToGif::new();
        addon.tenor_url = server;
        addon.rand_int = Arc::new(|n| n.saturating_sub(1));
        assert_eq!(addon.roleplay_gif().unwrap(), "https://cdn/a.mp4");

        let (vacio, _h) = serve_many(1, |_| {
            Response::ok("application/json", b"{\"results\":[]}".to_vec())
        });
        let mut addon = EmojiToGif::new();
        addon.tenor_url = vacio;
        assert_eq!(addon.roleplay_gif().unwrap(), "");
    }

    #[test]
    fn descarga_y_error_http() {
        use crate::testserver::{Response, serve_many};
        let (server, _h) = serve_many(1, |_| Response::ok("image/gif", b"gif".to_vec()));
        let addon = EmojiToGif::new();
        assert_eq!(addon.download(&server).unwrap(), b"gif");

        let (error, _h) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        assert!(addon.download(&error).is_err());
    }

    #[test]
    fn reaccion_de_corazon_envia_gif_y_cuenta() {
        use crate::testserver::{Response, serve_many};
        use std::sync::Arc as StdArc;
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReactionMessage, ReceivedMessage};
        use whatsbot_core::store::{Contact, Store};

        let (server, handle) = serve_many(4, |request| {
            if request.contains("cdn") || request.contains("/gif") {
                return Response::ok("image/gif", b"GIFDATA".to_vec());
            }
            let host = request
                .lines()
                .find_map(|l| l.strip_prefix("host: "))
                .unwrap_or("")
                .trim();
            Response::ok(
                "application/json",
                format!(
                    r#"{{"results":[{{"media_formats":{{"tinymp4":{{"url":"http://{host}/gif.mp4"}}}}}}]}}"#
                )
                .into_bytes(),
            )
        });

        let dir = tempfile::tempdir().unwrap();
        let mut addon =
            EmojiToGif::with_paths(dir.path().join("cfg.json"), dir.path().join("stats.json"));
        addon.tenor_url = server;
        addon.rand_int = StdArc::new(|_| 0);
        addon.ensure_files().unwrap();
        addon
            .save_config(&EmojiConfig {
                active_groups: vec!["1205@g.us".into()],
            })
            .unwrap();

        let store = StdArc::new(Store::new(dir.path().join("store.json")));
        let mut fields = Contact::new();
        fields.insert("notify".into(), serde_json::json!("Ana"));
        store.upsert("9999@s.whatsapp.net", fields);

        let c = StdArc::new(Capture::default());
        let mut ctx = c.ctx("onreaccion", &[]);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER),
                push_name: "Luis".into(),
                ..Default::default()
            },
            ..Default::default()
        }));
        let videos: StdArc<std::sync::Mutex<Vec<String>>> =
            StdArc::new(std::sync::Mutex::new(Vec::new()));
        let registro = videos.clone();
        ctx.send_hook = Some(StdArc::new(move |msg: &whatsbot_core::Message| {
            if let Some(video) = &msg.video {
                registro
                    .lock()
                    .unwrap()
                    .push(video.caption.clone().unwrap_or_default());
            }
            Ok(())
        }));

        let msg = ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER),
                push_name: "Luis".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let reaccion = ReactionMessage {
            text: "❤️".into(),
            target_id: "9999@s.whatsapp.net".into(),
            participant: "9999@s.whatsapp.net".into(),
            ..Default::default()
        };

        addon.handle_reaction(&ctx, &msg, &reaccion, Some(&store));
        {
            let videos = videos.lock().unwrap();
            assert_eq!(videos.len(), 1);
            assert!(videos[0].contains("1 veces"), "{videos:?}");
            assert!(videos[0].contains("Ana"), "{videos:?}");
        }

        addon.handle_reaction(&ctx, &msg, &reaccion, Some(&store));
        assert!(videos.lock().unwrap()[1].contains("2 veces"));

        let no_corazon = ReactionMessage {
            text: "👍".into(),
            ..reaccion.clone()
        };
        addon.handle_reaction(&ctx, &msg, &no_corazon, Some(&store));
        assert_eq!(videos.lock().unwrap().len(), 2);
        handle.join().unwrap();
    }

    #[test]
    fn emoji_is_heart() {
        for emoji in HEART_EMOJIS {
            assert!(is_heart(emoji), "{emoji:?} debería ser corazón");
        }
        assert!(!is_heart("👍"));
        assert!(!is_heart(""));
    }
}
