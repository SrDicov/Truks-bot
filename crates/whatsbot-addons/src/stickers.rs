//! Núcleo de `stickers`: parseo de argumentos y constructores de argumentos
//! de ffmpeg. Réplica de la parte de `addons/stickers.go`.
//!
//! El addon completo (sesiones de colección, pipeline y `Handle`) se porta por
//! fases sobre la base ya portada de `sa`.

/// Límite del sticker estático (bytes).
pub const STATIC_LIMIT: usize = 100_000;
/// Límite del sticker animado (bytes).
pub const ANIMATED_LIMIT: usize = 1_000_000;
/// TTL de la colección.
pub const COLLECTION_TTL: std::time::Duration = std::time::Duration::from_secs(2 * 60);
/// Máximo de elementos por colección.
pub const MAX_COLLECTION_ITEMS: usize = 60;
/// Máximo de bytes por colección.
pub const MAX_COLLECTION_BYTES: usize = 200 << 20;

/// Comandos del addon.
pub fn commands() -> Vec<String> {
    vec!["st".into(), "sticker".into(), "s".into()]
}

/// Argumentos del addon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickersArgs {
    /// Recortar en cuadrado.
    pub crop: bool,
    /// Invertir.
    pub reverse: bool,
    /// Estirar al cuadrado.
    pub stretch: bool,
    /// `none` | `spherical` | `border`.
    pub shape: String,
    /// `default` | `high` | `fluid`.
    pub mode: String,
}

impl Default for StickersArgs {
    fn default() -> Self {
        Self {
            crop: false,
            reverse: false,
            stretch: false,
            shape: "none".into(),
            mode: "default".into(),
        }
    }
}

/// Normaliza los argumentos: minúsculas y separados por espacios.
pub fn normalize_args(args: &[String]) -> Vec<String> {
    args.iter()
        .flat_map(|a| {
            a.to_lowercase()
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `true` si la lista contiene el valor.
pub fn has(args: &[String], v: &str) -> bool {
    args.iter().any(|a| a == v)
}

/// Interpreta los argumentos.
pub fn parse_args(args: &[String]) -> StickersArgs {
    let mut out = StickersArgs {
        crop: has(args, "crop") || has(args, "c"),
        reverse: has(args, "reverse") || has(args, "r"),
        stretch: has(args, "e") || has(args, "estirar"),
        ..Default::default()
    };
    for a in args {
        if a == "spherical" || a == "s" {
            out.shape = "spherical".into();
            break;
        }
        if a == "border" || a == "b" {
            out.shape = "border".into();
            break;
        }
    }
    for a in args {
        if a == "h" || a == "high" {
            out.mode = "high".into();
            break;
        }
        if a == "f" || a == "fluid" {
            out.mode = "fluid".into();
            break;
        }
    }
    if out.shape == "spherical" {
        out.crop = true;
    }
    out
}

/// Argumentos de ffmpeg para un sticker estático.
pub fn static_args(input: &str, output: &str, filter: &str, q: i32) -> Vec<String> {
    vec![
        "-y".into(),
        "-err_detect".into(),
        "ignore_err".into(),
        "-i".into(),
        input.into(),
        "-vcodec".into(),
        "libwebp".into(),
        "-lossless".into(),
        "0".into(),
        "-q:v".into(),
        q.to_string(),
        "-compression_level".into(),
        "6".into(),
        "-an".into(),
        "-vf".into(),
        filter.into(),
        output.into(),
    ]
}

/// Argumentos para extraer frames.
pub fn extract_frames_args(
    input: &str,
    frames_pattern: &str,
    fps: i32,
    trim: f64,
    filter: &str,
    ext: &str,
) -> Vec<String> {
    let mut args: Vec<String> = vec!["-y".into()];
    if ext == "webp" {
        args.extend(["-vcodec".into(), "libwebp_anim".into()]);
    }
    args.extend([
        "-err_detect".into(),
        "ignore_err".into(),
        "-i".into(),
        input.into(),
        "-t".into(),
        format!("{trim}"),
        "-c:v".into(),
        "png".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        "-vf".into(),
        format!("fps={fps},{filter}"),
        frames_pattern.into(),
    ]);
    args
}

/// Argumentos para codificar frames.
pub fn encode_args(frames_pattern: &str, output: &str, fps: i32, q: i32) -> Vec<String> {
    vec![
        "-y".into(),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        frames_pattern.into(),
        "-c:v".into(),
        "libwebp".into(),
        "-lossless".into(),
        "0".into(),
        "-q:v".into(),
        q.to_string(),
        "-compression_level".into(),
        "4".into(),
        "-loop".into(),
        "0".into(),
        "-an".into(),
        output.into(),
    ]
}

/// Secuencia de frames del bucle invertido (entra y sale del primer frame).
pub fn reverse_frame_sequence(total: usize) -> Vec<usize> {
    if total == 0 {
        return Vec::new();
    }
    let mut mapped: Vec<usize> = Vec::new();
    let mut current = 0.0f64;
    while current < (total - 1) as f64 {
        mapped.push(current.round() as usize);
        let progress = current / total as f64;
        let mut speed = 1.0;
        if progress <= 0.25 {
            let t = progress / 0.25;
            speed = 0.6 + 0.4 * (t * std::f64::consts::FRAC_PI_2).sin();
        } else if progress >= 0.75 {
            let t = (progress - 0.75) / 0.25;
            speed = 1.0 + 0.4 * (1.0 - (t * std::f64::consts::FRAC_PI_2).cos());
        }
        current += speed;
    }
    if mapped.last().copied() != Some(total - 1) {
        mapped.push(total - 1);
    }
    let mut final_seq = mapped.clone();
    for i in (0..mapped.len().saturating_sub(1)).rev() {
        final_seq.push(mapped[i]);
    }
    final_seq
}

/// Renombra los frames a `loop_%04d.png` en el orden invertido.
pub fn reverse_frames(dir: &std::path::Path) -> whatsbot_core::Result<()> {
    let mut frames: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with("frame_"))
        .collect();
    frames.sort();
    let seq = reverse_frame_sequence(frames.len());
    for (i, src_idx) in seq.iter().enumerate() {
        if *src_idx >= frames.len() {
            continue;
        }
        let src = dir.join(&frames[*src_idx]);
        let dst = dir.join(format!("loop_{:04}.png", i + 1));
        if std::fs::copy(&src, &dst).is_err() {
            return Err(whatsbot_core::CoreError::Message(format!(
                "no se pudo copiar {}",
                src.display()
            )));
        }
    }
    for frame in frames {
        let _ = std::fs::remove_file(dir.join(frame));
    }
    Ok(())
}

/// Prefijos configurados (o los por defecto).
pub fn get_prefixes(config_path: &std::path::Path) -> Vec<String> {
    #[derive(serde::Deserialize, Default)]
    struct Cfg {
        #[serde(default)]
        prefixes: Vec<String>,
    }
    match whatsbot_core::paths::read_json::<Cfg>(config_path) {
        Ok(cfg) if !cfg.prefixes.is_empty() => cfg.prefixes,
        _ => vec![",".into(), "!".into(), "/".into()],
    }
}

/// `true` si el texto invoca `.st`/`.sticker`/`.s`.
pub fn is_sticker_command(text: &str, prefixes: &[String]) -> bool {
    if text.is_empty() {
        return false;
    }
    let cmds = ["st", "sticker", "s"];
    for p in prefixes {
        if p.is_empty() || !text.starts_with(p.as_str()) {
            continue;
        }
        let rest = text[p.len()..].trim();
        let Some(first) = rest.split_whitespace().next() else {
            continue;
        };
        if cmds.contains(&first.to_lowercase().as_str()) {
            return true;
        }
    }
    false
}

// ─── Directorios de trabajo y limpieza ────────────────────────────────────

use std::path::Path;
use std::time::{Duration as StdDuration, SystemTime};

/// Nombre de la raíz temporal.
pub const TEMP_ROOT_NAME: &str = "whatsbot-stickers";
/// Antigüedad máxima de los restos temporales.
pub const TEMP_MAX_AGE: StdDuration = StdDuration::from_secs(10 * 60);

/// Raíz temporal del bot.
pub fn temp_root() -> std::path::PathBuf {
    std::env::temp_dir().join(TEMP_ROOT_NAME)
}

fn size_of(path: &Path) -> u64 {
    let Ok(info) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !info.is_dir() {
        return info.len();
    }
    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            total += size_of(&entry.path());
        }
    }
    total
}

