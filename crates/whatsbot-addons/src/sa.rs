//! Base de `sa`: clasificación de medios, WebP y helpers puros.
//! Réplica de la parte pura de `addons/sa.go`.
//!
//! El addon completo (sesiones, ffmpeg, filtros, EXIF, audio) se porta por
//! fases; este módulo ya reúne las piezas verificables.

use std::path::PathBuf;

use whatsbot_core::message::{MediaMessage, Message};
use whatsbot_core::{Addon, CoreError, Result};

/// Tipo de medio detectado.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// Sin medio.
    #[default]
    None,
    /// Imagen.
    Image,
    /// Vídeo.
    Video,
    /// Sticker.
    Sticker,
    /// Audio.
    Audio,
}

/// Medio clasificado.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Media {
    /// Tipo.
    pub kind: Kind,
    /// Animado (vídeo o sticker animado).
    pub animated: bool,
    /// Nota de voz.
    pub ptt: bool,
    /// Audio anidado en un sticker.
    pub nested_audio: Option<MediaMessage>,
}

/// Desenvuelve contenedores habituales hasta el mensaje real.
pub fn unwrap_message(msg: &Message) -> &Message {
    let mut cur = msg;
    for _ in 0..8 {
        if let Some(inner) = &cur.ephemeral {
            cur = inner;
        } else if let Some(inner) = &cur.view_once {
            cur = inner;
        } else if let Some(inner) = &cur.view_once_v2 {
            cur = inner;
        } else if let Some(inner) = &cur.document_with_caption {
            cur = inner;
        } else if let Some(inner) = &cur.audio_sticker {
            cur = inner;
        } else {
            return cur;
        }
    }
    cur
}

/// Clasifica el medio del mensaje.
pub fn classify(msg: &Message) -> Media {
    let msg = unwrap_message(msg);
    if msg.image.is_some() {
        return Media {
            kind: Kind::Image,
            ..Default::default()
        };
    }
    if msg.video.is_some() {
        return Media {
            kind: Kind::Video,
            animated: true,
            ..Default::default()
        };
    }
    if let Some(audio) = &msg.audio {
        return Media {
            kind: Kind::Audio,
            ptt: audio.is_ptt,
            ..Default::default()
        };
    }
    if let Some(sticker) = &msg.sticker {
        return Media {
            kind: Kind::Sticker,
            animated: sticker.is_animated,
            nested_audio: audio_de_sticker(msg),
            ..Default::default()
        };
    }
    Media::default()
}

fn audio_de_sticker(msg: &Message) -> Option<MediaMessage> {
    msg.sticker
        .as_ref()
        .and_then(|sticker| sticker.nested_audio.as_deref().cloned())
}

/// `true` si el tipo es visual.
pub fn is_visual(kind: Kind) -> bool {
    matches!(kind, Kind::Image | Kind::Video | Kind::Sticker)
}

