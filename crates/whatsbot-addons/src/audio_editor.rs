//! `.au`: editor de audio y modo `unir`. Réplica de `addons/audio_editor.go`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::{Addon, Context, CoreError, Message, ReceivedMessage, Result};

/// Duración del modo unir.
pub const UNIR_DURACION: Duration = Duration::from_secs(60);
/// Máximo de audios por unión.
pub const UNIR_MAX_AUDIOS: usize = 25;
/// Máximo de medios en caché.
pub const UNIR_MAX_CACHE: usize = 400;
/// Tamaño máximo del audio unido.
pub const MAX_BYTES: u64 = 15 * 1024 * 1024;

/// Texto de ayuda.
pub const HELP_TEXT: &str = "🎵 *Editor de audio AU*\nComandos:\n- `.au vn` → convierte el audio/video a nota de voz.\n- `.au audio` → convierte a audio normal.\n- `.au r <inicio> <fin> [vn]` → recorta del segundo A al B. Agrega \"vn\" al final para que sea nota de voz.\n- `.au unir [vn]` → junta varios audios en uno solo. Manda (o reacciona a) los audios durante 1 minuto; al final los envía unidos. Con \"vn\" el resultado va como nota de voz.\n- `.au unir cancel` → cancela la unión en curso.\nEjemplo: `.au r 2,5 8.3 vn`\n\n💡 Funciona con audios y videos (extrae el audio del video automáticamente).";

type ExecFn = Arc<dyn Fn(&[String]) -> Result<Vec<u8>> + Send + Sync>;
type DownloadFn = Arc<dyn Fn(&Context, &Message, &str) -> Result<Vec<u8>> + Send + Sync>;

struct Cached {
    msg: ReceivedMessage,
    content: Message,
}

