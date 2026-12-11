//! Núcleo del diagnóstico `.debug-st` / `.sdebug`: formato seguro, lectura de
//! EXIF de WebP y parseo de ffprobe. Réplica de la parte pura de
//! `addons/debug_st.go`.
//!
//! El addon completo (caché de protobuf, secciones del reporte, descarga real)
//! se porta por fases; este módulo contiene las piezas verificables.

/// Describe un secreto sin exponerlo: longitud + prefijo corto.
pub fn secreto(raw: &[u8]) -> String {
    if raw.is_empty() {
        return "no".to_string();
    }
    let prefijo = &raw[..raw.len().min(4)];
    let hex: String = prefijo.iter().map(|b| format!("{b:02x}")).collect();
    format!("{} bytes (prefijo {hex})", raw.len())
}

/// Recorta un `DirectPath` a su parte relativa sin query.
pub fn ruta_segura(raw: &str) -> String {
    if raw.is_empty() {
        return "no".to_string();
    }
    let mut raw = raw.split('?').next().unwrap_or("").to_string();
    if raw.chars().count() > 100 {
        raw = raw.chars().take(100).collect::<String>() + "…";
    }
    raw
}

/// Texto o guion si está vacío.
pub fn texto_o_guion(v: &str) -> &str {
    if v.is_empty() { "—" } else { v }
}

/// `true`/`false`.
pub fn booleano(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

/// Entero sin signo.
pub fn entero(v: u32) -> String {
    v.to_string()
}

/// `N bytes`.
pub fn bytes_len(b: &[u8]) -> String {
    format!("{} bytes", b.len())
}

// ─── EXIF del WebP ─────────────────────────────────────────────────────────

/// Extrae el payload de un chunk RIFF concreto.
pub fn webp_chunk(data: &[u8], fourcc: &[u8; 4]) -> Option<Vec<u8>> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        if start
            .checked_add(size)
            .map(|end| end > data.len())
            .unwrap_or(true)
        {
            break;
        }
        if &data[pos..pos + 4] == fourcc {
            return Some(data[start..start + size].to_vec());
        }
        pos = start + size;
        if pos % 2 == 1 {
            pos += 1;
        }
    }
    None
}

/// Lee un entero de 16 bits.
pub fn leer16(b: &[u8], little: bool) -> u16 {
    if b.len() < 2 {
        return 0;
    }
    let par = [b[0], b[1]];
    if little {
        u16::from_le_bytes(par)
    } else {
        u16::from_be_bytes(par)
    }
}

/// Lee un entero de 32 bits.
pub fn leer32(b: &[u8], little: bool) -> u32 {
    if b.len() < 4 {
        return 0;
    }
    let par = [b[0], b[1], b[2], b[3]];
    if little {
        u32::from_le_bytes(par)
    } else {
        u32::from_be_bytes(par)
    }
}

/// Localiza el tag UserComment (0x9286) en el TIFF.
pub fn exif_user_comment(payload: &[u8]) -> Option<Vec<u8>> {
    let payload = if payload.len() > 6 && &payload[..6] == b"Exif\x00\x00" {
        &payload[6..]
    } else {
        payload
    };
    if payload.len() < 8 {
        return None;
    }
    let little = match (payload[0], payload[1]) {
        (b'I', b'I') => true,
        (b'M', b'M') => false,
        _ => return None,
    };
    if leer16(&payload[2..], little) != 42 {
        return None;
    }
    let ifd = leer32(&payload[4..], little) as usize;
    if ifd + 2 > payload.len() {
        return None;
    }
    let n = leer16(&payload[ifd..], little) as usize;
    for i in 0..n {
        let off = ifd + 2 + i * 12;
        if off + 12 > payload.len() {
            break;
        }
        let tag = leer16(&payload[off..], little);
        if tag != 0x9286 {
            continue;
        }
        let count = leer32(&payload[off + 4..], little) as usize;
        let value_off = leer32(&payload[off + 8..], little) as usize;
        if count == 0 {
            return None;
        }
        if count <= 4 {
            if off + 8 + count > payload.len() {
                return None;
            }
            return Some(payload[off + 8..off + 8 + count].to_vec());
        }
        if value_off
            .checked_add(count)
            .map(|end| end > payload.len())
            .unwrap_or(true)
        {
            return None;
        }
        return Some(payload[value_off..value_off + count].to_vec());
    }
    None
}