/// Elimina `path` si su mtime es anterior a `cutoff`; devuelve bytes liberados.
pub fn remove_if_older(path: &Path, cutoff: SystemTime) -> u64 {
    let Ok(info) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if info.modified().map(|m| m > cutoff).unwrap_or(true) {
        return 0;
    }
    let size = size_of(path);
    let _ = if info.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    size
}

/// Barre un directorio conservando lo que `keep` acepte.
pub fn sweep_dir(dir: &Path, cutoff: SystemTime, keep: &dyn Fn(&str) -> bool) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !keep(&name) {
            continue;
        }
        freed += remove_if_older(&entry.path(), cutoff);
    }
    freed
}

fn sweep_prefix(dir: &Path, prefix: &str, cutoff: SystemTime) -> u64 {
    sweep_dir(dir, cutoff, &|name| name.starts_with(prefix))
}

/// Barrido de restos antiguos (raíz temporal y cachés heredadas).
pub fn sweep_now(temp: &Path, cache: &Path, cutoff: SystemTime) -> u64 {
    let mut freed = sweep_dir(temp, cutoff, &|_| true);
    for prefix in ["stk_", "sa_"] {
        freed += sweep_prefix(temp, prefix, cutoff);
    }
    for prefix in ["in_static_", "out_static_"] {
        freed += sweep_prefix(cache, prefix, cutoff);
    }
    freed
}

// ─── Sesiones de colección ────────────────────────────────────────────────

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::{Addon, Context, Message, Result};

use crate::sa;

/// Medio recogido en una colección.
#[derive(Debug, Clone, Default)]
pub struct Buffer {
    /// Datos.
    pub buffer: Vec<u8>,
    /// MIME.
    pub mimetype: String,
    /// Era un sticker animado.
    pub is_animated_sticker: bool,
}

struct Collection {
    args: Vec<String>,
    buffers: Vec<Buffer>,
    active: bool,
    invoker: Context,
}

type ProcessStaticFn =
    Arc<dyn Fn(&[u8], bool, &str, &str, usize, &str, bool) -> Result<Vec<u8>> + Send + Sync>;
type ProcessAnimatedFn = Arc<
    dyn Fn(&[u8], &str, bool, bool, &str, &str, &str, usize, bool, bool) -> Result<Vec<u8>>
        + Send
        + Sync,
>;
type DownloadFn = Arc<dyn Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync>;

/// Addon `.st` / `.sticker` / `.s`.
pub struct Stickers {
    sessions: Arc<Mutex<HashMap<String, Arc<Mutex<Collection>>>>>,
    ttl: Duration,
    process_static: ProcessStaticFn,
    process_animated: ProcessAnimatedFn,
    download: DownloadFn,
}

/// Presupuesto del WebP estático descontando la reserva de EXIF.
pub fn static_budget(limit: usize) -> usize {
    (limit as i64 - sa::exif_reserve() as i64).max((limit / 4) as i64) as usize
}