/// Elimina el temporal de `.au` al salir por cualquier ruta.
struct TempGuard(PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Cache {
    map: HashMap<String, Cached>,
    order: VecDeque<String>,
}

struct Session {
    key: String,
    vn: bool,
    invoker: Context,
    items: Mutex<Vec<ReceivedMessage>>,
    usados: Mutex<HashSet<String>>,
    done: AtomicBool,
    avisado_lleno: AtomicBool,
    avisado_viejo: AtomicBool,
}

/// Addon `.au`.
#[derive(Clone)]
pub struct AudioEditor {
    exec: ExecFn,
    download: DownloadFn,
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    cache: Arc<Mutex<Cache>>,
    unir_duracion: Duration,
}

impl AudioEditor {
    /// Addon con ffmpeg y descarga reales.
    pub fn new() -> Self {
        Self {
            exec: Arc::new(|args: &[String]| {
                let output =
                    crate::sa::run_timeout("ffmpeg", args, std::time::Duration::from_secs(120))
                        .map_err(|err| CoreError::Message(err.to_string()))?;
                let mut combined = output.stdout;
                combined.extend_from_slice(&output.stderr);
                if !output.status.success() {
                    return Err(CoreError::Message(
                        String::from_utf8_lossy(&combined).trim().to_string(),
                    ));
                }
                Ok(combined)
            }),
            download: Arc::new(|ctx: &Context, msg: &Message, _tipo: &str| ctx.download(msg)),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            cache: Arc::new(Mutex::new(Cache::default())),
            unir_duracion: UNIR_DURACION,
        }
    }

    /// Addon con ejecución y descarga inyectadas (tests).
    pub fn with(
        exec: impl Fn(&[String]) -> Result<Vec<u8>> + Send + Sync + 'static,
        download: impl Fn(&Context, &Message, &str) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        let mut addon = Self::new();
        addon.exec = Arc::new(exec);
        addon.download = Arc::new(download);
        addon
    }

    /// Sustituye la duración de la unión (tests).
    pub fn with_unir_duration(mut self, duration: Duration) -> Self {
        self.unir_duracion = duration;
        self
    }

    fn tmp_dir(&self) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "au_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn normalize(
        &self,
        input: &Path,
        output: &Path,
        start: Option<f64>,
        dur: Option<f64>,
    ) -> Result<()> {
        let args = normalize_args(
            &input.to_string_lossy(),
            &output.to_string_lossy(),
            start.is_some(),
            start.unwrap_or(0.0),
            dur.is_some(),
            dur.unwrap_or(0.0),
        );
        (self.exec)(&args).map(|_| ())
    }

    fn error_medio(ctx: &Context, err: &CoreError) -> Result<()> {
        ctx.react("❌")?;
        ctx.reply(&format!("❌ Error procesando medio: {err}"))
    }

    fn iniciar(&self, ctx: &Context, chat: &str, owner: &str, vn: bool) -> Result<()> {
        let key = format!("{chat}|{owner}");
        let had_prev = {
            let mut sessions = whatsbot_core::lock(&self.sessions);
            match sessions.remove(&key) {
                Some(prev) => {
                    prev.done.store(true, Ordering::SeqCst);
                    true
                }
                None => false,
            }
        };
        let session = Arc::new(Session {
            key: key.clone(),
            vn,
            invoker: ctx.clone(),
            items: Mutex::new(Vec::new()),
            usados: Mutex::new(HashSet::new()),
            done: AtomicBool::new(false),
            avisado_lleno: AtomicBool::new(false),
            avisado_viejo: AtomicBool::new(false),
        });
        self.sessions
            .lock()
            .unwrap()
            .insert(key.clone(), session.clone());

        let sessions = self.sessions.clone();
        let cache = self.cache.clone();
        let exec = self.exec.clone();
        let download = self.download.clone();
        let duracion = self.unir_duracion;
        std::thread::spawn(move || {
            std::thread::sleep(duracion);
            finalizar(&session, &sessions, &cache, &exec, &download);
        });

        ctx.react("⏱️")?;
        let mut text = "🔗 *Modo unir activado* (1 minuto)\n\n\
             Manda los audios que quieras unir, *o reacciona a audios/videos ya enviados en este chat* \
             (la reacción solo funciona con medios que el bot haya visto desde que está encendido; \
             si uno viejo no lo reconoce, reenvíalo).\n\n\
             Cada medio recogido se marca con ✓. Al minuto los envío unidos en *un solo audio*. "
            .to_string();
        if vn {
            text.push_str("El resultado irá como *nota de voz* 🎙️.\n");
        }
        text.push_str("Progreso: ");
        if had_prev {
            text.push_str("(reinicié una unión en curso) ");
        }
        text.push_str("Cancelar con `.au unir cancel`");
        ctx.reply(&text)
    }

    fn cancelar(&self, ctx: &Context, chat: &str, owner: &str) -> Result<()> {
        let key = format!("{chat}|{owner}");
        let session = {
            let mut sessions = whatsbot_core::lock(&self.sessions);
            match sessions.get(&key) {
                Some(s) if !s.done.load(Ordering::SeqCst) => {
                    let s = sessions.remove(&key).unwrap();
                    s.done.store(true, Ordering::SeqCst);
                    Some(s)
                }
                _ => None,
            }
        };
        let Some(session) = session else {
            ctx.reply("ℹ️ No hay ninguna unión de audios activa en este chat.")?;
            return ctx.react("🤷");
        };
        ctx.react("🛑")?;
        let n = session.items.lock().unwrap().len();
        ctx.reply(&format!(
            "🛑 Unión cancelada. Los {n} audios recogidos no se enviarán."
        ))
    }

    /// Registra un audio/vídeo recibido durante una unión activa.
    pub fn registrar_medio(&self, ctx: &Context, msg: &ReceivedMessage) {
        let content = unwrap_media(&msg.message);
        let Some(content) = content else {
            return;
        };
        let chat = msg.info.chat.to_string();
        let owner = if msg.info.sender.to_string().is_empty() {
            chat.clone()
        } else {
            msg.info.sender.to_string()
        };
        let id = msg.info.id.clone();
        if id.is_empty() {
            return;
        }
        self.record_cache(&chat, &id, msg, content);
        let key = format!("{chat}|{owner}");
        let session = whatsbot_core::lock(&self.sessions).get(&key).cloned();
        let Some(session) = session else {
            return;
        };
        if session.done.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut usados = session.usados.lock().unwrap();
            if usados.contains(&id) {
                return;
            }
            let mut items = session.items.lock().unwrap();
            if items.len() >= UNIR_MAX_AUDIOS {
                drop(items);
                drop(usados);
                if !session.avisado_lleno.swap(true, Ordering::SeqCst) {
                    let _ = ctx.reply(&format!(
                        "⚠️ Tope de {UNIR_MAX_AUDIOS} audios para la unión; lo que llegue de más se ignorará."
                    ));
                }
                return;
            }
            usados.insert(id);
            items.push(msg.clone());
        }
        let _ = ctx.react("✅");
    }

    /// Registra una reacción a un audio cacheado durante una unión activa.
    pub fn registrar_reaccion(
        &self,
        ctx: &Context,
        reaction: &whatsbot_core::message::ReactionMessage,
        reactor: &whatsbot_core::Jid,
    ) {
        let chat = ctx.chat_jid().to_string();
        let reactor = if reactor.to_string().is_empty() {
            chat.clone()
        } else {
            reactor.to_string()
        };
        let key = format!("{chat}|{reactor}");
        let session = whatsbot_core::lock(&self.sessions).get(&key).cloned();
        let Some(session) = session else {
            return;
        };
        if session.done.load(Ordering::SeqCst) || reaction.target_id.is_empty() {
            return;
        }
        let target_chat = if reaction.remote_jid.is_empty() {
            chat.clone()
        } else {
            reaction.remote_jid.clone()
        };
        let cached = {
            let cache = whatsbot_core::lock(&self.cache);
            cache
                .map
                .get(&cache_key(&target_chat, &reaction.target_id))
                .or_else(|| cache.map.get(&cache_key(&chat, &reaction.target_id)))
                .map(|c| (c.msg.clone(), c.content.clone()))
        };
        let Some((msg, content)) = cached else {
            if !session.avisado_viejo.swap(true, Ordering::SeqCst) {
                let _ = ctx.reply(
                    "ℹ️ No tengo en caché ese audio reaccionado (muy antiguo o el bot se reinició). Reenvíalo durante el minuto y lo agrego igual.",
                );
            }
            return;
        };
        if !is_unir_media(&content) {
            return;
        }
        let id = msg.info.id.clone();
        {
            let mut usados = session.usados.lock().unwrap();
            if usados.contains(&id) {
                return;
            }
            let mut items = session.items.lock().unwrap();
            if items.len() >= UNIR_MAX_AUDIOS {
                drop(items);
                drop(usados);
                if !session.avisado_lleno.swap(true, Ordering::SeqCst) {
                    let _ = ctx.reply(&format!(
                        "⚠️ Tope de {UNIR_MAX_AUDIOS} audios para la unión; lo que llegue de más se ignorará."
                    ));
                }
                return;
            }
            usados.insert(id);
            items.push(msg);
        }
        let _ = ctx.react("✅");
    }

    fn record_cache(&self, chat: &str, id: &str, msg: &ReceivedMessage, content: &Message) {
        if !is_unir_media(content) {
            return;
        }
        let key = cache_key(chat, id);
        let mut cache = whatsbot_core::lock(&self.cache);
        if !cache.map.contains_key(&key) {
            if cache.order.len() >= UNIR_MAX_CACHE {
                if let Some(oldest) = cache.order.pop_front() {
                    cache.map.remove(&oldest);
                }
            }
            cache.order.push_back(key.clone());
        }
        cache.map.insert(
            key,
            Cached {
                msg: msg.clone(),
                content: content.clone(),
            },
        );
    }
}