/// Lee las dimensiones de un WebP sin ffprobe (VP8X, VP8 y VP8L).
pub fn webp_dims(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 30 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    match &data[12..16] {
        b"VP8X" => {
            let w = 1 + (data[24] as u32 | (data[25] as u32) << 8 | (data[26] as u32) << 16);
            let h = 1 + (data[27] as u32 | (data[28] as u32) << 8 | (data[29] as u32) << 16);
            Some((w, h))
        }
        b"VP8 " => {
            if data[23] == 0x9d && data[24] == 0x01 && data[25] == 0x2a {
                let w = u16::from_le_bytes([data[26], data[27]]) as u32 & 0x3fff;
                let h = u16::from_le_bytes([data[28], data[29]]) as u32 & 0x3fff;
                Some((w, h))
            } else {
                None
            }
        }
        b"VP8L" => {
            if data[20] == 0x2f {
                let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
                let w = (bits & 0x3fff) + 1;
                let h = ((bits >> 14) & 0x3fff) + 1;
                Some((w, h))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Detecta el chunk `ANMF` de los WebP animados.
pub fn webp_is_animated(data: &[u8]) -> bool {
    data.windows(4).any(|w| w == b"ANMF")
}

/// Extensión para el archivo temporal de entrada.
pub fn mime_ext(mimetype: &str) -> &'static str {
    let m = mimetype.to_lowercase();
    if m.contains("webp") {
        "webp"
    } else if m.contains("gif") {
        "gif"
    } else if m.contains("png") {
        "png"
    } else if m.contains("jpeg") || m.contains("jpg") {
        "jpg"
    } else if m.contains("mp4") || m.starts_with("video/") {
        "mp4"
    } else if m.contains("ogg") || m.contains("opus") {
        "ogg"
    } else if m.contains("mpeg") || m.contains("mp3") {
        "mp3"
    } else if m.contains("wav") {
        "wav"
    } else {
        "bin"
    }
}

const EXIF_HEADER: [u8; 22] = [
    0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x41, 0x57, 0x07, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x16, 0x00, 0x00, 0x00,
];

/// Nombre del pack por defecto.
pub const DEFAULT_PACK_NAME: &str = "˚｡•Wboms • Free • Opensource✮⋆˙";
/// Editor del pack por defecto.
pub const DEFAULT_PACK_PUBLISHER: &str = "github.com/k4wai1/WhatsBotOnMySelf";

/// Nombre del pack con un resolutor de entorno dado.
pub fn pack_name_from(lookup: &dyn Fn(&str) -> Option<String>) -> String {
    lookup("STICKER_PACK_NAME")
        .or_else(|| lookup("SA_PACK_NAME"))
        .unwrap_or_else(|| DEFAULT_PACK_NAME.to_string())
}

/// Editor del pack con un resolutor de entorno dado.
pub fn pack_publisher_from(lookup: &dyn Fn(&str) -> Option<String>) -> String {
    lookup("STICKER_PACK_PUBLISHER")
        .or_else(|| lookup("SA_PACK_PUBLISHER"))
        .unwrap_or_else(|| DEFAULT_PACK_PUBLISHER.to_string())
}

fn env_lookup(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// Nombre del pack (entorno con fallback).
pub fn pack_name() -> String {
    pack_name_from(&env_lookup)
}

/// Editor del pack (entorno con fallback).
pub fn pack_publisher() -> String {
    pack_publisher_from(&env_lookup)
}

/// EXIF que WhatsApp lee: cabecera TIFF de 22 bytes + JSON UTF-8.
pub fn exif_blob(pack: &str, publisher: &str) -> Vec<u8> {
    let payload = serde_json::json!({
        "sticker-pack-id": "com.whatsbot.sa",
        "sticker-pack-name": pack,
        "sticker-pack-publisher": publisher,
        "emojis": [""],
    });
    let payload = serde_json::to_vec(&payload).unwrap_or_default();
    let mut out = Vec::with_capacity(EXIF_HEADER.len() + payload.len());
    out.extend_from_slice(&EXIF_HEADER);
    let len = payload.len() as u32;
    out[14..18].copy_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

/// Reconoce algunos formatos de audio por cabecera.
pub fn sniff_audio_mime(data: &[u8]) -> &'static str {
    if data.len() >= 4 && &data[..4] == b"OggS" {
        return "audio/ogg";
    }
    if data.len() >= 3 && &data[..3] == b"ID3" {
        return "audio/mpeg";
    }
    if data.len() >= 2 && data[0] == 0xFF && data[1] & 0xE0 == 0xE0 {
        return "audio/mpeg";
    }
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        return "audio/mp4";
    }
    if data.len() >= 4 && &data[..4] == b"RIFF" {
        return "audio/wav";
    }
    "audio/ogg"
}

// ─── ffmpeg y máscaras ─────────────────────────────────────────────────────

/// Ejecutor de ffmpeg inyectable.
pub type FfmpegRun = Arc<dyn Fn(&[String]) -> Result<()> + Send + Sync>;

/// Argumentos base de ffmpeg con recursos acotados.
pub fn ffmpeg_base() -> Vec<String> {
    [
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-filter_complex_threads",
        "1",
        "-probesize",
        "1M",
        "-analyzeduration",
        "1M",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Extrae audio a OGG/Opus con ffmpeg (recorte opcional).
pub fn extract_ogg_ffmpeg(
    input: &std::path::Path,
    output: &std::path::Path,
    start: f64,
    dur: f64,
) -> Result<()> {
    let mut args = ffmpeg_base();
    if start > 0.0 {
        args.extend(["-ss".into(), start.to_string()]);
    }
    args.extend([
        "-i".into(),
        input.to_string_lossy().to_string(),
        "-t".into(),
        dur.to_string(),
        "-vn".into(),
        "-c:a".into(),
        "libopus".into(),
        "-b:a".into(),
        "64k".into(),
        "-ar".into(),
        "48000".into(),
        "-f".into(),
        "ogg".into(),
        output.to_string_lossy().to_string(),
    ]);
    ffmpeg_run(&args)
}

/// Salida máxima retenida por proceso; el resto se drena y se descarta.
const OUTPUT_CAP: usize = 1024 * 1024;

/// Ejecuta `name` con `args` y lo mata si supera `timeout`.
///
/// stdout/stderr se drenan en hilos (sin bloquear al hijo ni al padre) y se
/// retiene como máximo [`OUTPUT_CAP`] bytes de cada uno. Al expirar mata el
/// proceso, lo recoge y devuelve `ErrorKind::TimedOut`.
pub fn run_timeout(
    name: &str,
    args: &[String],
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    use std::process::Stdio;

    fn drenar(mut pipe: impl Read) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let resto = OUTPUT_CAP.saturating_sub(buf.len());
                    if resto > 0 {
                        buf.extend_from_slice(&chunk[..n.min(resto)]);
                    }
                }
                Err(_) => break,
            }
        }
        buf
    }

    let mut child = std::process::Command::new(name)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out_pipe = child.stdout.take().expect("stdout");
    let err_pipe = child.stderr.take().expect("stderr");
    let out_h = std::thread::spawn(move || drenar(out_pipe));
    let err_h = std::thread::spawn(move || drenar(err_pipe));
    let deadline = std::time::Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let stdout = out_h.join().unwrap_or_default();
    let stderr = err_h.join().unwrap_or_default();
    if timed_out {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("{name} superó el límite de {timeout:?}"),
        ));
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod run_timeout_tests {
    use super::run_timeout;

    #[test]
    #[cfg(unix)]
    fn mata_al_superar_el_timeout() {
        let inicio = std::time::Instant::now();
        let err = run_timeout(
            "sleep",
            &["5".to_string()],
            std::time::Duration::from_millis(150),
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(inicio.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    #[cfg(unix)]
    fn devuelve_salida_si_termina_a_tiempo() {
        let out = run_timeout("true", &[], std::time::Duration::from_secs(5)).unwrap();
        assert!(out.status.success());
    }
}

/// Ejecuta ffmpeg de verdad.
pub fn ffmpeg_run(args: &[String]) -> Result<()> {
    let mut full = ffmpeg_base();
    full.extend(args.iter().cloned());
    let output = run_timeout("ffmpeg", &full, std::time::Duration::from_secs(120))
        .map_err(|err| CoreError::Message(format!("ffmpeg: {err}")))?;
    if !output.status.success() {
        return Err(CoreError::Message(format!(
            "ffmpeg: {} ({})",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Máscara en escala de grises 512x512 (`spherical` o `border`).
pub fn mask_png(kind: &str) -> Option<Vec<u8>> {
    if kind.is_empty() {
        return None;
    }
    const SIZE: u32 = 512;
    let mut img = image::GrayImage::new(SIZE, SIZE);
    let half = SIZE as f64 / 2.0;
    let radio = half;
    let borde_r = SIZE as f64 * 0.1;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let cx = x as f64 + 0.5 - half;
            let cy = y as f64 + 0.5 - half;
            let inside = match kind {
                "spherical" => cx * cx + cy * cy <= radio * radio,
                "border" => {
                    let dx = (cx.abs() - (half - borde_r)).max(0.0);
                    let dy = (cy.abs() - (half - borde_r)).max(0.0);
                    dx * dx + dy * dy <= borde_r * borde_r
                }
                _ => false,
            };
            img.put_pixel(x, y, image::Luma([if inside { 0xff } else { 0x00 }]));
        }
    }
    let mut buf = Vec::new();
    image::DynamicImage::ImageLuma8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .ok()?;
    Some(buf)
}

// ─── Búsqueda de calidad acotada ───────────────────────────────────────────

type EncodeFn = Arc<dyn Fn(i32) -> std::result::Result<(), CoreError> + Send + Sync>;

/// Búsqueda de calidad que maximiza el tamaño dentro del presupuesto.
pub struct QualitySearch {
    /// Archivo de salida que escribe `encode`.
    pub output_path: PathBuf,
    /// Presupuesto máximo en bytes.
    pub budget: usize,
    /// Calidad inicial.
    pub start: i32,
    /// Calidad mínima.
    pub min: i32,
    /// Calidad máxima.
    pub max: i32,
    /// Fracción del presupuesto que se considera "baja".
    pub low_ratio: f64,
    /// Codifica con una calidad dada.
    pub encode: EncodeFn,
}

fn clamp_int(v: i32, lo: i32, hi: i32) -> i32 {
    v.clamp(lo, hi)
}

impl QualitySearch {
    /// Ejecuta hasta 3 codificaciones y devuelve el mejor WebP que quepa.
    pub fn run(&self) -> std::result::Result<Vec<u8>, CoreError> {
        let q = clamp_int(self.start, self.min, self.max);
        let low = if self.low_ratio <= 0.0 {
            0.85
        } else {
            self.low_ratio
        };
        let target_low = (self.budget as f64 * low) as usize;
        let mut best: Option<Vec<u8>> = None;
        let mut best_size: i64 = -1;
        let mut samples: Vec<(i32, usize)> = Vec::with_capacity(3);

        let size = self.encode_quality(q, &mut samples, &mut best, &mut best_size)?;
        if size <= self.budget && (size >= target_low || q >= self.max) {
            return Ok(best.unwrap_or_default());
        }

        // Segundo punto: mitad del rango restante.
        let mut q2 = if size > self.budget {
            (q + self.min) / 2
        } else {
            (q + self.max) / 2
        };
        if q2 == q {
            q2 = if size > self.budget { q - 1 } else { q + 1 };
        }
        q2 = clamp_int(q2, self.min, self.max);
        let size2 = self.encode_quality(q2, &mut samples, &mut best, &mut best_size)?;
        if size2 <= self.budget && (size2 >= target_low || q2 >= self.max) {
            return Ok(best.unwrap_or_default());
        }

        // Tercer punto: interpolación logarítmica tamaño↔calidad.
        let mut q3 = self.estimate_quality(&samples);
        if q3 == q || q3 == q2 {
            q3 = if size2 > self.budget {
                clamp_int(q2 - 1, self.min, self.max)
            } else {
                clamp_int(q2 + 1, self.min, self.max)
            };
        }
        let size3 = self.encode_quality(q3, &mut samples, &mut best, &mut best_size)?;
        if size3 <= self.budget && (size3 >= target_low || q3 >= self.max) {
            return Ok(best.unwrap_or_default());
        }

        if let Some(best) = best {
            return Ok(best);
        }
        if q3 != self.min && q2 != self.min && q != self.min {
            (self.encode)(self.min)?;
            let info = std::fs::metadata(&self.output_path)?;
            if info.len() as usize <= self.budget {
                return Ok(std::fs::read(&self.output_path)?);
            }
        }
        Err(CoreError::Message(
            "no se pudo ajustar el sticker al tamaño permitido".into(),
        ))
    }

    fn encode_quality(
        &self,
        quality: i32,
        samples: &mut Vec<(i32, usize)>,
        best: &mut Option<Vec<u8>>,
        best_size: &mut i64,
    ) -> std::result::Result<usize, CoreError> {
        (self.encode)(quality)?;
        let info = std::fs::metadata(&self.output_path)?;
        let size = info.len() as usize;
        samples.push((quality, size));
        if size <= self.budget && (size as i64) > *best_size {
            *best = Some(std::fs::read(&self.output_path)?);
            *best_size = size as i64;
        }
        Ok(size)
    }

    fn estimate_quality(&self, samples: &[(i32, usize)]) -> i32 {
        if samples.len() < 2 {
            return self.start;
        }
        let a = samples[samples.len() - 2];
        let b = samples[samples.len() - 1];
        if a.0 == b.0 || a.1 == 0 || b.1 == 0 || self.budget == 0 {
            return b.0;
        }
        let la = (a.1 as f64).ln();
        let lb = (b.1 as f64).ln();
        if (lb - la).abs() < 1e-9 {
            return b.0;
        }
        let ratio = ((self.budget as f64).ln() - la) / (lb - la);
        clamp_int(
            (a.0 as f64 + ratio * (b.0 - a.0) as f64).round() as i32,
            self.min,
            self.max,
        )
    }
}

/// Codifica un WebP estático maximizando la calidad dentro del presupuesto.
pub fn encode_static(
    input: &std::path::Path,
    output: &std::path::Path,
    filter: &str,
    mask_kind: &str,
    mask_before_pad: bool,
    budget: usize,
    work_dir: &std::path::Path,
) -> Result<Vec<u8>> {
    encode_static_with(
        input,
        output,
        filter,
        mask_kind,
        mask_before_pad,
        budget,
        work_dir,
        Arc::new(ffmpeg_run),
    )
}

/// Igual que [`encode_static`] con el ejecutor de ffmpeg inyectado.
#[allow(clippy::too_many_arguments)] // espejo de stickerEncodeStaticFile
pub fn encode_static_with(
    input: &std::path::Path,
    output: &std::path::Path,
    filter: &str,
    mask_kind: &str,
    mask_before_pad: bool,
    budget: usize,
    work_dir: &std::path::Path,
    run: FfmpegRun,
) -> Result<Vec<u8>> {
    let mask_path = if mask_kind.is_empty() {
        None
    } else {
        let data = mask_png(mask_kind)
            .ok_or_else(|| CoreError::Message("no se pudo generar la máscara".into()))?;
        let path = work_dir.join(format!("mask_{mask_kind}.png"));
        std::fs::write(&path, data)?;
        Some(path)
    };

    let input = input.to_string_lossy().to_string();
    let output = output.to_string_lossy().to_string();
    let filter = filter.to_string();
    let search = QualitySearch {
        output_path: PathBuf::from(&output),
        budget,
        start: 85,
        min: 10,
        max: 100,
        low_ratio: 0.88,
        encode: Arc::new(move |q| {
            let mut args: Vec<String> = vec![
                "-y".into(),
                "-err_detect".into(),
                "ignore_err".into(),
                "-i".into(),
                input.clone(),
            ];
            if let Some(mask) = &mask_path {
                let mask = mask.to_string_lossy().to_string();
                let graph = if mask_before_pad {
                    format!(
                        "[0:v]{filter}[img];[1:v]format=gray[m];[m][img]scale2ref[ms][im];[im][ms]alphamerge[am];[am]pad=512:512:(ow-iw)/2:(oh-ih)/2:color=0x00000000[out]"
                    )
                } else {
                    format!("[0:v]{filter}[v];[1:v]format=gray[m];[v][m]alphamerge[out]")
                };
                args.extend([
                    "-i".into(),
                    mask,
                    "-filter_complex".into(),
                    graph,
                    "-map".into(),
                    "[out]".into(),
                ]);
            } else {
                args.extend(["-vf".into(), filter.clone()]);
            }
            args.extend([
                "-vcodec".into(),
                "libwebp".into(),
                "-lossless".into(),
                "0".into(),
                "-q:v".into(),
                q.to_string(),
                "-compression_level".into(),
                "6".into(),
                "-frames:v".into(),
                "1".into(),
                "-an".into(),
                output.clone(),
            ]);
            run(&args)
        }),
    };
    search.run()
}

/// Metadatos de un archivo multimedia.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeInfo {
    /// Duración (s).
    pub duration: f64,
    /// FPS.
    pub fps: f64,
    /// Ancho.
    pub width: i32,
    /// Alto.
    pub height: i32,
    /// Tiene vídeo.
    pub has_video: bool,
    /// Tiene audio.
    pub has_audio: bool,
}

/// Sondea duración/fps/dimensiones con ffprobe.
pub fn probe_info(path: &std::path::Path) -> ProbeInfo {
    let mut args: Vec<String> = [
        "-v",
        "error",
        "-probesize",
        "1M",
        "-analyzeduration",
        "1M",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(path.to_string_lossy().to_string());
    let output = run_timeout("ffprobe", &args, std::time::Duration::from_secs(30));
    let Ok(output) = output else {
        return ProbeInfo::default();
    };
    #[derive(serde::Deserialize, Default)]
    struct Format {
        #[serde(default)]
        duration: String,
    }
    #[derive(serde::Deserialize, Default)]
    struct Stream {
        #[serde(default)]
        codec_type: String,
        #[serde(default)]
        r_frame_rate: String,
        #[serde(default)]
        width: i32,
        #[serde(default)]
        height: i32,
    }
    #[derive(serde::Deserialize, Default)]
    struct Parsed {
        #[serde(default)]
        format: Format,
        #[serde(default)]
        streams: Vec<Stream>,
    }
    let Ok(parsed) = serde_json::from_slice::<Parsed>(&output.stdout) else {
        return ProbeInfo::default();
    };
    let mut info = ProbeInfo {
        fps: 24.0,
        ..Default::default()
    };
    if let Ok(v) = parsed.format.duration.parse::<f64>() {
        info.duration = v;
    }
    for stream in parsed.streams {
        match stream.codec_type.as_str() {
            "video" => {
                info.has_video = true;
                if info.width == 0 {
                    info.width = stream.width;
                    info.height = stream.height;
                }
                if let Some((a, b)) = stream.r_frame_rate.split_once('/') {
                    if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
                        if b != 0.0 {
                            info.fps = a / b;
                        }
                    }
                }
            }
            "audio" => info.has_audio = true,
            _ => {}
        }
    }
    if info.fps <= 0.0 || info.fps.is_nan() {
        info.fps = 24.0;
    }
    info
}

/// Normaliza audio a OGG/Opus mono aplicando el tope de duración.
pub fn prepare_audio_in_dir(
    work_dir: &std::path::Path,
    data: &[u8],
    source_seconds: f64,
    max_seconds: f64,
    start: f64,
    probe: &dyn Fn(&std::path::Path) -> ProbeInfo,
    extract: &dyn Fn(&std::path::Path, &std::path::Path, f64, f64) -> Result<()>,
) -> Result<(Vec<u8>, u32)> {
    if data.is_empty() {
        return Err(CoreError::Message("audio vacío".into()));
    }
    if data.len() > 30 * 1024 * 1024 {
        return Err(CoreError::Message("el audio supera los 30 MB".into()));
    }
    let ext = mime_ext(sniff_audio_mime(data));
    let input_path = work_dir.join(format!("in_audio.{ext}"));
    std::fs::write(&input_path, data)?;

    let mut source_seconds = source_seconds;
    if source_seconds <= 0.0 {
        source_seconds = probe(&input_path).duration;
    }
    if source_seconds <= 0.0 {
        source_seconds = max_seconds;
    }
    let mut dur = clamp_duration(source_seconds, max_seconds);
    let mut start = start;
    if start < 0.0 {
        start = 0.0;
    }
    if start >= source_seconds {
        start = 0.0;
    }
    let remain = source_seconds - start;
    if remain > 0.0 && remain < dur {
        dur = remain;
    }

    let output_path = work_dir.join("out_audio.ogg");
    extract(&input_path, &output_path, start, dur)
        .map_err(|err| CoreError::Message(format!("convirtiendo audio a OGG/Opus: {err}")))?;
    let ogg = std::fs::read(&output_path)?;
    if ogg.is_empty() {
        return Err(CoreError::Message("el OGG resultante está vacío".into()));
    }
    let mut seconds = dur.ceil() as u32;
    if seconds == 0 {
        seconds = 1;
    }
    Ok((ogg, seconds))
}

/// Opciones de la codificación animada.
#[derive(Debug, Clone)]
pub struct AnimatedOptions {
    /// Entrada.
    pub input_path: PathBuf,
    /// Salida WebP.
    pub output_path: PathBuf,
    /// Directorio de frames para `reverse`.
    pub frames_dir: PathBuf,
    /// Directorio de trabajo.
    pub work_dir: PathBuf,
    /// Filtro visual.
    pub filter: String,
    /// Máscara (`""` si no).
    pub mask_kind: String,
    /// Máscara antes del pad.
    pub mask_before_pad: bool,
    /// FPS inicial.
    pub fps: i32,
    /// Inicio (s).
    pub start: f64,
    /// Duración (s).
    pub duration: f64,
    /// Invertir el bucle.
    pub reverse: bool,
    /// Presupuesto (bytes).
    pub budget: usize,
    /// Calidad inicial.
    pub start_q: i32,
    /// Calidad mínima.
    pub min_q: i32,
    /// Calidad máxima.
    pub max_q: i32,
    /// Ratio de calidad baja.
    pub low_ratio: f64,
}

impl Default for AnimatedOptions {
    fn default() -> Self {
        Self {
            input_path: PathBuf::new(),
            output_path: PathBuf::new(),
            frames_dir: PathBuf::new(),
            work_dir: PathBuf::new(),
            filter: String::new(),
            mask_kind: String::new(),
            mask_before_pad: false,
            fps: 12,
            start: 0.0,
            duration: 10.0,
            reverse: false,
            budget: 500_000,
            start_q: 75,
            min_q: 20,
            max_q: 100,
            low_ratio: 0.85,
        }
    }
}

fn mask_graph(base: &str, fps: i32) -> String {
    // Diferencia deliberada con Go: el pad va antes de la máscara y se evita
    // `scale2ref`. Con vídeo animado `scale2ref` espera al flujo infinito de la
    // máscara (`loop=-1`) y ffmpeg nunca termina; `alphamerge` corta al acabar
    // el vídeo. El resultado visible de la máscara es el mismo en el lienzo 512.
    let mask = format!("[1:v]format=gray,loop=-1:size=1:start=0,fps={fps}[m]");
    format!(
        "[0:v]{base},pad=512:512:(ow-iw)/2:(oh-ih)/2:color=0x00000000[im];{mask};[im][m]alphamerge[out]"
    )
}

fn encode_animated_once(
    opts: &AnimatedOptions,
    mask_path: Option<&std::path::Path>,
    fps: i32,
    q: i32,
    run: &FfmpegRun,
) -> Result<()> {
    let mut args: Vec<String> = vec!["-y".into(), "-err_detect".into(), "ignore_err".into()];
    if opts.start > 0.0 {
        args.extend(["-ss".into(), fmt_float(opts.start)]);
    }
    if opts
        .input_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("webp"))
        .unwrap_or(false)
    {
        args.extend(["-vcodec".into(), "libwebp_anim".into()]);
    }
    args.extend(["-i".into(), opts.input_path.to_string_lossy().to_string()]);
    let vs = format!("fps={fps},{}", opts.filter);
    if let Some(mask) = mask_path {
        args.extend([
            "-i".into(),
            mask.to_string_lossy().to_string(),
            "-filter_complex".into(),
            mask_graph(&vs, fps),
            "-map".into(),
            "[out]".into(),
        ]);
    } else {
        args.extend(["-vf".into(), vs]);
    }
    args.extend([
        "-t".into(),
        fmt_float(opts.duration),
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
        opts.output_path.to_string_lossy().to_string(),
    ]);
    run(&args)
}

fn extract_frames(
    opts: &AnimatedOptions,
    mask_path: Option<&std::path::Path>,
    fps: i32,
    run: &FfmpegRun,
) -> Result<PathBuf> {
    let _ = std::fs::remove_dir_all(&opts.frames_dir);
    std::fs::create_dir_all(&opts.frames_dir)?;
    let pattern = opts.frames_dir.join("frame_%04d.png");
    let mut args: Vec<String> = vec!["-y".into(), "-err_detect".into(), "ignore_err".into()];
    if opts.start > 0.0 {
        args.extend(["-ss".into(), fmt_float(opts.start)]);
    }
    if opts
        .input_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("webp"))
        .unwrap_or(false)
    {
        args.extend(["-vcodec".into(), "libwebp_anim".into()]);
    }
    args.extend(["-i".into(), opts.input_path.to_string_lossy().to_string()]);
    let vs = format!("fps={fps},{}", opts.filter);
    if let Some(mask) = mask_path {
        args.extend([
            "-i".into(),
            mask.to_string_lossy().to_string(),
            "-filter_complex".into(),
            mask_graph(&vs, fps),
            "-map".into(),
            "[out]".into(),
        ]);
    } else {
        args.extend(["-vf".into(), vs]);
    }
    args.extend([
        "-t".into(),
        fmt_float(opts.duration),
        "-c:v".into(),
        "png".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        pattern.to_string_lossy().to_string(),
    ]);
    run(&args)?;
    Ok(pattern)
}

fn encode_frames_once(
    pattern: &std::path::Path,
    output: &std::path::Path,
    fps: i32,
    q: i32,
    run: &FfmpegRun,
) -> Result<()> {
    let args: Vec<String> = vec![
        "-y".into(),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        pattern.to_string_lossy().to_string(),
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
        output.to_string_lossy().to_string(),
    ];
    run(&args)
}

/// Renombra `frame_%04d.png` a `loop_%04d.png` en orden inverso.
pub fn reverse_frames(dir: &std::path::Path) -> Result<()> {
    crate::stickers::reverse_frames(dir)
}

fn fmt_float(v: f64) -> String {
    format!("{v}")
}

/// Codifica un sticker animado ajustando fps y calidad al presupuesto.
pub fn encode_animated(opts: AnimatedOptions) -> Result<Vec<u8>> {
    encode_animated_with(opts, Arc::new(ffmpeg_run))
}

/// Igual que [`encode_animated`] con el ejecutor inyectado.
pub fn encode_animated_with(mut opts: AnimatedOptions, run: FfmpegRun) -> Result<Vec<u8>> {
    if opts.duration <= 0.0 {
        opts.duration = 10.0;
    }
    if opts.fps <= 0 {
        opts.fps = 12;
    }
    if opts.start_q == 0 {
        opts.start_q = 75;
    }
    if opts.max_q == 0 {
        opts.max_q = 100;
    }
    if opts.low_ratio <= 0.0 {
        opts.low_ratio = 0.85;
    }
    let mask_path = if opts.mask_kind.is_empty() {
        None
    } else {
        let data = mask_png(&opts.mask_kind)
            .ok_or_else(|| CoreError::Message("no se pudo generar la máscara".into()))?;
        let path = opts.work_dir.join(format!("mask_{}.png", opts.mask_kind));
        std::fs::write(&path, data)?;
        Some(path)
    };

    let mut floor = 5i32;
    if opts.min_q > 20 {
        floor = 4;
    }
    if opts.fps < floor {
        floor = opts.fps;
    }
    let floor = floor.max(1);
    let mut min_q = if opts.min_q <= 0 { 10 } else { opts.min_q };

    let mut fps = opts.fps;
    for _ in 0..12 {
        let mut opts = opts.clone();
        opts.fps = fps;
        let encode: EncodeFn = if opts.reverse {
            extract_frames(&opts, mask_path.as_deref(), fps, &run)?;
            reverse_frames(&opts.frames_dir)?;
            let loop_pattern = opts.frames_dir.join("loop_%04d.png");
            let output = opts.output_path.clone();
            let run = run.clone();
            Arc::new(move |q| encode_frames_once(&loop_pattern, &output, fps, q, &run))
        } else {
            let run = run.clone();
            let opts_for_encode = opts.clone();
            let mask = mask_path.clone();
            Arc::new(move |q| encode_animated_once(&opts_for_encode, mask.as_deref(), fps, q, &run))
        };

        let search = QualitySearch {
            output_path: opts.output_path.clone(),
            budget: opts.budget,
            start: opts.start_q,
            min: min_q,
            max: opts.max_q,
            low_ratio: opts.low_ratio,
            encode,
        };
        match search.run() {
            Ok(data) => return Ok(data),
            Err(_) => {
                let mut next = (fps as f64 * 0.8).floor() as i32;
                if next >= fps {
                    next = fps - 1;
                }
                if next < floor {
                    next = floor;
                }
                if next == fps {
                    if min_q > 20 {
                        min_q = 20;
                        continue;
                    }
                    break;
                }
                fps = next;
            }
        }
    }
    Err(CoreError::Message(
        "no se pudo ajustar el sticker animado al tamaño permitido".into(),
    ))
}

// ─── Construcción del sticker de audio ────────────────────────────────────

/// Lado del sticker.
pub const SIZE: u32 = 512;

/// Metadatos de una subida de medios.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadInfo {
    /// URL.
    pub url: String,
    /// Ruta directa.
    pub direct_path: String,
    /// Clave de medios.
    pub media_key: Vec<u8>,
    /// SHA-256.
    pub file_sha256: Vec<u8>,
    /// SHA-256 cifrado.
    pub file_enc_sha256: Vec<u8>,
    /// Tamaño.
    pub file_length: u64,
}

/// Une los metadatos de subida en StickerMessage + Audio.
pub fn build_audio_sticker(
    webp: &UploadInfo,
    audio: &UploadInfo,
    mut seconds: u32,
    animated: bool,
    ptt: bool,
    wrap: bool,
) -> Message {
    if seconds == 0 {
        seconds = 1;
    }
    let audio_media = MediaMessage {
        url: audio.url.clone(),
        mimetype: Some("audio/ogg; codecs=opus".into()),
        file_sha256: audio.file_sha256.clone(),
        file_length: Some(audio.file_length),
        seconds,
        is_ptt: ptt,
        media_key: audio.media_key.clone(),
        file_enc_sha256: audio.file_enc_sha256.clone(),
        direct_path: audio.direct_path.clone(),
        ..Default::default()
    };
    let sticker = MediaMessage {
        url: webp.url.clone(),
        mimetype: Some("image/webp".into()),
        file_sha256: webp.file_sha256.clone(),
        file_enc_sha256: webp.file_enc_sha256.clone(),
        media_key: webp.media_key.clone(),
        height: SIZE,
        width: SIZE,
        direct_path: webp.direct_path.clone(),
        file_length: Some(webp.file_length),
        is_animated: animated,
        nested_audio: Some(Box::new(audio_media)),
        ..Default::default()
    };
    let inner = Message {
        sticker: Some(sticker),
        ..Default::default()
    };
    if wrap {
        Message {
            audio_sticker: Some(Box::new(inner)),
            ..Default::default()
        }
    } else {
        inner
    }
}

// ─── Límites y envoltura ───────────────────────────────────────────────────

/// Bitrate del audio OGG/Opus (kbps).
pub const AUDIO_BITRATE_KBPS: i64 = 64;

/// `true` si se envuelve el sticker en AudioStickerMessage (134).
pub fn wrap_134_enabled(raw: Option<&str>) -> bool {
    raw.unwrap_or("true").to_lowercase() != "false"
}

/// `true` si el audio se envía como nota de voz.
pub fn ptt_enabled(raw: Option<&str>) -> bool {
    raw.map(|v| v.to_lowercase() == "true").unwrap_or(false)
}

/// Texto de ayuda de `.sa`.
pub fn usage_text() -> String {
    [
        "🎵 *Stickers con audio (.sa)*",
        "• Vídeo con `.sa` → sticker animado + su audio.",
        "• Imagen/sticker + audio citado → sticker estático + audio.",
        "• Responde a un audio con `.sa` y luego manda la imagen.",
        "• `.sa auto` con un audio → onda generada.",
        "• `.sa audio` citando un sticker sonoro → extrae el sonido.",
        "• `.sa 0:03` o `.sa 2 5` → recorte de inicio/duración.",
        "• Efectos: `crop`/`c`, `e`/`estirar`, `s`/`spherical`, `b`/`border`, `r`/`reverse`, `f`/`fluid` (más fluido), `h`/`high` (más calidad).",
        "• `.sa inspect` → inspecciona el sticker citado.",
    ]
    .join("\n")
}

// ─── Presupuesto WebP y EXIF ───────────────────────────────────────────────

/// Margen de seguridad del presupuesto (%).
pub const SAFETY_MARGIN_PCT: usize = 3;
/// Reserva mínima para el EXIF (bytes).
pub const MIN_EXIF_RESERVE: usize = 256;

/// Chunk RIFF de un WebP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebpChunk {
    /// Identificador de 4 bytes.
    pub id: [u8; 4],
    /// Datos.
    pub data: Vec<u8>,
}

/// Divide un WebP en chunks.
pub fn parse_webp_chunks(webp: &[u8]) -> std::result::Result<Vec<WebpChunk>, String> {
    if webp.len() < 12 || &webp[0..4] != b"RIFF" || &webp[8..12] != b"WEBP" {
        return Err("webp inválido".into());
    }
    let mut chunks = Vec::new();
    let mut offset = 12usize;
    while offset + 8 <= webp.len() {
        let id: [u8; 4] = webp[offset..offset + 4].try_into().unwrap();
        let size = u32::from_le_bytes(webp[offset + 4..offset + 8].try_into().unwrap()) as usize;
        if offset + 8 + size > webp.len() {
            return Err(format!("chunk {} truncado", String::from_utf8_lossy(&id)));
        }
        chunks.push(WebpChunk {
            id,
            data: webp[offset + 8..offset + 8 + size].to_vec(),
        });
        offset += 8 + size + (size & 1);
    }
    Ok(chunks)
}

/// Reconstruye un WebP a partir de sus chunks.
pub fn build_webp(chunks: &[WebpChunk]) -> Vec<u8> {
    let mut total = 4usize;
    for chunk in chunks {
        total += 8 + chunk.data.len() + (chunk.data.len() & 1);
    }
    let mut out = vec![0u8; 8 + total];
    out[0..4].copy_from_slice(b"RIFF");
    out[4..8].copy_from_slice(&(total as u32).to_le_bytes());
    out[8..12].copy_from_slice(b"WEBP");
    let mut offset = 12usize;
    for chunk in chunks {
        out[offset..offset + 4].copy_from_slice(&chunk.id);
        out[offset + 4..offset + 8].copy_from_slice(&(chunk.data.len() as u32).to_le_bytes());
        out[offset + 8..offset + 8 + chunk.data.len()].copy_from_slice(&chunk.data);
        offset += 8 + chunk.data.len();
        if chunk.data.len() & 1 == 1 {
            out[offset] = 0;
            offset += 1;
        }
    }
    out
}

/// Índice del chunk con ese id (-1 si no está).
pub fn chunk_index(chunks: &[WebpChunk], id: &[u8; 4]) -> i64 {
    chunks
        .iter()
        .position(|chunk| &chunk.id == id)
        .map(|i| i as i64)
        .unwrap_or(-1)
}

/// `true` si existe el chunk.
pub fn has_chunk(chunks: &[WebpChunk], id: &[u8; 4]) -> bool {
    chunk_index(chunks, id) >= 0
}

fn write_uint24(dst: &mut [u8], v: u32) {
    dst[0] = v as u8;
    dst[1] = (v >> 8) as u8;
    dst[2] = (v >> 16) as u8;
}

/// Inyecta el chunk EXIF y actualiza VP8X/RIFF.
pub fn inject_exif(webp: &[u8], exif: &[u8]) -> std::result::Result<Vec<u8>, String> {
    if exif.is_empty() {
        return Ok(webp.to_vec());
    }
    let chunks = parse_webp_chunks(webp)?;

    let vp8x_index = chunk_index(&chunks, b"VP8X");
    let mut vp8x: Vec<u8>;
    if vp8x_index >= 0 && chunks[vp8x_index as usize].data.len() >= 10 {
        vp8x = chunks[vp8x_index as usize].data[..10].to_vec();
    } else {
        let (w, h) = webp_dims(webp).ok_or("no se pudieron leer las dimensiones del WebP")?;
        vp8x = vec![0u8; 10];
        if has_chunk(&chunks, b"ANIM") || has_chunk(&chunks, b"ANMF") {
            vp8x[0] |= 0x02;
        }
        if has_chunk(&chunks, b"ALPH") || has_chunk(&chunks, b"VP8L") {
            vp8x[0] |= 0x10;
        }
        if has_chunk(&chunks, b"ICCP") {
            vp8x[0] |= 0x20;
        }
        if has_chunk(&chunks, b"XMP ") {
            vp8x[0] |= 0x04;
        }
        write_uint24(&mut vp8x[4..7], w - 1);
        write_uint24(&mut vp8x[7..10], h - 1);
    }
    vp8x[0] |= 0x08;

    let mut out: Vec<WebpChunk> = Vec::with_capacity(chunks.len() + 2);
    if vp8x_index >= 0 {
        for (i, chunk) in chunks.into_iter().enumerate() {
            if i == vp8x_index as usize {
                out.push(WebpChunk {
                    id: *b"VP8X",
                    data: vp8x.clone(),
                });
                continue;
            }
            if &chunk.id == b"EXIF" {
                continue;
            }
            out.push(chunk);
        }
    } else {
        out.push(WebpChunk {
            id: *b"VP8X",
            data: vp8x.clone(),
        });
        for chunk in chunks {
            if &chunk.id == b"EXIF" {
                continue;
            }
            out.push(chunk);
        }
    }
    out.push(WebpChunk {
        id: *b"EXIF",
        data: exif.to_vec(),
    });
    Ok(build_webp(&out))
}

/// Reserva de espacio para el EXIF inyectado.
pub fn exif_reserve() -> usize {
    (exif_blob(&pack_name(), &pack_publisher()).len() + 64).max(MIN_EXIF_RESERVE)
}

/// `true` si el modo de presupuesto combinado está activo en el entorno.
pub fn combined_budget_enabled() -> bool {
    std::env::var("SA_COMBINED_BUDGET")
        .map(|v| v.to_lowercase() == "true")
        .unwrap_or(false)
}

/// Presupuesto del WebP y tope final (con el modo combinado inyectado).
pub fn webp_budget(
    plan: SaPlan,
    audio_bytes: usize,
    combined: bool,
    reserve: usize,
) -> std::result::Result<(usize, usize), String> {
    let mut final_limit = plan.size_limit;
    if plan.animated && combined && audio_bytes > 0 {
        final_limit = final_limit.saturating_sub(audio_bytes);
    }
    let margin = (plan.size_limit as f64 * SAFETY_MARGIN_PCT as f64 / 100.0) as usize;
    let budget = final_limit.checked_sub(reserve + margin).ok_or_else(|| {
        format!("el audio ({audio_bytes} B) deja poco espacio para el sticker animado")
    })?;
    if budget < plan.size_limit / 4 {
        return Err(format!(
            "el audio ({audio_bytes} B) deja poco espacio para el sticker animado"
        ));
    }
    Ok((budget, final_limit))
}

/// Aplica el EXIF del pack al WebP.
pub fn apply_exif(webp: &[u8]) -> Vec<u8> {
    match inject_exif(webp, &exif_blob(&pack_name(), &pack_publisher())) {
        Ok(out) if !out.is_empty() => out,
        _ => webp.to_vec(),
    }
}

// ─── Inspector ────────────────────────────────────────────────────────────

/// Datos extraídos de un sticker con audio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inspection {
    /// Venía envuelto en AudioStickerMessage.
    pub wrapped: bool,
    /// Nota de voz.
    pub ptt: bool,
    /// Segundos.
    pub seconds: u32,
    /// MIME del audio.
    pub mimetype: String,
    /// Sticker animado.
    pub animated: bool,
    /// Ancho.
    pub width: u32,
    /// Alto.
    pub height: u32,
    /// Bytes de la forma de onda.
    pub waveform: usize,
}

/// Detecta stickers con audio y extrae sus parámetros.
pub fn inspect_payload(msg: &Message) -> Option<Inspection> {
    let wrapped = msg.audio_sticker.is_some();
    let inner = unwrap_message(msg);
    let sticker = inner.sticker.as_ref()?;
    let audio = sticker.nested_audio.as_deref()?;
    Some(Inspection {
        wrapped,
        ptt: audio.is_ptt,
        seconds: audio.seconds,
        mimetype: audio.mimetype.clone().unwrap_or_default(),
        animated: sticker.is_animated,
        width: sticker.width,
        height: sticker.height,
        waveform: audio.waveform.len(),
    })
}

/// Texto del inspector.
pub fn inspection_text(i: &Inspection) -> String {
    format!(
        "🔎 *Inspector .sa*\n\
         • Envoltura 134: {}\n\
         • PTT: {}\n\
         • Seconds: {}\n\
         • Mimetype: {}\n\
         • IsAnimated: {}\n\
         • Tamaño: {}x{}\n\
         • Waveform: {} bytes",
        i.wrapped, i.ptt, i.seconds, i.mimetype, i.animated, i.width, i.height, i.waveform
    )
}

// ─── Imagen de onda ───────────────────────────────────────────────────────

/// Dibuja una onda de audio determinista en 512x512.
pub fn wave_image(audio: &[u8]) -> Vec<u8> {
    const SIZE: i32 = 512;
    let mut seed: u32 = 2166136261;
    for b in audio {
        seed ^= *b as u32;
        seed = seed.wrapping_mul(16777619);
    }

    let mut img = crate::draw::lienzo(
        SIZE as u32,
        SIZE as u32,
        image::Rgba([0x10, 0x14, 0x1e, 0xff]),
    );

    // Resplandor circular.
    let (cx, cy) = (SIZE / 2, SIZE / 2);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = (x - cx) as f64;
            let dy = (y - cy) as f64;
            let dist = dx.hypot(dy);
            if dist > 200.0 {
                continue;
            }
            let alpha = ((1.0 - dist / 200.0).max(0.0) * 70.0) as u8;
            img.put_pixel(x as u32, y as u32, image::Rgba([0x22, 0x7a, 0xc8, alpha]));
        }
    }

    // Barras de onda.
    let bars = 41i32;
    let bar_w = 7i32;
    let gap = 2i32;
    let total_w = bars * bar_w + (bars - 1) * gap;
    let start_x = (SIZE - total_w) / 2;
    let mut state = seed;
    for i in 0..bars {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let amp = 0.12 + 0.78 * (i as f64 * 0.55 + (state % 97) as f64 / 97.0).sin().abs();
        let h = (amp * 300.0) as i32;
        let x = start_x + i * (bar_w + gap);
        let y0 = cy - h / 2;
        for y in y0..y0 + h {
            for x2 in x..x + bar_w {
                if x2 < 0 || y < 0 || x2 >= SIZE || y >= SIZE {
                    continue;
                }
                let t = (y - y0) as f64 / (h.max(1) as f64);
                img.put_pixel(
                    x2 as u32,
                    y as u32,
                    image::Rgba([
                        (120.0 + 135.0 * t) as u8,
                        (200.0 - 60.0 * t) as u8,
                        (255.0 - 40.0 * t) as u8,
                        0xff,
                    ]),
                );
            }
        }
    }

    crate::draw::png(&img)
}