/// Elimina el temporal del sticker al salir por cualquier ruta.
struct TempGuard(std::path::PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn work_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sticker_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn unique_id() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let rnd = {
        use rand::Rng;
        rand::rng().random_range(0..100_000)
    };
    format!("{stamp}_{rnd:05}")
}

impl Stickers {
    /// Addon con ffmpeg real y sesiones propias.
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            ttl: COLLECTION_TTL,
            process_static: Arc::new(|buffer, crop, shape, unique, limit, ext, stretch| {
                let dir = work_dir();
                let _guard = TempGuard(dir.clone());
                let input = dir.join(format!("in_{unique}.{ext}"));
                let output = dir.join(format!("out_{unique}.webp"));
                std::fs::write(&input, buffer)?;
                let budget =
                    (limit as i64 - sa::exif_reserve() as i64).max((limit / 4) as i64) as usize;
                let result = sa::encode_static(
                    &input,
                    &output,
                    &sa::visual_filter(crop, shape, stretch),
                    sa::mask_kind(shape),
                    sa::mask_before_pad(shape, crop, stretch),
                    budget,
                    &dir,
                );
                let _ = std::fs::remove_dir_all(&dir);
                result
            }),
            process_animated: Arc::new(
                |buffer, mode, crop, reverse, shape, unique, ext, limit, _is_gif, stretch| {
                    let dir = work_dir();
                    let _guard = TempGuard(dir.clone());
                    let input = dir.join(format!("in_{unique}.{ext}"));
                    let output = dir.join(format!("out_{unique}.webp"));
                    std::fs::write(&input, buffer)?;
                    let budget =
                        (limit as i64 - sa::exif_reserve() as i64).max((limit / 4) as i64) as usize;
                    let probe = sa::probe_info(&input);
                    let source_duration = if probe.duration > 0.0 {
                        probe.duration
                    } else {
                        5.0
                    };
                    let source_fps = if probe.fps > 0.0 { probe.fps } else { 30.0 };
                    let mut trim = source_duration.min(9.9);
                    if reverse {
                        trim = source_duration.min(4.9);
                    }
                    let final_duration = if reverse { trim * 2.0 } else { trim };
                    let profile = sa::calc_mode(mode, final_duration, source_fps);
                    let result = sa::encode_animated(sa::AnimatedOptions {
                        input_path: input,
                        output_path: output,
                        frames_dir: dir.join("frames"),
                        work_dir: dir.clone(),
                        filter: sa::visual_filter(crop, shape, stretch),
                        mask_kind: sa::mask_kind(shape).to_string(),
                        mask_before_pad: sa::mask_before_pad(shape, crop, stretch),
                        fps: profile.fps,
                        start: 0.0,
                        duration: trim,
                        reverse,
                        budget,
                        start_q: profile.start_q,
                        min_q: profile.min_q,
                        max_q: profile.max_q,
                        low_ratio: profile.low_ratio,
                    });
                    let _ = std::fs::remove_dir_all(&dir);
                    result
                },
            ),
            download: Arc::new(|ctx: &Context, msg: &Message| ctx.download(msg)),
        }
    }

    /// Sustituye los procesadores (tests).
    pub fn with_processors(
        mut self,
        estatico: impl Fn(&[u8], bool, &str, &str, usize, &str, bool) -> Result<Vec<u8>>
        + Send
        + Sync
        + 'static,
        animado: impl Fn(
            &[u8],
            &str,
            bool,
            bool,
            &str,
            &str,
            &str,
            usize,
            bool,
            bool,
        ) -> Result<Vec<u8>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.process_static = Arc::new(estatico);
        self.process_animated = Arc::new(animado);
        self
    }

    /// Sustituye el TTL de la colección (tests).
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Sustituye la descarga (tests).
    pub fn with_download(
        mut self,
        download: impl Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.download = Arc::new(download);
        self
    }

    /// Añade un medio a la colección activa del chat.
    pub fn add_to_session(
        &self,
        jid: &str,
        buffer: Vec<u8>,
        mimetype: &str,
        animated: bool,
    ) -> bool {
        let session = whatsbot_core::lock(&self.sessions).get(jid).cloned();
        let Some(session) = session else {
            return false;
        };
        let mut collection = session.lock().unwrap();
        if !collection.active {
            return false;
        }
        if collection.buffers.len() >= MAX_COLLECTION_ITEMS {
            return false;
        }
        let total: usize = collection.buffers.iter().map(|b| b.buffer.len()).sum();
        if total + buffer.len() > MAX_COLLECTION_BYTES {
            return false;
        }
        collection.buffers.push(Buffer {
            buffer,
            mimetype: mimetype.to_string(),
            is_animated_sticker: animated,
        });
        true
    }

    /// Número de medios recogidos en un chat (tests).
    pub fn collection_len(&self, jid: &str) -> usize {
        self.sessions
            .lock()
            .unwrap()
            .get(jid)
            .map(|s| s.lock().unwrap().buffers.len())
            .unwrap_or(0)
    }

    fn iniciar_coleccion(&self, ctx: &Context, jid: &str, args: Vec<String>) -> Result<()> {
        {
            let mut sessions = whatsbot_core::lock(&self.sessions);
            if let Some(prev) = sessions.remove(jid) {
                prev.lock().unwrap().active = false;
            }
            sessions.insert(
                jid.to_string(),
                Arc::new(Mutex::new(Collection {
                    args,
                    buffers: Vec::new(),
                    active: true,
                    invoker: ctx.clone(),
                })),
            );
        }
        let session = whatsbot_core::lock(&self.sessions)
            .get(jid)
            .cloned()
            .unwrap();
        let sessions = self.sessions.clone();
        let jid_owned = jid.to_string();
        let ttl = self.ttl;
        let process_static = self.process_static.clone();
        let process_animated = self.process_animated.clone();
        std::thread::spawn(move || {
            std::thread::sleep(ttl);
            {
                let mut collection = session.lock().unwrap();
                collection.active = false;
                let mut sessions = sessions.lock().unwrap();
                if sessions
                    .get(&jid_owned)
                    .map(|s| Arc::ptr_eq(s, &session))
                    .unwrap_or(false)
                {
                    sessions.remove(&jid_owned);
                }
            }
            procesar_coleccion(&session, &process_static, &process_animated);
        });

        ctx.reply(
            "📦 Modo colección activado. Envíame imágenes, vídeos o stickers durante el próximo minuto. Cada archivo se convertirá en un sticker individual con los filtros indicados.",
        )?;
        ctx.react("⏳")
    }

    fn mimetype_of(msg: &Message) -> String {
        let msg = sa::unwrap_message(msg);
        if let Some(media) = &msg.image {
            return media.mimetype.clone().unwrap_or_default();
        }
        if let Some(media) = &msg.video {
            return media.mimetype.clone().unwrap_or_default();
        }
        if let Some(media) = &msg.document {
            return media.mimetype.clone().unwrap_or_default();
        }
        if let Some(media) = &msg.sticker {
            return media.mimetype.clone().unwrap_or_default();
        }
        String::new()
    }

    fn tiene_medio(msg: &Message) -> bool {
        let msg = sa::unwrap_message(msg);
        msg.image.is_some()
            || msg.video.is_some()
            || msg.document.is_some()
            || msg.sticker.is_some()
    }

    fn extract(&self, ctx: &Context) -> (Vec<u8>, String, bool) {
        if let Some(message) = &ctx.message {
            if Self::tiene_medio(&message.message) {
                let data = (self.download)(ctx, &message.message).unwrap_or_default();
                let animated = sa::unwrap_message(&message.message)
                    .sticker
                    .as_ref()
                    .map(|s| s.is_animated)
                    .unwrap_or(false);
                return (data, Self::mimetype_of(&message.message), animated);
            }
        }
        let Some(quoted) = ctx.quoted_message() else {
            return (Vec::new(), String::new(), false);
        };
        if !Self::tiene_medio(quoted) {
            return (Vec::new(), String::new(), false);
        }
        let data = (self.download)(ctx, quoted).unwrap_or_default();
        let animated = sa::unwrap_message(quoted)
            .sticker
            .as_ref()
            .map(|s| s.is_animated)
            .unwrap_or(false);
        (data, Self::mimetype_of(quoted), animated)
    }
}