impl Default for AudioEditor {
    fn default() -> Self {
        Self::new()
    }
}

fn cache_key(chat: &str, id: &str) -> String {
    format!("{chat}:{id}")
}

/// Desenrolla view-once/efímeros hasta el audio/vídeo real.
pub fn unwrap_media(msg: &Message) -> Option<&Message> {
    let mut m = msg;
    for _ in 0..5 {
        if m.audio.is_some() || m.video.is_some() {
            return Some(m);
        }
        m = m
            .view_once
            .as_deref()
            .or(m.view_once_v2.as_deref())
            .or(m.ephemeral.as_deref())?;
    }
    None
}

fn is_unir_media(content: &Message) -> bool {
    content.audio.is_some() || content.video.is_some()
}

fn media_type(content: &Message) -> &'static str {
    if content.audio.is_some() {
        "audio"
    } else {
        "video"
    }
}

fn es_descargable(content: &Message, media_type: &str) -> bool {
    let media = if media_type == "video" {
        content.video.as_ref()
    } else {
        content.audio.as_ref()
    };
    media
        .map(|m| !m.url.is_empty() || !m.direct_path.is_empty())
        .unwrap_or(false)
}

fn finalizar(
    session: &Arc<Session>,
    sessions: &Arc<Mutex<HashMap<String, Arc<Session>>>>,
    cache: &Arc<Mutex<Cache>>,
    exec: &ExecFn,
    download: &DownloadFn,
) {
    if session.done.swap(true, Ordering::SeqCst) {
        return;
    }
    sessions.lock().unwrap().remove(&session.key);
    let items: Vec<ReceivedMessage> = session.items.lock().unwrap().clone();
    let _ = cache;

    let ctx = &session.invoker;
    if items.is_empty() {
        let _ = ctx.reply("🫥 No se recogió ningún audio; el modo unir termina sin resultado.");
        let _ = ctx.react("🫥");
        return;
    }

    let dir = std::env::temp_dir().join(format!(
        "au_unir_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    if let Err(err) = std::fs::create_dir_all(&dir) {
        finalizar_error(ctx, &err.to_string());
        return;
    }

    let mut inputs: Vec<String> = Vec::new();
    let mut omitidos = 0;
    for (i, item) in items.iter().enumerate() {
        let content = unwrap_media(&item.message).unwrap_or(&item.message);
        let tipo = media_type(content);
        let data = match download(ctx, content, tipo) {
            Ok(data) if !data.is_empty() => data,
            _ => {
                tracing::warn!(indice = i, "⚠️ .au unir: medio omitido");
                omitidos += 1;
                continue;
            }
        };
        let ext = if tipo == "video" { "mp4" } else { "ogg" };
        let raw = dir.join(format!("src_{}.{ext}", inputs.len()));
        if std::fs::write(&raw, data).is_err() {
            omitidos += 1;
            continue;
        }
        inputs.push(raw.to_string_lossy().to_string());
    }

    if inputs.is_empty() {
        let _ = std::fs::remove_dir_all(&dir);
        let causa = if items.len() == 1
            && !es_descargable(&items[0].message, media_type(&items[0].message))
        {
            "el audio no es re-descargable (fue enviado por el bot: reenvíalo desde otro chat y reacciona a esa copia)"
        } else {
            "todos los audios recogidos están expirados o no descargables"
        };
        finalizar_error(ctx, causa);
        return;
    }

    let _ = ctx.react("🔗");
    let merged_path = dir.join("merged.ogg");
    let args = merge_args(&inputs, &merged_path.to_string_lossy());
    if let Err(err) = exec(&args) {
        let _ = std::fs::remove_dir_all(&dir);
        finalizar_error(ctx, &err.to_string());
        return;
    }
    let merged = match std::fs::read(&merged_path) {
        Ok(data) => data,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&dir);
            finalizar_error(ctx, &err.to_string());
            return;
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    if merged.is_empty() {
        finalizar_error(ctx, "la fusión salió vacía");
        return;
    }
    if merged.len() as u64 > MAX_BYTES {
        finalizar_error(
            ctx,
            &format!(
                "el audio unido pesa {:.1} MB y WhatsApp lo rechaza; une menos o más cortos",
                merged.len() as f64 / (1024.0 * 1024.0)
            ),
        );
        return;
    }
    if let Err(err) = ctx.send_audio(&merged, "audio/ogg; codecs=opus", session.vn, 0) {
        finalizar_error(ctx, &err.to_string());
        return;
    }
    let _ = ctx.react("✅");
    let mut text = format!("🔗 Audios unidos: {}", inputs.len());
    if omitidos > 0 {
        text.push_str(&format!(
            " ({omitidos} omitidos: expirados o no descargables)"
        ));
    }
    let _ = ctx.reply(&text);
}

fn finalizar_error(ctx: &Context, err: &str) {
    tracing::error!(error = err, "Error en AU/unir (fusión)");
    let _ = ctx.react("❌");
    let _ = ctx.reply(&format!("❌ Error al unir audios: {err}"));
}

/// Argumentos de normalización.
pub fn normalize_args(
    input: &str,
    output: &str,
    has_start: bool,
    start: f64,
    has_dur: bool,
    duration: f64,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-i".into(),
        input.into(),
        "-vn".into(),
        "-ar".into(),
        "48000".into(),
    ];
    if has_start {
        args.extend(["-ss".into(), format!("{start}")]);
    }
    if has_dur {
        args.extend(["-t".into(), format!("{duration}")]);
    }
    args.extend([
        "-c:a".into(),
        "libopus".into(),
        "-f".into(),
        "ogg".into(),
        output.into(),
    ]);
    args
}