/// Quita ceros y espacios de relleno.
pub fn trim_padding(raw: &[u8]) -> Vec<u8> {
    let mut raw = raw.to_vec();
    while raw.last() == Some(&0) {
        raw.pop();
    }
    let mut raw = String::from_utf8_lossy(&raw).trim().as_bytes().to_vec();
    if raw.len() >= 8 {
        let prefijo = &raw[..8];
        if prefijo == b"ASCII\x00\x00\x00" || prefijo == b"UNICODE\x00" {
            raw = trim_padding(&raw[8..]);
        }
    }
    raw
}

/// Devuelve el JSON del EXIF si existe: (texto, tamaño del payload, ok).
pub fn exif_json(webp: &[u8]) -> (String, usize, bool) {
    let Some(payload) = webp_chunk(webp, b"EXIF") else {
        return (String::new(), 0, false);
    };
    if let Some(comment) = exif_user_comment(&payload) {
        let limpio = trim_padding(&comment);
        if !limpio.is_empty() {
            let texto = String::from_utf8_lossy(&limpio).to_string();
            if serde_json::from_str::<serde_json::Value>(&texto).is_ok() {
                return (texto, payload.len(), true);
            }
            let s = json_en(&payload);
            if !s.is_empty() {
                return (s, payload.len(), true);
            }
            return (texto, payload.len(), true);
        }
    }
    (json_en(&payload), payload.len(), true)
}

/// Busca el primer objeto JSON válido dentro de un bloque binario.
pub fn json_en(raw: &[u8]) -> String {
    let Some(inicio) = raw.iter().position(|b| *b == b'{') else {
        return String::new();
    };
    let mut fin = raw.len();
    while fin > inicio {
        if raw[fin - 1] != b'}' {
            fin -= 1;
            continue;
        }
        let candidato = &raw[inicio..fin];
        if let Ok(texto) = std::str::from_utf8(candidato) {
            if serde_json::from_str::<serde_json::Value>(texto).is_ok() {
                return texto.to_string();
            }
        }
        fin -= 1;
    }
    String::new()
}

// ─── ffprobe del audio ────────────────────────────────────────────────────

/// Metadatos de audio de ffprobe.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeResultado {
    /// Códec.
    pub codec: String,
    /// Canales.
    pub channels: i64,
    /// Frecuencia de muestreo.
    pub sample_rate: String,
    /// Duración (s).
    pub duration: f64,
}

/// Parsea la salida JSON de ffprobe.
pub fn parsear_probe(raw: &[u8]) -> std::result::Result<ProbeResultado, String> {
    #[derive(serde::Deserialize, Default)]
    struct Stream {
        #[serde(default)]
        codec_type: String,
        #[serde(default)]
        codec_name: String,
        #[serde(default)]
        channels: i64,
        #[serde(default)]
        sample_rate: String,
        #[serde(default)]
        duration: String,
    }
    #[derive(serde::Deserialize, Default)]
    struct Format {
        #[serde(default)]
        duration: String,
    }
    #[derive(serde::Deserialize, Default)]
    struct Parsed {
        #[serde(default)]
        format: Format,
        #[serde(default)]
        streams: Vec<Stream>,
    }

    let parsed: Parsed = serde_json::from_slice(raw).map_err(|err| err.to_string())?;
    let mut out = ProbeResultado::default();
    let mut encontrado = false;
    for stream in parsed.streams {
        if stream.codec_type != "audio" {
            continue;
        }
        encontrado = true;
        out.codec = stream.codec_name;
        out.channels = stream.channels;
        out.sample_rate = stream.sample_rate;
        if let Ok(v) = stream.duration.parse::<f64>() {
            out.duration = v;
        }
        break;
    }
    if !encontrado {
        return Err("sin pista de audio en ffprobe".to_string());
    }
    if out.duration == 0.0 {
        if let Ok(v) = parsed.format.duration.parse::<f64>() {
            out.duration = v;
        }
    }
    Ok(out)
}