impl Default for Stickers {
    fn default() -> Self {
        Self::new()
    }
}

fn procesar_coleccion(
    session: &Arc<Mutex<Collection>>,
    process_static: &ProcessStaticFn,
    process_animated: &ProcessAnimatedFn,
) {
    let (buffers, args, invoker) = {
        let mut collection = session.lock().unwrap();
        (
            std::mem::take(&mut collection.buffers),
            collection.args.clone(),
            collection.invoker.clone(),
        )
    };
    if buffers.is_empty() {
        let _ = invoker.send_text("❌ No se recibieron archivos durante la colección.");
        return;
    }
    let parsed = parse_args(&args);
    let mut processed = 0;
    for item in buffers {
        let is_gif = item.mimetype == "image/gif";
        let is_video = item.mimetype.starts_with("video/");
        let is_animated_input = is_gif || is_video || item.is_animated_sticker;
        let unique = unique_id();
        let mut ext = "jpg";
        if item.mimetype.contains("webp") {
            ext = "webp";
        }
        let result = if !is_animated_input {
            process_static(
                &item.buffer,
                parsed.crop,
                &parsed.shape,
                &unique,
                STATIC_LIMIT,
                ext,
                parsed.stretch,
            )
        } else {
            ext = if is_gif {
                "gif"
            } else if item.is_animated_sticker {
                "webp"
            } else {
                "mp4"
            };
            process_animated(
                &item.buffer,
                &parsed.mode,
                parsed.crop,
                parsed.reverse,
                &parsed.shape,
                &unique,
                ext,
                ANIMATED_LIMIT,
                is_gif,
                parsed.stretch,
            )
        };
        let limit = if is_animated_input {
            ANIMATED_LIMIT
        } else {
            STATIC_LIMIT
        };
        match result {
            Err(err) => {
                tracing::error!(error = %err, "Error procesando un elemento de la colección");
                let _ = invoker.send_text("❌ Error al procesar uno de los archivos.");
            }
            Ok(final_data) => {
                let final_data = apply_exif(&final_data, limit);
                if final_data.is_empty() || final_data.len() > limit {
                    let _ = invoker.send_text(&format!(
                        "⚠️ Un archivo supera el límite de tamaño ({} KB) y no se pudo procesar.",
                        limit / 1000
                    ));
                    continue;
                }
                if invoker.send_sticker(&final_data, is_animated_input).is_ok() {
                    processed += 1;
                }
            }
        }
    }
    let _ = invoker.send_text(&format!(
        "✅ Colección completada. Se generaron {processed} stickers."
    ));
}

/// Inyecta el EXIF del pack sin superar el límite real.
pub fn apply_exif(webp: &[u8], limit: usize) -> Vec<u8> {
    if webp.is_empty() {
        return webp.to_vec();
    }
    let out = sa::apply_exif(webp);
    if !out.is_empty() && out.len() <= limit {
        return out;
    }
    webp.to_vec()
}

