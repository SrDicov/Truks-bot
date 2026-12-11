//! Transcripción con el ASR de DeepSeek: audio en OGG/Opus por trozos.

use std::sync::Arc;

use reqwest::blocking::Client;
use whatsbot_core::{CoreError, Result};

/// Endpoint del ASR de DeepSeek.
pub const DEEPSEEK_ASR_URL: &str = "https://api.deepseek.com/v1/tools/asr";

/// Límite de duración por petición del ASR de DeepSeek (segundos).
pub const ASR_MAX_SECS: u32 = 115;

/// Prepara el audio en trozos aceptables por el ASR.
pub type PrepareFn = Arc<dyn Fn(&[u8]) -> Result<Vec<Vec<u8>>> + Send + Sync>;

/// Convierte a OGG/Opus mono y parte en trozos de `ASR_MAX_SECS` segundos.
pub fn prepare_audio_chunks(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    if data.is_empty() {
        return Err(CoreError::Message("audio vacío".into()));
    }
    let dir = std::env::temp_dir().join(format!(
        "trans_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir)?;
    let ext = crate::sa::mime_ext(crate::sa::sniff_audio_mime(data));
    let input = dir.join(format!("in.{ext}"));
    let resultado = (|| -> Result<Vec<Vec<u8>>> {
        std::fs::write(&input, data)?;
        let patron = dir.join("chunk_%03d.ogg");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-i",
                &input.to_string_lossy(),
                "-vn",
                "-ac",
                "1",
                "-ar",
                "16000",
                "-c:a",
                "libopus",
                "-b:a",
                "32k",
                "-f",
                "segment",
                "-segment_time",
                &ASR_MAX_SECS.to_string(),
                "-reset_timestamps",
                "1",
                &patron.to_string_lossy(),
            ])
            .status()
            .map_err(|err| CoreError::Message(format!("ffmpeg: {err}")))?;
        if !status.success() {
            return Err(CoreError::Message(format!("ffmpeg: {status}")));
        }
        let mut rutas: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().starts_with("chunk_"))
                    .unwrap_or(false)
            })
            .collect();
        rutas.sort();
        let mut trozos = Vec::with_capacity(rutas.len());
        for ruta in rutas {
            trozos.push(std::fs::read(ruta)?);
        }
        Ok(trozos)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    resultado
}

/// Transcribe un trozo de audio con el ASR de DeepSeek.
pub fn transcribir_trozo(http: &Client, url: &str, key: &str, data: &[u8]) -> Result<String> {
    let part = reqwest::blocking::multipart::Part::bytes(data.to_vec())
        .file_name("audio.ogg")
        .mime_str("application/octet-stream")
        .map_err(|err| CoreError::Message(err.to_string()))?;
    let form = reqwest::blocking::multipart::Form::new().part("file", part);

    let response = http
        .post(url)
        .header("Authorization", format!("Bearer {}", key))
        .multipart(form)
        .send()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    let status = response.status();
    let body = response
        .bytes()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    if !status.is_success() {
        return Err(CoreError::Message(format!(
            "Error en DeepSeek ASR: {}: {}",
            status.canonical_reason().unwrap_or(""),
            String::from_utf8_lossy(&body).trim()
        )));
    }

    #[derive(serde::Deserialize)]
    struct Parsed {
        #[serde(default)]
        text: String,
    }
    let parsed: Parsed =
        serde_json::from_slice(&body).map_err(|err| CoreError::Message(err.to_string()))?;
    if parsed.text.trim().is_empty() {
        return Err(CoreError::Message("DeepSeek ASR no devolvió texto.".into()));
    }
    Ok(parsed.text.trim().to_string())
}

/// Prepara el audio y une la transcripción de todos los trozos.
pub fn transcribir(
    http: &Client,
    url: &str,
    key: &str,
    prepare: &PrepareFn,
    data: &[u8],
) -> Result<String> {
    let trozos = prepare(data)?;
    if trozos.is_empty() {
        return Err(CoreError::Message("audio vacío tras prepararlo".into()));
    }
    let mut partes: Vec<String> = Vec::with_capacity(trozos.len());
    for trozo in trozos {
        partes.push(transcribir_trozo(http, url, key, &trozo)?);
    }
    Ok(partes.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_audio_chunks_real() {
        // Audio vacío: error sin tocar ffmpeg.
        assert!(prepare_audio_chunks(&[]).is_err());

        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("in.wav");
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
            ])
            .arg(&wav)
            .status()
            .unwrap();
        assert!(status.success());
        let trozos = prepare_audio_chunks(&std::fs::read(&wav).unwrap()).unwrap();
        assert_eq!(trozos.len(), 1);
        assert!(trozos[0].starts_with(b"OggS"));
    }
}
