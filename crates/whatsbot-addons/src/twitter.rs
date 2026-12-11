//! `.x` / `.tw` / `.twitter`: descarga tweets con las APIs de embeds
//! (fxtwitter con fallback a vxtwitter). Réplica de `addons/twitter.go`.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use reqwest::blocking::Client;
use serde::Deserialize;
use whatsbot_core::message::VideoMeta;
use whatsbot_core::{Addon, Context, CoreError, Result};

use crate::dl_disk::{DlDisk, WARN_SIZE};

const USER_AGENT: &str = "Mozilla/5.0 (compatible; WhatsBotOnMySelf)";
const MAX_IMAGE: i64 = 20 << 20;
const MAX_API: u64 = 2 << 20;

/// Error de la descarga de tweets.
#[derive(Debug, thiserror::Error)]
pub enum TwitterError {
    /// Tweet privado, borrado o inexistente.
    #[error("tweet privado, borrado o inexistente")]
    NotFound,
    /// Otro error.
    #[error("{0}")]
    Message(String),
}

type TwResult<T> = std::result::Result<T, TwitterError>;
type RunCmdFn = Arc<dyn Fn(&str, &[String]) -> Result<Vec<u8>> + Send + Sync>;

fn msg(err: impl std::fmt::Display) -> TwitterError {
    TwitterError::Message(err.to_string())
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Variant {
    #[serde(default)]
    url: String,
    #[serde(default)]
    bitrate: i64,
    #[serde(default)]
    content_type: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Media {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    full_url: String,
    #[serde(default)]
    original_url: String,
    #[serde(default)]
    content_type: String,
    #[serde(default)]
    thumbnail_url: String,
    #[serde(default)]
    variants: Vec<Variant>,
}

fn name_param_re() -> Regex {
    Regex::new(r"name=[a-zA-Z0-9_-]+").unwrap()
}

fn media_es_video(m: &Media) -> bool {
    let tipo = format!("{} {}", m.kind, m.content_type).to_lowercase();
    if tipo.contains("video") || tipo.contains("gif") || tipo.contains("animated") {
        return true;
    }
    [&m.url, &m.original_url, &m.full_url]
        .iter()
        .any(|u| u.to_lowercase().contains(".mp4"))
}

fn best_url(m: &Media) -> String {
    if !m.variants.is_empty() {
        let mut best = String::new();
        let mut bitrate = -1i64;
        for v in &m.variants {
            if v.url.is_empty() || v.url.contains(".m3u8") {
                continue;
            }
            let ct = v.content_type.to_lowercase();
            if !ct.is_empty() && !ct.contains("mp4") && !ct.contains("video") {
                continue;
            }
            if v.bitrate >= bitrate {
                best = v.url.clone();
                bitrate = v.bitrate;
            }
        }
        if !best.is_empty() {
            return best;
        }
    }
    for u in [&m.url, &m.original_url, &m.full_url] {
        if u.is_empty() {
            continue;
        }
        if media_es_video(m) {
            return u.clone();
        }
        return name_param_re().replace_all(u, "name=orig").to_string();
    }
    String::new()
}

#[derive(Debug, Clone, Default, Deserialize)]
struct MediaBag {
    #[serde(default)]
    all: Vec<Media>,
    #[serde(default)]
    photos_and_videos: Vec<Media>,
    #[serde(default)]
    photos: Vec<Media>,
    #[serde(default)]
    videos: Vec<Media>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Author {
    #[serde(default)]
    name: String,
    #[serde(default)]
    screen_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Tweet {
    #[serde(default)]
    id: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    thumbnail_url: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    full_text: String,
    #[serde(default)]
    author: Author,
    #[serde(default)]
    likes: i64,
    #[serde(default)]
    retweets: i64,
    #[serde(default)]
    replies: i64,
    #[serde(default)]
    views: i64,
    #[serde(default)]
    quote: Option<Box<Tweet>>,
    #[serde(default)]
    media: MediaBag,
    #[serde(default, rename = "tweetID")]
    tweet_id: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    user_name: String,
    #[serde(default)]
    screen_name: String,
    #[serde(default, rename = "mediaURLs")]
    media_urls: Vec<String>,
    #[serde(default, rename = "mediaExtended")]
    media_extended: Vec<Media>,
}

impl Tweet {
    fn texto(&self) -> String {
        if !self.text.is_empty() {
            self.text.clone()
        } else {
            self.full_text.clone()
        }
    }

    fn medias(&self) -> Vec<Media> {
        let mut out: Vec<Media> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let candidatos = self
            .media
            .all
            .iter()
            .chain(self.media.photos_and_videos.iter())
            .chain(self.media.photos.iter())
            .chain(self.media.videos.iter())
            .chain(self.media_extended.iter());
        for m in candidatos {
            let u = best_url(m);
            if !u.is_empty() && seen.insert(u) {
                out.push(m.clone());
            }
        }
        for u in &self.media_urls {
            let m = Media {
                url: u.clone(),
                ..Default::default()
            };
            let key = best_url(&m);
            if !key.is_empty() && seen.insert(key) {
                out.push(m);
            }
        }
        out
    }
}

#[derive(Debug, Default, Deserialize)]
struct ApiResponse {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    tweet: Option<Box<Tweet>>,
    #[serde(flatten)]
    base: Tweet,
}

impl ApiResponse {
    fn result(self) -> Tweet {
        if let Some(tweet) = self.tweet {
            return *tweet;
        }
        let mut t = self.base;
        if t.id.is_empty() {
            t.id = t.tweet_id.clone();
        }
        if t.author.name.is_empty() {
            t.author.name = t.user.clone();
        }
        if t.author.screen_name.is_empty() {
            t.author.screen_name = t.user_name.clone();
        }
        if t.author.screen_name.is_empty() {
            t.author.screen_name = t.screen_name.clone();
        }
        if t.url.is_empty() && !t.id.is_empty() {
            t.url = format!("https://x.com/i/status/{}", t.id);
        }
        t
    }
}

/// Extrae el ID y el usuario de cualquier URL de X/Twitter.
pub fn status_id(raw: &str) -> (String, String) {
    let re = Regex::new(
        r"(?i)https?://(?:www\.|mobile\.)?(?:x\.com|twitter\.com|fxtwitter\.com|vxtwitter\.com|fixupx\.com)/(?:i/(?:web/)?status/|([A-Za-z0-9_]+)/status/)(\d+)",
    )
    .unwrap();
    match re.captures(raw) {
        Some(caps) => (
            caps.get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            caps.get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
        ),
        None => (String::new(), String::new()),
    }
}

fn not_found_text(s: &str) -> bool {
    let s = s.to_lowercase();
    [
        "not found",
        "no encontrado",
        "private",
        "privado",
        "deleted",
        "borrado",
        "unavailable",
        "no longer",
        "does not exist",
        "inexistente",
    ]
    .iter()
    .any(|needle| s.contains(needle))
}

/// Contador compacto (`1.2K`, `3.4M`).
pub fn count(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

/// Caption del tweet.
fn caption(t: &Tweet) -> String {
    let mut nombre = t.author.name.clone();
    if nombre.is_empty() {
        nombre = t.user.clone();
    }
    let mut handle = t.author.screen_name.clone();
    if handle.is_empty() {
        handle = t.user_name.clone();
    }
    let mut lineas = vec![format!("🐦 *{nombre}*")];
    if !handle.is_empty() {
        lineas[0].push_str(&format!(" (@{handle})"));
    }
    let txt = t.texto();
    if !txt.is_empty() {
        lineas.push(String::new());
        lineas.push(txt);
    }
    if let Some(quote) = &t.quote {
        if !quote.texto().is_empty() {
            lineas.push(String::new());
            lineas.push(format!("🔁 *Citado:* {}", quote.texto()));
        }
    }
    let mut metricas = Vec::new();
    if t.likes > 0 {
        metricas.push(format!("❤️ {}", count(t.likes)));
    }
    if t.retweets > 0 {
        metricas.push(format!("🔁 {}", count(t.retweets)));
    }
    if t.replies > 0 {
        metricas.push(format!("💬 {}", count(t.replies)));
    }
    if t.views > 0 {
        metricas.push(format!("👁 {}", count(t.views)));
    }
    if !metricas.is_empty() {
        lineas.push(String::new());
        lineas.push(metricas.join(" · "));
    }
    if !t.url.is_empty() {
        lineas.push(String::new());
        lineas.push(t.url.clone());
    }
    lineas.join("\n")
}

/// Flags del comando.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    /// Forzar imágenes sueltas.
    pub images: bool,
    /// Empaquetar en ZIP.
    pub zip: bool,
    /// Argumentos no-flag.
    pub rest: Vec<String>,
}

/// Interpreta los flags.
pub fn parse_flags(args: &[String]) -> Flags {
    let mut flags = Flags::default();
    for arg in args {
        match arg.trim().to_lowercase().as_str() {
            "-i" | "--img" | "img" | "foto" | "fotos" | "images" => flags.images = true,
            "c" | "zip" | "comp" => flags.zip = true,
            _ => flags.rest.push(arg.clone()),
        }
    }
    flags
}

/// Empaqueta imágenes en un ZIP sin compresión.
pub fn zip_images(images: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (i, data) in images.iter().enumerate() {
            writer
                .start_file(format!("{:02}.jpg", i + 1), options)
                .map_err(|err| CoreError::Message(err.to_string()))?;
            writer
                .write_all(data)
                .map_err(|err| CoreError::Message(err.to_string()))?;
        }
        writer
            .finish()
            .map_err(|err| CoreError::Message(err.to_string()))?;
    }
    Ok(cursor.into_inner())
}

/// Toma el caption dejándolo vacío.
pub fn take_caption(caption: &mut String) -> String {
    std::mem::take(caption)
}

/// Argumentos de remux/recodificado.
pub fn remux_args(input: &str, output: &str, compatible: bool) -> Vec<String> {
    if compatible {
        return vec![
            "-y".into(),
            "-i".into(),
            input.into(),
            "-c".into(),
            "copy".into(),
            "-movflags".into(),
            "+faststart".into(),
            "-an".into(),
            output.into(),
        ];
    }
    vec![
        "-y".into(),
        "-i".into(),
        input.into(),
        "-c:v".into(),
        "libx264".into(),
        "-profile:v".into(),
        "baseline".into(),
        "-level".into(),
        "3.0".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-preset".into(),
        "ultrafast".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-an".into(),
        output.into(),
    ]
}

/// Metadatos de un vídeo obtenidos con ffprobe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoProbe {
    /// Códec.
    pub codec: String,
    /// Formato de píxel.
    pub pix_fmt: String,
    /// Ancho.
    pub width: u32,
    /// Alto.
    pub height: u32,
    /// Segundos.
    pub seconds: u32,
}

/// Addon de descarga de tweets.
pub struct Twitter {
    http: Client,
    api_bases: Vec<String>,
    run_cmd: RunCmdFn,
    disk: DlDisk,
}

impl Twitter {
    /// Addon con HTTP, APIs y ffmpeg reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("cliente HTTP válido"),
            api_bases: vec![
                "https://api.fxtwitter.com/status/".into(),
                "https://api.vxtwitter.com/Twitter/status/".into(),
            ],
            run_cmd: Arc::new(|name, args| {
                let output = std::process::Command::new(name)
                    .args(args)
                    .output()
                    .map_err(|err| CoreError::Message(err.to_string()))?;
                let mut combined = output.stdout;
                combined.extend_from_slice(&output.stderr);
                if !output.status.success() {
                    return Err(CoreError::Message(format!(
                        "{name}: {}: {}",
                        output.status,
                        String::from_utf8_lossy(&combined)
                    )));
                }
                Ok(combined)
            }),
            disk: DlDisk::new(),
        }
    }

    /// Addon con HTTP y bases de API inyectados (tests).
    pub fn with_http(http: Client, api_bases: Vec<String>) -> Self {
        let mut twitter = Self::new();
        twitter.http = http;
        twitter.api_bases = api_bases;
        twitter
    }

    /// Sustituye el ejecutor de comandos (tests).
    pub fn with_run(
        mut self,
        run: impl Fn(&str, &[String]) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.run_cmd = Arc::new(run);
        self
    }

    fn fetch_one(&self, base: &str, status_id: &str) -> TwResult<Tweet> {
        let url = format!("{base}{status_id}");
        let response = self
            .http
            .get(&url)
            .header("User-Agent", USER_AGENT)
            .send()
            .map_err(msg)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            if status == 404 || status == 403 {
                return Err(TwitterError::NotFound);
            }
            return Err(msg(format!("HTTP {status}")));
        }
        let raw = response.bytes().map_err(msg)?;
        let limited = &raw[..raw.len().min(MAX_API as usize)];
        let parsed: ApiResponse = serde_json::from_slice(limited).map_err(msg)?;
        let mut m = parsed.message.clone();
        if m.is_empty() {
            m = parsed.error.clone();
        }
        if parsed.code != 0 && parsed.code != 200 {
            if parsed.code == 404 || parsed.code == 403 || not_found_text(&m) {
                return Err(TwitterError::NotFound);
            }
            return Err(msg(format!("API {}: {m}", parsed.code)));
        }
        if not_found_text(&m) {
            return Err(TwitterError::NotFound);
        }
        let tweet = parsed.result();
        if tweet.texto().is_empty() && tweet.medias().is_empty() {
            return Err(msg("respuesta vacía"));
        }
        Ok(tweet)
    }

    /// Busca el tweet probando todas las APIs.
    fn fetch(&self, status_id: &str) -> TwResult<Tweet> {
        let mut last_err: Option<TwitterError> = None;
        let mut not_found = false;
        for base in &self.api_bases {
            match self.fetch_one(base, status_id) {
                Ok(tweet) => return Ok(tweet),
                Err(TwitterError::NotFound) => {
                    not_found = true;
                    last_err = Some(TwitterError::NotFound);
                }
                Err(err) => last_err = Some(err),
            }
        }
        if not_found {
            return Err(TwitterError::NotFound);
        }
        Err(last_err.unwrap_or_else(|| msg("sin respuesta de las APIs")))
    }

    /// Descarga una URL con límite.
    pub fn download(&self, url: &str, limite: i64) -> Result<Vec<u8>> {
        let response = self
            .http
            .get(url)
            .header("User-Agent", USER_AGENT)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!(
                "HTTP {} al descargar",
                response.status()
            )));
        }
        let mut buf = Vec::new();
        response
            .take(limite as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if buf.len() as i64 > limite {
            return Err(CoreError::Message("archivo demasiado grande".into()));
        }
        Ok(buf)
    }

    fn download_images(&self, items: &[Media]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for m in items {
            if let Ok(data) = self.download(&best_url(m), MAX_IMAGE) {
                if !data.is_empty() {
                    out.push(data);
                }
            }
        }
        out
    }

    fn probe_video(&self, path: &str) -> Result<VideoProbe> {
        let args: Vec<String> = vec![
            "-v".into(),
            "error".into(),
            "-print_format".into(),
            "json".into(),
            "-show_streams".into(),
            "-show_format".into(),
            path.into(),
        ];
        let out = (self.run_cmd)("ffprobe", &args)?;
        #[derive(Deserialize, Default)]
        struct Stream {
            #[serde(default)]
            codec_type: String,
            #[serde(default)]
            codec_name: String,
            #[serde(default)]
            pix_fmt: String,
            #[serde(default)]
            width: u32,
            #[serde(default)]
            height: u32,
            #[serde(default)]
            duration: String,
        }
        #[derive(Deserialize, Default)]
        struct Format {
            #[serde(default)]
            duration: String,
        }
        #[derive(Deserialize, Default)]
        struct Parsed {
            #[serde(default)]
            streams: Vec<Stream>,
            #[serde(default)]
            format: Format,
        }
        let parsed: Parsed =
            serde_json::from_slice(&out).map_err(|err| CoreError::Message(err.to_string()))?;
        let mut probe = VideoProbe::default();
        for stream in parsed.streams {
            if stream.codec_type != "video" {
                continue;
            }
            probe.codec = stream.codec_name;
            probe.pix_fmt = stream.pix_fmt;
            probe.width = stream.width;
            probe.height = stream.height;
            if let Ok(d) = stream.duration.parse::<f64>() {
                probe.seconds = d as u32;
            }
            break;
        }
        if probe.seconds == 0 {
            if let Ok(d) = parsed.format.duration.parse::<f64>() {
                probe.seconds = d as u32;
            }
        }
        Ok(probe)
    }

    /// Reempaqueta o recodifica el vídeo para compatibilidad.
    pub fn prepare_video(&self, data: &[u8]) -> (Vec<u8>, VideoProbe) {
        let dir = std::env::temp_dir().join(format!(
            "twvideo-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        if std::fs::create_dir_all(&dir).is_err() {
            return (data.to_vec(), VideoProbe::default());
        }
        let input = dir.join("in.mp4");
        if std::fs::write(&input, data).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return (data.to_vec(), VideoProbe::default());
        }
        let probe = match self.probe_video(&input.to_string_lossy()) {
            Ok(probe) => probe,
            Err(_) => {
                let _ = std::fs::remove_dir_all(&dir);
                return (data.to_vec(), VideoProbe::default());
            }
        };
        let compatible = probe.codec == "h264" && probe.pix_fmt == "yuv420p";
        let output = dir.join("out.mp4");
        let args = remux_args(
            &input.to_string_lossy(),
            &output.to_string_lossy(),
            compatible,
        );
        if (self.run_cmd)("ffmpeg", &args).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return (data.to_vec(), probe);
        }
        let processed = std::fs::read(&output).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        if processed.is_empty() {
            return (data.to_vec(), probe);
        }
        (processed, probe)
    }

    fn thumbnail(&self, video: &Media, tweet: &Tweet) -> Vec<u8> {
        let thumb_url = if video.thumbnail_url.is_empty() {
            tweet.thumbnail_url.clone()
        } else {
            video.thumbnail_url.clone()
        };
        if thumb_url.is_empty() {
            return Vec::new();
        }
        let data = match self.download(&thumb_url, 4 << 20) {
            Ok(data) if !data.is_empty() => data,
            _ => return Vec::new(),
        };
        let Ok(img) = image::load_from_memory(&data) else {
            return Vec::new();
        };
        let img = if img.width() > 320 || img.height() > 320 {
            let scale = (320.0 / img.width() as f64).min(320.0 / img.height() as f64);
            image::DynamicImage::ImageRgba8(image::imageops::resize(
                &img.to_rgba8(),
                (img.width() as f64 * scale) as u32,
                (img.height() as f64 * scale) as u32,
                image::imageops::FilterType::Lanczos3,
            ))
        } else {
            img
        };
        let mut buf = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 80);
        if encoder.encode_image(&img).is_err() {
            return Vec::new();
        }
        buf
    }

    fn send(&self, ctx: &Context, tweet: &Tweet, flags: &Flags) -> Result<()> {
        let mut medias = tweet.medias();
        if let Some(quote) = &tweet.quote {
            medias.extend(quote.medias());
        }
        let mut caption = caption(tweet);
        if medias.is_empty() {
            return ctx.send_text(&caption);
        }

        let mut videos = Vec::new();
        let mut fotos = Vec::new();
        for m in medias {
            if media_es_video(&m) {
                videos.push(m);
            } else {
                fotos.push(m);
            }
        }

        for video in videos {
            let mut limite = self.disk.send_max;
            if let Ok(budget) = self.disk.budget() {
                if budget < limite {
                    limite = budget;
                }
            }
            let data = match self.download(&best_url(&video), limite) {
                Ok(data) => data,
                Err(err) => {
                    if err.to_string().contains("demasiado grande") {
                        let _ = ctx.send_text(&format!(
                            "📦 El video supera el límite del servidor. Descárgalo directo desde tu teléfono:\n{}",
                            best_url(&video)
                        ));
                    }
                    continue;
                }
            };
            if data.is_empty() {
                continue;
            }
            let es_gif = video.kind.to_lowercase().contains("gif");
            let mut probe = VideoProbe::default();
            let mut data = data;
            if es_gif {
                let (preparado, p) = self.prepare_video(&data);
                probe = p;
                if !preparado.is_empty() {
                    data = preparado;
                }
            }
            if data.len() as i64 > WARN_SIZE {
                ctx.send_document_to(
                    ctx.chat_jid(),
                    &format!("twitter_{}.mp4", tweet.id),
                    &data,
                    None,
                )?;
            } else {
                let meta = VideoMeta {
                    jpeg_thumbnail: self.thumbnail(&video, tweet),
                    width: probe.width,
                    height: probe.height,
                    seconds: probe.seconds,
                };
                ctx.send_video_with_meta(&data, &take_caption(&mut caption), es_gif, &meta)?;
            }
        }

        if fotos.is_empty() {
            return Ok(());
        }
        let images = self.download_images(&fotos);
        if images.is_empty() {
            return Ok(());
        }
        if flags.zip || (images.len() > 4 && !flags.images) {
            let zip = zip_images(&images)?;
            return ctx.send_document_to(
                ctx.chat_jid(),
                &format!("twitter_{}.zip", tweet.id),
                &zip,
                None,
            );
        }
        for (i, data) in images.iter().enumerate() {
            let cap = if i == 0 { caption.as_str() } else { "" };
            ctx.send_image(data, cap)?;
        }
        Ok(())
    }
}