impl Addon for Stickers {
    fn commands(&self) -> Vec<String> {
        commands()
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let normalized = normalize_args(&ctx.args);
        let jid = ctx.chat_jid().to_string();

        if has(&normalized, "a") {
            let sin_a: Vec<String> = normalized.into_iter().filter(|a| a != "a").collect();
            return self.iniciar_coleccion(ctx, &jid, sin_a);
        }

        let parsed = parse_args(&normalized);
        let Some(message) = &ctx.message else {
            return ctx.react("❓");
        };
        if message.message.view_once.is_some() || message.message.view_once_v2.is_some() {
            return ctx.react("🚫");
        }
        ctx.react("⏳")?;

        let (data, mimetype, is_animated_sticker) = self.extract(ctx);
        if data.len() < 100
            || mimetype.is_empty()
            || (!mimetype.starts_with("image/") && !mimetype.starts_with("video/"))
        {
            return ctx.react("❓");
        }

        let is_gif = mimetype == "image/gif";
        let is_video = mimetype.starts_with("video/");
        let is_animated_input = is_gif || is_video || is_animated_sticker;
        let unique = unique_id();

        let ext = if !is_animated_input {
            if mimetype.contains("webp") {
                "webp"
            } else {
                "jpg"
            }
        } else if is_gif {
            "gif"
        } else if is_animated_sticker {
            "webp"
        } else {
            "mp4"
        };
        let result = if !is_animated_input {
            (self.process_static)(
                &data,
                parsed.crop,
                &parsed.shape,
                &unique,
                STATIC_LIMIT,
                ext,
                parsed.stretch,
            )
        } else {
            (self.process_animated)(
                &data,
                &parsed.mode,
                parsed.crop,
                parsed.reverse,
                &parsed.shape,
                &unique,
                ext,
                ANIMATED_LIMIT,
                is_gif,
                parsed.stretch,
            )
        };
        let final_data = match result {
            Ok(final_data) => final_data,
            Err(err) => {
                tracing::error!(error = %err, "Error en addon de stickers");
                return ctx.react("❌");
            }
        };
        let limit = if is_animated_input {
            ANIMATED_LIMIT
        } else {
            STATIC_LIMIT
        };
        let final_data = apply_exif(&final_data, limit);
        if final_data.is_empty() || final_data.len() > limit {
            return ctx.react("❌");
        }
        ctx.send_sticker(&final_data, is_animated_input)?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;

    /// Espera acotada (hasta 5 s) a que se cumpla una condición.
    fn esperar(cond: impl Fn() -> bool) {
        let limite = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < limite && !cond() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    use std::sync::Arc as StdArc;
    use whatsbot_core::Message;
    use whatsbot_core::message::MediaMessage;

    #[test]
    fn stickers_commands() {
        assert_eq!(
            commands(),
            vec!["st".to_string(), "sticker".to_string(), "s".to_string()]
        );
    }

    #[test]
    fn stickers_parse_args() {
        let casos: Vec<(Vec<&str>, StickersArgs)> = vec![
            (
                vec![],
                StickersArgs {
                    shape: "none".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["crop"],
                StickersArgs {
                    crop: true,
                    shape: "none".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["c"],
                StickersArgs {
                    crop: true,
                    shape: "none".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["reverse"],
                StickersArgs {
                    reverse: true,
                    shape: "none".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["e"],
                StickersArgs {
                    stretch: true,
                    shape: "none".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["spherical"],
                StickersArgs {
                    crop: true,
                    shape: "spherical".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["b"],
                StickersArgs {
                    shape: "border".into(),
                    mode: "default".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["h"],
                StickersArgs {
                    shape: "none".into(),
                    mode: "high".into(),
                    ..Default::default()
                },
            ),
            (
                vec!["fluid"],
                StickersArgs {
                    shape: "none".into(),
                    mode: "fluid".into(),
                    ..Default::default()
                },
            ),
        ];
        for (entrada, want) in casos {
            let entrada: Vec<String> = entrada.iter().map(|s| s.to_string()).collect();
            assert_eq!(parse_args(&entrada), want, "args={entrada:?}");
        }
    }

    #[test]
    fn stickers_reverse_frame_sequence() {
        let seq = reverse_frame_sequence(20);
        assert!(seq.len() >= 2, "secuencia demasiado corta: {seq:?}");
        assert_eq!(seq[0], 0);
        assert_eq!(*seq.last().unwrap(), 0);
        assert_eq!(*seq.iter().max().unwrap(), 19);
        assert!(reverse_frame_sequence(0).is_empty());
    }

    fn ctx_sticker(c: &StdArc<Capture>, args: &[&str], media: Option<MediaMessage>) -> Context {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};
        let mut ctx = c.ctx("st", args);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: match media {
                Some(image) => Message {
                    image: Some(image),
                    ..Default::default()
                },
                None => Message::text("st"),
            },
        }));
        ctx
    }

    fn ctx_con_hooks(c: &StdArc<Capture>) -> Context {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};
        let mut ctx = c.ctx("st", &["crop", "spherical"]);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message {
                image: Some(MediaMessage {
                    mimetype: Some("image/jpeg".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn handle_procesa_y_envia_sticker() {
        use crate::testutil::Capture;
        use std::sync::Arc as StdArc;

        let stickers = Stickers::new()
            .with_download(|_, _| Ok(vec![0u8; 200]))
            .with_processors(
                |buffer, crop, shape, _unique, _limit, _ext, stretch| {
                    assert_eq!(buffer.len(), 200);
                    assert!(crop);
                    assert_eq!(shape, "spherical");
                    assert!(!stretch);
                    Ok(b"RIFF-webp".to_vec())
                },
                |_, _, _, _, _, _, _, _, _, _| {
                    Err(whatsbot_core::CoreError::Message("no debía usarse".into()))
                },
            );

        let c = StdArc::new(Capture::default());
        type Enviados = StdArc<Mutex<Vec<(Vec<u8>, bool)>>>;
        let enviados: Enviados = StdArc::new(Mutex::new(Vec::new()));
        let registro = enviados.clone();
        let mut ctx = ctx_con_hooks(&c);
        ctx.sticker_hook = Some(StdArc::new(move |data: &[u8], animated: bool| {
            registro.lock().unwrap().push((data.to_vec(), animated));
            Ok(())
        }));

        stickers.handle(&ctx).unwrap();
        let enviados = enviados.lock().unwrap();
        assert_eq!(enviados.len(), 1);
        assert!(!enviados[0].1, "el sticker debía ser estático");
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn handle_sin_medio_reacciona_interrogacion() {
        use crate::testutil::Capture;
        use std::sync::Arc as StdArc;

        let c = StdArc::new(Capture::default());
        let ctx = ctx_sticker(&c, &[], None);
        Stickers::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❓".to_string()]);
    }

    #[test]
    fn coleccion_expira_y_procesa() {
        use crate::testutil::Capture;
        use std::sync::Arc as StdArc;
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};

        let stickers = Stickers::new().with_ttl(Duration::from_millis(50));
        let c = StdArc::new(Capture::default());
        let mut ctx = c.ctx("st", &["a"]);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        stickers.handle(&ctx).unwrap();
        assert!(stickers.add_to_session("1205@g.us", vec![1u8; 10], "image/jpeg", false));

        esperar(|| c.texts().iter().any(|t| t.contains("Colección completada")));
        assert!(
            !stickers.add_to_session("1205@g.us", vec![1u8; 10], "image/jpeg", false),
            "la colección debía haber expirado"
        );
        let textos = c.texts();
        assert!(
            textos.iter().any(|t| t.contains("Colección completada")),
            "textos={textos:?}"
        );
    }

    #[test]
    fn presupuesto_estatico_reserva_exif() {
        let budget = static_budget(STATIC_LIMIT);
        assert!(budget < STATIC_LIMIT);
        assert!(budget >= STATIC_LIMIT / 4);
    }

    #[test]
    fn coleccion_recoge_y_limita() {
        use crate::testutil::Capture;
        use std::sync::Arc as StdArc;
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};

        let stickers = Stickers::new().with_ttl(Duration::from_secs(3600));
        let c = StdArc::new(Capture::default());
        let mut ctx = c.ctx("st", &["a"]);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        stickers.handle(&ctx).unwrap();

        let jid = "1205@g.us";
        assert!(stickers.add_to_session(jid, vec![1u8; 10], "image/jpeg", false));
        assert_eq!(stickers.collection_len(jid), 1);
        for _ in 0..MAX_COLLECTION_ITEMS {
            stickers.add_to_session(jid, vec![1u8; 10], "image/jpeg", false);
        }
        assert_eq!(stickers.collection_len(jid), MAX_COLLECTION_ITEMS);
        assert!(!stickers.add_to_session(jid, vec![1u8; 10], "image/jpeg", false));
    }

    #[test]
    fn sweep_elimina_restos_viejos() {
        let base = tempfile::tempdir().unwrap();
        let temp = base.path().join("whatsbot-stickers");
        std::fs::create_dir_all(&temp).unwrap();
        let viejo = temp.join("run-test-viejo");
        let nuevo = temp.join("run-test-nuevo");
        for dir in [&viejo, &nuevo] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let antiguo = SystemTime::now() - StdDuration::from_secs(3600);
        let file = std::fs::File::open(&viejo).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(antiguo))
            .unwrap();

        let cache = base.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(cache.join("in_static_viejo")).unwrap();
        let file = std::fs::File::open(cache.join("in_static_viejo")).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(antiguo))
            .unwrap();

        let cutoff = SystemTime::now() - TEMP_MAX_AGE;
        sweep_now(&temp, &cache, cutoff);
        assert!(!viejo.exists(), "el directorio viejo debía eliminarse");
        assert!(nuevo.exists(), "el reciente no debía eliminarse");
        assert!(!cache.join("in_static_viejo").exists());
    }

    #[test]
    fn process_animated_nunca_excede_limite() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=10",
                "-t",
                "2",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success());
        let video = std::fs::read(&input).unwrap();

        let stickers = Stickers::new();
        let limit = 200_000usize;
        let out = (stickers.process_animated)(
            &video, "default", false, false, "none", "uid", "mp4", limit, false, false,
        )
        .unwrap();
        assert!(!out.is_empty());
        assert!(out.len() <= limit, "{} > {limit}", out.len());
        assert!(crate::sa::webp_is_animated(&out), "debía ser WebP animado");
    }

    #[test]
    fn prefijos_y_comando() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        assert_eq!(get_prefixes(&config), vec![",", "!", "/"]);
        std::fs::write(&config, br##"{"prefixes":["#"]}"##).unwrap();
        let prefixes = get_prefixes(&config);
        assert_eq!(prefixes, vec!["#".to_string()]);

        assert!(is_sticker_command("#st", &prefixes));
        assert!(is_sticker_command("# sticker crop", &prefixes));
        assert!(!is_sticker_command("#dado", &prefixes));
        assert!(!is_sticker_command("st", &prefixes));
        assert!(!is_sticker_command("", &prefixes));
    }

    #[test]
    fn stickers_arg_builders() {
        let args = static_args("in.webp", "out.webp", "scale=512:512", 80).join(" ");
        for want in [
            "-i in.webp",
            "libwebp",
            "-q:v 80",
            "-vf scale=512:512",
            "out.webp",
        ] {
            assert!(args.contains(want), "falta {want:?} en {args}");
        }

        let args =
            extract_frames_args("in.mp4", "f_%04d.png", 12, 3.5, "scale=512:512", "webp").join(" ");
        for want in [
            "libwebp_anim",
            "-t 3.5",
            "-vf fps=12,scale=512:512",
            "f_%04d.png",
        ] {
            assert!(args.contains(want), "falta {want:?} en {args}");
        }

        let args = encode_args("f_%04d.png", "out.webp", 12, 75).join(" ");
        for want in [
            "-framerate 12",
            "f_%04d.png",
            "-q:v 75",
            "-loop 0",
            "out.webp",
        ] {
            assert!(args.contains(want), "falta {want:?} en {args}");
        }
    }

    type Enviados = StdArc<Mutex<Vec<(Vec<u8>, bool)>>>;

    fn media(mimetype: &str) -> MediaMessage {
        MediaMessage {
            mimetype: Some(mimetype.into()),
            ..Default::default()
        }
    }

    fn ctx_con_mensaje(c: &StdArc<Capture>, msg: Message) -> Context {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};
        let mut ctx = c.ctx("st", &[]);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: msg,
        }));
        ctx
    }