/// Argumentos de fusión (concat de N pistas mono 48 kHz).
pub fn merge_args(inputs: &[String], output: &str) -> Vec<String> {
    let n = inputs.len();
    let chains: Vec<String> = (0..n)
        .map(|i| format!("[{i}:a]aformat=sample_rates=48000:channel_layouts=mono[a{i}]"))
        .collect();
    let labels: Vec<String> = (0..n).map(|i| format!("[a{i}]")).collect();
    let graph = format!(
        "{};{}concat=n={n}:v=0:a=1[out]",
        chains.join(";"),
        labels.join("")
    );
    let mut args: Vec<String> = vec!["-y".into()];
    for input in inputs {
        args.extend(["-i".into(), input.clone()]);
    }
    args.extend([
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "[out]".into(),
        "-vn".into(),
        "-c:a".into(),
        "libopus".into(),
        "-ar".into(),
        "48000".into(),
        "-b:a".into(),
        "64k".into(),
        "-f".into(),
        "ogg".into(),
        output.into(),
    ]);
    args
}

/// Interpreta un tiempo (`2.5`, `2,5`, `8.3s`, `-3`).
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let bytes = s.as_bytes();
    let mut end = 0;
    let mut seen_dot = false;
    while end < bytes.len() {
        let c = bytes[end];
        if c.is_ascii_digit() {
            end += 1;
            continue;
        }
        if c == b'.' && !seen_dot {
            seen_dot = true;
            end += 1;
            continue;
        }
        if (c == b'+' || c == b'-') && end == 0 {
            end += 1;
            continue;
        }
        break;
    }
    if end == 0 {
        return None;
    }
    s[..end].parse::<f64>().ok()
}