impl Default for Twitter {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Twitter {
    fn commands(&self) -> Vec<String> {
        vec!["x".into(), "tw".into(), "twitter".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let flags = parse_flags(&ctx.args);
        let mut raw = flags.rest.join(" ");
        if raw.trim().is_empty() {
            raw = ctx.raw_text.clone();
        }
        let (id, _user) = status_id(&raw);
        if id.is_empty() {
            return ctx.reply("🐦 Pasa un enlace de X/Twitter: `!x <url>`");
        }
        ctx.react("⏳")?;
        let tweet = match self.fetch(&id) {
            Ok(tweet) => tweet,
            Err(TwitterError::NotFound) => {
                let _ = ctx.react("❌");
                return ctx.reply("❌ El tweet es privado, fue borrado o no existe.");
            }
            Err(err) => {
                eprintln!("❌ [twitter]: {err}");
                let _ = ctx.react("❌");
                return ctx.reply(&format!("❌ No se pudo descargar el tweet: {err}"));
            }
        };
        if let Err(err) = self.send(ctx, &tweet, &flags) {
            eprintln!("❌ [twitter]: {err}");
            let _ = ctx.react("❌");
            return ctx.reply(&format!("❌ No se pudo descargar el tweet: {err}"));
        }
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use image::Rgba;
    use whatsbot_core::Jid;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn jpeg_8x8() -> Vec<u8> {
        let mut img = image::RgbaImage::new(8, 8);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let mut buf = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
        encoder
            .encode_image(&image::DynamicImage::ImageRgba8(img))
            .unwrap();
        buf
    }

    fn ctx_tw(c: &Arc<Capture>, args: &[&str]) -> Context {
        let mut ctx = c.ctx("x", args);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn twitter_parse_url() {
        let casos = [
            ("https://x.com/ana/status/123?s=20", "123"),
            ("https://twitter.com/ana/status/456", "456"),
            ("https://mobile.twitter.com/ana/status/789", "789"),
            ("https://fxtwitter.com/ana/status/111", "111"),
            ("https://vxtwitter.com/ana/status/222", "222"),
            ("https://fixupx.com/ana/status/333", "333"),
            ("mira https://x.com/ana/status/444/photo/1", "444"),
        ];
        for (raw, want) in casos {
            assert_eq!(status_id(raw).0, want, "raw={raw:?}");
        }
        assert!(status_id("https://youtube.com/watch?v=x").0.is_empty());
    }

    #[test]
    fn twitter_zip_usa_store() {
        let data = zip_images(&[b"uno".to_vec(), b"dos".to_vec()]).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).expect("ZIP válido");
        assert_eq!(archive.len(), 2);
        for i in 0..archive.len() {
            let file = archive.by_index(i).unwrap();
            assert_eq!(file.compression(), zip::CompressionMethod::Stored);
        }
    }

    #[test]
    fn twitter_remux_args() {
        let copy_args = remux_args("in.mp4", "out.mp4", true).join(" ");
        for want in ["-c copy", "-movflags +faststart", "-an"] {
            assert!(copy_args.contains(want), "remux sin {want:?}: {copy_args}");
        }
        assert!(!copy_args.contains("libx264"));

        let recode = remux_args("in.mp4", "out.mp4", false).join(" ");
        for want in ["libx264", "baseline", "yuv420p", "ultrafast", "+faststart"] {
            assert!(recode.contains(want), "fallback sin {want:?}: {recode}");
        }
    }

    #[test]
    fn twitter_prepara_video_segun_codec() {
        for (pix_fmt, want_cmd) in [("yuv420p", "-c copy"), ("yuv444p", "libx264")] {
            let comandos = Arc::new(Mutex::new(Vec::<String>::new()));
            let registro = comandos.clone();
            let pix_fmt = pix_fmt.to_string();
            let pix_fmt_closure = pix_fmt.clone();
            let twitter = Twitter::new().with_run(move |name, args| {
                registro.lock().unwrap().push(name.to_string());
                if name == "ffprobe" {
                    return Ok(format!(
                        r#"{{"streams":[{{"codec_type":"video","codec_name":"h264","pix_fmt":"{pix_fmt_closure}","width":720,"height":1280,"duration":"3.5"}}],"format":{{"duration":"3.5"}}}}"#
                    )
                    .into_bytes());
                }
                std::fs::write(args.last().unwrap(), b"procesado").unwrap();
                Ok(Vec::new())
            });

            let (data, probe) = twitter.prepare_video(b"original");
            assert_eq!(data, b"procesado", "pix_fmt={pix_fmt}");
            assert_eq!(probe.codec, "h264");
            assert_eq!((probe.width, probe.height, probe.seconds), (720, 1280, 3));
            let comandos = comandos.lock().unwrap();
            assert_eq!(&*comandos, &["ffprobe".to_string(), "ffmpeg".to_string()]);
            let args = remux_args("in", "out", want_cmd == "-c copy").join(" ");
            assert!(args.contains(want_cmd));
        }
    }

    #[test]
    fn twitter_fallback_vx() {
        let jpeg = jpeg_8x8();
        let (server, handle) = serve_many(4, move |request| {
            if request.starts_with("GET /status/") {
                return Response {
                    status: 500,
                    content_type: "text/plain",
                    body: Vec::new(),
                };
            }
            if request.starts_with("GET /Twitter/status/") {
                let host = host_de(request);
                let json = format!(
                    r#"{{"tweetID":"123","user":"Ana","user_name":"ana","text":"Hola desde X","likes":10,"mediaURLs":["http://{host}/img/0.jpg","http://{host}/img/1.jpg"]}}"#
                );
                return Response::ok("application/json", json.into_bytes());
            }
            Response::ok("image/jpeg", jpeg.clone())
        });

        let twitter = Twitter::with_http(
            cliente(),
            vec![
                format!("{server}/status/"),
                format!("{server}/Twitter/status/"),
            ],
        );
        let c = Arc::new(Capture::default());
        twitter
            .handle(&ctx_tw(&c, &["https://x.com/ana/status/123"]))
            .unwrap();
        handle.join().unwrap();

        let messages = c.messages();
        assert_eq!(messages.len(), 2, "esperaba 2 imágenes");
        for m in &messages {
            assert!(m.image.is_some(), "mensaje no imagen: {m:?}");
        }
        assert!(
            messages[0]
                .image
                .as_ref()
                .and_then(|i| i.caption.clone())
                .unwrap_or_default()
                .contains("Hola desde X")
        );
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn twitter_mas_de_cuatro_va_en_zip() {
        let jpeg = jpeg_8x8();
        let (server, handle) = serve_many(7, move |request| {
            if request.starts_with("GET /status/") {
                return Response {
                    status: 500,
                    content_type: "text/plain",
                    body: Vec::new(),
                };
            }
            if request.starts_with("GET /Twitter/status/") {
                let host = host_de(request);
                let urls: Vec<String> = (0..5)
                    .map(|i| format!("\"http://{host}/img/{i}.jpg\""))
                    .collect();
                let json = format!(
                    r#"{{"tweetID":"123","user":"Ana","text":"x","mediaURLs":[{}]}}"#,
                    urls.join(",")
                );
                return Response::ok("application/json", json.into_bytes());
            }
            Response::ok("image/jpeg", jpeg.clone())
        });

        let twitter = Twitter::with_http(
            cliente(),
            vec![
                format!("{server}/status/"),
                format!("{server}/Twitter/status/"),
            ],
        );
        let c = Arc::new(Capture::default());
        twitter
            .handle(&ctx_tw(&c, &["https://x.com/ana/status/123"]))
            .unwrap();
        handle.join().unwrap();

        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let doc = messages[0].document.as_ref().expect("documento");
        assert_eq!(doc.filename.as_deref(), Some("twitter_123.zip"));
    }

    #[test]
    fn twitter_flag_img_fuerza_imagenes() {
        let jpeg = jpeg_8x8();
        for flag in ["-i", "img", "fotos"] {
            let jpeg = jpeg.clone();
            let (server, handle) = serve_many(7, move |request| {
                if request.starts_with("GET /status/") {
                    return Response {
                        status: 500,
                        content_type: "text/plain",
                        body: Vec::new(),
                    };
                }
                if request.starts_with("GET /Twitter/status/") {
                    let host = host_de(request);
                    let urls: Vec<String> = (0..5)
                        .map(|i| format!("\"http://{host}/img/{i}.jpg\""))
                        .collect();
                    let json = format!(
                        r#"{{"tweetID":"123","user":"Ana","text":"x","mediaURLs":[{}]}}"#,
                        urls.join(",")
                    );
                    return Response::ok("application/json", json.into_bytes());
                }
                Response::ok("image/jpeg", jpeg.clone())
            });
            let twitter = Twitter::with_http(
                cliente(),
                vec![
                    format!("{server}/status/"),
                    format!("{server}/Twitter/status/"),
                ],
            );
            let c = Arc::new(Capture::default());
            twitter
                .handle(&ctx_tw(&c, &[flag, "https://x.com/ana/status/123"]))
                .unwrap();
            handle.join().unwrap();
            let messages = c.messages();
            assert_eq!(messages.len(), 5, "flag {flag}");
            assert!(messages.iter().all(|m| m.image.is_some()), "flag {flag}");
        }
    }

    fn host_de(request: &str) -> String {
        request
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("host")
                    .then(|| value.trim().to_string())
            })
            .unwrap_or_default()
    }

    #[test]
    fn twitter_gif_video_message_con_meta() {
        let jpeg = jpeg_8x8();
        let (server, handle) = serve_many(3, move |request| {
            if request.starts_with("GET /status/") {
                let host = host_de(request);
                let json = format!(
                    r#"{{"tweetID":"123","user":"Ana","text":"gif","mediaExtended":[{{"type":"gif","url":"http://{host}/gif.mp4","thumbnail_url":"http://{host}/thumb.jpg"}}]}}"#
                );
                return Response::ok("application/json", json.into_bytes());
            }
            if request.starts_with("GET /gif.mp4") {
                return Response::ok("video/mp4", b"mp4-original".to_vec());
            }
            Response::ok("image/jpeg", jpeg.clone())
        });

        let ffmpeg_args = Arc::new(Mutex::new(String::new()));
        let registro = ffmpeg_args.clone();
        let twitter = Twitter::with_http(cliente(), vec![format!("{server}/status/")])
            .with_run(move |name, args| {
                if name == "ffprobe" {
                    return Ok(br#"{"streams":[{"codec_type":"video","codec_name":"h264","pix_fmt":"yuv420p","width":720,"height":1280,"duration":"2"}],"format":{"duration":"2"}}"#.to_vec());
                }
                *registro.lock().unwrap() = args.join(" ");
                std::fs::write(args.last().unwrap(), b"mp4-remux").unwrap();
                Ok(Vec::new())
            });

        let c = Arc::new(Capture::default());
        twitter
            .handle(&ctx_tw(&c, &["https://x.com/ana/status/123"]))
            .unwrap();
        handle.join().unwrap();

        assert!(ffmpeg_args.lock().unwrap().contains("-c copy"));
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let video = messages[0].video.as_ref().expect("vídeo");
        assert!(video.is_gif);
        let meta = video.meta.as_ref().expect("meta");
        assert_eq!((meta.width, meta.height, meta.seconds), (720, 1280, 2));
        assert!(!meta.jpeg_thumbnail.is_empty());
    }
}