    #[test]
    fn handle_sin_mensaje_reacciona_interrogacion() {
        let c = StdArc::new(Capture::default());
        let ctx = c.ctx("st", &[]);
        Stickers::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn handle_view_once_rechaza() {
        let c = StdArc::new(Capture::default());
        let ctx = ctx_con_mensaje(
            &c,
            Message {
                view_once: Some(Box::new(Message::text("x"))),
                ..Default::default()
            },
        );
        Stickers::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["🚫".to_string()]);
    }

    #[test]
    fn mimetype_y_medio_por_tipo() {
        let casos = [
            (
                Message {
                    image: Some(media("image/jpeg")),
                    ..Default::default()
                },
                "image/jpeg",
            ),
            (
                Message {
                    video: Some(media("video/mp4")),
                    ..Default::default()
                },
                "video/mp4",
            ),
            (
                Message {
                    document: Some(media("application/pdf")),
                    ..Default::default()
                },
                "application/pdf",
            ),
            (
                Message {
                    sticker: Some(media("image/webp")),
                    ..Default::default()
                },
                "image/webp",
            ),
            (Message::text("hola"), ""),
        ];
        for (msg, want) in casos {
            assert_eq!(Stickers::mimetype_of(&msg), want);
            assert_eq!(Stickers::tiene_medio(&msg), !want.is_empty());
        }
    }