impl Addon for AudioEditor {
    fn commands(&self) -> Vec<String> {
        vec!["au".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let chat = ctx.chat_jid().to_string();
        let owner = {
            let owner = ctx.sender_jid().to_string();
            if owner.is_empty() {
                chat.clone()
            } else {
                owner
            }
        };
        let sub = ctx
            .args
            .first()
            .map(|a| a.to_lowercase())
            .unwrap_or_default();

        // .au unir
        if sub == "unir" {
            let vn = ctx.args[1..].iter().any(|a| a.to_lowercase() == "vn");
            if let Some(segundo) = ctx.args.get(1) {
                let segundo = segundo.to_lowercase();
                if segundo == "cancel" || segundo == "cancelar" {
                    return self.cancelar(ctx, &chat, &owner);
                }
            }
            return self.iniciar(ctx, &chat, &owner, vn);
        }

        let Some(quoted) = ctx.quoted_message().cloned() else {
            ctx.react("🎧")?;
            return ctx.reply("❌ Debes responder a un mensaje de audio o video.");
        };
        if quoted.audio.is_none() && quoted.video.is_none() {
            ctx.react("🎧")?;
            return ctx.reply("❌ Debes responder a un mensaje de audio o video.");
        }
        let media_type = if quoted.video.is_some() {
            "video"
        } else {
            "audio"
        };

        let dir = self.tmp_dir();
        let _guard = TempGuard(dir.clone());
        ctx.react("📥")?;
        let data = match (self.download)(ctx, &quoted, media_type) {
            Ok(data) => data,
            Err(err) => return Self::error_medio(ctx, &err),
        };
        if data.is_empty() {
            return Self::error_medio(
                ctx,
                &CoreError::Message(
                    "El buffer devuelto está vacío. El medio original podría estar expirado o inaccesible."
                        .into(),
                ),
            );
        }
        let raw_path = dir.join("raw.tmp");
        if let Err(err) = std::fs::write(&raw_path, data) {
            return Self::error_medio(ctx, &CoreError::from(err));
        }
        let processed = dir.join("processed.ogg");

        match sub.as_str() {
            "vn" | "audio" => {
                let as_voice = sub == "vn";
                ctx.react("🔄")?;
                if let Err(err) = self.normalize(&raw_path, &processed, None, None) {
                    return Self::error_medio(ctx, &err);
                }
                let buf = match std::fs::read(&processed) {
                    Ok(buf) => buf,
                    Err(err) => return Self::error_medio(ctx, &CoreError::from(err)),
                };
                let _ = std::fs::remove_dir_all(&dir);
                ctx.send_audio(&buf, "audio/ogg; codecs=opus", as_voice, 0)?;
                return ctx.react("✅");
            }
            "r" => {
                if ctx.args.len() < 3 {
                    ctx.reply("❌ Uso: .au r <inicio> <fin> [vn]\nEjemplo: .au r 0 5.5 vn")?;
                    return ctx.react("⚠️");
                }
                let start = parse_time(&ctx.args[1]);
                let end = parse_time(&ctx.args[2]);
                let as_voice = ctx
                    .args
                    .get(3)
                    .map(|a| a.to_lowercase() == "vn")
                    .unwrap_or(false);
                let (Some(start), Some(end)) = (start, end) else {
                    ctx.reply("❌ Tiempos inválidos. Asegúrate de que inicio < fin y sean números positivos.")?;
                    return ctx.react("⚠️");
                };
                if start < 0.0 || end <= start {
                    ctx.reply("❌ Tiempos inválidos. Asegúrate de que inicio < fin y sean números positivos.")?;
                    return ctx.react("⚠️");
                }
                ctx.react("✂️")?;
                if let Err(err) =
                    self.normalize(&raw_path, &processed, Some(start), Some(end - start))
                {
                    return Self::error_medio(ctx, &err);
                }
                let buf = match std::fs::read(&processed) {
                    Ok(buf) => buf,
                    Err(err) => return Self::error_medio(ctx, &CoreError::from(err)),
                };
                let _ = std::fs::remove_dir_all(&dir);
                ctx.send_audio(&buf, "audio/ogg; codecs=opus", as_voice, 0)?;
                return ctx.react("✅");
            }
            _ => {}
        }
        let _ = std::fs::remove_dir_all(&dir);
        ctx.reply(HELP_TEXT)?;
        ctx.react("ℹ️")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::MediaMessage;

    #[test]
    fn audio_editor_commands() {
        assert_eq!(AudioEditor::new().commands(), vec!["au".to_string()]);
    }

    #[test]
    fn au_parse_time() {
        let casos = [
            ("2.5", Some(2.5)),
            ("2,5", Some(2.5)),
            ("8.3s", Some(8.3)),
            ("12", Some(12.0)),
            ("-3", Some(-3.0)),
            ("abc", None),
            ("", None),
        ];
        for (entrada, want) in casos {
            assert_eq!(parse_time(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn au_normalize_args() {
        let args = normalize_args("in.ogg", "out.ogg", true, 2.5, true, 8.0).join(" ");
        for want in [
            "-i in.ogg",
            "-ss 2.5",
            "-t 8",
            "-ar 48000",
            "libopus",
            "-f ogg",
        ] {
            assert!(args.contains(want), "args sin {want:?}: {args}");
        }
        let args = normalize_args("in.ogg", "out.ogg", true, 2.5, true, 8.0);
        assert_eq!(args.last().unwrap(), "out.ogg");

        let sin_cortes = normalize_args("a", "b", false, 0.0, false, 0.0).join(" ");
        assert!(!sin_cortes.contains("-ss"));
        assert!(!sin_cortes.contains("-t "));
    }

    #[test]
    fn au_merge_args() {
        let args = merge_args(&["a.ogg".to_string(), "b.ogg".to_string()], "out.ogg").join(" ");
        for want in [
            "-i a.ogg",
            "-i b.ogg",
            "-filter_complex",
            "concat=n=2:v=0:a=1[out]",
            "-map [out]",
        ] {
            assert!(args.contains(want), "args sin {want:?}: {args}");
        }
        let args = merge_args(&["a.ogg".to_string()], "out.ogg");
        assert_eq!(args.last().unwrap(), "out.ogg");
        let _ = args;
    }

    #[test]
    fn au_sin_media_citado() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("au", &["r", "1", "2"]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message::text("au r 1 2"),
        }));
        AudioEditor::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["🎧".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Debes responder a un mensaje de audio o video"));
    }

    fn ctx_sesion(c: &Arc<Capture>, args: &[&str], id: &str) -> Context {
        let mut ctx = c.ctx("au", args);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                id: id.into(),
                ..Default::default()
            },
            message: Message::text("au"),
        }));
        ctx
    }