// ─── Sesiones y cooldowns ──────────────────────────────────────────────────

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::Context;

use crate::shared::{owner_numbers, sender_jids};

/// TTL de una sesión (2 min).
pub const SESSION_TTL_MS: i64 = 2 * 60 * 1000;
/// Cooldown por defecto (15 s).
pub const DEFAULT_COOLDOWN_MS: i64 = 15 * 1000;

/// Visual guardado en una sesión.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaVisual {
    /// Datos del archivo.
    pub data: Vec<u8>,
    /// MIME.
    pub mimetype: String,
    /// Animado.
    pub animated: bool,
    /// Es sticker.
    pub is_sticker: bool,
    /// Es vídeo.
    pub is_video: bool,
}

/// Sesión temporal de 2 pasos.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SaSession {
    /// Visual.
    pub visual: Option<SaVisual>,
    /// Audio.
    pub audio: Vec<u8>,
    /// Segundos de audio.
    pub audio_seconds: f64,
    /// Audio PTT.
    pub audio_ptt: bool,
    /// Expiración (epoch ms).
    pub expires: i64,
}

type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;
type CooldownFn = Arc<dyn Fn() -> Duration + Send + Sync>;
type OwnersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Estado de sesiones y cooldowns de `sa`.
pub struct SaState {
    sessions: Mutex<HashMap<String, SaSession>>,
    cooldowns: Mutex<HashMap<String, i64>>,
    now: NowFn,
    cooldown: CooldownFn,
    owners: OwnersFn,
}

impl SaState {
    /// Estado con reloj real y entorno.
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            now: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0)
            }),
            cooldown: Arc::new(|| {
                std::env::var("SA_COOLDOWN_SEC")
                    .ok()
                    .and_then(|raw| raw.trim().parse::<f64>().ok())
                    .filter(|v| *v >= 0.0)
                    .map(Duration::from_secs_f64)
                    .unwrap_or(Duration::from_millis(DEFAULT_COOLDOWN_MS as u64))
            }),
            owners: Arc::new(owner_numbers),
        }
    }

    /// Estado con reloj, cooldown y dueños inyectados (tests).
    pub fn with(
        now: impl Fn() -> i64 + Send + Sync + 'static,
        cooldown: Duration,
        owners: impl Fn() -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            now: Arc::new(now),
            cooldown: Arc::new(move || cooldown),
            owners: Arc::new(owners),
        }
    }

    fn key(chat: &str, user: &str) -> String {
        format!("{chat}|{user}")
    }

    /// Sesión vigente (vacía si expiró).
    pub fn get_session(&self, chat: &str, user: &str) -> SaSession {
        let key = Self::key(chat, user);
        let mut sessions = whatsbot_core::lock(&self.sessions);
        let Some(session) = sessions.get(&key) else {
            return SaSession::default();
        };
        if session.expires != 0 && (self.now)() > session.expires {
            sessions.remove(&key);
            return SaSession::default();
        }
        session.clone()
    }

    /// Guarda una sesión renovando su expiración.
    pub fn put_session(&self, chat: &str, user: &str, mut session: SaSession) {
        session.expires = (self.now)() + SESSION_TTL_MS;
        self.sessions
            .lock()
            .unwrap()
            .insert(Self::key(chat, user), session);
    }

    /// Guarda el visual en la sesión.
    pub fn store_visual(&self, chat: &str, user: &str, visual: SaVisual) {
        let mut session = self.get_session(chat, user);
        session.visual = Some(visual);
        self.put_session(chat, user, session);
    }

    /// Guarda el audio en la sesión.
    pub fn store_audio(&self, chat: &str, user: &str, data: Vec<u8>, seconds: f64, ptt: bool) {
        let mut session = self.get_session(chat, user);
        session.audio = data;
        session.audio_seconds = seconds;
        session.audio_ptt = ptt;
        self.put_session(chat, user, session);
    }

    /// Borra la sesión.
    pub fn clear_session(&self, chat: &str, user: &str) {
        whatsbot_core::lock(&self.sessions).remove(&Self::key(chat, user));
    }

    /// Vacía todas las sesiones.
    pub fn reset_sessions(&self) {
        whatsbot_core::lock(&self.sessions).clear();
    }

    /// Vacía todos los cooldowns.
    pub fn reset_cooldowns(&self) {
        whatsbot_core::lock(&self.cooldowns).clear();
    }

    /// Sesiones almacenadas (tests).
    pub fn session_count(&self) -> usize {
        whatsbot_core::lock(&self.sessions).len()
    }

    /// Cooldowns almacenados (tests).
    pub fn cooldown_count(&self) -> usize {
        whatsbot_core::lock(&self.cooldowns).len()
    }

    /// Libera sesiones y cooldowns vencidos.
    pub fn prune_expired(&self) {
        let now = (self.now)();
        {
            let mut sessions = whatsbot_core::lock(&self.sessions);
            sessions.retain(|_, s| s.expires == 0 || now <= s.expires);
        }
        {
            let mut cooldowns = whatsbot_core::lock(&self.cooldowns);
            cooldowns.retain(|_, until| now <= *until);
        }
    }

    /// `true` si algún JID del remitente es dueño del bot.
    pub fn is_owner(&self, ctx: &Context) -> bool {
        if ctx.message.is_none() {
            return false;
        }
        if crate::shared::sender_is_self(ctx) {
            return true;
        }
        let owners = (self.owners)();
        sender_jids(ctx)
            .iter()
            .any(|jid| owners.contains(&jid.user))
    }

    /// `(puede_usar, espera_restante)`.
    pub fn check_cooldown(&self, ctx: &Context) -> (bool, Duration) {
        if self.is_owner(ctx) {
            return (true, Duration::ZERO);
        }
        let d = (self.cooldown)();
        if d.is_zero() {
            return (true, Duration::ZERO);
        }
        let key = ctx.sender_jid().to_string();
        let now = (self.now)();
        let mut cooldowns = whatsbot_core::lock(&self.cooldowns);
        if let Some(until) = cooldowns.get(&key) {
            if now < *until {
                return (false, Duration::from_millis((*until - now) as u64));
            }
        }
        cooldowns.insert(key, now + d.as_millis() as i64);
        (true, Duration::ZERO)
    }
}

impl Default for SaState {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Perfiles de modo y filtros (base compartida con `.st`) ────────────────

/// Perfil de fps y calidad de un modo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModeProfile {
    /// FPS objetivo.
    pub fps: i32,
    /// Calidad inicial.
    pub start_q: i32,
    /// Calidad mínima.
    pub min_q: i32,
    /// Calidad máxima.
    pub max_q: i32,
    /// Umbral de calidad baja.
    pub low_ratio: f64,
}

/// Tipo de máscara para una forma (`""` si no aplica).
pub fn mask_kind(shape: &str) -> &'static str {
    match shape {
        "spherical" => "spherical",
        "border" => "border",
        _ => "",
    }
}

/// `true` si la máscara se aplica antes del padding.
pub fn mask_before_pad(shape: &str, is_crop: bool, is_stretch: bool) -> bool {
    shape == "border" && !is_crop && !is_stretch
}

/// Filtro ffmpeg de escala/recorte (la máscara va aparte).
pub fn visual_filter(is_crop: bool, shape: &str, is_stretch: bool) -> String {
    if is_stretch {
        return "scale=512:512,format=rgba".to_string();
    }
    if is_crop {
        return "scale='max(512,iw*512/ih)':'max(512,ih*512/iw)',format=rgba,crop=512:512"
            .to_string();
    }
    let base = "scale=512:512:force_original_aspect_ratio=decrease,format=rgba";
    if mask_before_pad(shape, is_crop, is_stretch) {
        return base.to_string();
    }
    format!("{base},pad=512:512:(ow-iw)/2:(oh-ih)/2:color=0x00000000")
}

/// Perfil del modo para una duración final.
pub fn calc_mode(mode: &str, duration: f64, source_fps: f64) -> ModeProfile {
    let (mut fps, start_q, min_q);
    match mode {
        "fluid" => {
            start_q = 65;
            min_q = 15;
            fps = if duration < 2.0 {
                30
            } else if duration < 4.0 {
                24
            } else if duration < 6.0 {
                18
            } else {
                12
            };
        }
        "high" => {
            start_q = 90;
            min_q = 45;
            fps = if duration < 2.0 {
                15
            } else if duration < 4.0 {
                10
            } else if duration < 6.0 {
                8
            } else {
                6
            };
        }
        _ => {
            start_q = 75;
            min_q = 20;
            fps = if duration < 2.0 {
                24
            } else if duration < 4.0 {
                16
            } else if duration < 6.0 {
                12
            } else {
                8
            };
        }
    }
    if source_fps > 0.0 {
        let mut cap = source_fps.round() as i32;
        if cap < 5 && source_fps >= 5.0 {
            cap = 5;
        }
        if cap < 1 {
            cap = 1;
        }
        if fps > cap {
            fps = cap;
        }
    }
    ModeProfile {
        fps,
        start_q,
        min_q,
        max_q: 100,
        low_ratio: 0.85,
    }
}

