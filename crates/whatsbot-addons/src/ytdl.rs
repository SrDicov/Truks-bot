//! Base del cluster `ytdl`: tipos de yt-dlp y helpers puros.
//! Réplica de la parte de `addons/ytdl.go`.
//!
//! El addon completo (cliente, sesiones, mosaico y menús) se porta por fases;
//! este módulo contiene ya los tipos y helpers verificables.

use crate::dl_disk::WARN_SIZE;

/// Escalones de resolución considerados.
pub const RES_TIERS: [i32; 9] = [4320, 2160, 1440, 1080, 720, 480, 360, 240, 144];

/// Miniatura de yt-dlp.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct YtdlThumbnail {
    /// URL.
    #[serde(default)]
    pub url: String,
}

/// Formato de yt-dlp.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct YtdlFormat {
    /// ID.
    #[serde(default)]
    pub id: String,
    /// URL directa.
    #[serde(default)]
    pub url: String,
    /// URL de la página.
    #[serde(default)]
    pub webpage_url: String,
    /// Título.
    #[serde(default)]
    pub title: String,
    /// Duración (s).
    #[serde(default)]
    pub duration: f64,
    /// Canal.
    #[serde(default)]
    pub channel: String,
    /// Título del canal.
    #[serde(default)]
    pub channel_title: String,
    /// ID del canal.
    #[serde(default)]
    pub channel_id: String,
    /// Subidor.
    #[serde(default)]
    pub uploader: String,
    /// ID del subidor.
    #[serde(default)]
    pub uploader_id: String,
    /// Canal de la playlist.
    #[serde(default)]
    pub playlist_channel: String,
    /// Subidor de la playlist.
    #[serde(default)]
    pub playlist_uploader: String,
    /// Creadores.
    #[serde(default)]
    pub creators: Vec<String>,
    /// Miniatura.
    #[serde(default)]
    pub thumbnail: String,
    /// Miniaturas.
    #[serde(default)]
    pub thumbnails: Vec<YtdlThumbnail>,
    /// Códec de vídeo.
    #[serde(default)]
    pub vcodec: String,
    /// Códec de audio.
    #[serde(default)]
    pub acodec: String,
    /// Alto.
    #[serde(default)]
    pub height: i32,
    /// Bitrate total (kbps).
    #[serde(default)]
    pub tbr: f64,
    /// Tamaño.
    #[serde(default)]
    pub filesize: i64,
    /// Tamaño aproximado.
    #[serde(default)]
    pub filesize_approx: i64,
    /// Formatos anidados.
    #[serde(default)]
    pub formats: Vec<YtdlFormat>,
}

/// Información de un vídeo.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct YtdlInfo {
    /// ID.
    #[serde(default)]
    pub id: String,
    /// Título.
    #[serde(default)]
    pub title: String,
    /// Canal.
    #[serde(default)]
    pub channel: String,
    /// Miniatura.
    #[serde(default)]
    pub thumbnail: String,
    /// URL de la página.
    #[serde(default)]
    pub webpage_url: String,
    /// Duración (s).
    #[serde(default)]
    pub duration: f64,
    /// Formatos.
    #[serde(default)]
    pub formats: Vec<YtdlFormat>,
}

/// Opción del menú de descarga.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct YtdlOption {
    /// Alto (0 = solo audio).
    pub height: i32,
    /// Etiqueta.
    pub label: String,
    /// Especificación de formato de yt-dlp.
    pub format_spec: String,
    /// Tamaño estimado.
    pub size_bytes: i64,
    /// Solo audio.
    pub is_audio: bool,
}

/// Resultado de búsqueda.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct YtdlSearchResult {
    /// ID.
    #[serde(default)]
    pub id: String,
    /// Título.
    #[serde(default)]
    pub title: String,
    /// URL.
    #[serde(default)]
    pub url: String,
    /// Canal.
    #[serde(default)]
    pub channel: String,
    /// Miniatura.
    #[serde(default)]
    pub thumbnail: String,
    /// Duración (s).
    #[serde(default)]
    pub duration: f64,
}