/// Texto legible del probe.
pub fn probe_texto(r: &ProbeResultado) -> String {
    let sr = if r.sample_rate.is_empty() {
        "?"
    } else {
        &r.sample_rate
    };
    format!(
        "• Códec: {}\n• Canales: {}\n• Muestreo: {sr} Hz\n• Duración: {:.2}s",
        texto_o_guion(&r.codec),
        r.channels,
        r.duration
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn webp_con_chunk(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF".to_vec();
        let size = 4 + 8 + payload.len() + (payload.len() % 2);
        out.extend((size as u32).to_le_bytes());
        out.extend(b"WEBP");
        out.extend(fourcc);
        out.extend((payload.len() as u32).to_le_bytes());
        out.extend(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    /// TIFF mínimo little-endian con un tag UserComment.
    fn exif_blob(json: &str) -> Vec<u8> {
        let data = json.as_bytes();
        let mut tiff = Vec::new();
        tiff.extend(b"II");
        tiff.extend(42u16.to_le_bytes());
        tiff.extend(8u32.to_le_bytes());
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(0x9286u16.to_le_bytes());
        tiff.extend(2u16.to_le_bytes());
        tiff.extend((data.len() as u32).to_le_bytes());
        let value_off = 8 + 2 + 12 + 4;
        tiff.extend((value_off as u32).to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(data);
        let mut out = b"Exif\x00\x00".to_vec();
        out.extend(tiff);
        out
    }

    #[test]
    fn exif_json_del_webp() {
        let exif = exif_blob(r#"{"sticker-pack-name":"PackX","publisher":"PubY"}"#);
        let webp = webp_con_chunk(b"EXIF", &exif);
        let (texto, n, ok) = exif_json(&webp);
        assert!(ok);
        assert_eq!(n, exif.len());
        for want in ["sticker-pack-name", "PackX", "PubY"] {
            assert!(texto.contains(want), "JSON EXIF inesperado: {texto:?}");
        }

        // Fallback: JSON plano dentro del chunk, sin cabecera TIFF.
        let plano = br#"{"ok":true,"pack":"prueba"}"#;
        let webp2 = webp_con_chunk(b"EXIF", plano);
        let (texto, _, ok) = exif_json(&webp2);
        assert!(ok);
        assert_eq!(texto, String::from_utf8_lossy(plano));

        let (_, _, ok) = exif_json(&webp_con_chunk(b"VP8X", &[1, 2, 3]));
        assert!(!ok, "no debía encontrar EXIF");
    }

    #[test]
    fn parse_probe() {
        let raw = br#"{"format":{"duration":"2.50"},"streams":[{"codec_type":"video","codec_name":"h264"},{"codec_type":"audio","codec_name":"opus","channels":1,"sample_rate":"48000"}]}"#;
        let res = parsear_probe(raw).unwrap();
        assert_eq!(res.codec, "opus");
        assert_eq!(res.channels, 1);
        assert_eq!(res.sample_rate, "48000");
        assert_eq!(res.duration, 2.5);

        assert!(parsear_probe(br#"{"streams":[{"codec_type":"video"}]}"#).is_err());
        assert!(parsear_probe(b"no json").is_err());
    }

    #[test]
    fn secret_y_path() {
        assert_eq!(secreto(&[]), "no");
        assert_eq!(
            secreto(&[0xde, 0xad, 0xbe, 0xef, 0x01]),
            "5 bytes (prefijo deadbeef)"
        );
        assert_eq!(ruta_segura("/v/t62/x?token=abc"), "/v/t62/x");
        assert_eq!(ruta_segura(""), "no");
    }

    #[test]
    fn probe_texto_formatea() {
        let texto = probe_texto(&ProbeResultado {
            codec: "opus".into(),
            channels: 1,
            sample_rate: String::new(),
            duration: 1.5,
        });
        assert!(texto.contains("opus"));
        assert!(texto.contains("? Hz"));
        assert!(texto.contains("1.50s"));
    }
}

// ─── Caché de stickers originales ──────────────────────────────────────────

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use whatsbot_core::message::MediaMessage;
use whatsbot_core::{Addon, Context, Message, Result};

/// Límite de la caché.
pub const CACHE_LIMIT: usize = 100;

/// Mensaje original cacheado.
#[derive(Debug, Clone, Default)]
pub struct Cached {
    /// Mensaje completo.
    pub message: Option<Message>,
    /// Tipo de stanza.
    pub tipo: String,
    /// Tipo de media.
    pub media_type: String,
}

#[derive(Default)]
struct CacheInner {
    map: HashMap<String, Cached>,
    order: VecDeque<String>,
}

/// Envoltorios detectados hasta el sticker.
#[derive(Debug, Clone, Default)]
pub struct Wrapper {
    /// Cadena de envoltorios.
    pub chain: Vec<String>,
    /// Sticker encontrado.
    pub sticker: Option<MediaMessage>,
    /// Audio anidado del sticker.
    pub audio: Option<MediaMessage>,
    /// Mensaje interior.
    pub inner: Option<Message>,
}

/// Recorre los envoltorios conocidos hasta el sticker.
pub fn inspect_wrappers(msg: &Message) -> Wrapper {
    let mut out = Wrapper::default();
    let mut cur = Some(msg.clone());
    for _ in 0..8 {
        let Some(m) = cur.take() else { break };
        if let Some(inner) = &m.audio_sticker {
            out.chain.push("AudioStickerMessage (campo 134)".into());
            cur = Some((**inner).clone());
        } else if let Some(inner) = &m.lottie_sticker {
            out.chain.push("LottieStickerMessage (campo 74)".into());
            cur = Some((**inner).clone());
        } else if let Some(inner) = &m.ephemeral {
            out.chain.push("EphemeralMessage".into());
            cur = Some((**inner).clone());
        } else if let Some(inner) = &m.view_once {
            out.chain.push("ViewOnceMessage".into());
            cur = Some((**inner).clone());
        } else if let Some(inner) = &m.view_once_v2 {
            out.chain.push("ViewOnceMessageV2".into());
            cur = Some((**inner).clone());
        } else if let Some(inner) = &m.document_with_caption {
            out.chain.push("DocumentWithCaptionMessage".into());
            cur = Some((**inner).clone());
        } else {
            out.sticker = m.sticker.clone();
            out.audio = m.audio.clone();
            out.inner = Some(m);
            return out;
        }
    }
    out
}

/// Texto de la cadena de envoltorios.
pub fn chain_text(chain: &[String]) -> String {
    if chain.is_empty() {
        return "directo (StickerMessage)".to_string();
    }
    format!("{} → StickerMessage", chain.join(" → "))
}

type DownloadFn = Arc<dyn Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync>;
type ProbeFn = Arc<dyn Fn(&[u8]) -> std::result::Result<ProbeResultado, String> + Send + Sync>;

/// Addon `.debug-st` / `.sdebug`.
pub struct DebugSt {
    cache: Arc<Mutex<CacheInner>>,
    download: DownloadFn,
    probe: ProbeFn,
}

impl DebugSt {
    /// Addon con descarga y ffprobe reales.
    pub fn new() -> Self {
        Self {
            cache: Arc::new(Mutex::new(CacheInner::default())),
            download: Arc::new(|ctx, msg| ctx.download(msg)),
            probe: Arc::new(|data| {
                let dir = std::env::temp_dir().join(format!(
                    "debugst_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                ));
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let ext = if data.starts_with(b"OggS") {
                    "ogg"
                } else {
                    "bin"
                };
                let path = dir.join(format!("audio.{ext}"));
                std::fs::write(&path, data).map_err(|e| e.to_string())?;
                let output = std::process::Command::new("ffprobe")
                    .args([
                        "-v",
                        "error",
                        "-print_format",
                        "json",
                        "-show_format",
                        "-show_streams",
                    ])
                    .arg(&path)
                    .output()
                    .map_err(|e| e.to_string());
                let _ = std::fs::remove_dir_all(&dir);
                let output = output?;
                parsear_probe(&output.stdout)
            }),
        }
    }

    /// Addon con descarga y probe inyectados (tests).
    pub fn with(
        download: impl Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync + 'static,
        probe: impl Fn(&[u8]) -> std::result::Result<ProbeResultado, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            cache: Arc::new(Mutex::new(CacheInner::default())),
            download: Arc::new(download),
            probe: Arc::new(probe),
        }
    }

    /// Guarda un mensaje entrante si contiene un sticker.
    pub fn remember(&self, id: &str, message: &Message, tipo: &str, media_type: &str) -> bool {
        if id.is_empty() || inspect_wrappers(message).sticker.is_none() {
            return false;
        }
        let mut cache = whatsbot_core::lock(&self.cache);
        if !cache.map.contains_key(id) {
            cache.order.push_back(id.to_string());
        }
        cache.map.insert(
            id.to_string(),
            Cached {
                message: Some(message.clone()),
                tipo: tipo.to_string(),
                media_type: media_type.to_string(),
            },
        );
        while cache.order.len() > CACHE_LIMIT {
            if let Some(viejo) = cache.order.pop_front() {
                cache.map.remove(&viejo);
            }
        }
        true
    }

    /// Consulta la caché por ID.
    pub fn cache_get(&self, id: &str) -> Option<Cached> {
        if id.is_empty() {
            return None;
        }
        whatsbot_core::lock(&self.cache).map.get(id).cloned()
    }

    /// Vacía la caché.
    pub fn reset_cache(&self) {
        *whatsbot_core::lock(&self.cache) = CacheInner::default();
    }

    /// Número de entradas cacheadas.
    pub fn cache_len(&self) -> usize {
        whatsbot_core::lock(&self.cache).map.len()
    }

    fn stanza_section(ctx: &Context, original: Option<&Cached>) -> String {
        let mut out = String::from("*Stanza (mensaje actual)*\n");
        let Some(message) = &ctx.message else {
            out.push_str("• sin Info disponible\n");
            return out;
        };
        let info = &message.info;
        match original {
            Some(original) => {
                out.push_str(&format!(
                    "• Tipo: {} (original cacheado)\n",
                    texto_o_guion(&original.tipo)
                ));
                out.push_str(&format!(
                    "• MediaType: {} (original cacheado)\n",
                    texto_o_guion(&original.media_type)
                ));
            }
            None => {
                out.push_str(&format!("• Tipo: {}\n", texto_o_guion("")));
                out.push_str(&format!("• MediaType: {}\n", texto_o_guion("")));
            }
        }
        out.push_str(&format!(
            "• Chat: {}\n",
            texto_o_guion(&info.chat.to_string())
        ));
        out.push_str(&format!(
            "• De: {}\n",
            texto_o_guion(&info.sender.to_string())
        ));
        out.push_str(&format!("• ID: {}\n", texto_o_guion(&info.id)));
        if !info.push_name.is_empty() {
            out.push_str(&format!("• PushName: {}\n", info.push_name));
        }
        if info.timestamp_ms != 0 {
            use chrono::TimeZone;
            if let Some(ts) = chrono::Local
                .timestamp_millis_opt(info.timestamp_ms)
                .single()
            {
                out.push_str(&format!(
                    "• Timestamp: {}\n",
                    ts.format("%Y-%m-%d %H:%M:%S %:z")
                ));
            }
        }
        if let Some(ci) = ctx.context_info() {
            out.push_str(&format!(
                "• Cita stanzaID: {}\n",
                texto_o_guion(&ci.stanza_id)
            ));
            out.push_str(&format!(
                "• Cita participante: {}\n",
                texto_o_guion(&ci.participant)
            ));
        }
        out
    }

    fn sticker_section(st: &MediaMessage) -> String {
        let mut out = String::from("*StickerMessage*\n");
        out.push_str(&format!(
            "• Mimetype: {}\n",
            texto_o_guion(st.mimetype.as_deref().unwrap_or(""))
        ));
        out.push_str(&format!(
            "• Tamaño: {}x{}\n",
            entero(st.width),
            entero(st.height)
        ));
        out.push_str(&format!("• FileLength: {}\n", st.file_length.unwrap_or(0)));
        out.push_str(&format!("• IsAnimated: {}\n", booleano(st.is_animated)));
        out.push_str(&format!("• IsLottie: {}\n", booleano(st.is_lottie)));
        out.push_str(&format!("• IsAvatar: {}\n", booleano(st.is_avatar)));
        out.push_str(&format!("• IsAiSticker: {}\n", booleano(st.is_ai)));
        out.push_str(&format!("• Emojis: {}\n", texto_o_guion(&st.emojis)));
        out.push_str(&format!(
            "• AccessibilityLabel: {}\n",
            texto_o_guion(&st.accessibility_label)
        ));
        out.push_str(&format!(
            "• PngThumbnail: {}\n",
            bytes_len(&st.png_thumbnail)
        ));
        out.push_str(&format!("• MediaKey: {}\n", secreto(&st.media_key)));
        out.push_str(&format!("• DirectPath: {}\n", ruta_segura(&st.direct_path)));
        out.push_str(&format!("• FileSHA256: {}\n", secreto(&st.file_sha256)));
        out.push_str(&format!(
            "• FileEncSHA256: {}\n",
            secreto(&st.file_enc_sha256)
        ));
        out
    }

    fn audio_section(a: Option<&MediaMessage>) -> String {
        let Some(a) = a else {
            return String::new();
        };
        let mut out = String::from("\n*AudioMessage anidado (campo 26)*\n");
        out.push_str(&format!(
            "• Mimetype: {}\n",
            texto_o_guion(a.mimetype.as_deref().unwrap_or(""))
        ));
        out.push_str(&format!("• PTT: {}\n", booleano(a.is_ptt)));
        out.push_str(&format!("• Seconds: {}\n", a.seconds));
        out.push_str(&format!("• FileLength: {}\n", a.file_length.unwrap_or(0)));
        out.push_str(&format!("• Waveform: {}\n", bytes_len(&a.waveform)));
        out.push_str(&format!(
            "• StreamingSidecar: {}\n",
            bytes_len(&a.streaming_sidecar)
        ));
        out.push_str(&format!("• ViewOnce: {}\n", booleano(a.view_once)));
        out.push_str(&format!("• DirectPath: {}\n", ruta_segura(&a.direct_path)));
        out.push_str(&format!("• MediaKey: {}\n", secreto(&a.media_key)));
        out.push_str(&format!("• FileSHA256: {}\n", secreto(&a.file_sha256)));
        out.push_str(&format!(
            "• FileEncSHA256: {}\n",
            secreto(&a.file_enc_sha256)
        ));
        out
    }

    fn full_section(
        &self,
        ctx: &Context,
        sticker: &MediaMessage,
        audio: Option<&MediaMessage>,
    ) -> String {
        let mut out = String::from("\n*Descarga real + EXIF + ffprobe*\n");
        let sticker_message = Message {
            sticker: Some(sticker.clone()),
            ..Default::default()
        };
        match (self.download)(ctx, &sticker_message) {
            Err(err) => out.push_str(&format!("• WebP: ❌ error al descargar: {err}\n")),
            Ok(webp) => {
                out.push_str(&format!(
                    "• WebP: ✅ descifrado OK ({} bytes)\n",
                    webp.len()
                ));
                let (exif, exif_len, ok) = exif_json(&webp);
                if !ok {
                    out.push_str("• EXIF: no encontrado en el WebP\n");
                } else {
                    out.push_str(&format!("• EXIF: encontrado ({exif_len} bytes)\n"));
                    if !exif.is_empty() {
                        const MAX: usize = 1500;
                        if exif.len() > MAX {
                            out.push_str(&format!(
                                "```json\n{}\n```\n_(recortado; JSON completo en consola)_\n",
                                &exif[..MAX]
                            ));
                        } else {
                            out.push_str(&format!("```json\n{exif}\n```\n"));
                        }
                    } else {
                        out.push_str("• EXIF: sin JSON legible\n");
                    }
                }
            }
        }

        let Some(audio) = audio else {
            out.push_str("• Audio: no tiene AudioMessage anidado\n");
            return out;
        };
        let audio_message = Message {
            audio: Some(audio.clone()),
            ..Default::default()
        };
        match (self.download)(ctx, &audio_message) {
            Err(err) => out.push_str(&format!("• Audio: ❌ error al descargar: {err}\n")),
            Ok(data) => {
                out.push_str(&format!(
                    "• Audio: ✅ descifrado OK ({} bytes)\n",
                    data.len()
                ));
                match (self.probe)(&data) {
                    Err(err) => out.push_str(&format!("• ffprobe: ⚠️ {err}\n")),
                    Ok(probe) => {
                        out.push_str(&format!("• ffprobe: {}\n", probe_texto_inline(&probe)))
                    }
                }
            }
        }
        out
    }

    /// `true` si algún argumento es `full`.
    pub fn wants_full(args: &[String]) -> bool {
        args.iter().any(|a| a.trim().eq_ignore_ascii_case("full"))
    }
}

impl Default for DebugSt {
    fn default() -> Self {
        Self::new()
    }
}

fn probe_texto_inline(r: &ProbeResultado) -> String {
    let sr = if r.sample_rate.is_empty() {
        "?"
    } else {
        &r.sample_rate
    };
    format!(
        "codec={}, canales={}, sample_rate={sr} Hz, duración={:.2} s",
        texto_o_guion(&r.codec),
        r.channels,
        r.duration
    )
}

impl Addon for DebugSt {
    fn commands(&self) -> Vec<String> {
        vec!["debug-st".into(), "sdebug".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if ctx.message.is_none() {
            return Ok(());
        }
        let quoted = ctx.quoted_message().cloned();
        let stanza_id = ctx
            .context_info()
            .map(|ci| ci.stanza_id.clone())
            .unwrap_or_default();

        let mut source = quoted;
        let mut fuente =
            "fallback QuotedMessage (puede venir recortado; reenvía el sticker primero)";
        let mut original: Option<Cached> = None;
        if let Some(cached) = self.cache_get(&stanza_id) {
            if cached.message.is_some() {
                source = cached.message.clone();
                original = Some(cached);
                fuente = "caché original en vivo";
            }
        }
        let Some(source) = source else {
            return ctx.reply("⚠️ Cita un sticker con `.debug-st` para inspeccionarlo.");
        };

        let w = inspect_wrappers(&source);
        let Some(sticker) = w.sticker else {
            return ctx.reply("⚠️ El mensaje citado no contiene un StickerMessage.");
        };

        let mut out = String::from("🔬 *DEBUG STICKER*\n\n");
        out.push_str(&format!("*Fuente:* {fuente}\n"));
        out.push_str(&format!("*Envoltorio:* {}\n\n", chain_text(&w.chain)));
        out.push_str(&Self::stanza_section(ctx, original.as_ref()));
        out.push('\n');
        out.push_str(&Self::sticker_section(&sticker));
        out.push_str(&Self::audio_section(w.audio.as_ref()));
        if Self::wants_full(&ctx.args) {
            out.push_str(&self.full_section(ctx, &sticker, w.audio.as_ref()));
        } else {
            out.push_str("\n💡 Usa `.debug-st full` para descargar, leer EXIF y correr ffprobe.");
        }

        ctx.reply(&out)?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod addon_tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::ReceivedMessage;

    fn sticker() -> MediaMessage {
        MediaMessage {
            mimetype: Some("image/webp".into()),
            file_length: Some(100),
            width: 512,
            height: 512,
            media_key: vec![1, 2, 3, 4, 5],
            direct_path: "/v/t62/x?token=abc".into(),
            ..Default::default()
        }
    }

    fn webp_con_chunk(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF".to_vec();
        let size = 4 + 8 + payload.len() + (payload.len() % 2);
        out.extend((size as u32).to_le_bytes());
        out.extend(b"WEBP");
        out.extend(fourcc);
        out.extend((payload.len() as u32).to_le_bytes());
        out.extend(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn ctx_con(c: &Arc<Capture>, message: Message) -> Context {
        let mut ctx = c.ctx("debug-st", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                id: "ID1".into(),
                ..Default::default()
            },
            message,
        }));
        ctx
    }

    #[test]
    fn wrappers_encadenan() {
        let msg = Message {
            ephemeral: Some(Box::new(Message {
                view_once_v2: Some(Box::new(Message {
                    sticker: Some(sticker()),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        let w = inspect_wrappers(&msg);
        assert_eq!(w.chain, vec!["EphemeralMessage", "ViewOnceMessageV2"]);
        assert!(w.sticker.is_some());
        assert_eq!(
            chain_text(&w.chain),
            "EphemeralMessage → ViewOnceMessageV2 → StickerMessage"
        );
    }

    #[test]
    fn cache_fifo() {
        let addon = DebugSt::new();
        for i in 0..(CACHE_LIMIT + 5) {
            let msg = Message {
                sticker: Some(sticker()),
                ..Default::default()
            };
            assert!(addon.remember(&format!("id{i}"), &msg, "media", "image"));
        }
        assert_eq!(addon.cache_len(), CACHE_LIMIT);
        assert!(addon.cache_get("id0").is_none());
        assert!(addon.cache_get(&format!("id{}", CACHE_LIMIT + 4)).is_some());

        let texto = Message::text("hola");
        assert!(!addon.remember("otro", &texto, "", ""));
    }

    #[test]
    fn sin_cita() {
        let c = Arc::new(Capture::default());
        DebugSt::new()
            .handle(&ctx_con(&c, Message::text("debug")))
            .unwrap();
        assert_eq!(
            c.texts(),
            vec!["⚠️ Cita un sticker con `.debug-st` para inspeccionarlo.".to_string()]
        );
    }

    #[test]
    fn cita_no_sticker() {
        let c = Arc::new(Capture::default());
        let msg = Message {
            extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                text: Some("debug".into()),
                context_info: Some(whatsbot_core::message::ContextInfo {
                    quoted_message: Some(Box::new(Message::text("hola"))),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        DebugSt::new().handle(&ctx_con(&c, msg)).unwrap();
        assert_eq!(
            c.texts(),
            vec!["⚠️ El mensaje citado no contiene un StickerMessage.".to_string()]
        );
    }

    #[test]
    fn reporte_de_sticker() {
        let c = Arc::new(Capture::default());
        let msg = Message {
            extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                text: Some("debug".into()),
                context_info: Some(whatsbot_core::message::ContextInfo {
                    quoted_message: Some(Box::new(Message {
                        sticker: Some(sticker()),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        DebugSt::new().handle(&ctx_con(&c, msg)).unwrap();
        assert_eq!(c.reactions(), vec!["✅".to_string()]);
        let out = &c.texts()[0];
        for want in [
            "🔬 *DEBUG STICKER*",
            "*StickerMessage*",
            "• Tamaño: 512x512",
            "• MediaKey: 5 bytes (prefijo 01020304)",
            "• DirectPath: /v/t62/x",
            "Usa `.debug-st full`",
        ] {
            assert!(out.contains(want), "reporte sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn full_con_descarga_y_probe() {
        let c = Arc::new(Capture::default());
        let msg = Message {
            extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                text: Some("debug".into()),
                context_info: Some(whatsbot_core::message::ContextInfo {
                    quoted_message: Some(Box::new(Message {
                        sticker: Some(sticker()),
                        audio: Some(MediaMessage {
                            mimetype: Some("audio/ogg".into()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let mut ctx = ctx_con(&c, msg);
        ctx.args = vec!["full".into()];

        let webp = webp_con_chunk(b"EXIF", br#"{"pack":"x"}"#);
        let addon = DebugSt::with(
            move |_, m: &Message| {
                if m.sticker.is_some() {
                    Ok(webp.clone())
                } else {
                    Ok(b"OggS audio".to_vec())
                }
            },
            |_| {
                Ok(ProbeResultado {
                    codec: "opus".into(),
                    channels: 1,
                    sample_rate: "48000".into(),
                    duration: 1.5,
                })
            },
        );
        addon.handle(&ctx).unwrap();
        let out = &c.texts()[0];
        for want in [
            "• WebP: ✅ descifrado OK",
            "• EXIF: encontrado",
            "• Audio: ✅ descifrado OK",
            "• ffprobe: codec=opus",
        ] {
            assert!(out.contains(want), "reporte sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn probe_audio_real() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sine.ogg");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "0.5",
                "-c:a",
                "libopus",
                "-ac",
                "1",
            ])
            .arg(&path)
            .status();
        let Ok(status) = status else { return };
        if !status.success() {
            return;
        }
        let data = std::fs::read(&path).unwrap();
        let addon = DebugSt::new();
        let probe = (addon.probe)(&data).expect("probe del OGG");
        assert_eq!(probe.codec, "opus", "{probe:?}");
        assert_eq!(probe.channels, 1);
        assert_eq!(probe.sample_rate, "48000");
        assert!(probe.duration > 0.0);
    }

    #[test]
    fn full_con_error_de_descarga() {
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_con(
            &c,
            Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    text: Some("debug".into()),
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(Message {
                            sticker: Some(sticker()),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        );
        ctx.args = vec!["full".into()];
        let addon = DebugSt::with(
            |_, _| Err(whatsbot_core::CoreError::Message("sin red".into())),
            |_| Err("no debería llegar".into()),
        );
        addon.handle(&ctx).unwrap();
        let out = &c.texts()[0];
        assert!(out.contains("❌ error al descargar"), "{out}");
    }

    #[test]
    fn usa_cache_original() {
        let c = Arc::new(Capture::default());
        let addon = DebugSt::new();
        let original = Message {
            audio_sticker: Some(Box::new(Message {
                sticker: Some(sticker()),
                ..Default::default()
            })),
            ..Default::default()
        };
        addon.remember("STANZA", &original, "media", "image");

        let msg = Message {
            extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                text: Some("debug".into()),
                context_info: Some(whatsbot_core::message::ContextInfo {
                    stanza_id: "STANZA".into(),
                    quoted_message: Some(Box::new(Message::text("recortado"))),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        addon.handle(&ctx_con(&c, msg)).unwrap();
        let out = &c.texts()[0];
        assert!(out.contains("*Fuente:* caché original en vivo"), "{out}");
        assert!(out.contains("AudioStickerMessage (campo 134)"), "{out}");
    }
}