    #[test]
    fn apply_exif_respeta_vacio_y_limite() {
        assert!(apply_exif(&[], STATIC_LIMIT).is_empty());
        let grande = vec![0u8; 50];
        assert_eq!(apply_exif(&grande, 1), grande);
    }

    fn sticker_ctx_con_hook(c: &StdArc<Capture>, msg: Message, enviados: &Enviados) -> Context {
        let mut ctx = ctx_con_mensaje(c, msg);
        let registro = enviados.clone();
        ctx.sticker_hook = Some(StdArc::new(move |data: &[u8], animated: bool| {
            registro.lock().unwrap().push((data.to_vec(), animated));
            Ok(())
        }));
        ctx
    }

    #[test]
    fn handle_variantes_animadas_y_estaticas() {
        // Vídeo: ruta animada, extensión mp4.
        let stickers = Stickers::new()
            .with_download(|_, _| Ok(vec![0u8; 200]))
            .with_processors(
                |_, _, _, _, _, _, _| Err(whatsbot_core::CoreError::Message("no".into())),
                |buffer, _, _, _, _, _, ext, limit, is_gif, _| {
                    assert_eq!(buffer.len(), 200);
                    assert_eq!((ext, is_gif, limit), ("mp4", false, ANIMATED_LIMIT));
                    Ok(b"RIFF".to_vec())
                },
            );
        let c = StdArc::new(Capture::default());
        let enviados: Enviados = StdArc::new(Mutex::new(Vec::new()));
        let msg = Message {
            video: Some(media("video/mp4")),
            ..Default::default()
        };
        stickers
            .handle(&sticker_ctx_con_hook(&c, msg, &enviados))
            .unwrap();
        assert!(enviados.lock().unwrap()[0].1);

        // GIF: ruta animada con is_gif y extensión gif.
        let stickers = Stickers::new()
            .with_download(|_, _| Ok(vec![0u8; 200]))
            .with_processors(
                |_, _, _, _, _, _, _| Err(whatsbot_core::CoreError::Message("no".into())),
                |_, _, _, _, _, _, ext, _, is_gif, _| {
                    assert_eq!((ext, is_gif), ("gif", true));
                    Ok(b"RIFF".to_vec())
                },
            );
        let enviados: Enviados = StdArc::new(Mutex::new(Vec::new()));
        let msg = Message {
            image: Some(media("image/gif")),
            ..Default::default()
        };
        stickers
            .handle(&sticker_ctx_con_hook(&c, msg, &enviados))
            .unwrap();
        assert!(enviados.lock().unwrap()[0].1);

        // Sticker animado: extensión webp; sticker webp estático: también webp.
        for (animado, want_ext, want_animated) in [(true, "webp", true), (false, "webp", false)] {
            let stickers = Stickers::new()
                .with_download(|_, _| Ok(vec![0u8; 200]))
                .with_processors(
                    move |_, _, _, _, _, ext, _| {
                        assert_eq!(ext, want_ext);
                        Ok(b"RIFF".to_vec())
                    },
                    move |_, _, _, _, _, _, ext, _, _, _| {
                        assert_eq!(ext, want_ext);
                        Ok(b"RIFF".to_vec())
                    },
                );
            let enviados: Enviados = StdArc::new(Mutex::new(Vec::new()));
            let msg = Message {
                sticker: Some(MediaMessage {
                    mimetype: Some("image/webp".into()),
                    is_animated: animado,
                    ..Default::default()
                }),
                ..Default::default()
            };
            stickers
                .handle(&sticker_ctx_con_hook(&c, msg, &enviados))
                .unwrap();
            assert_eq!(enviados.lock().unwrap()[0].1, want_animated);
        }
    }