/// Duración legible (`1:05`, `1:02:05`, `?:??`).
pub fn fmt_duration(secs: f64) -> String {
    if secs <= 0.0 {
        return "?:??".to_string();
    }
    let total = secs as i64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Tamaño legible (`512 KB`, `5 MB`, `? MB`).
pub fn fmt_size(bytes: i64) -> String {
    if bytes <= 0 {
        return "? MB".to_string();
    }
    if bytes < 1024 * 1024 {
        return format!("{:.0} KB", bytes as f64 / 1024.0);
    }
    format!("{:.0} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// Recorta a `n` bytes sin partir caracteres.
pub fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut end = n;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Prefijo entero al estilo de `ytdlParseInt`.
pub fn parse_int(s: &str) -> Option<(i64, bool)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes[0] == b'+' || bytes[0] == b'-' {
        i += 1;
    }
    let inicio = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == inicio {
        return None;
    }
    // `get` evita cortes a mitad de un carácter multibyte.
    s.get(..i)?.parse::<i64>().ok().map(|n| (n, true))
}

/// Autor con fallback `YouTube`.
pub fn autor(d: &YtdlFormat) -> String {
    for candidate in [
        &d.channel,
        &d.uploader,
        &d.channel_title,
        &d.uploader_id,
        &d.channel_id,
        &d.playlist_channel,
        &d.playlist_uploader,
    ] {
        if !candidate.trim().is_empty() {
            return candidate.trim().to_string();
        }
    }
    for creator in &d.creators {
        if !creator.trim().is_empty() {
            return creator.trim().to_string();
        }
    }
    "YouTube".to_string()
}

fn score(f: &YtdlFormat) -> f64 {
    let mut score = f.tbr;
    if !f.acodec.is_empty() && f.acodec != "none" {
        score += 1000.0;
    }
    score
}

/// Construye las opciones del menú de descarga.
pub fn build_format_options(info: &YtdlInfo) -> Vec<YtdlOption> {
    let formats = &info.formats;
    let duration = info.duration;
    let mut used: std::collections::HashSet<i32> = std::collections::HashSet::new();
    let mut results: Vec<YtdlOption> = Vec::with_capacity(RES_TIERS.len() + 1);

    let video_formats: Vec<&YtdlFormat> = formats
        .iter()
        .filter(|f| !f.vcodec.is_empty() && f.vcodec != "none" && f.height >= 144)
        .collect();
    let audio_only: Vec<&YtdlFormat> = formats
        .iter()
        .filter(|f| {
            !f.acodec.is_empty()
                && f.acodec != "none"
                && (f.vcodec.is_empty() || f.vcodec == "none")
        })
        .collect();
    let best_audio: YtdlFormat = audio_only
        .iter()
        .copied()
        .max_by(|a, b| a.tbr.total_cmp(&b.tbr))
        .cloned()
        .unwrap_or_default();

    for tier in RES_TIERS {
        let candidates: Vec<&YtdlFormat> = video_formats
            .iter()
            .copied()
            .filter(|f| f.height <= tier && f.height > tier - 80 && !used.contains(&f.height))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let best = candidates
            .iter()
            .copied()
            .reduce(|best, cur| if score(cur) > score(best) { cur } else { best })
            .unwrap_or(candidates[0]);
        used.insert(best.height);

        let total_bitrate = best.tbr + best_audio.tbr;
        let mut est = if best.filesize != 0 {
            best.filesize
        } else {
            best.filesize_approx
        };
        if total_bitrate > 0.0 && duration > 0.0 {
            est = (total_bitrate * 1000.0 / 8.0 * duration) as i64;
        }
        let has_audio = !best.acodec.is_empty() && best.acodec != "none";
        let mut spec = format!(
            "bestvideo[height<={0}]+bestaudio/best[height<={0}]",
            best.height
        );
        if has_audio {
            spec = format!("best[height<={}]", best.height);
        }
        let label = if best.height >= 2160 {
            format!("{}p (4K)", best.height)
        } else if best.height >= 1440 {
            format!("{}p (2K)", best.height)
        } else {
            format!("{}p", best.height)
        };
        results.push(YtdlOption {
            height: best.height,
            label,
            format_spec: spec,
            size_bytes: est,
            is_audio: false,
        });
    }

    let audio_size = if best_audio.tbr > 0.0 && duration > 0.0 {
        (best_audio.tbr * 1000.0 / 8.0 * duration) as i64
    } else {
        0
    };
    results.push(YtdlOption {
        height: 0,
        label: "🎵 Solo audio (MP3)".to_string(),
        format_spec: "bestaudio/best".to_string(),
        size_bytes: audio_size,
        is_audio: true,
    });
    results
}

/// Menú textual de selección de formato.
pub fn menu_text(info: &YtdlInfo, options: &[YtdlOption], prefix: &str) -> String {
    let mut lines = vec![
        "╭━━━━━━━━━━━━━━━━━━━━".to_string(),
        format!("┃ 📹 *{}*", info.title),
        format!("┃ ⏱  {}", fmt_duration(info.duration)),
        format!("┃ 📺 {}", info.channel),
        "╰━━━━━━━━━━━━━━━━━━━━".to_string(),
        String::new(),
        "*Selecciona resolución:*".to_string(),
        String::new(),
    ];
    for (i, opt) in options.iter().enumerate() {
        let num = i + 1;
        let size = fmt_size(opt.size_bytes);
        if opt.is_audio {
            lines.push(format!("{num} 〉🎵 *{}*  — {size}", opt.label));
            continue;
        }
        let warn = if opt.size_bytes > WARN_SIZE {
            " ⚠️"
        } else {
            ""
        };
        lines.push(format!("{num} 〉*{}*  — {size}{warn}", opt.label));
    }
    lines.push(String::new());
    lines.push(format!(
        "Responde con: `{prefix} <núm>`  (ej: `{prefix} 3`)"
    ));
    lines.push(format!(
        "Agrega `c` al final para comprimir en ZIP: `{prefix} 3 c`"
    ));
    lines.push(format!("`{prefix} cancel` para salir"));
    lines.join("\n")
}

/// Menú de resultados de búsqueda.
pub fn search_menu(results: &[YtdlSearchResult], prefix: &str) -> String {
    let mut lines = vec!["🔍 *Resultados de búsqueda:*".to_string(), String::new()];
    for (i, r) in results.iter().take(6).enumerate() {
        let dur = if r.duration > 0.0 {
            format!(" ⏱ {}", fmt_duration(r.duration))
        } else {
            String::new()
        };
        let channel = if r.channel.trim().is_empty() {
            "YouTube"
        } else {
            r.channel.trim()
        };
        lines.push(format!("{}. *{}*", i + 1, r.title));
        lines.push(format!("   📺 {channel}{dur}"));
    }
    lines.push(String::new());
    lines.push(format!(
        "Responde `{prefix} <núm>` (1..{}) · `{prefix} cancel`",
        results.len().min(6)
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_duration_y_size() {
        for (input, want) in [(0.0, "?:??"), (65.0, "1:05"), (3725.0, "1:02:05")] {
            assert_eq!(fmt_duration(input), want, "fmt_duration({input})");
        }
        for (input, want) in [
            (0, "? MB"),
            (512 * 1024, "512 KB"),
            (5 * 1024 * 1024, "5 MB"),
        ] {
            assert_eq!(fmt_size(input), want, "fmt_size({input})");
        }
    }

    #[test]
    fn build_format_options_y_menu() {
        let info = YtdlInfo {
            title: "Video de prueba".into(),
            duration: 60.0,
            formats: vec![
                YtdlFormat {
                    height: 1080,
                    vcodec: "avc1".into(),
                    acodec: "none".into(),
                    tbr: 4000.0,
                    ..Default::default()
                },
                YtdlFormat {
                    height: 720,
                    vcodec: "avc1".into(),
                    acodec: "mp4a".into(),
                    tbr: 2000.0,
                    ..Default::default()
                },
                YtdlFormat {
                    vcodec: "none".into(),
                    acodec: "opus".into(),
                    tbr: 128.0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let options = build_format_options(&info);
        assert!(options.len() >= 2, "opciones insuficientes: {options:?}");
        let joined = options
            .iter()
            .map(|o| o.label.clone())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(joined.contains("1080p"), "faltan resoluciones: {joined}");
        assert!(joined.contains("720p"), "faltan resoluciones: {joined}");
        let last = options.last().unwrap();
        assert!(last.is_audio);
        assert_eq!(last.format_spec, "bestaudio/best");

        let menu = menu_text(&info, &options, ".ytdl");
        assert!(menu.contains("Video de prueba"), "menú:\n{menu}");
        assert!(menu.contains("1080p"), "menú:\n{menu}");
        assert!(menu.contains(".ytdl cancel"), "menú:\n{menu}");
    }

    #[test]
    fn autor_fallback_youtube() {
        let casos: Vec<(YtdlFormat, &str)> = vec![
            (
                YtdlFormat {
                    channel: "Saintontas".into(),
                    uploader: "Otro".into(),
                    ..Default::default()
                },
                "Saintontas",
            ),
            (
                YtdlFormat {
                    channel_title: "Wuthering Waves".into(),
                    ..Default::default()
                },
                "Wuthering Waves",
            ),
            (
                YtdlFormat {
                    uploader_id: "@wutheringwaves".into(),
                    ..Default::default()
                },
                "@wutheringwaves",
            ),
            (
                YtdlFormat {
                    channel_id: "UC123".into(),
                    ..Default::default()
                },
                "UC123",
            ),
            (
                YtdlFormat {
                    playlist_channel: "IGN".into(),
                    ..Default::default()
                },
                "IGN",
            ),
            (
                YtdlFormat {
                    playlist_uploader: "Wuthering Waves".into(),
                    ..Default::default()
                },
                "Wuthering Waves",
            ),
            (
                YtdlFormat {
                    creators: vec!["Canal Creador".into()],
                    ..Default::default()
                },
                "Canal Creador",
            ),
            (YtdlFormat::default(), "YouTube"),
        ];
        for (i, (formato, want)) in casos.iter().enumerate() {
            assert_eq!(autor(formato), *want, "caso {i}");
        }
    }

    #[test]
    fn search_menu_limita_a_seis() {
        let results: Vec<YtdlSearchResult> = (0..8)
            .map(|i| YtdlSearchResult {
                title: format!("R{i}"),
                channel: if i == 0 {
                    String::new()
                } else {
                    "Canal".into()
                },
                duration: if i == 1 { 65.0 } else { 0.0 },
                ..Default::default()
            })
            .collect();
        let menu = search_menu(&results, ".yt");
        assert!(menu.contains("R5"));
        assert!(!menu.contains("R6"));
        assert!(menu.contains("📺 YouTube"), "menú:\n{menu}");
        assert!(menu.contains("⏱ 1:05"), "menú:\n{menu}");
    }
}

// ─── Servicio y addon `ytdl` ────────────────────────────────────────────────

use std::collections::HashMap;
use std::sync::Arc;

use reqwest::blocking::Client;
use whatsbot_core::{Addon, Context, CoreError, Result};

use crate::dl_disk::{DlDisk, fmt_bytes};
use crate::twitter::{Twitter, status_id};
use crate::ytdl_client::{YtdlClient, YtdlFailure, error_text};
use crate::ytdl_session::{YtdlSearchSession, YtdlSession, YtdlSessionStore};

/// Servicio con cliente y sesiones.
pub struct YtdlService {
    /// Cliente de yt-dlp.
    pub client: YtdlClient,
    /// Sesiones interactivas.
    pub sessions: YtdlSessionStore,
}

impl YtdlService {
    /// Servicio con valores reales.
    pub fn new() -> Self {
        Self {
            client: YtdlClient::new(),
            sessions: YtdlSessionStore::new(None),
        }
    }

    /// Servicio con dependencias inyectadas.
    pub fn with(client: YtdlClient, sessions: YtdlSessionStore) -> Self {
        Self { client, sessions }
    }
}

impl Default for YtdlService {
    fn default() -> Self {
        Self::new()
    }
}

/// Addon de descargas de YouTube/TikTok/X.
pub struct Ytdl {
    /// Servicio compartido.
    pub svc: Arc<YtdlService>,
    /// Cliente HTTP para miniaturas.
    pub http: Client,
    /// Descargador a disco.
    pub disk: DlDisk,
    /// Motor de descargas de X/Twitter.
    pub twitter: TwitterEngine,
}

impl Ytdl {
    /// Addon con valores reales.
    pub fn new() -> Self {
        Self {
            svc: Arc::new(YtdlService::new()),
            http: Client::builder()
                .timeout(std::time::Duration::from_secs(8))
                .build()
                .expect("cliente HTTP válido"),
            disk: DlDisk::new(),
            twitter: Arc::new(|ctx| Twitter::new().handle(ctx)),
        }
    }

    /// Addon con el servicio inyectado (tests).
    pub fn with_service(svc: Arc<YtdlService>) -> Self {
        Self {
            svc,
            http: Client::builder()
                .timeout(std::time::Duration::from_secs(8))
                .build()
                .expect("cliente HTTP válido"),
            disk: DlDisk::new(),
            twitter: Arc::new(|ctx| Twitter::new().handle(ctx)),
        }
    }

    /// Sustituye el cliente HTTP de miniaturas (tests).
    pub fn with_http(mut self, http: Client) -> Self {
        self.http = http;
        self
    }

    /// Sustituye el motor de X/Twitter (tests).
    pub fn with_twitter(
        mut self,
        twitter: impl Fn(&Context) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.twitter = Arc::new(twitter);
        self
    }

    fn prefix(&self, ctx: &Context) -> String {
        prefix(ctx)
    }

    fn reply(ctx: &Context, text: &str) -> Result<()> {
        ctx.send_text(text)
    }

    fn revoke_menu(ctx: &Context, id: &str) {
        if id.is_empty() {
            return;
        }
        if let Err(err) = ctx.revoke_message(id) {
            tracing::debug!(error = %err, id, "ytdl: no se pudo revocar el menú");
        }
    }

    fn invalid_selection(ctx: &Context, max: usize, prefix: &str) -> Result<()> {
        ctx.react("❓")?;
        Self::reply(
            ctx,
            &format!(
                "❌ Número inválido. Elige entre 1 y {max} con `{prefix} <núm>` o `{prefix} cancel`."
            ),
        )
    }

    fn send_error(&self, ctx: &Context, err: &YtdlFailure) -> Result<()> {
        ctx.react("❌")?;
        let (deno, node) = (self.svc.client.find_runtime)();
        let hint = if !deno.trim().is_empty() {
            format!("Deno: {deno}")
        } else if !node.trim().is_empty() {
            format!("Node: {node}")
        } else {
            String::new()
        };
        Self::reply(ctx, &error_text(Some(err), &hint))
    }

    fn send_menu(&self, ctx: &Context, menu: &str, thumbnail_url: &str) -> String {
        if !thumbnail_url.is_empty() {
            if let Ok(response) = self.http.get(thumbnail_url).send() {
                if response.status().is_success() {
                    if let Ok(data) = response.bytes() {
                        if !data.is_empty() {
                            if let Ok(id) = ctx.send_image_id(&data, menu) {
                                return id;
                            }
                        }
                    }
                }
            }
        }
        ctx.send_text_id(menu).unwrap_or_default()
    }

    fn fetch_and_store(
        &self,
        ctx: &Context,
        sender: &str,
        prefix: &str,
        raw_url: &str,
    ) -> Result<()> {
        ctx.react("⏳")?;
        let info = match self.svc.client.fetch_info(raw_url) {
            Ok(info) => info,
            Err(err) => return self.send_error(ctx, &err),
        };
        let options = build_format_options(&info);
        if options.is_empty() {
            ctx.react("❌")?;
            return Self::reply(
                ctx,
                "❌ No se encontraron formatos descargables para este video.",
            );
        }
        let menu = menu_text(&info, &options, prefix);
        let msg_id = self.send_menu(ctx, &menu, &info.thumbnail);
        self.svc.sessions.store_download(
            sender,
            YtdlSession {
                info,
                options,
                menu_msg_id: msg_id,
                created_at: None,
            },
        );
        ctx.react("✅")
    }

    fn download_selected(
        &self,
        ctx: &Context,
        session: &YtdlSession,
        selection: usize,
        compress: bool,
    ) -> Result<()> {
        let selected = &session.options[selection - 1];
        ctx.react("⏳")?;

        if let Ok(budget) = self.disk.budget() {
            if selected.size_bytes > self.disk.send_max {
                match self.svc.client.resolve_url(
                    &session.info.webpage_url,
                    &selected.format_spec,
                    selected.is_audio,
                ) {
                    Ok(link) if !link.is_empty() => {
                        let _ = ctx.react("✅");
                        return Self::reply(
                            ctx,
                            &format!(
                                "📦 El archivo pesa ~{} y el límite del servidor es {}.\nDescárgalo directo desde tu teléfono:\n{link}",
                                fmt_size(selected.size_bytes),
                                fmt_bytes(budget)
                            ),
                        );
                    }
                    _ => {
                        let _ = ctx.react("❌");
                        return Self::reply(
                            ctx,
                            &format!(
                                "❌ El archivo pesa ~{} y no cabe en el servidor; tampoco pude obtener el enlace directo.",
                                fmt_size(selected.size_bytes)
                            ),
                        );
                    }
                }
            }
        }

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_dir = std::env::temp_dir().join(format!("dl-{stamp}"));
        if let Err(err) = std::fs::create_dir_all(&tmp_dir) {
            return ytdl_download_error(ctx, &err.to_string());
        }

        let result = (|| -> Result<()> {
            let downloaded = self
                .svc
                .client
                .download(
                    &session.info.webpage_url,
                    &selected.format_spec,
                    &tmp_dir,
                    selected.is_audio,
                )
                .map_err(|err| CoreError::Message(err.detail))?;
            let stat = std::fs::metadata(&downloaded)?;
            if stat.len() as i64 > self.disk.send_max {
                if let Ok(link) = self.svc.client.resolve_url(
                    &session.info.webpage_url,
                    &selected.format_spec,
                    selected.is_audio,
                ) {
                    let _ = ctx.react("✅");
                    return Self::reply(
                        ctx,
                        &format!(
                            "📦 El archivo pesa {} y no cabe en memoria para enviarlo. Descárgalo directo:\n{link}",
                            fmt_bytes(stat.len() as i64)
                        ),
                    );
                }
                return ytdl_download_error(
                    ctx,
                    &format!("archivo de {} no enviable", fmt_bytes(stat.len() as i64)),
                );
            }
            let data = std::fs::read(&downloaded)?;

            if compress {
                let name = downloaded
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let files = HashMap::from([(name, data)]);
                let zip = crate::ytdl_client::zip_bytes(&files)?;
                return ctx.send_document_to(
                    ctx.chat_jid(),
                    &format!("video_{}.zip", session.info.id),
                    &zip,
                    None,
                );
            }

            if selected.is_audio {
                ctx.send_audio(&data, "audio/mpeg", false, 0)?;
            } else {
                let ext = downloaded
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                match ext.as_str() {
                    "mp4" | "webm" | "mkv" => {
                        if stat.len() as i64 > WARN_SIZE {
                            let actual = if ext == "mp4" {
                                ext.clone()
                            } else {
                                "mp4".to_string()
                            };
                            ctx.send_document_to(
                                ctx.chat_jid(),
                                &format!("video_{}.{actual}", session.info.id),
                                &data,
                                None,
                            )?;
                        } else {
                            ctx.send_video(&data, &format!("📹 {}", session.info.title), false)?;
                        }
                    }
                    _ => {
                        let name = downloaded
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        ctx.send_document_to(ctx.chat_jid(), &name, &data, None)?;
                    }
                }
            }
            Ok(())
        })();

        let _ = std::fs::remove_dir_all(&tmp_dir);
        match result {
            Ok(()) => ctx.react("✅"),
            Err(err) => Err(err),
        }
    }
}

/// Motor de descargas de X/Twitter.
pub type TwitterEngine = Arc<dyn Fn(&Context) -> Result<()> + Send + Sync>;

impl Default for Ytdl {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Ytdl {
    fn commands(&self) -> Vec<String> {
        vec!["ytdl".into(), "ytdlp".into(), "yt".into(), "youtube".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let prefix = self.prefix(ctx);
        let sender = {
            let s = ctx.sender_jid().to_string();
            if s.is_empty() {
                ctx.chat_jid().to_string()
            } else {
                s
            }
        };

        let mut compress = false;
        let mut clean_args: Vec<String> = Vec::new();
        for arg in &ctx.args {
            let a = arg.trim().to_lowercase();
            if a == "c" || a == "zip" || a == "comp" {
                compress = true;
                continue;
            }
            clean_args.push(arg.clone());
        }
        let first = clean_args.first().cloned().unwrap_or_default();

        // Cancelar
        if first.eq_ignore_ascii_case("cancel") {
            let (ids, had) = self.svc.sessions.cancel(&sender);
            for id in ids {
                Self::revoke_menu(ctx, &id);
            }
            return Self::reply(
                ctx,
                if had {
                    "✅ Descarga/Búsqueda cancelada."
                } else {
                    "❌ No tienes nada activo para cancelar."
                },
            );
        }

        // Selección numérica
        if let Some((selection, _)) = parse_int(&first) {
            if let Some(session) = self.svc.sessions.peek_download(&sender) {
                if selection < 1 || selection as usize > session.options.len() {
                    return Self::invalid_selection(ctx, session.options.len(), &prefix);
                }
                Self::revoke_menu(ctx, &session.menu_msg_id);
                let Some(session) = self.svc.sessions.take_download(&sender) else {
                    return Self::reply(ctx, "❌ Tu sesión expiró. Vuelve a intentarlo.");
                };
                return self.download_selected(ctx, &session, selection as usize, compress);
            }
            if let Some(search) = self.svc.sessions.peek_search(&sender) {
                if selection < 1 || selection as usize > search.results.len() {
                    return Self::invalid_selection(ctx, search.results.len(), &prefix);
                }
                let chosen = search.results[selection as usize - 1].clone();
                Self::revoke_menu(ctx, &search.menu_msg_id);
                if self.svc.sessions.take_search(&sender).is_none() {
                    return Self::reply(ctx, "❌ Tu sesión expiró. Vuelve a intentarlo.");
                }
                return self.fetch_and_store(ctx, &sender, &prefix, &chosen.url);
            }
        }

        let raw = clean_args.join(" ").trim().to_string();
        if raw.is_empty() {
            ctx.react("❓")?;
            return Self::reply(ctx, &help_text(&prefix));
        }

        // Enlaces de X/Twitter: manejador nativo.
        if !status_id(&raw).0.is_empty() {
            let mut redirigido = ctx.clone();
            redirigido.command = "x".into();
            redirigido.args = clean_args.clone();
            if compress {
                redirigido.args.push("zip".into());
            }
            return (self.twitter)(&redirigido);
        }

        let lower = raw.to_lowercase();
        let is_direct = lower.starts_with("http://") || lower.starts_with("https://");

        if !is_direct {
            ctx.react("🔍")?;
            let results = match self.svc.client.search(&raw) {
                Ok(results) => results,
                Err(err) => return self.send_error(ctx, &err),
            };
            if results.is_empty() {
                ctx.react("❌")?;
                return Self::reply(ctx, "❌ No se encontraron resultados para esa búsqueda.");
            }
            let caption = search_menu(&results, &prefix);
            let mosaic = crate::ytdl_mosaic::build_mosaic(&results, &self.http)
                .ok()
                .filter(|m| !m.is_empty());
            let id = match mosaic {
                Some(m) => ctx.send_image_id(&m, &caption).unwrap_or_default(),
                None => ctx.send_text_id(&caption).unwrap_or_default(),
            };
            self.svc.sessions.store_search(
                &sender,
                YtdlSearchSession {
                    results,
                    menu_msg_id: id,
                    created_at: None,
                },
            );
            return ctx.react("✅");
        }

        self.fetch_and_store(ctx, &sender, &prefix, &raw)
    }
}

fn ytdl_download_error(ctx: &Context, detail: &str) -> Result<()> {
    ctx.react("❌")?;
    ctx.send_text(&format!("❌ Error descargando: {}", truncate(detail, 250)))
}

fn prefix(ctx: &Context) -> String {
    let prefix = format!("{}{}", ctx.prefix, ctx.command).trim().to_string();
    if prefix.is_empty() {
        ".yt".to_string()
    } else {
        prefix
    }
}

fn help_text(prefix: &str) -> String {
    let prefix = if prefix.trim().is_empty() {
        ".yt"
    } else {
        prefix
    };
    [
        "📹 *YouTube / TikTok / X (Twitter) Downloader*".to_string(),
        String::new(),
        "Uso:".to_string(),
        format!("  `{prefix} <url>` — Lista resoluciones disponibles"),
        format!("  `{prefix} <núm>` — Descarga la opción seleccionada"),
        format!("  `{prefix} cancel` — Cancela la descarga actual"),
        format!("  `{prefix} c <url>` — Descarga + comprime en ZIP"),
        format!("  `{prefix} <núm> c` — Selección + comprime en ZIP"),
        format!("  `{prefix} <query>` — Buscar videos en YouTube"),
        String::new(),
        "Ejemplos:".to_string(),
        format!("  `{prefix} https://youtube.com/watch?v=xxx`"),
        format!("  `{prefix} 3`  (selecciona la opción 3)"),
        format!("  `{prefix} curso de python`  (búsqueda)"),
    ]
    .join("\n")
}

#[cfg(test)]
mod handle_tests {
    use std::sync::Mutex;

    use whatsbot_core::Message;

    use super::*;
    use crate::ytdl::YtdlInfo;
    use crate::ytdl_client::YtdlClient;
    use crate::ytdl_session::{YtdlSession, YtdlSessionStore};
    use whatsbot_core::Jid;

    fn cliente_stub() -> YtdlClient {
        let mut client = YtdlClient::new();
        client.run = Arc::new(|_, _| (String::new(), String::new(), None));
        client.cookie_paths = Arc::new(Vec::new);
        client.find_runtime = Arc::new(|| (String::new(), String::new()));
        client
    }

    fn ctx_ytdl(c: &Arc<crate::testutil::Capture>, args: &[&str]) -> Context {
        let mut ctx = c.ctx("ytdl", args);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn ytdl_commands() {
        assert_eq!(
            Ytdl::new().commands(),
            vec![
                "ytdl".to_string(),
                "ytdlp".to_string(),
                "yt".to_string(),
                "youtube".to_string()
            ]
        );
    }

    #[test]
    fn ytdl_redirige_url_de_x() {
        let llamadas = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let registro = llamadas.clone();
        let ejecutados = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ejecutados_run = ejecutados.clone();

        let mut client = YtdlClient::new();
        client.run = Arc::new(move |_, _| {
            ejecutados_run.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (
                String::new(),
                String::new(),
                Some("yt-dlp no debió invocarse".into()),
            )
        });
        client.cookie_paths = Arc::new(Vec::new);
        client.find_runtime = Arc::new(|| (String::new(), String::new()));
        let svc = Arc::new(YtdlService::with(client, YtdlSessionStore::new(None)));

        let c = Arc::new(crate::testutil::Capture::default());
        let ytdl = Ytdl::with_service(svc).with_twitter(move |ctx| {
            registro.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ctx.send_text("redirect nativo")
        });
        let mut ctx = ctx_ytdl(&c, &["https://x.com/ana/status/123"]);
        ctx.command = "yt".into();
        ytdl.handle(&ctx).unwrap();

        assert_eq!(llamadas.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            ejecutados.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "yt-dlp no debía invocarse"
        );
        let texts = c.texts().join("\n");
        assert!(texts.contains("redirect nativo"), "texts={texts:?}");
    }

    #[test]
    fn ytdl_prefix_dinamico() {
        for (prefix, command, want) in [
            (".", "ytdl", ".ytdl"),
            ("!", "youtube", "!youtube"),
            ("", "", ".yt"),
        ] {
            let c = Arc::new(crate::testutil::Capture::default());
            let mut ctx = ctx_ytdl(&c, &[]);
            ctx.prefix = prefix.into();
            ctx.command = command.into();
            let svc = Arc::new(YtdlService::with(
                cliente_stub(),
                YtdlSessionStore::new(None),
            ));
            Ytdl::with_service(svc).handle(&ctx).unwrap();
            let got = c.texts().join("\n");
            assert!(
                got.contains(want),
                "prefijo {prefix:?}: la ayuda no contiene {want:?}:\n{got}"
            );
        }
    }

    #[derive(Default)]
    struct Captura {
        textos: Mutex<Vec<String>>,
        ids: Mutex<Vec<String>>,
        revocados: Mutex<Vec<String>>,
    }

    fn ctx_captura(c: &Arc<Captura>, args: &[&str]) -> Context {
        let mut ctx = ctx_ytdl(&Arc::new(crate::testutil::Capture::default()), args);
        let c_send = c.clone();
        ctx.send_hook = Some(Arc::new(move |msg: &Message| {
            c_send.textos.lock().unwrap().push(msg.extract_text());
            Ok(())
        }));
        let c_id = c.clone();
        ctx.send_id_hook = Some(Arc::new(move |msg: &Message| {
            let texto = msg.extract_text();
            if !texto.is_empty() {
                c_id.textos.lock().unwrap().push(texto);
            }
            let mut ids = c_id.ids.lock().unwrap();
            let next = ids.len() + 1;
            ids.push(format!("id-{next}"));
            Ok(ids.last().unwrap().clone())
        }));
        let c_rev = c.clone();
        ctx.revoke_hook = Some(Arc::new(move |id: &str| {
            c_rev.revocados.lock().unwrap().push(id.to_string());
            Ok(())
        }));
        ctx
    }

    #[test]
    fn ytdl_ciclo_revocado_busqueda_menu_descarga_y_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let dir_run = dir.path().to_path_buf();
        let mut client = cliente_stub();
        client.run = Arc::new(move |_, args| {
            let joined = args.join(" ");
            if joined.contains("ytsearch6:") {
                return (
                    "{\"id\":\"a\",\"title\":\"Resultado a\",\"channel\":\"Canal\",\"duration\":60}\n{\"id\":\"b\",\"title\":\"Resultado b\",\"channel\":\"Canal\",\"duration\":60}".to_string(),
                    String::new(),
                    None,
                );
            }
            if joined.contains("--dump-json") {
                return (
                    r#"{"id":"a","title":"Video a","duration":125,"channel":"Canal","webpage_url":"https://youtu.be/a","thumbnail":"https://img.test/a.jpg","formats":[{"height":720,"vcodec":"avc1","acodec":"mp4a","tbr":2000},{"vcodec":"none","acodec":"opus","tbr":128}]}"#.to_string(),
                    String::new(),
                    None,
                );
            }
            if joined.contains(" -f ") {
                if let Some(pos) = args.iter().position(|a| a == "-o") {
                    let pattern = &args[pos + 1];
                    let out = pattern
                        .replace("%(title)s", "video")
                        .replace("%(ext)s", "mp4");
                    let _ = std::fs::write(&out, b"mp4");
                }
                let _ = &dir_run;
                return (String::new(), String::new(), None);
            }
            (String::new(), String::new(), None)
        });
        let svc = Arc::new(YtdlService::with(client, YtdlSessionStore::new(None)));
        let ytdl = Ytdl::with_service(svc.clone());
        let c = Arc::new(Captura::default());

        ytdl.handle(&ctx_captura(&c, &["curso", "de", "python"]))
            .unwrap();
        assert_eq!(c.ids.lock().unwrap().len(), 1, "menú de búsqueda");

        ytdl.handle(&ctx_captura(&c, &["1"])).unwrap();
        assert_eq!(c.ids.lock().unwrap().len(), 2, "menú de resoluciones");
        assert_eq!(c.revocados.lock().unwrap()[0], "id-1");

        ytdl.handle(&ctx_captura(&c, &["1"])).unwrap();
        assert_eq!(c.revocados.lock().unwrap()[1], "id-2");

        let sender = "1@s.whatsapp.net";
        svc.sessions.store_search(
            sender,
            YtdlSearchSession {
                results: vec![YtdlSearchResult {
                    id: "z".into(),
                    title: "Pendiente".into(),
                    ..Default::default()
                }],
                menu_msg_id: "menu-cancel".into(),
                created_at: None,
            },
        );
        ytdl.handle(&ctx_captura(&c, &["cancel"])).unwrap();
        assert_eq!(c.revocados.lock().unwrap()[2], "menu-cancel");
    }

    #[test]
    fn ytdl_seleccion_busqueda_muestra_menu_con_fallback_texto() {
        let (_thumb_server, _thumb_handle) =
            crate::testserver::serve_many(1, |_| crate::testserver::Response {
                status: 500,
                content_type: "text/plain",
                body: Vec::new(),
            });
        let mut client = cliente_stub();
        let thumb_url = format!("{_thumb_server}/thumb.jpg");
        client.run = Arc::new(move |_, args| {
            if args.join(" ").contains("--dump-json") {
                return (
                    format!(
                        r#"{{"id":"a","title":"Video a","duration":125,"channel":"Canal","webpage_url":"https://youtu.be/a","thumbnail":"{thumb_url}","formats":[{{"height":720,"vcodec":"avc1","acodec":"mp4a","tbr":2000}}]}}"#
                    ),
                    String::new(),
                    None,
                );
            }
            (String::new(), String::new(), None)
        });
        let svc = Arc::new(YtdlService::with(client, YtdlSessionStore::new(None)));
        svc.sessions.store_search(
            "1@s.whatsapp.net",
            YtdlSearchSession {
                results: vec![YtdlSearchResult {
                    id: "a".into(),
                    title: "Resultado a".into(),
                    url: "https://youtu.be/a".into(),
                    ..Default::default()
                }],
                menu_msg_id: "menu-1".into(),
                created_at: None,
            },
        );

        let c = Arc::new(Captura::default());
        let ctx = ctx_captura(&c, &["1"]);
        let http = reqwest::blocking::Client::builder().build().unwrap();
        let ytdl = Ytdl::with_service(svc).with_http(http);
        ytdl.handle(&ctx).unwrap();

        let textos = c.textos.lock().unwrap().join("\n");
        assert!(
            textos.contains("Video a"),
            "menú no enviado como texto: {textos:?}"
        );
        assert!(textos.contains("720p"), "{textos:?}");
    }

    #[test]
    fn ytdl_seleccion_fuera_de_rango_no_destruye_sesion() {
        let sessions = YtdlSessionStore::new(None);
        let sender = "1@s.whatsapp.net";
        sessions.store_download(
            sender,
            YtdlSession {
                info: YtdlInfo {
                    title: "Video".into(),
                    webpage_url: "https://youtu.be/x".into(),
                    ..Default::default()
                },
                options: vec![
                    YtdlOption {
                        label: "720p".into(),
                        ..Default::default()
                    },
                    YtdlOption {
                        label: "🎵 Solo audio".into(),
                        ..Default::default()
                    },
                ],
                menu_msg_id: "menu-1".into(),
                created_at: None,
            },
        );
        let svc = Arc::new(YtdlService::with(cliente_stub(), sessions));

        let revocados = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = revocados.clone();
        let c = Arc::new(crate::testutil::Capture::default());
        let mut ctx = ctx_ytdl(&c, &["9"]);
        ctx.revoke_hook = Some(Arc::new(move |id: &str| {
            registro.lock().unwrap().push(id.to_string());
            Ok(())
        }));

        Ytdl::with_service(svc.clone()).handle(&ctx).unwrap();
        let got = c.texts().join("\n");
        assert!(got.contains("inválido"), "falta el aviso: {got}");
        assert!(revocados.lock().unwrap().is_empty(), "no se debía revocar");
        let peeked = svc.sessions.peek_download(sender).expect("sesión viva");
        assert_eq!(peeked.menu_msg_id, "menu-1");
    }
}