    #[test]
    fn unir_inicia_cancela_y_limpia() {
        let editor = AudioEditor::new().with_unir_duration(Duration::from_secs(3600));
        let c = Arc::new(Capture::default());
        editor
            .handle(&ctx_sesion(&c, &["unir", "vn"], "M1"))
            .unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("Modo unir activado"), "{textos:?}");
        assert!(textos[0].contains("nota de voz"), "{textos:?}");

        let cancel = Arc::new(Capture::default());
        editor
            .handle(&ctx_sesion(&cancel, &["unir", "cancel"], "M2"))
            .unwrap();
        let textos = cancel.texts();
        assert!(textos[0].contains("Unión cancelada"), "{textos:?}");

        let nada = Arc::new(Capture::default());
        editor
            .handle(&ctx_sesion(&nada, &["unir", "cancelar"], "M3"))
            .unwrap();
        assert!(
            nada.texts()[0].contains("No hay ninguna unión"),
            "{:?}",
            nada.texts()
        );
    }

    #[test]
    fn unir_recoge_medio_y_reaccion_desconocida() {
        let editor = AudioEditor::new().with_unir_duration(Duration::from_secs(3600));
        let c = Arc::new(Capture::default());
        editor.handle(&ctx_sesion(&c, &["unir"], "M1")).unwrap();

        let medio = Arc::new(Capture::default());
        let mut ctx = ctx_sesion(&medio, &[], "A1");
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                id: "A1".into(),
                ..Default::default()
            },
            message: Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            },
        }));
        editor.registrar_medio(&ctx, ctx.message.as_ref().unwrap());
        assert_eq!(medio.reactions(), vec!["✅".to_string()]);

        // Reacción a un medio no cacheado: aviso una sola vez.
        let aviso = Arc::new(Capture::default());
        let mut rctx = ctx_sesion(&aviso, &[], "R1");
        rctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        let reaccion = whatsbot_core::message::ReactionMessage {
            target_id: "NO-EXISTE".into(),
            text: "👍".into(),
            participant: "1@s.whatsapp.net".into(),
            ..Default::default()
        };
        let reactor = Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER);
        editor.registrar_reaccion(&rctx, &reaccion, &reactor);
        assert_eq!(aviso.texts().len(), 1);
        assert!(aviso.texts()[0].contains("No tengo en caché"));
        editor.registrar_reaccion(&rctx, &reaccion, &reactor);
        assert_eq!(aviso.texts().len(), 1, "el aviso no debe repetirse");
    }

    #[test]
    fn unir_finaliza_y_envia_audio() {
        let c = Arc::new(Capture::default());
        let editor = AudioEditor::with(
            |_args| {
                // El merge escribe la salida (último argumento).
                std::fs::write(_args.last().unwrap(), b"ogg-unido").unwrap();
                Ok(Vec::new())
            },
            |_, _, _| Ok(b"audio".to_vec()),
        )
        .with_unir_duration(Duration::from_millis(100));
        editor.handle(&ctx_sesion(&c, &["unir"], "M1")).unwrap();

        let medio = ctx_sesion(&c, &[], "A1");
        let mut medio = medio;
        medio.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                id: "A1".into(),
                ..Default::default()
            },
            message: Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            },
        }));
        editor.registrar_medio(&medio, medio.message.as_ref().unwrap());

        // Espera acotada: bajo carga el hilo de finalización puede tardar.
        let limite = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < limite && !c.messages().iter().any(|m| m.audio.is_some())
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mensajes = c.messages();
        let audio = mensajes
            .iter()
            .find_map(|m| m.audio.clone())
            .expect("debía enviar el audio unido");
        assert_eq!(audio.mimetype.as_deref(), Some("audio/ogg; codecs=opus"));
        let textos = c.texts();
        assert!(
            textos.iter().any(|t| t.contains("Audios unidos: 1")),
            "{textos:?}"
        );
    }

    #[test]
    fn au_recorta_audio_citado() {
        let exec_args = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = exec_args.clone();
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("au", &["r", "1", "2", "vn"]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    text: Some("au r 1 2 vn".into()),
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(Message {
                            audio: Some(MediaMessage::default()),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        let editor = AudioEditor::with(
            move |args| {
                *registro.lock().unwrap() = args.to_vec();
                let out = args.last().unwrap().clone();
                std::fs::write(out, b"ogg-final").unwrap();
                Ok(Vec::new())
            },
            |_, _, _| Ok(b"raw".to_vec()),
        );
        editor.handle(&ctx).unwrap();
        let args = exec_args.lock().unwrap().join(" ");
        assert!(args.contains("-ss 1"), "{args}");
        assert!(args.contains("-t 1"), "{args}");
        let messages = c.messages();
        let audio = messages.last().unwrap().audio.as_ref().unwrap();
        assert!(audio.is_ptt);
    }

    #[test]
    fn au_helpers_puros() {
        let editor = AudioEditor::default();
        assert!(editor.is_heavy());
        assert_eq!(editor.commands(), vec!["au".to_string()]);

        // unwrap_media desenvuelve cada contenedor.
        let audio = Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        };
        let view_once = Message {
            view_once: Some(Box::new(audio.clone())),
            ..Default::default()
        };
        assert!(unwrap_media(&view_once).unwrap().audio.is_some());
        let view_once_v2 = Message {
            view_once_v2: Some(Box::new(audio.clone())),
            ..Default::default()
        };
        assert!(unwrap_media(&view_once_v2).unwrap().audio.is_some());
        let ephemeral = Message {
            ephemeral: Some(Box::new(audio.clone())),
            ..Default::default()
        };
        assert!(unwrap_media(&ephemeral).unwrap().audio.is_some());
        assert!(unwrap_media(&Message::text("x")).is_none());

        // es_descargable y media_type.
        let con_url = Message {
            audio: Some(MediaMessage {
                url: "https://x".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(es_descargable(&con_url, "audio"));
        let video = Message {
            video: Some(MediaMessage {
                direct_path: "/x".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(es_descargable(&video, "video"));
        let sin_rutas = Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        };
        assert!(!es_descargable(&sin_rutas, "audio"));
        assert!(!es_descargable(&Message::default(), "audio"));
        assert_eq!(media_type(&audio), "audio");
        assert_eq!(media_type(&video), "video");
    }

    fn ctx_citando(c: &Arc<Capture>, args: &[&str], citado: Message) -> Context {
        let mut ctx = c.ctx("au", args);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    text: Some("au".into()),
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(citado)),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn au_handle_ramas() {
        let c = Arc::new(Capture::default());
        let audio = Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        };

        // Cita que no es audio ni vídeo.
        AudioEditor::new()
            .handle(&ctx_citando(&c, &["vn"], Message::text("solo texto")))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("🎧"));

        let editor_ok = AudioEditor::with(
            |args| {
                let out = args.last().unwrap().clone();
                std::fs::write(out, b"ogg").unwrap();
                Ok(Vec::new())
            },
            |_, _, _| Ok(b"raw".to_vec()),
        );

        // Recorte: faltan tiempos, tiempos inválidos y rango invertido.
        for args in [vec!["r"], vec!["r", "abc", "2"], vec!["r", "5", "2"]] {
            editor_ok
                .handle(&ctx_citando(&c, &args, audio.clone()))
                .unwrap();
            assert_eq!(c.reactions().last().map(String::as_str), Some("⚠️"));
        }

        // Error de descarga y descarga vacía.
        let editor_malo = AudioEditor::with(
            |_| Ok(Vec::new()),
            |_, _, _| Err(CoreError::Message("sin medio".into())),
        );
        editor_malo
            .handle(&ctx_citando(&c, &["vn"], audio.clone()))
            .unwrap();
        assert!(
            c.texts().last().unwrap().contains("Error procesando medio"),
            "{:?}",
            c.texts()
        );
        let editor_vacio = AudioEditor::with(|_| Ok(Vec::new()), |_, _, _| Ok(Vec::new()));
        editor_vacio
            .handle(&ctx_citando(&c, &["vn"], audio.clone()))
            .unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("buffer devuelto está vacío"),
            "{:?}",
            c.texts()
        );

        // Subcomando desconocido con cita válida: ayuda.
        editor_ok
            .handle(&ctx_citando(&c, &["x"], audio.clone()))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("ℹ️"));

        // Voz: normaliza y envía nota de voz.
        editor_ok.handle(&ctx_citando(&c, &["vn"], audio)).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn au_registrar_bordes_y_cache() {
        let editor = AudioEditor::new().with_unir_duration(Duration::from_secs(3600));
        let c = Arc::new(Capture::default());
        editor.handle(&ctx_sesion(&c, &["unir"], "M1")).unwrap();
        let dueno = Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER);

        let ctx_medio = |id: &str, sender: Jid| -> Context {
            let mut ctx = ctx_sesion(&c, &[], id);
            ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    sender,
                    id: id.into(),
                    ..Default::default()
                },
                message: Message {
                    audio: Some(MediaMessage::default()),
                    ..Default::default()
                },
            }));
            ctx
        };

        // Sin medio.
        let ctx = ctx_sesion(&c, &[], "X");
        editor.registrar_medio(&ctx, ctx.message.as_ref().unwrap());
        // Id vacío.
        let sin_id = ctx_medio("", dueno.clone());
        editor.registrar_medio(&sin_id, sin_id.message.as_ref().unwrap());
        // Remitente vacío: el dueño es el chat y no hay sesión con esa clave.
        let sin_remitente = ctx_medio("B2", Jid::empty());
        editor.registrar_medio(&sin_remitente, sin_remitente.message.as_ref().unwrap());
        // Reacción con reactor vacío (clave del chat, sin sesión).
        editor.registrar_reaccion(
            &sin_remitente,
            &whatsbot_core::message::ReactionMessage::default(),
            &Jid::empty(),
        );

        // Medio con sesión: se registra una vez y se reacciona desde la caché.
        let medio = ctx_medio("B3", dueno.clone());
        editor.registrar_medio(&medio, medio.message.as_ref().unwrap());
        editor.registrar_medio(&medio, medio.message.as_ref().unwrap()); // ya usado
        let reaccion = whatsbot_core::message::ReactionMessage {
            target_id: "B3".into(),
            ..Default::default()
        };
        editor.registrar_reaccion(&medio, &reaccion, &dueno);
        editor.registrar_reaccion(&medio, &reaccion, &dueno); // ya usado
        editor.registrar_reaccion(
            &medio,
            &whatsbot_core::message::ReactionMessage::default(),
            &dueno,
        ); // sin destino

        // Tope de audios: se avisa una sola vez.
        for i in 0..UNIR_MAX_AUDIOS + 1 {
            let ctx = ctx_medio(&format!("T{i}"), dueno.clone());
            editor.registrar_medio(&ctx, ctx.message.as_ref().unwrap());
        }
        let textos = c.texts();
        assert_eq!(
            textos.iter().filter(|t| t.contains("Tope de")).count(),
            1,
            "{textos:?}"
        );

        // Caché llena: se desaloja la entrada más vieja.
        let cache = AudioEditor::new();
        for i in 0..UNIR_MAX_CACHE + 1 {
            cache.record_cache(
                "chat",
                &format!("C{i}"),
                &whatsbot_core::message::ReceivedMessage::default(),
                &Message {
                    audio: Some(MediaMessage::default()),
                    ..Default::default()
                },
            );
        }
        {
            let guard = cache.cache.lock().unwrap();
            assert_eq!(guard.order.len(), UNIR_MAX_CACHE);
            assert!(!guard.map.contains_key(&cache_key("chat", "C0")));
        }

        // Una sesión terminada se elimina.
        let corta = AudioEditor::new().with_unir_duration(Duration::from_millis(20));
        let c2 = Arc::new(Capture::default());
        corta.handle(&ctx_sesion(&c2, &["unir"], "M9")).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(corta.sessions.lock().unwrap().is_empty());
    }
}