/// FPS objetivo de un modo.
pub fn calc_target_fps(mode: &str, duration: f64, source_fps: f64) -> i32 {
    calc_mode(mode, duration, source_fps).fps
}

// ─── Argumentos y plan ─────────────────────────────────────────────────────

/// Límite del sticker estático (bytes).
pub const STATIC_LIMIT: usize = 100_000;
/// Límite del sticker animado (bytes).
pub const ANIMATED_LIMIT: usize = 1_000_000;
/// Duración máxima de audio para un sticker estático (s).
pub const STATIC_MAX_AUDIO: f64 = 10.0;
/// Duración máxima de vídeo (s).
pub const MAX_VIDEO_SECONDS: f64 = 10.0;

/// Argumentos del comando `.sa` / `.st`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SaArgs {
    /// Segundo de inicio.
    pub start: f64,
    /// Duración.
    pub duration: f64,
    /// Detección automática.
    pub auto: bool,
    /// Forma de onda.
    pub wave: bool,
    /// Inspeccionar.
    pub inspect: bool,
    /// Extraer audio.
    pub extract_audio: bool,
    /// Recortar.
    pub crop: bool,
    /// Invertir.
    pub reverse: bool,
    /// Estirar.
    pub stretch: bool,
    /// `none` | `spherical` | `border`.
    pub shape: String,
    /// `default` | `fluid` | `high`.
    pub mode: String,
}

/// Plan visual (límites).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaPlan {
    /// Animado.
    pub animated: bool,
    /// Límite de tamaño.
    pub size_limit: usize,
    /// Duración máxima de audio.
    pub max_audio_secs: u64,
}

/// Interpreta los argumentos.
pub fn parse_args(args: &[String]) -> SaArgs {
    let mut out = SaArgs {
        shape: "none".into(),
        mode: "default".into(),
        ..Default::default()
    };
    let mut numbers: Vec<f64> = Vec::new();
    for raw in args {
        for token in raw.to_lowercase().split_whitespace() {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            match token {
                "auto" => {
                    out.auto = true;
                    continue;
                }
                "wave" | "onda" => {
                    out.wave = true;
                    continue;
                }
                "inspect" | "inspeccionar" => {
                    out.inspect = true;
                    continue;
                }
                "audio" | "mp3" | "sonido" => {
                    out.extract_audio = true;
                    continue;
                }
                "crop" | "c" => {
                    out.crop = true;
                    continue;
                }
                "reverse" | "r" => {
                    out.reverse = true;
                    continue;
                }
                "e" | "estirar" => {
                    out.stretch = true;
                    continue;
                }
                "spherical" | "s" => {
                    out.shape = "spherical".into();
                    continue;
                }
                "border" | "b" => {
                    out.shape = "border".into();
                    continue;
                }
                "h" | "high" => {
                    out.mode = "high".into();
                    continue;
                }
                "f" | "fluid" => {
                    out.mode = "fluid".into();
                    continue;
                }
                _ => {}
            }
            if let Some(v) = parse_clock(token) {
                numbers.push(v);
                continue;
            }
            if let Ok(v) = token.parse::<f64>() {
                if v >= 0.0 {
                    numbers.push(v);
                }
            }
        }
    }
    if let Some(v) = numbers.first() {
        out.start = *v;
    }
    if let Some(v) = numbers.get(1) {
        out.duration = *v;
    }
    // Igual que `.st`: la máscara esférica necesita recorte previo.
    if out.shape == "spherical" {
        out.crop = true;
    }
    out
}

/// Acepta `SS`, `M:SS` y `H:MM:SS`.
pub fn parse_clock(token: &str) -> Option<f64> {
    let parts: Vec<&str> = token.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for p in parts {
        if p.is_empty() {
            return None;
        }
        let v: f64 = p.parse().ok()?;
        if v < 0.0 {
            return None;
        }
        total = total * 60.0 + v;
    }
    Some(total)
}

/// Plan visual según si es animado.
pub fn plan_for(animated: bool) -> SaPlan {
    if animated {
        SaPlan {
            animated: true,
            size_limit: ANIMATED_LIMIT,
            max_audio_secs: MAX_VIDEO_SECONDS as u64,
        }
    } else {
        SaPlan {
            animated: false,
            size_limit: STATIC_LIMIT,
            max_audio_secs: STATIC_MAX_AUDIO as u64,
        }
    }
}

/// Recorta a la duración máxima; sin duración usa el tope.
pub fn clamp_duration(d: f64, max: f64) -> f64 {
    if d <= 0.0 || d > max { max } else { d }
}