    #[test]
    fn handle_error_y_resultado_grande() {
        let c = StdArc::new(Capture::default());
        let msg = Message {
            image: Some(media("image/jpeg")),
            ..Default::default()
        };

        let stickers = Stickers::new()
            .with_download(|_, _| Ok(vec![0u8; 200]))
            .with_processors(
                |_, _, _, _, _, _, _| Err(whatsbot_core::CoreError::Message("boom".into())),
                |_, _, _, _, _, _, _, _, _, _| Ok(Vec::new()),
            );
        stickers.handle(&ctx_con_mensaje(&c, msg.clone())).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        let stickers = Stickers::new()
            .with_download(|_, _| Ok(vec![0u8; 200]))
            .with_processors(
                |_, _, _, _, _, _, _| Ok(vec![0u8; STATIC_LIMIT + 1]),
                |_, _, _, _, _, _, _, _, _, _| Ok(Vec::new()),
            );
        stickers.handle(&ctx_con_mensaje(&c, msg)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn extract_usa_la_cita() {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{
            ContextInfo, ExtendedTextMessage, MessageInfo, ReceivedMessage,
        };

        let stickers = Stickers::new().with_download(|ctx, msg| {
            assert!(ctx.message.as_ref().unwrap().message.image.is_none());
            Ok(if msg.image.is_some() {
                vec![0u8; 200]
            } else {
                Vec::new()
            })
        });
        let c = StdArc::new(Capture::default());
        let mut ctx = c.ctx("st", &[]);
        let citado = |msg: Message| Message {
            extended_text: Some(ExtendedTextMessage {
                context_info: Some(ContextInfo {
                    quoted_message: Some(Box::new(msg)),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            message: citado(Message {
                image: Some(media("image/jpeg")),
                ..Default::default()
            }),
        }));
        let (data, mimetype, animado) = stickers.extract(&ctx);
        assert_eq!(data.len(), 200);
        assert_eq!(mimetype, "image/jpeg");
        assert!(!animado);

        // Cita sin medio: no se descarga nada.
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            message: citado(Message::text("solo texto")),
        }));
        let (data, mimetype, animado) = stickers.extract(&ctx);
        assert!(data.is_empty() && mimetype.is_empty() && !animado);
    }

    #[test]
    fn coleccion_sin_archivos_avisa() {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};

        let stickers = Stickers::new().with_ttl(Duration::from_millis(20));
        let c = StdArc::new(Capture::default());
        let mut ctx = c.ctx("st", &["a"]);
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        stickers.handle(&ctx).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        assert!(
            c.texts()
                .iter()
                .any(|t| t.contains("No se recibieron archivos")),
            "textos={:?}",
            c.texts()
        );
    }

    #[test]
    fn coleccion_procesa_animados_errores_y_limite() {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};

        type Vistos = StdArc<Mutex<Vec<(String, bool)>>>;
        let vistos: Vistos = StdArc::new(Mutex::new(Vec::new()));
        let registro = vistos.clone();
        let enviados = StdArc::new(Mutex::new(0usize));
        let contador = enviados.clone();

        let stickers = Stickers::new()
            .with_ttl(Duration::from_millis(20))
            .with_processors(
                |_, _, _, _, _, _, _| Ok(b"RIFF".to_vec()),
                move |buffer, _, _, _, _, _, ext, _, is_gif, _| {
                    registro.lock().unwrap().push((ext.to_string(), is_gif));
                    if buffer.starts_with(b"ERR") {
                        return Err(whatsbot_core::CoreError::Message("boom".into()));
                    }
                    if buffer.starts_with(b"BIG") {
                        return Ok(vec![0u8; ANIMATED_LIMIT + 1]);
                    }
                    Ok(b"RIFF".to_vec())
                },
            );
        let c = StdArc::new(Capture::default());
        let mut ctx = c.ctx("st", &["a"]);
        let contador = contador.clone();
        ctx.sticker_hook = Some(StdArc::new(move |_, _| {
            *contador.lock().unwrap() += 1;
            Ok(())
        }));
        ctx.message = Some(StdArc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        stickers.handle(&ctx).unwrap();

        let jid = "1205@g.us";
        assert!(stickers.add_to_session(jid, vec![1u8; 10], "image/gif", false));
        assert!(stickers.add_to_session(jid, vec![1u8; 10], "video/mp4", false));
        assert!(stickers.add_to_session(jid, vec![1u8; 10], "image/webp", true));
        assert!(stickers.add_to_session(jid, b"ERR".to_vec(), "image/gif", false));
        assert!(stickers.add_to_session(jid, b"BIG".to_vec(), "video/mp4", false));

        esperar(|| c.texts().iter().any(|t| t.contains("Colección completada")));
        assert_eq!(
            *vistos.lock().unwrap(),
            vec![
                ("gif".to_string(), true),
                ("mp4".to_string(), false),
                ("webp".to_string(), false),
                ("gif".to_string(), true),
                ("mp4".to_string(), false),
            ]
        );
        assert_eq!(*enviados.lock().unwrap(), 3, "solo los válidos se envían");
        let textos = c.texts();
        assert!(
            textos
                .iter()
                .any(|t| t.contains("Error al procesar uno de los archivos")),
            "textos={textos:?}"
        );
        assert!(
            textos.iter().any(|t| t.contains("supera el límite")),
            "textos={textos:?}"
        );
        assert!(
            textos
                .iter()
                .any(|t| t.contains("Colección completada. Se generaron 3 stickers")),
            "textos={textos:?}"
        );
    }
}