/// Rango de calidad de codificación WebP.
pub fn quality_range(animated: bool) -> (i32, i32) {
    if animated { (20, 100) } else { (10, 100) }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn vp8x(w: u32, h: u32) -> Vec<u8> {
        let mut data = vec![0u8; 30];
        data[0..4].copy_from_slice(b"RIFF");
        data[8..12].copy_from_slice(b"WEBP");
        data[12..16].copy_from_slice(b"VP8X");
        let w = w - 1;
        let h = h - 1;
        data[24] = w as u8;
        data[25] = (w >> 8) as u8;
        data[26] = (w >> 16) as u8;
        data[27] = h as u8;
        data[28] = (h >> 8) as u8;
        data[29] = (h >> 16) as u8;
        data
    }

    #[test]
    fn webp_dims_y_animado() {
        let data = vp8x(512, 300);
        assert_eq!(webp_dims(&data), Some((512, 300)));

        let mut animado = data.clone();
        animado.extend_from_slice(b"ANMF");
        assert!(webp_is_animated(&animado));
        assert!(!webp_is_animated(&data));

        assert_eq!(webp_dims(b"no es webp"), None);

        let mut vp8l = vec![0u8; 30];
        vp8l[0..4].copy_from_slice(b"RIFF");
        vp8l[8..12].copy_from_slice(b"WEBP");
        vp8l[12..16].copy_from_slice(b"VP8L");
        vp8l[20] = 0x2f;
        let bits: u32 = (99) | (199 << 14);
        vp8l[21..25].copy_from_slice(&bits.to_le_bytes());
        assert_eq!(webp_dims(&vp8l), Some((100, 200)));
    }

    #[test]
    fn clasifica_medios() {
        let imagen = Message {
            image: Some(MediaMessage::default()),
            ..Default::default()
        };
        assert_eq!(classify(&imagen).kind, Kind::Image);

        let sticker = Message {
            sticker: Some(MediaMessage {
                is_animated: true,
                nested_audio: Some(Box::new(MediaMessage {
                    is_ptt: true,
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let media = classify(&sticker);
        assert_eq!(media.kind, Kind::Sticker);
        assert!(media.animated);
        assert!(media.nested_audio.is_some());

        let audio = Message {
            audio: Some(MediaMessage {
                is_ptt: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(classify(&audio).kind, Kind::Audio);
        assert!(classify(&audio).ptt);

        assert_eq!(classify(&Message::default()).kind, Kind::None);
        assert!(is_visual(Kind::Sticker));
        assert!(!is_visual(Kind::Audio));
    }

    #[test]
    fn desenvuelve_contenedores() {
        let msg = Message {
            ephemeral: Some(Box::new(Message {
                view_once_v2: Some(Box::new(Message {
                    image: Some(MediaMessage::default()),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert!(unwrap_message(&msg).image.is_some());
    }

    #[test]
    fn mime_ext_tabla() {
        assert_eq!(mime_ext("image/webp"), "webp");
        assert_eq!(mime_ext("image/jpeg"), "jpg");
        assert_eq!(mime_ext("video/mp4"), "mp4");
        assert_eq!(mime_ext("audio/ogg"), "ogg");
        assert_eq!(mime_ext("audio/mpeg"), "mp3");
        assert_eq!(mime_ext("audio/wav"), "wav");
        assert_eq!(mime_ext("application/octet-stream"), "bin");
    }

    #[test]
    fn sniff_audio_tabla() {
        assert_eq!(sniff_audio_mime(b"OggS...."), "audio/ogg");
        assert_eq!(sniff_audio_mime(b"ID3...."), "audio/mpeg");
        assert_eq!(sniff_audio_mime(&[0xFF, 0xFB, 0x00]), "audio/mpeg");
        assert_eq!(sniff_audio_mime(b"....ftyp...."), "audio/mp4");
        assert_eq!(sniff_audio_mime(b"RIFF...."), "audio/wav");
        assert_eq!(sniff_audio_mime(b"zzzz"), "audio/ogg");
    }

    fn ctx_remitente(c: &std::sync::Arc<crate::testutil::Capture>, from_me: bool) -> Context {
        let mut ctx = c.ctx("sa", &[]);
        ctx.message = Some(std::sync::Arc::new(
            whatsbot_core::message::ReceivedMessage {
                info: whatsbot_core::message::MessageInfo {
                    chat: whatsbot_core::Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                    sender: whatsbot_core::Jid::new(
                        "58412345678",
                        whatsbot_core::jid::DEFAULT_USER_SERVER,
                    ),
                    is_from_me: from_me,
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        ctx
    }

    #[test]
    fn sa_sessions_expiran() {
        let ahora = Arc::new(Mutex::new(1_700_000_000_000i64));
        let reloj = ahora.clone();
        let state = SaState::with(
            move || *reloj.lock().unwrap(),
            Duration::from_secs(15),
            Vec::new,
        );

        state.store_visual(
            "chat",
            "user",
            SaVisual {
                data: b"webp".to_vec(),
                animated: true,
                ..Default::default()
            },
        );
        let s = state.get_session("chat", "user");
        assert_eq!(s.visual.as_ref().unwrap().data, b"webp");

        state.store_audio("chat", "user", b"ogg".to_vec(), 4.0, true);
        let s = state.get_session("chat", "user");
        assert!(s.visual.is_some());
        assert_eq!(s.audio.len(), 3);
        assert_eq!(s.audio_seconds, 4.0);
        assert!(s.audio_ptt);

        *ahora.lock().unwrap() += SESSION_TTL_MS + 1000;
        let s = state.get_session("chat", "user");
        assert!(s.visual.is_none());
        assert!(s.audio.is_empty());

        state.store_visual(
            "chat",
            "user",
            SaVisual {
                data: b"x".to_vec(),
                ..Default::default()
            },
        );
        state.clear_session("chat", "user");
        assert!(state.get_session("chat", "user").visual.is_none());
    }

    #[test]
    fn sa_sesion_por_usuario_y_chat() {
        let state = SaState::with(|| 0, Duration::from_secs(15), Vec::new);
        state.store_visual(
            "chatA",
            "user1",
            SaVisual {
                data: b"a".to_vec(),
                ..Default::default()
            },
        );
        assert!(state.get_session("chatA", "user2").visual.is_none());
        assert!(state.get_session("chatB", "user1").visual.is_none());
        assert!(state.get_session("chatA", "user1").visual.is_some());
    }

    #[test]
    fn sa_cooldown() {
        let ahora = Arc::new(Mutex::new(1_700_000_000_000i64));
        let reloj = ahora.clone();
        let state = SaState::with(
            move || *reloj.lock().unwrap(),
            Duration::from_secs(15),
            Vec::new,
        );
        let c = Arc::new(crate::testutil::Capture::default());
        let ctx = ctx_remitente(&c, false);

        assert!(
            state.check_cooldown(&ctx).0,
            "el primer uso debía permitirse"
        );
        let (ok, wait) = state.check_cooldown(&ctx);
        assert!(!ok);
        assert!(wait > Duration::ZERO && wait <= Duration::from_secs(15));
        *ahora.lock().unwrap() += 16_000;
        assert!(
            state.check_cooldown(&ctx).0,
            "tras la ventana debía permitirse"
        );
    }

    #[test]
    fn sa_cooldown_dueno_exento() {
        let state = SaState::with(
            || 1_700_000_000_000,
            Duration::from_secs(60),
            || vec!["58412345678".to_string()],
        );
        let c = Arc::new(crate::testutil::Capture::default());
        let ctx = ctx_remitente(&c, false);
        for i in 0..3 {
            assert!(
                state.check_cooldown(&ctx).0,
                "el dueño debía pasar en el intento {}",
                i + 1
            );
        }
    }

    #[test]
    fn sa_cooldown_desactivado() {
        let state = SaState::with(|| 1_700_000_000_000, Duration::ZERO, Vec::new);
        let c = Arc::new(crate::testutil::Capture::default());
        let ctx = ctx_remitente(&c, false);
        for i in 0..3 {
            assert!(
                state.check_cooldown(&ctx).0,
                "cooldown 0 debía permitir el intento {}",
                i + 1
            );
        }
    }

    #[test]
    fn sa_prune_expired_libera_sesiones_y_cooldowns() {
        let ahora = Arc::new(Mutex::new(1_700_000_000_000i64));
        let reloj = ahora.clone();
        let state = SaState::with(
            move || *reloj.lock().unwrap(),
            Duration::from_secs(1),
            Vec::new,
        );

        state.put_session(
            "chat",
            "user",
            SaSession {
                audio: b"x".to_vec(),
                ..Default::default()
            },
        );
        {
            let c = Arc::new(crate::testutil::Capture::default());
            state.check_cooldown(&ctx_remitente(&c, false));
        }
        *ahora.lock().unwrap() += 3 * 60 * 1000;
        state.prune_expired();
        assert_eq!(state.session_count(), 0);
        assert_eq!(state.cooldown_count(), 0);
    }

    /// Quinto diferencial contra Go: filtros, máscaras y perfiles de fps.
    #[test]
    fn diferencial_contra_go_lote5() {
        let fixture = include_str!("../tests/fixtures/diff_go5.txt");
        let mut comprobados = 0;
        for line in fixture.lines() {
            let go: serde_json::Value = serde_json::from_str(line).expect("línea JSON de Go");
            let rust = match go["fn"].as_str().unwrap_or_default() {
                "visual_filter" => serde_json::json!({
                    "fn": "visual_filter",
                    "crop": go["crop"],
                    "shape": go["shape"],
                    "stretch": go["stretch"],
                    "out": visual_filter(
                        go["crop"].as_bool().unwrap_or(false),
                        go["shape"].as_str().unwrap_or(""),
                        go["stretch"].as_bool().unwrap_or(false),
                    ),
                }),
                "mask_kind" => serde_json::json!({
                    "fn": "mask_kind",
                    "shape": go["shape"],
                    "out": mask_kind(go["shape"].as_str().unwrap_or("")),
                }),
                "mask_before_pad" => serde_json::json!({
                    "fn": "mask_before_pad",
                    "crop": go["crop"],
                    "shape": go["shape"],
                    "stretch": go["stretch"],
                    "out": mask_before_pad(
                        go["shape"].as_str().unwrap_or(""),
                        go["crop"].as_bool().unwrap_or(false),
                        go["stretch"].as_bool().unwrap_or(false),
                    ),
                }),
                "calc_mode" => {
                    let p = calc_mode(
                        go["mode"].as_str().unwrap_or("default"),
                        go["dur"].as_f64().unwrap_or(0.0),
                        go["src"].as_f64().unwrap_or(0.0),
                    );
                    serde_json::json!({
                        "fn": "calc_mode",
                        "mode": go["mode"],
                        "dur": go["dur"],
                        "src": go["src"],
                        "fps": p.fps,
                        "start_q": p.start_q,
                        "min_q": p.min_q,
                        "max_q": p.max_q,
                        "low": p.low_ratio,
                    })
                }
                otra => panic!("función desconocida: {otra}"),
            };
            assert_eq!(rust, go, "divergencia en {line}");
            comprobados += 1;
        }
        assert_eq!(comprobados, 45, "corpus incompleto");
    }

    #[test]
    fn filtro_visual_tabla() {
        let normal = visual_filter(false, "none", false);
        assert!(normal.contains("scale=512:512:force_original_aspect_ratio=decrease"));
        assert!(normal.contains("pad=512:512"));

        let crop = visual_filter(true, "none", false);
        assert!(crop.contains("crop=512:512"));

        let stretch = visual_filter(false, "none", true);
        assert!(stretch.starts_with("scale=512:512,format=rgba"));

        assert!(!visual_filter(false, "spherical", false).contains("geq="));
        assert_eq!(mask_kind("spherical"), "spherical");
        assert_eq!(mask_kind("border"), "border");
        assert_eq!(mask_kind("none"), "");
    }

    #[test]
    fn calc_target_fps_tabla() {
        let casos = [
            ("default", 1.0, 30.0, 24),
            ("default", 3.0, 30.0, 16),
            ("default", 5.0, 30.0, 12),
            ("default", 10.0, 30.0, 8),
            ("default", 1.0, 10.0, 10),
            ("fluid", 1.0, 30.0, 30),
            ("fluid", 3.0, 30.0, 24),
            ("fluid", 5.0, 30.0, 18),
            ("fluid", 10.0, 30.0, 12),
            ("high", 1.0, 25.0, 15),
            ("high", 2.0, 60.0, 10),
            ("high", 5.0, 60.0, 8),
            ("high", 10.0, 60.0, 6),
        ];
        for (mode, duration, source, want) in casos {
            assert_eq!(
                calc_target_fps(mode, duration, source),
                want,
                "fps({mode:?}, {duration}, {source})"
            );
        }
    }

    #[test]
    fn calc_mode_orden_perfiles() {
        for dur in [1.0, 3.0, 5.0, 9.0] {
            let def = calc_mode("default", dur, 0.0);
            let fluid = calc_mode("fluid", dur, 0.0);
            let high = calc_mode("high", dur, 0.0);
            assert!(high.fps < def.fps && def.fps < fluid.fps, "fps a {dur}s");
            assert!(
                high.min_q > def.min_q && def.min_q > fluid.min_q,
                "MinQ a {dur}s"
            );
            assert!(
                high.start_q > def.start_q && def.start_q > fluid.start_q,
                "StartQ a {dur}s"
            );
        }
        assert_eq!(calc_mode("default", 1.0, 10.0).fps, 10);
        let high = calc_mode("high", 1.0, 0.0);
        assert_eq!((high.max_q, high.start_q, high.min_q), (100, 90, 45));
    }

    #[test]
    fn calc_fps_adaptativo() {
        let mut anterior = calc_target_fps("default", 0.5, 0.0);
        for dur in [1.6, 3.1, 5.0, 9.0] {
            let actual = calc_target_fps("default", dur, 0.0);
            assert!(actual <= anterior, "fps no decrece: {anterior} → {actual}");
            anterior = actual;
        }
        assert_eq!(calc_target_fps("default", 0.5, 0.0), 24);
        assert_eq!(calc_target_fps("default", 9.0, 0.0), 8);
    }

    fn upload(tag: &str) -> UploadInfo {
        UploadInfo {
            url: format!("https://mmg.example/{tag}"),
            direct_path: format!("/v/{tag}"),
            media_key: format!("key-{tag}").into_bytes(),
            file_sha256: format!("sha-{tag}").into_bytes(),
            file_enc_sha256: format!("enc-{tag}").into_bytes(),
            file_length: (tag.len() * 100) as u64,
        }
    }

    fn calidad_buscable(budget: usize) -> (QualitySearch, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("out.webp");
        let encode_path = output_path.clone();
        (
            QualitySearch {
                output_path,
                budget,
                start: 75,
                min: 20,
                max: 100,
                low_ratio: 0.85,
                encode: Arc::new(move |q| {
                    std::fs::write(&encode_path, vec![0u8; (q as usize) * 1000])
                        .map_err(whatsbot_core::CoreError::from)
                }),
            },
            dir,
        )
    }

    #[test]
    fn encode_static_con_ffmpeg_real() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.png");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=320x240",
                "-frames:v",
                "1",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success());

        let output = dir.path().join("out.webp");
        let data = encode_static(
            &input,
            &output,
            "scale=512:512:force_original_aspect_ratio=decrease,format=rgba,pad=512:512:(ow-iw)/2:(oh-ih)/2:color=0x00000000",
            "",
            false,
            100_000,
            dir.path(),
        )
        .unwrap();
        assert!(!data.is_empty());
        assert_eq!(webp_dims(&data), Some((512, 512)));
        assert!(webp_dims(&data).is_some());
    }

    #[test]
    fn prepare_audio_vacio() {
        let dir = tempfile::tempdir().unwrap();
        let err = prepare_audio_in_dir(
            dir.path(),
            b"",
            1.0,
            10.0,
            0.0,
            &|_| ProbeInfo::default(),
            &|_, _, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("audio vacío"));
    }

    #[test]
    fn prepare_audio_escribe_ogg_y_segundos() {
        let dir = tempfile::tempdir().unwrap();
        let (ogg, seconds) = prepare_audio_in_dir(
            dir.path(),
            b"OggS datos",
            12.0,
            10.0,
            0.0,
            &|_| ProbeInfo::default(),
            &|_, out, start, dur| {
                assert_eq!(start, 0.0);
                assert_eq!(dur, 10.0);
                std::fs::write(out, b"OGG-FINAL").map_err(CoreError::from)
            },
        )
        .unwrap();
        assert_eq!(ogg, b"OGG-FINAL");
        assert_eq!(seconds, 10);
        // Sin duración de origen se usa el tope.
        let (_, seconds) = prepare_audio_in_dir(
            dir.path(),
            b"OggS datos",
            0.0,
            4.0,
            0.0,
            &|_| ProbeInfo::default(),
            &|_, out, _, _| std::fs::write(out, b"x").map_err(CoreError::from),
        )
        .unwrap();
        assert_eq!(seconds, 4);
    }

    #[test]
    fn encode_animated_con_ffmpeg_real() {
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
                "-y",
                "-loglevel",
                "error",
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

        let output = dir.path().join("out.webp");
        let opts = AnimatedOptions {
            input_path: input,
            output_path: output,
            frames_dir: dir.path().join("frames"),
            work_dir: dir.path().to_path_buf(),
            filter: "scale=512:512:force_original_aspect_ratio=decrease,format=rgba,pad=512:512:(ow-iw)/2:(oh-ih)/2:color=0x00000000".into(),
            fps: 12,
            duration: 2.0,
            budget: 500_000,
            ..Default::default()
        };
        let data = encode_animated(opts).unwrap();
        assert!(!data.is_empty());
        assert!(webp_is_animated(&data), "debe ser WebP animado");
        assert!(
            data.len() <= 500_000,
            "presupuesto excedido: {}",
            data.len()
        );
    }

    #[test]
    fn encode_animated_reduce_fps_al_no_caber() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out.webp");
        let output_path = output.clone();
        let fps_vistos = Arc::new(Mutex::new(Vec::<i32>::new()));
        let registro = fps_vistos.clone();
        let run: FfmpegRun = Arc::new(move |args: &[String]| {
            let fps = args
                .iter()
                .find_map(|a| a.strip_prefix("fps="))
                .and_then(|rest| rest.split(',').next())
                .and_then(|n| n.parse::<i32>().ok())
                .unwrap_or(0);
            registro.lock().unwrap().push(fps);
            if fps > 6 {
                return Err(CoreError::Message("no cabe".into()));
            }
            let q = args
                .iter()
                .position(|a| a == "-q:v")
                .and_then(|i| args.get(i + 1))
                .and_then(|q| q.parse::<usize>().ok())
                .unwrap_or(1);
            std::fs::write(&output_path, vec![0u8; q * 1000]).map_err(CoreError::from)
        });

        let opts = AnimatedOptions {
            output_path: output,
            work_dir: dir.path().to_path_buf(),
            frames_dir: dir.path().join("frames"),
            fps: 12,
            duration: 1.0,
            budget: 30_000,
            ..Default::default()
        };
        let data = encode_animated_with(opts, run).unwrap();
        assert!(!data.is_empty());
        assert!(data.len() <= 30_000);
        let vistos = fps_vistos.lock().unwrap();
        assert!(vistos.iter().any(|f| *f <= 6), "fps vistos: {vistos:?}");
    }

    #[test]
    fn reverse_frames_invierte() {
        let dir = tempfile::tempdir().unwrap();
        for i in 1..=3 {
            std::fs::write(dir.path().join(format!("frame_{i:04}.png")), i.to_string()).unwrap();
        }
        reverse_frames(dir.path()).unwrap();
        // La secuencia entra y sale del primer frame: [0, 1, 2, 1, 0].
        assert_eq!(
            std::fs::read_to_string(dir.path().join("loop_0001.png")).unwrap(),
            "1"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("loop_0003.png")).unwrap(),
            "3"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("loop_0005.png")).unwrap(),
            "1"
        );
    }

    #[test]
    fn prepare_audio_con_ffmpeg_real() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let entrada = dir.path().join("in.ogg");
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
                "2",
                "-c:a",
                "libopus",
                "-ac",
                "1",
            ])
            .arg(&entrada)
            .status()
            .unwrap();
        assert!(status.success());
        let data = std::fs::read(&entrada).unwrap();

        let (ogg, seconds) = prepare_audio_in_dir(
            dir.path(),
            &data,
            2.0,
            5.0,
            0.0,
            &|_| ProbeInfo::default(),
            &|input, output, _start, dur| {
                let salida = std::process::Command::new("ffmpeg")
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-y",
                        "-err_detect",
                        "ignore_err",
                        "-i",
                    ])
                    .arg(input)
                    .args([
                        "-t",
                        &format!("{dur}"),
                        "-vn",
                        "-map",
                        "0:a:0",
                        "-c:a",
                        "libopus",
                        "-ac",
                        "1",
                        "-ar",
                        "48000",
                        "-b:a",
                        "64k",
                        "-avoid_negative_ts",
                        "make_zero",
                    ])
                    .arg(output)
                    .status()
                    .unwrap();
                assert!(salida.success());
                Ok(())
            },
        )
        .unwrap();
        assert!(ogg.starts_with(b"OggS"), "no es OGG");
        assert_eq!(seconds, 2);
    }

    #[test]
    fn duracion_real_evita_fps_lentos() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=10",
                "-t",
                "2",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());

        let info = probe_info(&path);
        assert!(
            (info.duration - 2.0).abs() < 0.6,
            "duración={}",
            info.duration
        );
        assert!(info.has_video);
        assert!(info.fps > 0.0);
        assert!(
            calc_target_fps("default", info.duration, info.fps)
                > calc_target_fps("default", 10.0, info.fps),
            "la duración real debe dar más fps que el tope genérico"
        );
    }

    #[test]
    fn inject_exif_en_todos_los_tipos_webp() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let exif = exif_blob("Pack", "Pub");
        // (nombre, entrada, argumentos de codificación)
        let variantes: Vec<(&str, &[&str], Vec<&str>)> = vec![
            (
                "lossy",
                &["-f", "lavfi", "-i", "color=c=red:s=64x64", "-frames:v", "1"],
                vec!["-c:v", "libwebp", "-lossless", "0", "-q:v", "80"],
            ),
            (
                "lossless",
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=blue:s=64x64",
                    "-frames:v",
                    "1",
                ],
                vec!["-c:v", "libwebp", "-lossless", "1"],
            ),
            (
                "alfa",
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=green@0.5:s=64x64",
                    "-frames:v",
                    "1",
                ],
                vec!["-c:v", "libwebp", "-lossless", "0", "-q:v", "80"],
            ),
            (
                "animado",
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=64x64:rate=5",
                    "-t",
                    "0.6",
                ],
                vec!["-c:v", "libwebp_anim", "-loop", "0"],
            ),
        ];
        for (nombre, entrada, codec) in variantes {
            let path = dir.path().join(format!("{nombre}.webp"));
            let status = std::process::Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(entrada)
                .args(&codec)
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success(), "ffmpeg falló para {nombre}");
            let original = std::fs::read(&path).unwrap();
            let dims = webp_dims(&original);

            let out = inject_exif(&original, &exif).unwrap_or_else(|e| panic!("{nombre}: {e}"));
            assert!(out.len() > original.len(), "{nombre}: EXIF no inyectado");
            assert_eq!(webp_dims(&out), dims, "{nombre}: dimensiones cambiadas");
            let chunks = parse_webp_chunks(&out).unwrap();
            assert!(has_chunk(&chunks, b"EXIF"), "{nombre}: falta EXIF");
            assert!(has_chunk(&chunks, b"VP8X"), "{nombre}: falta VP8X");
            let vp8x = chunks.iter().find(|c| &c.id == b"VP8X").unwrap();
            assert_ne!(vp8x.data[0] & 0x08, 0, "{nombre}: flag EXIF apagado");
        }
    }

    #[test]
    fn build_webp_transformaciones_ffmpeg() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.png");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240",
                "-frames:v",
                "1",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success());

        let casos: [(&str, bool, bool); 3] = [
            ("none", true, false),
            ("spherical", false, false),
            ("border", false, false),
        ];
        for (shape, crop, stretch) in casos {
            let output = dir.path().join(format!("out_{shape}_{crop}.webp"));
            let webp = encode_static(
                &input,
                &output,
                &visual_filter(crop, shape, stretch),
                mask_kind(shape),
                mask_before_pad(shape, crop, stretch),
                100_000,
                dir.path(),
            )
            .unwrap();
            assert_eq!(
                webp_dims(&webp),
                Some((512, 512)),
                "shape={shape} crop={crop}"
            );
            assert!(webp.len() <= 100_000, "shape={shape} tamaño={}", webp.len());
        }
    }

    #[test]
    fn build_webp_reutiliza_sticker() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sticker_path = dir.path().join("sticker.webp");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red@0.5:s=512x512",
                "-frames:v",
                "1",
                "-c:v",
                "libwebp",
                "-lossless",
                "0",
                "-q:v",
                "80",
            ])
            .arg(&sticker_path)
            .status()
            .unwrap();
        assert!(status.success());
        let original = std::fs::read(&sticker_path).unwrap();

        let addon = SaAddon::new();
        let visual = SaVisual {
            data: original.clone(),
            mimetype: "image/webp".into(),
            is_sticker: true,
            ..Default::default()
        };
        let args = SaArgs::default();
        let plan = plan_for(false);
        let out = addon
            .build_webp(&visual, plan, &args, 0.0, 10.0, dir.path())
            .unwrap();
        assert!(
            out.len() > original.len(),
            "debía reutilizar e inyectar EXIF"
        );
        let chunks = parse_webp_chunks(&out).unwrap();
        assert!(has_chunk(&chunks, b"EXIF"));

        // Un sticker animado con transformaciones no se reutiliza.
        assert!(!needs_visual_transform(&args));
        let con_crop = SaArgs {
            crop: true,
            ..Default::default()
        };
        assert!(needs_visual_transform(&con_crop));
    }

    #[test]
    fn build_from_visual_no_doble_audio() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sticker_path = dir.path().join("sticker.webp");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red@0.5:s=512x512",
                "-frames:v",
                "1",
                "-c:v",
                "libwebp",
                "-lossless",
                "0",
                "-q:v",
                "80",
            ])
            .arg(&sticker_path)
            .status()
            .unwrap();
        assert!(status.success());

        let preparaciones = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let registro = preparaciones.clone();
        let addon = SaAddon::new().with_prepare_audio(move |_, _, _, _, _| {
            registro.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((b"ogg-normalizado".to_vec(), 3))
        });

        let visual = SaVisual {
            data: std::fs::read(&sticker_path).unwrap(),
            mimetype: "image/webp".into(),
            is_sticker: true,
            ..Default::default()
        };
        let (webp, ogg, seconds) = addon
            .build_from_visual(
                Some(&visual),
                b"audio-crudo",
                5.0,
                false,
                plan_for(false),
                &SaArgs::default(),
                0.0,
                10.0,
                10.0,
                dir.path(),
            )
            .unwrap();
        assert_eq!(
            preparaciones.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "el audio se prepara una vez"
        );
        assert_eq!(ogg, b"ogg-normalizado");
        assert_eq!(seconds, 3);
        assert!(webp.len() > visual.data.len(), "debía inyectar EXIF");
        assert!(
            parse_webp_chunks(&webp)
                .unwrap()
                .iter()
                .any(|c| &c.id == b"EXIF")
        );
    }

    #[test]
    fn pipeline_ffmpeg_completo() {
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
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "3",
                "-shortest",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success());

        // WebP animado 512x512 dentro de 500 KB.
        let output = dir.path().join("out.webp");
        let webp = encode_animated(AnimatedOptions {
            input_path: input.clone(),
            output_path: output,
            frames_dir: dir.path().join("frames"),
            work_dir: dir.path().to_path_buf(),
            filter: "scale=512:512:force_original_aspect_ratio=decrease,format=rgba,pad=512:512:(ow-iw)/2:(oh-ih)/2:color=0x00000000".into(),
            fps: 12,
            duration: 3.0,
            budget: 500_000,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(webp_dims(&webp), Some((512, 512)));
        assert!(webp_is_animated(&webp));
        assert!(webp.len() <= 500_000, "{}", webp.len());

        // Audio OGG/Opus mono de <= 5 s.
        let video = std::fs::read(&input).unwrap();
        let (ogg, seconds) = prepare_audio_in_dir(
            dir.path(),
            &video,
            3.0,
            5.0,
            0.0,
            &|_| ProbeInfo::default(),
            &|entrada, salida, _inicio, dur| {
                let estado = std::process::Command::new("ffmpeg")
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-y",
                        "-err_detect",
                        "ignore_err",
                        "-i",
                    ])
                    .arg(entrada)
                    .args([
                        "-t",
                        &format!("{dur}"),
                        "-vn",
                        "-map",
                        "0:a:0",
                        "-c:a",
                        "libopus",
                        "-ac",
                        "1",
                        "-ar",
                        "48000",
                        "-b:a",
                        "64k",
                    ])
                    .arg(salida)
                    .status()
                    .unwrap();
                assert!(estado.success());
                Ok(())
            },
        )
        .unwrap();
        assert!(ogg.starts_with(b"OggS"));
        assert!(seconds <= 5, "seconds={seconds}");
    }

    #[test]
    fn encode_animated_con_mascara() {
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
                "testsrc=size=160x120:rate=10",
                "-t",
                "0.3",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success());

        // Forma "border": máscara antes del pad (grafo scale2ref).
        let opts = AnimatedOptions {
            input_path: input,
            output_path: dir.path().join("border.webp"),
            frames_dir: dir.path().join("frames"),
            work_dir: dir.path().to_path_buf(),
            filter: visual_filter(false, "border", false),
            mask_kind: mask_kind("border").to_string(),
            mask_before_pad: mask_before_pad("border", false, false),
            fps: 4,
            duration: 1.0,
            budget: 1_000_000,
            ..Default::default()
        };
        let out = encode_animated(opts).unwrap();
        assert_eq!(webp_dims(&out), Some((512, 512)));
        assert!(webp_is_animated(&out));
        assert!(out.len() <= 1_000_000, "{}", out.len());
    }

    #[test]
    fn mask_png_512() {
        let data = mask_png("spherical").unwrap();
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (512, 512));
        assert!(mask_png("").is_none());
    }

    #[test]
    fn quality_search_elige_el_mejor_que_cabe() {
        let (search, _dir) = calidad_buscable(50_000);
        let out = search.run().unwrap();
        assert_eq!(out.len(), 47_000);
    }

    #[test]
    fn quality_search_interpola() {
        let (search, _dir) = calidad_buscable(30_000);
        let out = search.run().unwrap();
        assert!(out.len() <= 30_000, "{}", out.len());
        assert!(!out.is_empty());
    }

    #[test]
    fn quality_search_inviable_falla() {
        let (search, _dir) = calidad_buscable(1_000);
        let err = search.run().unwrap_err();
        assert!(err.to_string().contains("no se pudo ajustar"));
    }

    #[test]
    fn build_audio_sticker_wrap134() {
        let msg = build_audio_sticker(&upload("webp"), &upload("ogg"), 3, true, true, true);
        let inner = msg.audio_sticker.expect("envoltura 134");
        let sticker = inner.sticker.expect("sticker");
        assert_eq!(sticker.mimetype.as_deref(), Some("image/webp"));
        assert_eq!((sticker.width, sticker.height), (SIZE, SIZE));
        assert!(sticker.is_animated);
        let audio = sticker.nested_audio.expect("audio anidado");
        assert_eq!(audio.mimetype.as_deref(), Some("audio/ogg; codecs=opus"));
        assert_eq!(audio.seconds, 3);
        assert!(audio.is_ptt);
    }

    #[test]
    fn build_audio_sticker_sin_wrap_y_ptt() {
        let msg = build_audio_sticker(&upload("webp"), &upload("ogg"), 2, false, false, false);
        assert!(msg.audio_sticker.is_none());
        let sticker = msg.sticker.expect("sticker directo");
        let audio = sticker.nested_audio.expect("audio anidado");
        assert!(!audio.is_ptt);
    }

    #[test]
    fn build_audio_sticker_seconds_minimo() {
        let msg = build_audio_sticker(&upload("webp"), &upload("ogg"), 0, false, false, false);
        let audio = msg.sticker.unwrap().nested_audio.unwrap();
        assert_eq!(audio.seconds, 1);
    }

    #[test]
    fn envoltura_env() {
        assert!(wrap_134_enabled(None));
        assert!(!ptt_enabled(None));
        assert!(!wrap_134_enabled(Some("false")));
        assert!(ptt_enabled(Some("true")));
    }

    #[test]
    fn usage_text_contenido() {
        let texto = usage_text();
        for want in [".sa", "audio", "auto", "inspect"] {
            assert!(texto.contains(want), "ayuda sin {want:?}");
        }
    }

    #[test]
    fn limites_sticker_audio_animado() {
        assert_eq!(AUDIO_BITRATE_KBPS, 64);
        assert_eq!(MAX_VIDEO_SECONDS, 10.0);
        assert_eq!(clamp_duration(12.0, MAX_VIDEO_SECONDS), 10.0);
    }

    #[test]
    fn webp_budget_tabla() {
        let ogg = vec![0u8; 50_000];
        let reserve = exif_reserve();
        let plan = plan_for(true);
        let margin = (ANIMATED_LIMIT as f64 * SAFETY_MARGIN_PCT as f64 / 100.0) as usize;

        let (budget, final_limit) = webp_budget(plan, ogg.len(), false, reserve).unwrap();
        assert_eq!(final_limit, ANIMATED_LIMIT);
        assert_eq!(budget, ANIMATED_LIMIT - reserve - margin);

        let (combined_budget, combined_limit) =
            webp_budget(plan, ogg.len(), true, reserve).unwrap();
        let want_limit = ANIMATED_LIMIT - ogg.len();
        assert_eq!(combined_limit, want_limit);
        assert_eq!(combined_budget, want_limit - reserve - margin);
        assert!(combined_budget < budget);

        let static_plan = plan_for(false);
        let (static_budget, static_limit) =
            webp_budget(static_plan, ogg.len(), false, reserve).unwrap();
        let want_static = STATIC_LIMIT
            - reserve
            - (STATIC_LIMIT as f64 * SAFETY_MARGIN_PCT as f64 / 100.0) as usize;
        assert_eq!(static_limit, STATIC_LIMIT);
        assert_eq!(static_budget, want_static);
    }

    #[test]
    fn exif_reserve_suficiente() {
        let reserve = exif_reserve();
        assert!(reserve >= MIN_EXIF_RESERVE);
        assert!(reserve >= exif_blob(&pack_name(), &pack_publisher()).len() + 64);
    }

    #[test]
    fn apply_exif_inyecta_chunk() {
        // Se genera un WebP real con ffmpeg; si no está, se omite.
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.webp");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=512x512",
                "-frames:v",
                "1",
            ])
            .arg(&input)
            .status();
        let Ok(status) = status else {
            return;
        };
        if !status.success() {
            return;
        }
        let original = std::fs::read(&input).unwrap();
        let out = apply_exif(&original);
        assert!(out.len() > original.len(), "EXIF no inyectado");

        let chunks = parse_webp_chunks(&out).unwrap();
        let exif = chunks
            .iter()
            .find(|c| &c.id == b"EXIF")
            .map(|c| c.data.clone())
            .expect("chunk EXIF");
        let vp8x = chunks.iter().find(|c| &c.id == b"VP8X").unwrap();
        assert_ne!(vp8x.data[0] & 0x08, 0, "flag EXIF no activado");
        assert_eq!(
            &exif[..12],
            &[
                0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x41, 0x57
            ]
        );
        let largo = u32::from_le_bytes(exif[14..18].try_into().unwrap()) as usize;
        assert_eq!(largo, exif.len() - 22);
        let json: serde_json::Value = serde_json::from_slice(&exif[22..]).unwrap();
        assert!(json.get("sticker-pack-name").is_some());

        let (texto, _, ok) = crate::debug_st::exif_json(&out);
        assert!(ok, "el parser de debug_st no leyó el EXIF");
        assert!(serde_json::from_str::<serde_json::Value>(&texto).is_ok());
    }

    #[test]
    fn sa_commands() {
        assert_eq!(SaAddon::new().commands(), vec!["sa".to_string()]);
    }

    #[test]
    fn border_no_cuadrado_enmascara_antes_del_pad() {
        assert!(mask_before_pad("border", false, false));
        assert!(!mask_before_pad("border", true, false));
        assert!(!mask_before_pad("border", false, true));
        assert!(!mask_before_pad("spherical", false, false));
        assert!(!mask_before_pad("none", false, false));
    }

    #[test]
    fn exif_blob_formato_whatsapp() {
        let blob = exif_blob("PackX", "PubY");
        assert!(blob.len() >= 22, "EXIF demasiado corto");
        let want = [
            0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x41, 0x57, 0x07, 0x00,
        ];
        assert_eq!(&blob[..14], &want, "cabecera inesperada");
        let largo = u32::from_le_bytes(blob[14..18].try_into().unwrap()) as usize;
        let json_bytes = &blob[22..];
        assert_eq!(largo, json_bytes.len());
        let parsed: serde_json::Value = serde_json::from_slice(json_bytes).unwrap();
        assert_eq!(parsed["sticker-pack-id"], "com.whatsbot.sa");
        assert_eq!(parsed["sticker-pack-name"], "PackX");
        assert_eq!(parsed["sticker-pack-publisher"], "PubY");
        assert_eq!(parsed["emojis"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn pack_defaults_y_overrides() {
        let ninguno = |_: &str| None;
        assert_eq!(pack_name_from(&ninguno), DEFAULT_PACK_NAME);
        assert_eq!(pack_publisher_from(&ninguno), DEFAULT_PACK_PUBLISHER);
        let blob = exif_blob(&pack_name_from(&ninguno), &pack_publisher_from(&ninguno));
        assert!(
            blob.windows(DEFAULT_PACK_NAME.len())
                .any(|w| w == DEFAULT_PACK_NAME.as_bytes())
        );

        let custom = |k: &str| match k {
            "STICKER_PACK_NAME" => Some("Pack Custom".to_string()),
            "STICKER_PACK_PUBLISHER" => Some("github.com/custom/repo".to_string()),
            _ => None,
        };
        assert_eq!(pack_name_from(&custom), "Pack Custom");
        assert_eq!(pack_publisher_from(&custom), "github.com/custom/repo");

        let solo_sa = |k: &str| match k {
            "SA_PACK_NAME" => Some("Pack SA".to_string()),
            "SA_PACK_PUBLISHER" => Some("Pub SA".to_string()),
            _ => None,
        };
        assert_eq!(pack_name_from(&solo_sa), "Pack SA");
        assert_eq!(pack_publisher_from(&solo_sa), "Pub SA");
    }

    #[test]
    fn classify_audio_sticker() {
        let msg = Message {
            audio_sticker: Some(Box::new(Message {
                sticker: Some(MediaMessage {
                    is_animated: false,
                    nested_audio: Some(Box::new(MediaMessage {
                        mimetype: Some("audio/ogg".into()),
                        seconds: 2,
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        let media = classify(&msg);
        assert_eq!(media.kind, Kind::Sticker);
        assert!(!media.animated);
        let nested = media.nested_audio.expect("audio anidado");
        assert_eq!(nested.seconds, 2);

        assert_eq!(
            classify(&Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            })
            .kind,
            Kind::Video
        );
        assert_eq!(
            classify(&Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            })
            .kind,
            Kind::Audio
        );
        assert_eq!(classify(&Message::default()).kind, Kind::None);
    }

    #[test]
    fn curva_calidad_10s() {
        assert!(calc_target_fps("default", 1.0, 0.0) > calc_target_fps("default", 10.0, 0.0));
        assert!(calc_target_fps("high", 1.0, 0.0) > calc_target_fps("high", 10.0, 0.0));
        assert_eq!(quality_range(true).1, 100);
    }

    #[test]
    fn inspect_payload_tabla() {
        let sticker = MediaMessage {
            width: 512,
            height: 512,
            is_animated: true,
            nested_audio: Some(Box::new(MediaMessage {
                mimetype: Some("audio/ogg; codecs=opus".into()),
                seconds: 3,
                is_ptt: true,
                waveform: vec![1, 2, 3],
                ..Default::default()
            })),
            ..Default::default()
        };

        let envuelto = Message {
            audio_sticker: Some(Box::new(Message {
                sticker: Some(sticker.clone()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let info = inspect_payload(&envuelto).expect("inspección envuelta");
        assert!(info.wrapped);
        assert!(info.ptt);
        assert_eq!(info.seconds, 3);
        assert_eq!(info.mimetype, "audio/ogg; codecs=opus");
        assert!(info.animated);
        assert_eq!((info.width, info.height), (512, 512));
        assert_eq!(info.waveform, 3);

        let directo = Message {
            sticker: Some(sticker),
            ..Default::default()
        };
        let info = inspect_payload(&directo).expect("inspección directa");
        assert!(!info.wrapped);

        assert!(inspect_payload(&Message::text("hola")).is_none());
        assert!(inspection_text(&info).contains("Waveform: 3 bytes"));
    }

    #[test]
    fn wave_image_512_y_determinista() {
        let data = wave_image(b"audio de prueba");
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (512, 512));
        assert_eq!(data, wave_image(b"audio de prueba"));
    }

    #[test]
    fn parse_args_tabla() {
        let def = SaArgs {
            shape: "none".into(),
            mode: "default".into(),
            ..Default::default()
        };
        let casos: Vec<(Vec<&str>, SaArgs)> = vec![
            (vec![], def.clone()),
            (
                vec!["0:03"],
                SaArgs {
                    start: 3.0,
                    ..def.clone()
                },
            ),
            (
                vec!["0:03", "5"],
                SaArgs {
                    start: 3.0,
                    duration: 5.0,
                    ..def.clone()
                },
            ),
            (
                vec!["2", "5"],
                SaArgs {
                    start: 2.0,
                    duration: 5.0,
                    ..def.clone()
                },
            ),
            (
                vec!["1:02:03"],
                SaArgs {
                    start: 3723.0,
                    ..def.clone()
                },
            ),
            (
                vec!["auto"],
                SaArgs {
                    auto: true,
                    ..def.clone()
                },
            ),
            (
                vec!["wave"],
                SaArgs {
                    wave: true,
                    ..def.clone()
                },
            ),
            (
                vec!["inspect"],
                SaArgs {
                    inspect: true,
                    ..def.clone()
                },
            ),
            (
                vec!["audio"],
                SaArgs {
                    extract_audio: true,
                    ..def.clone()
                },
            ),
            (
                vec!["AUTO", "2", "4"],
                SaArgs {
                    auto: true,
                    start: 2.0,
                    duration: 4.0,
                    ..def.clone()
                },
            ),
            (
                vec!["crop"],
                SaArgs {
                    crop: true,
                    ..def.clone()
                },
            ),
            (
                vec!["c"],
                SaArgs {
                    crop: true,
                    ..def.clone()
                },
            ),
            (
                vec!["e"],
                SaArgs {
                    stretch: true,
                    ..def.clone()
                },
            ),
            (
                vec!["estirar"],
                SaArgs {
                    stretch: true,
                    ..def.clone()
                },
            ),
            (
                vec!["reverse"],
                SaArgs {
                    reverse: true,
                    ..def.clone()
                },
            ),
            (
                vec!["r"],
                SaArgs {
                    reverse: true,
                    ..def.clone()
                },
            ),
            (
                vec!["spherical"],
                SaArgs {
                    crop: true,
                    shape: "spherical".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["s"],
                SaArgs {
                    crop: true,
                    shape: "spherical".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["border"],
                SaArgs {
                    shape: "border".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["b"],
                SaArgs {
                    shape: "border".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["high"],
                SaArgs {
                    mode: "high".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["h"],
                SaArgs {
                    mode: "high".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["fluid"],
                SaArgs {
                    mode: "fluid".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["f"],
                SaArgs {
                    mode: "fluid".into(),
                    ..def.clone()
                },
            ),
            (
                vec!["crop", "e", "b", "0:02", "3"],
                SaArgs {
                    crop: true,
                    stretch: true,
                    shape: "border".into(),
                    start: 2.0,
                    duration: 3.0,
                    ..def.clone()
                },
            ),
        ];
        for (args, want) in casos {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert_eq!(parse_args(&args), want, "args={args:?}");
        }
    }

    #[test]
    fn parse_clock_tabla() {
        assert_eq!(parse_clock("0:03"), Some(3.0));
        assert_eq!(parse_clock("1:00:00"), Some(3600.0));
        assert_eq!(parse_clock("hola"), None);
        assert_eq!(parse_clock("1:"), None);
    }

    #[test]
    fn plan_limits() {
        let estatico = plan_for(false);
        assert_eq!(estatico.size_limit, 100_000);
        assert_eq!(estatico.max_audio_secs, 10);
        assert!(!estatico.animated);
        let animado = plan_for(true);
        assert_eq!(animado.size_limit, 1_000_000);
        assert_eq!(animado.max_audio_secs, 10);
        assert!(animado.animated);
    }

    #[test]
    fn clamp_duracion() {
        assert_eq!(clamp_duration(0.0, 5.0), 5.0);
        assert_eq!(clamp_duration(3.0, 5.0), 3.0);
        assert_eq!(clamp_duration(9.0, 5.0), 5.0);
        assert_eq!(clamp_duration(-1.0, 10.0), 10.0);
    }

    #[test]
    fn quality_range_tabla() {
        assert_eq!(quality_range(false), (10, 100));
        assert_eq!(quality_range(true), (20, 100));
    }

    #[test]
    fn exif_blob_lleva_json_y_longitud() {
        let blob = exif_blob("Pack", "Pub");
        let payload = &blob[EXIF_HEADER.len()..];
        let len = u32::from_le_bytes(blob[14..18].try_into().unwrap()) as usize;
        assert_eq!(len, payload.len());
        let parsed: serde_json::Value = serde_json::from_slice(payload).unwrap();
        assert_eq!(parsed["sticker-pack-name"], "Pack");
        assert_eq!(parsed["sticker-pack-publisher"], "Pub");
        assert_eq!(parsed["sticker-pack-id"], "com.whatsbot.sa");
    }
}

// ─── Addon `.sa` ────────────────────────────────────────────────────────────

type DownloadMediaFn = Arc<dyn Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync>;
type ProbeFn = Arc<dyn Fn(&std::path::Path) -> ProbeInfo + Send + Sync>;
type PrepareAudioFn =
    Arc<dyn Fn(&std::path::Path, &[u8], f64, f64, f64) -> Result<(Vec<u8>, u32)> + Send + Sync>;
type ExtractOggFn =
    Arc<dyn Fn(&std::path::Path, &std::path::Path, f64, f64) -> Result<()> + Send + Sync>;

/// Addon `.sa`: sticker con audio desde vídeo, imagen o audio.
pub struct SaAddon {
    /// Sesiones y cooldowns.
    pub state: SaState,
    /// Descarga de medios.
    pub download: DownloadMediaFn,
    /// Sonda de duración/fps.
    pub probe: ProbeFn,
    /// Normalización de audio.
    pub prepare_audio: PrepareAudioFn,
    /// Extracción OGG/Opus.
    pub extract_ogg: ExtractOggFn,
}

impl SaAddon {
    /// Addon con descarga real y sesiones propias.
    pub fn new() -> Self {
        Self {
            state: SaState::new(),
            download: Arc::new(|ctx, msg| ctx.download(msg)),
            probe: Arc::new(probe_info),
            prepare_audio: Arc::new(|dir, data, source, max, start| {
                prepare_audio_in_dir(
                    dir,
                    data,
                    source,
                    max,
                    start,
                    &probe_info,
                    &extract_ogg_ffmpeg,
                )
            }),
            extract_ogg: Arc::new(extract_ogg_ffmpeg),
        }
    }

    /// Sustituye la descarga de medios (tests).
    pub fn with_download(
        mut self,
        download: impl Fn(&Context, &Message) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.download = Arc::new(download);
        self
    }

    /// Sustituye la sonda (tests).
    pub fn with_probe(
        mut self,
        probe: impl Fn(&std::path::Path) -> ProbeInfo + Send + Sync + 'static,
    ) -> Self {
        self.probe = Arc::new(probe);
        self
    }

    /// Sustituye la normalización de audio (tests).
    pub fn with_prepare_audio(
        mut self,
        prepare: impl Fn(&std::path::Path, &[u8], f64, f64, f64) -> Result<(Vec<u8>, u32)>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.prepare_audio = Arc::new(prepare);
        self
    }

    /// Sustituye la extracción OGG/Opus (tests).
    pub fn with_extract_ogg(
        mut self,
        extract: impl Fn(&std::path::Path, &std::path::Path, f64, f64) -> Result<()>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.extract_ogg = Arc::new(extract);
        self
    }

    fn visual_from(&self, ctx: &Context, msg: &Message) -> Result<SaVisual> {
        let media = classify(msg);
        let data = (self.download)(ctx, msg)
            .map_err(|err| CoreError::Message(format!("no pude descargar el medio: {err}")))?;
        if data.is_empty() {
            return Err(CoreError::Message("el medio visual está vacío".into()));
        }
        Ok(SaVisual {
            data,
            animated: media.kind == Kind::Video || media.animated,
            is_sticker: media.kind == Kind::Sticker,
            is_video: media.kind == Kind::Video,
            mimetype: match media.kind {
                Kind::Video => "video/mp4".into(),
                Kind::Sticker => "image/webp".into(),
                _ => "image/jpeg".into(),
            },
        })
    }

    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        tracing::error!(error = %err, "❌ [sa] Error:");
        let _ = ctx.react("❌");
        ctx.reply(&format!("❌ No pude crear el sticker con audio: {err}"))
    }
}

impl Default for SaAddon {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` si el sticker original ya cumple y puede reutilizarse.
pub fn can_reuse_sticker(visual: &SaVisual, args: &SaArgs, budget: usize) -> bool {
    if !visual.is_sticker || needs_visual_transform(args) || args.reverse {
        return false;
    }
    match webp_dims(&visual.data) {
        Some((w, h)) => w == SIZE && h == SIZE && visual.data.len() <= budget,
        None => false,
    }
}

/// `true` si los flags exigen recodificar.
pub fn needs_visual_transform(a: &SaArgs) -> bool {
    a.crop || a.stretch || (!a.shape.is_empty() && a.shape != "none")
}

impl Addon for SaAddon {
    fn commands(&self) -> Vec<String> {
        vec!["sa".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if ctx.message.is_none() {
            return Ok(());
        }
        let args = parse_args(&ctx.args);
        let cur = ctx
            .message
            .as_ref()
            .map(|m| unwrap_message(&m.message).clone());
        let quoted = ctx.quoted_message().map(|m| unwrap_message(m).clone());

        if args.inspect {
            let info = cur
                .as_ref()
                .and_then(inspect_payload)
                .or_else(|| quoted.as_ref().and_then(inspect_payload));
            return match info {
                Some(info) => ctx.reply(&inspection_text(&info)),
                None => ctx
                    .reply("🔎 No encontré un sticker con audio en este mensaje ni en el citado."),
            };
        }

        // Extraer el audio de un sticker sonoro.
        if args.extract_audio {
            let media = quoted
                .as_ref()
                .map(classify)
                .filter(|m| m.nested_audio.is_some())
                .or_else(|| {
                    cur.as_ref()
                        .map(classify)
                        .filter(|m| m.nested_audio.is_some())
                });
            let Some(media) = media else {
                return ctx.reply("⚠️ Cita un sticker con audio para extraer su sonido.");
            };
            let nested = media.nested_audio.unwrap_or_default();
            let audio_msg = Message {
                audio: Some(nested.clone()),
                ..Default::default()
            };
            ctx.react("⏳")?;
            let data = match (self.download)(ctx, &audio_msg) {
                Ok(data) if !data.is_empty() => data,
                _ => {
                    let _ = ctx.react("❌");
                    return ctx.reply("❌ No pude descargar el audio del sticker.");
                }
            };
            ctx.send_audio(
                &data,
                "audio/ogg; codecs=opus",
                nested.is_ptt,
                nested.seconds,
            )?;
            return ctx.react("✅");
        }

        let cur_media = cur.as_ref().map(classify).unwrap_or_default();
        let quo_media = quoted.as_ref().map(classify).unwrap_or_default();
        let chat = ctx.chat_jid().to_string();
        let user = ctx.sender_jid().to_string();
        let session = self.state.get_session(&chat, &user);

        let pending = session.visual.is_some() || !session.audio.is_empty();
        if !pending {
            let (ok, wait) = self.state.check_cooldown(ctx);
            if !ok {
                return ctx.reply(&format!(
                    "⏳ Espera {} s antes de volver a usar .sa.",
                    wait.as_secs_f64().ceil() as i64
                ));
            }
        }

        // 1. Visual (el actual tiene prioridad sobre el citado).
        let mut visual: Option<SaVisual> = None;
        if is_visual(cur_media.kind) {
            let msg = cur.as_ref().unwrap();
            visual = Some(self.visual_from(ctx, msg)?);
        } else if is_visual(quo_media.kind) {
            let msg = quoted.as_ref().unwrap();
            visual = Some(self.visual_from(ctx, msg)?);
        }

        // 2. Audio explícito.
        let mut audio_data: Vec<u8> = Vec::new();
        let mut audio_seconds = 0.0;
        let mut audio_ptt = false;
        let explicit = [
            (cur_media.clone(), cur.as_ref()),
            (quo_media.clone(), quoted.as_ref()),
        ]
        .into_iter()
        .find(|(m, _)| m.kind == Kind::Audio || m.nested_audio.is_some());
        if let Some((media, msg)) = explicit {
            let msg = msg.unwrap();
            let audio = match &media.nested_audio {
                Some(nested) => {
                    audio_ptt = nested.is_ptt;
                    audio_seconds = nested.seconds as f64;
                    Message {
                        audio: Some(nested.clone()),
                        ..Default::default()
                    }
                }
                None => {
                    audio_ptt = media.ptt;
                    msg.clone()
                }
            };
            match (self.download)(ctx, &audio) {
                Ok(data) if !data.is_empty() => audio_data = data,
                _ => {
                    return Self::fail(
                        ctx,
                        &CoreError::Message("no pude descargar el audio".into()),
                    );
                }
            }
        }

        // 3. Audio del vídeo.
        let mut audio_from_video = false;
        if audio_data.is_empty()
            && (visual.as_ref().map(|v| v.is_video).unwrap_or(false)
                || quo_media.kind == Kind::Video)
        {
            audio_from_video = true;
        }

        let has_audio = !audio_data.is_empty() || audio_from_video;
        if visual.is_none() && !has_audio {
            if session.visual.is_none() && session.audio.is_empty() {
                return ctx.reply(&usage_text());
            }
            return ctx.reply(
                "⚠️ Tienes una sesión .sa pendiente: envía el archivo que falta (o espera 2 min y caducará).",
            );
        }

        if visual.is_some() && !has_audio {
            if !session.audio.is_empty() {
                audio_data = session.audio.clone();
                audio_seconds = session.audio_seconds;
                audio_ptt = session.audio_ptt;
            } else {
                self.state
                    .store_visual(&chat, &user, visual.clone().unwrap());
                return ctx.reply(
                    "🖼️ Base visual guardada. Ahora envíame o cita el *audio* con `.sa` (tienes 2 minutos).",
                );
            }
        }

        if visual.is_none() && has_audio {
            if args.auto || args.wave {
                visual = Some(SaVisual {
                    data: wave_image(&audio_data),
                    mimetype: "image/png".into(),
                    ..Default::default()
                });
            } else if let Some(stored) = session.visual.clone() {
                visual = Some(stored);
            } else {
                self.state
                    .store_audio(&chat, &user, audio_data, audio_seconds, audio_ptt);
                return ctx.reply(
                    "🎵 Audio guardado. Ahora envíame o cita la *imagen, vídeo o sticker* con `.sa` (tienes 2 minutos).\n💡 O usa `.sa auto` para generar una onda.",
                );
            }
        }

        let visual = visual.unwrap_or_default();
        let plan = plan_for(visual.animated);
        let mut audio_max = plan.max_audio_secs as f64;
        let mut visual_duration = args.duration;
        if visual_duration <= 0.0 || visual_duration > MAX_VIDEO_SECONDS {
            visual_duration = MAX_VIDEO_SECONDS;
        }
        if args.duration > 0.0 && args.duration < audio_max {
            audio_max = args.duration;
        }

        ctx.react("⏳")?;

        let work_dir = std::env::temp_dir().join(format!(
            "sa_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&work_dir)?;

        let resultado = (|| -> Result<()> {
            let (ogg, seconds) = if !audio_data.is_empty() {
                (self.prepare_audio)(&work_dir, &audio_data, audio_seconds, audio_max, args.start)?
            } else {
                // Extrae el audio del visual de vídeo.
                let input = work_dir.join("in_visual.mp4");
                std::fs::write(&input, &visual.data)?;
                let out = work_dir.join("out_audio.ogg");
                (self.extract_ogg)(&input, &out, args.start, audio_max)?;
                let data = std::fs::read(&out)?;
                (data, audio_max.ceil() as u32)
            };

            let webp =
                self.build_webp(&visual, plan, &args, args.start, visual_duration, &work_dir)?;

            ctx.send_audio_sticker(
                &webp,
                &ogg,
                seconds,
                visual.animated,
                audio_ptt,
                wrap_134_enabled(std::env::var("SA_WRAP_134").ok().as_deref()),
            )?;
            self.state.clear_session(&chat, &user);
            Ok(())
        })();

        let _ = std::fs::remove_dir_all(&work_dir);
        match resultado {
            Ok(()) => ctx.react("✅"),
            Err(err) => Self::fail(ctx, &err),
        }
    }
}

impl SaAddon {
    fn build_webp(
        &self,
        visual: &SaVisual,
        plan: SaPlan,
        args: &SaArgs,
        start: f64,
        duration: f64,
        work_dir: &std::path::Path,
    ) -> Result<Vec<u8>> {
        let (budget, final_limit) = webp_budget(plan, 0, combined_budget_enabled(), exif_reserve())
            .map_err(CoreError::Message)?;
        self.build_webp_with_budget(
            visual,
            plan,
            args,
            start,
            duration,
            budget,
            final_limit,
            work_dir,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)] // espejo de saBuildWebPCore
    fn build_webp_with_budget(
        &self,
        visual: &SaVisual,
        plan: SaPlan,
        args: &SaArgs,
        start: f64,
        duration: f64,
        budget: usize,
        final_limit: usize,
        work_dir: &std::path::Path,
        info: Option<ProbeInfo>,
    ) -> Result<Vec<u8>> {
        let ext = mime_ext(&visual.mimetype);
        let input = work_dir.join(format!("in_visual.{ext}"));
        std::fs::write(&input, &visual.data)?;
        let info = match info {
            Some(info) => info,
            None if visual.is_video => (self.probe)(&input),
            None => ProbeInfo::default(),
        };

        let reserve = exif_reserve();

        if visual.is_sticker && !needs_visual_transform(args) && !args.reverse {
            if let Some((w, h)) = webp_dims(&visual.data) {
                if w == SIZE && h == SIZE && visual.data.len() <= budget {
                    let out = apply_exif(&visual.data);
                    if !out.is_empty() && out.len() <= final_limit {
                        return Ok(out);
                    }
                    if visual.data.len() <= final_limit {
                        return Ok(visual.data.clone());
                    }
                }
            }
        }

        let output = work_dir.join("out_visual.webp");
        let profile = calc_mode(&args.mode, duration, info.fps);
        let webp = if plan.animated {
            let (enc_start, enc_dur) = if visual.is_sticker {
                (0.0, MAX_VIDEO_SECONDS)
            } else {
                (start, duration)
            };
            encode_animated(AnimatedOptions {
                input_path: input.clone(),
                output_path: output.clone(),
                frames_dir: work_dir.join("frames"),
                work_dir: work_dir.to_path_buf(),
                filter: visual_filter(args.crop, &args.shape, args.stretch),
                mask_kind: mask_kind(&args.shape).to_string(),
                mask_before_pad: mask_before_pad(&args.shape, args.crop, args.stretch),
                fps: profile.fps,
                start: enc_start,
                duration: enc_dur,
                reverse: args.reverse,
                budget,
                start_q: profile.start_q,
                min_q: profile.min_q,
                max_q: profile.max_q,
                low_ratio: profile.low_ratio,
            })?
        } else {
            encode_static(
                &input,
                &output,
                &visual_filter(args.crop, &args.shape, args.stretch),
                mask_kind(&args.shape),
                mask_before_pad(&args.shape, args.crop, args.stretch),
                budget,
                work_dir,
            )?
        };
        if webp.len() > budget {
            return Err(CoreError::Message(format!(
                "el WebP ({} B) supera el presupuesto de {budget} B",
                webp.len()
            )));
        }
        let webp = if webp.len() + reserve <= final_limit {
            let out = apply_exif(&webp);
            if !out.is_empty() && out.len() <= final_limit {
                out
            } else {
                webp
            }
        } else {
            webp
        };
        if webp.len() > final_limit {
            return Err(CoreError::Message(format!(
                "el WebP con EXIF ({} B) supera el límite de {final_limit} B",
                webp.len()
            )));
        }
        Ok(webp)
    }

    fn write_visual(
        visual: &SaVisual,
        work_dir: &std::path::Path,
        input_path: &mut Option<std::path::PathBuf>,
    ) -> Result<()> {
        if input_path.is_some() {
            return Ok(());
        }
        if visual.data.len() > 100 * 1024 * 1024 {
            return Err(CoreError::Message(
                "el medio visual supera los 100 MB".into(),
            ));
        }
        let ext = mime_ext(&visual.mimetype);
        let path = work_dir.join(format!("in_visual.{ext}"));
        std::fs::write(&path, &visual.data)?;
        *input_path = Some(path);
        Ok(())
    }

    /// Pipeline completo: audio normalizado + WebP con presupuesto único.
    #[allow(clippy::too_many_arguments)] // espejo de saBuildFromVisual
    pub fn build_from_visual(
        &self,
        visual: Option<&SaVisual>,
        audio: &[u8],
        audio_seconds: f64,
        audio_from_video: bool,
        plan: SaPlan,
        args: &SaArgs,
        start: f64,
        duration: f64,
        audio_max: f64,
        work_dir: &std::path::Path,
    ) -> Result<(Vec<u8>, Vec<u8>, u32)> {
        let mut input_path: Option<std::path::PathBuf> = None;

        let mut probe = ProbeInfo::default();
        if let Some(visual) = visual {
            if !visual.is_sticker && (visual.is_video || visual.animated) {
                Self::write_visual(visual, work_dir, &mut input_path)?;
                if let Some(path) = &input_path {
                    probe = (self.probe)(path);
                }
            }
        }

        let (ogg, seconds) = if !audio.is_empty() {
            (self.prepare_audio)(work_dir, audio, audio_seconds, audio_max, start)?
        } else if audio_from_video {
            let Some(visual) = visual else {
                return Err(CoreError::Message(
                    "falta el vídeo de origen del audio".into(),
                ));
            };
            if !visual.is_video {
                return Err(CoreError::Message(
                    "falta el vídeo de origen del audio".into(),
                ));
            }
            Self::write_visual(visual, work_dir, &mut input_path)?;
            let input = input_path.clone().expect("visual escrita");
            let out = work_dir.join("out_audio.ogg");
            (self.extract_ogg)(&input, &out, start, audio_max)?;
            let data = std::fs::read(&out)?;
            let mut segundos = audio_max.ceil() as u32;
            if segundos == 0 {
                segundos = 1;
            }
            (data, segundos)
        } else {
            return Err(CoreError::Message("falta el audio".into()));
        };

        let (budget, final_limit) =
            webp_budget(plan, ogg.len(), combined_budget_enabled(), exif_reserve())
                .map_err(CoreError::Message)?;

        let Some(visual) = visual else {
            return Err(CoreError::Message("falta el medio visual".into()));
        };
        let reutiliza = can_reuse_sticker(visual, args, budget);
        if !reutiliza {
            Self::write_visual(visual, work_dir, &mut input_path)?;
        }
        let webp = self.build_webp_with_budget(
            visual,
            plan,
            args,
            start,
            duration,
            budget,
            final_limit,
            work_dir,
            Some(probe),
        )?;
        Ok((webp, ogg, seconds))
    }
}

#[cfg(test)]
mod addon_tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;

    fn ctx_con(c: &Arc<Capture>, quoted: Message) -> Context {
        let mut ctx = c.ctx("sa", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    text: Some("sa".into()),
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(quoted)),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn sa_commands() {
        assert_eq!(SaAddon::new().commands(), vec!["sa".to_string()]);
    }

    #[test]
    fn sa_sin_visual_ni_audio_usa_ayuda() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("sa", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: Message::text("sa"),
        }));
        SaAddon::new().handle(&ctx).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Stickers con audio"));
    }

    #[test]
    fn sa_audio_guardado_pide_visual() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_con(
            &c,
            Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            },
        );
        SaAddon::new()
            .with_download(|_, _| Ok(b"audio".to_vec()))
            .handle(&ctx)
            .unwrap();
        let texts = c.texts();
        assert!(texts[0].contains("Audio guardado"), "texts={texts:?}");
    }

    #[test]
    fn sa_visual_guardado_pide_audio() {
        let c = Arc::new(Capture::default());
        let ctx = ctx_con(
            &c,
            Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            },
        );
        SaAddon::new()
            .with_download(|_, _| Ok(b"img".to_vec()))
            .handle(&ctx)
            .unwrap();
        let texts = c.texts();
        assert!(texts[0].contains("Base visual guardada"), "texts={texts:?}");
    }
}

#[cfg(test)]
mod cobertura_tests {
    use super::*;

    #[test]
    fn sa_unwrap_y_clasifica() {
        // Contenedor de audio-sticker.
        let anidado = Message {
            audio: Some(MediaMessage::default()),
            ..Default::default()
        };
        let envuelto = Message {
            audio_sticker: Some(Box::new(anidado)),
            ..Default::default()
        };
        assert!(unwrap_message(&envuelto).audio.is_some());

        assert_eq!(
            classify(&Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            })
            .kind,
            Kind::Image
        );
        assert!(
            classify(&Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            })
            .animated
        );
        assert!(
            classify(&Message {
                audio: Some(MediaMessage {
                    is_ptt: true,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .ptt
        );
        let sticker = classify(&Message {
            sticker: Some(MediaMessage {
                is_animated: true,
                nested_audio: Some(Box::new(MediaMessage::default())),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert!(sticker.animated);
        assert!(sticker.nested_audio.is_some());
        assert_eq!(classify(&Message::default()).kind, Kind::None);

        assert!(is_visual(Kind::Image));
        assert!(is_visual(Kind::Video));
        assert!(is_visual(Kind::Sticker));
        assert!(!is_visual(Kind::Audio));
        assert!(!is_visual(Kind::None));
    }

    #[test]
    fn sa_webp_dims_variantes() {
        let base = |chunk: &[u8; 4]| -> Vec<u8> {
            let mut d = vec![0u8; 40];
            d[0..4].copy_from_slice(b"RIFF");
            d[8..12].copy_from_slice(b"WEBP");
            d[12..16].copy_from_slice(chunk);
            d
        };

        // VP8X: ancho y alto en 24 bits little endian + 1.
        let mut d = base(b"VP8X");
        d[24] = 0x01;
        d[27] = 0x02;
        assert_eq!(webp_dims(&d), Some((2, 3)));

        // VP8 válido.
        let mut d = base(b"VP8 ");
        d[23] = 0x9d;
        d[24] = 0x01;
        d[25] = 0x2a;
        d[26] = 0x40;
        d[28] = 0x20;
        assert_eq!(webp_dims(&d), Some((64, 32)));

        // VP8 con firma inválida.
        let d = base(b"VP8 ");
        assert_eq!(webp_dims(&d), None);

        // VP8L válido e inválido.
        let mut d = base(b"VP8L");
        d[20] = 0x2f;
        d[21] = 0x00;
        d[22] = 0x40; // ancho 1? bits bajos
        assert!(webp_dims(&d).is_some());
        let d = base(b"VP8L");
        assert_eq!(webp_dims(&d), None);

        // Chunk desconocido y datos cortos.
        assert_eq!(webp_dims(&base(b"XXXX")), None);
        assert_eq!(webp_dims(b"RIFF"), None);
    }

    #[test]
    fn sa_mime_ext_tabla() {
        for (mime, want) in [
            ("image/webp", "webp"),
            ("image/gif", "gif"),
            ("image/png", "png"),
            ("image/jpeg", "jpg"),
            ("image/jpg", "jpg"),
            ("video/mp4", "mp4"),
            ("audio/ogg; codecs=opus", "ogg"),
            ("audio/mpeg", "mp3"),
            ("audio/wav", "wav"),
            ("application/pdf", "bin"),
        ] {
            assert_eq!(mime_ext(mime), want, "mime={mime}");
        }
    }

    #[test]
    fn sa_encode_static_con_ejecutor() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.png");
        std::fs::write(&input, b"png").unwrap();
        let output = dir.path().join("out.webp");
        let trabajo = dir.path().join("work");
        std::fs::create_dir_all(&trabajo).unwrap();

        // Ejecutor que escribe la salida pedida (último argumento).
        let run: FfmpegRun = Arc::new(|args: &[String]| {
            let p = std::path::Path::new(args.last().unwrap());
            std::fs::write(p, b"webp").map_err(|e| CoreError::Message(e.to_string()))
        });

        // Sin máscara.
        let data = encode_static_with(
            &input,
            &output,
            "scale=512:512",
            "",
            false,
            100,
            &trabajo,
            run.clone(),
        )
        .unwrap();
        assert_eq!(data, b"webp");

        // Con máscara: antes del pad y después.
        for antes in [true, false] {
            let data = encode_static_with(
                &input,
                &output,
                "scale=512:512",
                "border",
                antes,
                100,
                &trabajo,
                run.clone(),
            )
            .unwrap();
            assert_eq!(data, b"webp");
        }
    }

    #[test]
    fn sa_quality_search_estimate() {
        let search = QualitySearch {
            output_path: std::path::PathBuf::new(),
            budget: 100,
            start: 80,
            min: 10,
            max: 100,
            low_ratio: 0.0,
            encode: Arc::new(|_| Ok(())),
        };
        // Menos de dos muestras: usa la calidad inicial.
        assert_eq!(search.estimate_quality(&[]), 80);
        assert_eq!(search.estimate_quality(&[(50, 10)]), 80);
        // Misma calidad o tamaño cero: la última calidad.
        assert_eq!(search.estimate_quality(&[(50, 10), (50, 20)]), 50);
        assert_eq!(search.estimate_quality(&[(50, 0), (60, 20)]), 60);
        // Tamaños iguales: no se puede interpolar.
        assert_eq!(search.estimate_quality(&[(50, 10), (60, 10)]), 60);
    }

    #[test]
    fn sa_quality_search_ramas() {
        let dir = tempfile::tempdir().unwrap();

        // start == min fuerza el ajuste de q2; low_ratio 0 usa el 0,85.
        let out = dir.path().join("a.webp");
        let ruta = out.clone();
        let search = QualitySearch {
            output_path: out.clone(),
            budget: 50,
            start: 10,
            min: 10,
            max: 100,
            low_ratio: 0.0,
            encode: Arc::new(move |q| {
                std::fs::write(&ruta, vec![0u8; q.max(1) as usize])
                    .map_err(|e| CoreError::Message(e.to_string()))
            }),
        };
        assert!(!search.run().unwrap().is_empty());

        // Nunca cabe en el presupuesto: agota la búsqueda y falla.
        let out = dir.path().join("b.webp");
        let ruta = out.clone();
        let search = QualitySearch {
            output_path: out,
            budget: 10,
            start: 80,
            min: 10,
            max: 100,
            low_ratio: 0.5,
            encode: Arc::new(move |_| {
                std::fs::write(&ruta, vec![0u8; 1000])
                    .map_err(|e| CoreError::Message(e.to_string()))
            }),
        };
        assert!(search.run().is_err());
    }

    #[test]
    fn sa_prepare_audio_bordes() {
        let dir = tempfile::tempdir().unwrap();
        let base = |data: &[u8], source: f64, max: f64, start: f64| {
            prepare_audio_in_dir(
                dir.path(),
                data,
                source,
                max,
                start,
                &|_| ProbeInfo::default(),
                &|_, _, _, _| Ok(()),
            )
        };
        // Sin datos.
        assert!(base(b"", 1.0, 10.0, 0.0).is_err());
        // Supera los 30 MB.
        let grande = vec![0u8; 30 * 1024 * 1024 + 1];
        assert!(base(&grande, 1.0, 10.0, 0.0).is_err());

        let visto = Arc::new(std::sync::Mutex::new(Vec::<(f64, f64)>::new()));
        let registro = visto.clone();
        let extract = move |_: &std::path::Path, out: &std::path::Path, start: f64, dur: f64| {
            registro.lock().unwrap().push((start, dur));
            std::fs::write(out, b"ogg").map_err(CoreError::from)
        };
        let probe = |_: &std::path::Path| ProbeInfo {
            duration: 30.0,
            ..Default::default()
        };

        // Inicio negativo → 0.
        let (_, seconds) =
            prepare_audio_in_dir(dir.path(), b"OggS x", 0.0, 10.0, -5.0, &probe, &extract).unwrap();
        assert_eq!(seconds, 10);
        assert_eq!(visto.lock().unwrap()[0], (0.0, 10.0));

        // Inicio posterior a la fuente → 0.
        let _ =
            prepare_audio_in_dir(dir.path(), b"OggS x", 0.0, 10.0, 50.0, &probe, &extract).unwrap();
        assert_eq!(visto.lock().unwrap()[1].0, 0.0);

        // Resto menor que la duración pedida.
        let (_, seconds) =
            prepare_audio_in_dir(dir.path(), b"OggS x", 5.0, 10.0, 4.0, &probe, &extract).unwrap();
        assert_eq!(visto.lock().unwrap()[2], (4.0, 1.0));
        assert_eq!(seconds, 1);

        // Tope 0: se garantiza al menos un segundo.
        let (_, seconds) = base(b"OggS x", 0.0, 0.0, 0.0).unwrap();
        assert_eq!(seconds, 1);
    }

    fn png_de(ancho: u32, alto: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(ancho, alto, image::Rgba([180, 20, 20, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn ctx_cita_media(c: &Arc<crate::testutil::Capture>, media: Message) -> Context {
        use whatsbot_core::message::{
            ContextInfo, ExtendedTextMessage, MessageInfo, ReceivedMessage,
        };
        let mut ctx = c.ctx("sa", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("sa".into()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(media)),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn sa_pipeline_real_imagen() {
        let c = Arc::new(crate::testutil::Capture::default());
        let mut ctx = ctx_cita_media(
            &c,
            Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            },
        );
        ctx.download_hook = Some(Arc::new(|_| Ok(png_de(64, 64))));
        SaAddon::new().handle(&ctx).unwrap();
        assert!(
            c.texts().iter().any(|t| t.contains("Base visual guardada")),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn sa_pipeline_real_video() {
        use std::sync::Mutex;

        // Vídeo de 1 s con pista de audio.
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "1",
                "-shortest",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success());
        let datos = std::fs::read(&video).unwrap();

        let c = Arc::new(crate::testutil::Capture::default());
        let mut ctx = ctx_cita_media(
            &c,
            Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            },
        );
        ctx.download_hook = Some(Arc::new(move |_| Ok(datos.clone())));
        let visto = Arc::new(Mutex::new(0usize));
        let registro = visto.clone();
        ctx.audio_sticker_hook = Some(Arc::new(
            move |webp: &[u8], ogg: &[u8], _s: u32, _a: bool, _p: bool, _w: bool| {
                assert!(webp.starts_with(b"RIFF"));
                assert!(ogg.starts_with(b"OggS"));
                *registro.lock().unwrap() += 1;
                Ok(())
            },
        ));
        SaAddon::new().handle(&ctx).unwrap();
        assert_eq!(*visto.lock().unwrap(), 1, "{:?}", c.texts());
    }

    #[test]
    fn sa_pipeline_real_audio_citado() {
        use std::sync::Mutex;

        let dir = tempfile::tempdir().unwrap();
        let ogg = dir.path().join("voz.ogg");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:a",
                "libopus",
            ])
            .arg(&ogg)
            .status()
            .unwrap();
        assert!(status.success());
        let datos = std::fs::read(&ogg).unwrap();

        let c = Arc::new(crate::testutil::Capture::default());
        // 1) Audio: se guarda en la sesión.
        let mut ctx = ctx_cita_media(
            &c,
            Message {
                audio: Some(MediaMessage {
                    seconds: 1,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        ctx.download_hook = Some(Arc::new(move |_| Ok(datos.clone())));
        let addon = SaAddon::new();
        addon.handle(&ctx).unwrap();
        assert!(
            c.texts().iter().any(|t| t.contains("Audio guardado")),
            "{:?}",
            c.texts()
        );

        // 2) Imagen: completa el sticker con audio real.
        let enviados = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let registro = enviados.clone();
        let mut ctx = ctx_cita_media(
            &c,
            Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            },
        );
        ctx.download_hook = Some(Arc::new(|_| Ok(png_de(64, 64))));
        ctx.audio_sticker_hook = Some(Arc::new(
            move |webp: &[u8], ogg: &[u8], _s: u32, _a: bool, _p: bool, _w: bool| {
                assert!(webp.starts_with(b"RIFF"));
                assert!(ogg.starts_with(b"OggS"));
                registro.lock().unwrap().push(webp.to_vec());
                Ok(())
            },
        ));
        addon.handle(&ctx).unwrap();
        assert_eq!(enviados.lock().unwrap().len(), 1, "{:?}", c.texts());
    }

    #[test]
    fn sa_encode_static_real() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.png");
        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 10, 10, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&input, &png).unwrap();
        let output = dir.path().join("out.webp");
        let data = encode_static_with(
            &input,
            &output,
            &visual_filter(true, "none", false),
            "",
            false,
            STATIC_LIMIT,
            dir.path(),
            Arc::new(ffmpeg_run),
        )
        .unwrap();
        assert!(data.starts_with(b"RIFF"), "len={}", data.len());
    }

    #[test]
    fn sa_sniff_y_ffmpeg() {
        assert_eq!(sniff_audio_mime(b"OggS...."), "audio/ogg");
        assert_eq!(sniff_audio_mime(b"ID3...."), "audio/mpeg");
        assert_eq!(sniff_audio_mime(&[0xFF, 0xE0]), "audio/mpeg");
        assert_eq!(sniff_audio_mime(b"xxxxftyp...."), "audio/mp4");
        assert_eq!(sniff_audio_mime(b"RIFF...."), "audio/wav");
        assert_eq!(sniff_audio_mime(b"zz"), "audio/ogg");

        // Tipo de máscara desconocido: se genera un PNG 512x512 opaco.
        let data = mask_png("otro").unwrap();
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (512, 512));

        // ffmpeg real con entrada inexistente: error controlado.
        assert!(
            ffmpeg_run(&[
                "-i".into(),
                "/no/existe-xyz".into(),
                "-f".into(),
                "null".into(),
                "-".into()
            ])
            .is_err()
        );
    }

    #[test]
    fn sa_parse_args_y_reloj() {
        let args = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };

        // Número negativo: no se acumula como tiempo.
        let a = parse_args(&args(&["-5"]));
        assert_eq!(a.start, 0.0);
        // Reloj negativo o malformado.
        assert_eq!(parse_clock("-1:30"), None);
        assert_eq!(parse_clock(":"), None);
        assert_eq!(parse_clock("1::2"), None);
        assert_eq!(parse_clock("a:b"), None);
        // Reloj válido.
        assert_eq!(parse_clock("2:30"), Some(150.0));
        assert_eq!(parse_clock("1:02:03"), Some(3723.0));
        // Esférico fuerza recorte.
        assert!(parse_args(&args(&["spherical"])).crop);
        // Planes, duración y rango de calidad.
        assert!(plan_for(true).animated);
        assert_eq!(plan_for(false).size_limit, STATIC_LIMIT);
        assert_eq!(clamp_duration(0.0, 5.0), 5.0);
        assert_eq!(clamp_duration(9.0, 5.0), 5.0);
        assert_eq!(clamp_duration(2.0, 5.0), 2.0);
        assert_eq!(quality_range(true), (20, 100));
        assert_eq!(quality_range(false), (10, 100));
    }

    #[test]
    fn sa_webp_chunks_roundtrip() {
        // WebP inválido y chunk truncado.
        assert!(parse_webp_chunks(b"no").is_err());
        let mut roto = b"RIFF\x00\x00\x00\x00WEBPVP8X".to_vec();
        roto.extend_from_slice(&[100, 0, 0, 0]);
        assert!(parse_webp_chunks(&roto).is_err());

        // Ida y vuelta con tamaño par e impar (relleno).
        let chunks = vec![
            WebpChunk {
                id: *b"VP8X",
                data: vec![0u8; 10],
            },
            WebpChunk {
                id: *b"ICCP",
                data: vec![1, 2, 3],
            },
            WebpChunk {
                id: *b"ANIM",
                data: vec![4, 5],
            },
        ];
        let webp = build_webp(&chunks);
        assert_eq!(parse_webp_chunks(&webp).unwrap(), chunks);
        assert_eq!(chunk_index(&chunks, b"ICCP"), 1);
        assert_eq!(chunk_index(&chunks, b"XMP "), -1);
        assert!(has_chunk(&chunks, b"ANIM"));
        assert!(!has_chunk(&chunks, b"XMP "));
    }

    #[test]
    fn sa_inject_exif_variantes() {
        // EXIF vacío: devuelve el mismo WebP.
        let webp = build_webp(&[WebpChunk {
            id: *b"VP8 ",
            data: vec![0u8; 20],
        }]);
        assert_eq!(inject_exif(&webp, &[]).unwrap(), webp);

        // Con VP8X existente y EXIF previo: se reemplaza.
        let webp = build_webp(&[
            WebpChunk {
                id: *b"VP8X",
                data: vec![0u8; 10],
            },
            WebpChunk {
                id: *b"EXIF",
                data: vec![9, 9],
            },
            WebpChunk {
                id: *b"ANIM",
                data: vec![1],
            },
        ]);
        let out = inject_exif(&webp, b"exif-nuevo").unwrap();
        let chunks = parse_webp_chunks(&out).unwrap();
        assert_eq!(chunks.iter().filter(|c| &c.id == b"EXIF").count(), 1);
        assert_eq!(chunks.last().unwrap().data, b"exif-nuevo");

        // Sin VP8X: se crea delante marcando ANIM/ALPH/ICCP/XMP/EXIF.
        let mut vp8 = vec![0u8; 20];
        vp8[3] = 0x9d;
        vp8[4] = 0x01;
        vp8[5] = 0x2a;
        vp8[6] = 0x40;
        vp8[8] = 0x20;
        let webp = build_webp(&[
            WebpChunk {
                id: *b"VP8 ",
                data: vp8,
            },
            WebpChunk {
                id: *b"ANIM",
                data: vec![1],
            },
            WebpChunk {
                id: *b"ALPH",
                data: vec![1],
            },
            WebpChunk {
                id: *b"ICCP",
                data: vec![1],
            },
            WebpChunk {
                id: *b"XMP ",
                data: vec![1],
            },
            WebpChunk {
                id: *b"EXIF",
                data: vec![9],
            },
        ]);
        let out = inject_exif(&webp, b"nuevo").unwrap();
        let chunks = parse_webp_chunks(&out).unwrap();
        assert_eq!(chunks[0].id, *b"VP8X");
        let flags = chunks[0].data[0];
        for bit in [0x02, 0x10, 0x20, 0x04, 0x08] {
            assert_eq!(flags & bit, bit, "bit {bit:#x} en {flags:#x}");
        }
        assert_eq!(chunks.iter().filter(|c| &c.id == b"EXIF").count(), 1);
    }

    #[test]
    fn sa_webp_budget_ramas() {
        let plan = || SaPlan {
            animated: true,
            size_limit: 1_000_000,
            max_audio_secs: 10,
        };
        // Modo combinado: descuenta el audio del límite final.
        let (budget, final_limit) = webp_budget(plan(), 200_000, true, 1000).unwrap();
        assert_eq!(final_limit, 800_000);
        assert_eq!(budget, 800_000 - 1000 - 30_000);
        // Sin combinar: límite completo.
        let (_, final_limit) = webp_budget(plan(), 200_000, false, 1000).unwrap();
        assert_eq!(final_limit, 1_000_000);
        // Reserva mayor que el presupuesto.
        assert!(webp_budget(plan(), 0, false, 1_000_000).is_err());
        // El audio deja menos de un cuarto del límite.
        assert!(webp_budget(plan(), 900_000, true, 0).is_err());
    }

    #[test]
    fn sa_pack_names() {
        let vacio = |_: &str| None;
        assert_eq!(pack_name_from(&vacio), DEFAULT_PACK_NAME);
        assert_eq!(pack_publisher_from(&vacio), DEFAULT_PACK_PUBLISHER);
        assert_eq!(
            pack_name_from(&|k| (k == "SA_PACK_NAME").then(|| "A".to_string())),
            "A"
        );
        assert_eq!(
            pack_name_from(&|k| (k == "STICKER_PACK_NAME").then(|| "B".to_string())),
            "B"
        );
        assert_eq!(
            pack_publisher_from(&|k| (k == "SA_PACK_PUBLISHER").then(|| "P".to_string())),
            "P"
        );
        assert_eq!(
            pack_publisher_from(&|k| (k == "STICKER_PACK_PUBLISHER").then(|| "Q".to_string())),
            "Q"
        );
        // Con el entorno real no debe romperse.
        let _ = pack_name();
        let _ = pack_publisher();
        assert!(!exif_blob("pack", "pub").is_empty());
    }

    fn opciones_animadas(dir: &std::path::Path) -> AnimatedOptions {
        AnimatedOptions {
            input_path: dir.join("in.mp4"),
            output_path: dir.join("out.webp"),
            frames_dir: dir.join("frames"),
            work_dir: dir.to_path_buf(),
            filter: "scale=512:512".into(),
            // Ceros: se sustituyen por los valores por defecto.
            fps: 0,
            duration: 0.0,
            start_q: 0,
            max_q: 0,
            low_ratio: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn sa_encode_animated_con_ejecutor() {
        let dir = tempfile::tempdir().unwrap();
        // Ejecutor que crea la ruta pedida (último argumento).
        let ok: FfmpegRun = Arc::new(|args: &[String]| {
            let p = std::path::Path::new(args.last().unwrap());
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(p, b"webp");
            Ok(())
        });

        // Rama normal con máscara.
        let mut o = opciones_animadas(dir.path());
        o.mask_kind = "border".into();
        assert_eq!(encode_animated_with(o, ok.clone()).unwrap(), b"webp");

        // Sin máscara.
        let o = opciones_animadas(dir.path());
        assert_eq!(encode_animated_with(o, ok.clone()).unwrap(), b"webp");

        // Con inicio y entrada WebP: añade -ss y el códec animado.
        let mut o = opciones_animadas(dir.path());
        o.input_path = dir.path().join("in.webp");
        o.start = 1.5;
        assert_eq!(encode_animated_with(o, ok.clone()).unwrap(), b"webp");

        // Rama inversa: extrae frames, los renombra y codifica.
        let mut o = opciones_animadas(dir.path());
        o.reverse = true;
        assert_eq!(encode_animated_with(o, ok.clone()).unwrap(), b"webp");

        // Nunca cabe en el presupuesto: baja fps hasta el mínimo y falla.
        let grande: FfmpegRun = Arc::new(|args: &[String]| {
            let p = std::path::Path::new(args.last().unwrap());
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(p, vec![0u8; 1000]);
            Ok(())
        });
        let mut o = opciones_animadas(dir.path());
        o.budget = 1;
        o.min_q = 30;
        let err = encode_animated_with(o, grande).unwrap_err().to_string();
        assert!(err.contains("no se pudo ajustar"), "{err}");
    }
}
