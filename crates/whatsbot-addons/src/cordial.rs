//! `.cordial` / `.cord`: convierte un audio con insultos en una versión cordial.
//! Transcribe con whisper.cpp local si hay modelo; Groq queda como respaldo.
//! Réplica de `addons/cordial.go`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;
use whatsbot_core::{Addon, Context, CoreError, Result};

use crate::llm::{Llm, LlmRequest};
use crate::shared::query_escape;

const SYSTEM_PROMPT: &str = r#"Eres un filtro de cordialidad estricto. Recibirás una transcripción. Identifica insultos, palabras malsonantes o frases agresivas.
Genera reemplazos extremadamente amables solo para esas palabras, educados o poéticos para esas frases, invirtiendo la agresividad a bondad. .inetanta covervar un +50% del las palabras originales sn editarlas
Responde ÚNICAMENTE con un JSON con la siguiente estructura, sin markdown, sin texto adicional:
{
  "replacements": [
    {"original": "puto hocico", "replacement": "hermosa boquita"},
    {"original": "te rompo la cara", "replacement": "te doy una caricia"}
  ]
}"#;

/// Palabra con timestamps de Whisper.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Word {
    /// Palabra.
    #[serde(default)]
    pub word: String,
    /// Inicio (s).
    #[serde(default)]
    pub start: f64,
    /// Fin (s).
    #[serde(default)]
    pub end: f64,
}

/// Parche de audio a insertar.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    /// Inicio (s).
    pub start: f64,
    /// Fin (s).
    pub end: f64,
    /// Texto cordial.
    pub text: String,
    /// Duración original del tramo.
    pub duration: f64,
}

/// Reemplazo pedido por el LLM.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Replacement {
    /// Texto original.
    #[serde(default)]
    pub original: String,
    /// Texto cordial.
    #[serde(default)]
    pub replacement: String,
}

#[derive(Debug, Default, Deserialize)]
struct Analysis {
    #[serde(default)]
    replacements: Vec<Replacement>,
}

type DownloadFn = Arc<dyn Fn(&Context) -> Result<Vec<u8>> + Send + Sync>;
type ConvertFn = Arc<dyn Fn(&Path, &Path) -> Result<()> + Send + Sync>;
type FetchTtsFn = Arc<dyn Fn(&str) -> Result<Vec<u8>> + Send + Sync>;
type BuildFn = Arc<dyn Fn(&Path, &[PathBuf], &[Patch], &Path) -> Result<()> + Send + Sync>;
type ProbeFn = Arc<dyn Fn(&Path) -> Result<f64> + Send + Sync>;

/// Pasos externos del pipeline (inyectables en tests).
pub struct Pipeline {
    /// Descarga el audio citado.
    pub download: DownloadFn,
    /// Convierte el audio crudo a MP3.
    pub convert: ConvertFn,
    /// Obtiene el TTS de un texto.
    pub fetch_tts: FetchTtsFn,
    /// Mezcla el audio original con los TTS.
    pub build: BuildFn,
    /// Duración de un archivo.
    pub probe: ProbeFn,
}

impl Pipeline {
    /// Pipeline real con ffmpeg/ffprobe y Google TTS.
    pub fn real(http: Client) -> Self {
        Self {
            download: Arc::new(|ctx| ctx.download_quoted()),
            convert: Arc::new(convert_mp3),
            fetch_tts: Arc::new(move |target: &str| {
                let response = http
                    .get(target)
                    .send()
                    .map_err(|err| CoreError::Message(err.to_string()))?;
                response
                    .bytes()
                    .map(|b| b.to_vec())
                    .map_err(|err| CoreError::Message(err.to_string()))
            }),
            build: Arc::new(build_audio),
            probe: Arc::new(probe_duration),
        }
    }
}

/// Addon de cordialidad de audio.
pub struct Cordial {
    http: Client,
    groq_url: String,
    deepseek_url: String,
    tts_endpoint: String,
    groq_key: String,
    llm: Llm,
    pipeline: Pipeline,
    whisper_model: Option<PathBuf>,
}

/// Modelo local de whisper.cpp (variable `WHISPER_MODEL` o ruta por defecto).
fn modelo_whisper() -> Option<PathBuf> {
    if let Ok(ruta) = std::env::var("WHISPER_MODEL") {
        let ruta = PathBuf::from(ruta);
        if ruta.is_file() {
            return Some(ruta);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let ruta = PathBuf::from(home).join(".local/share/whatsbot/models/ggml-base.bin");
    ruta.is_file().then_some(ruta)
}

/// Parsea la salida JSON de whisper.cpp (segmentos por palabra).
fn parse_whisper_json(raw: &[u8]) -> Result<(String, Vec<Word>)> {
    #[derive(serde::Deserialize, Default)]
    struct Offsets {
        #[serde(default)]
        from: f64,
        #[serde(default)]
        to: f64,
    }
    #[derive(serde::Deserialize)]
    struct Segmento {
        #[serde(default)]
        offsets: Option<Offsets>,
        #[serde(default)]
        text: String,
    }
    #[derive(serde::Deserialize)]
    struct Salida {
        #[serde(default)]
        transcription: Vec<Segmento>,
    }
    let salida: Salida =
        serde_json::from_slice(raw).map_err(|err| CoreError::Message(err.to_string()))?;
    let mut palabras = Vec::new();
    let mut texto = String::new();
    for segmento in salida.transcription {
        let limpio = segmento.text.trim();
        if limpio.is_empty() {
            continue;
        }
        let offsets = segmento.offsets.unwrap_or_default();
        if !texto.is_empty() {
            texto.push(' ');
        }
        texto.push_str(limpio);
        palabras.push(Word {
            word: limpio.to_string(),
            start: offsets.from / 1000.0,
            end: offsets.to / 1000.0,
        });
    }
    if palabras.is_empty() {
        return Err(CoreError::Message("whisper no devolvió texto".into()));
    }
    Ok((texto, palabras))
}

/// Transcribe localmente con whisper.cpp y devuelve texto y palabras con tiempos.
fn transcribir_whisper(modelo: &Path, audio: &[u8]) -> Result<(String, Vec<Word>)> {
    let dir = std::env::temp_dir().join(format!(
        "cordial_wh_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(CoreError::from)?;
    let resultado = (|| -> Result<(String, Vec<Word>)> {
        let ext = crate::sa::mime_ext(crate::sa::sniff_audio_mime(audio));
        let entrada = dir.join(format!("in.{ext}"));
        std::fs::write(&entrada, audio)?;
        let wav = dir.join("in.wav");
        // whisper.cpp necesita WAV PCM 16 kHz mono.
        let args_ffmpeg: Vec<String> = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-i",
            &entrada.to_string_lossy(),
            "-ar",
            "16000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            &wav.to_string_lossy(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let salida_ffmpeg =
            crate::sa::run_timeout("ffmpeg", &args_ffmpeg, std::time::Duration::from_secs(60))
                .map_err(|err| CoreError::Message(format!("ffmpeg: {err}")))?;
        if !salida_ffmpeg.status.success() {
            return Err(CoreError::Message(format!(
                "ffmpeg: {}",
                salida_ffmpeg.status
            )));
        }
        let prefijo = dir.join("out");
        let args_whisper: Vec<String> = [
            "-m",
            &modelo.to_string_lossy(),
            "-f",
            &wav.to_string_lossy(),
            "-l",
            "es",
            "-oj",
            "-ml",
            "1",
            "-sow",
            "-wt",
            "0.01",
            "-np",
            "-of",
            &prefijo.to_string_lossy(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let estado = crate::sa::run_timeout(
            "whisper-cli",
            &args_whisper,
            std::time::Duration::from_secs(300),
        )
        .map_err(|err| CoreError::Message(format!("whisper-cli: {err}")))?;
        if !estado.status.success() {
            return Err(CoreError::Message(format!(
                "whisper-cli: {}",
                estado.status
            )));
        }
        let raw = std::fs::read(prefijo.with_extension("json"))?;
        parse_whisper_json(&raw)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    resultado
}

impl Cordial {
    /// Addon con servicios reales.
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .expect("cliente HTTP válido");
        Self {
            http: http.clone(),
            groq_url: "https://api.groq.com/openai/v1/audio/transcriptions".into(),
            deepseek_url: "https://api.deepseek.com/v1/chat/completions".into(),
            tts_endpoint: "https://translate.google.com/translate_tts".into(),
            groq_key: std::env::var("GROQ_API_KEY").unwrap_or_default(),
            llm: Llm::new(),
            pipeline: Pipeline::real(http),
            whisper_model: modelo_whisper(),
        }
    }

    /// Addon con URLs y pipeline inyectados (tests).
    pub fn with(
        http: Client,
        groq_url: impl Into<String>,
        deepseek_url: impl Into<String>,
        pipeline: Pipeline,
    ) -> Self {
        Self {
            http,
            groq_url: groq_url.into(),
            deepseek_url: deepseek_url.into(),
            tts_endpoint: "https://translate.google.com/translate_tts".into(),
            groq_key: String::new(),
            llm: Llm::new(),
            pipeline,
            // Los tests no usan whisper local salvo que se pida.
            whisper_model: None,
        }
    }

    /// Fuerza el modelo local de whisper.cpp (tests).
    pub fn with_whisper(mut self, modelo: Option<PathBuf>) -> Self {
        self.whisper_model = modelo;
        self
    }

    fn transcribir(&self, mp3: &[u8]) -> Result<(String, Vec<Word>)> {
        if let Some(modelo) = &self.whisper_model {
            match transcribir_whisper(modelo, mp3) {
                Ok(resultado) => return Ok(resultado),
                Err(err) => {
                    tracing::warn!(error = %err, "cordial: whisper local falló, se usa Groq");
                }
            }
        }
        let part = reqwest::blocking::multipart::Part::bytes(mp3.to_vec())
            .file_name("audio.mp3")
            .mime_str("application/octet-stream")
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let form = reqwest::blocking::multipart::Form::new()
            .part("file", part)
            .text("model", "whisper-large-v3")
            .text("response_format", "verbose_json")
            .text("timestamp_granularities[]", "word");

        let response = self
            .http
            .post(&self.groq_url)
            .header("Authorization", format!("Bearer {}", self.groq_key))
            .multipart(form)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let body = response
            .bytes()
            .map_err(|err| CoreError::Message(err.to_string()))?;

        #[derive(Deserialize)]
        struct Error {
            #[serde(default)]
            message: String,
        }
        #[derive(Deserialize)]
        struct Parsed {
            #[serde(default)]
            error: Option<Error>,
            #[serde(default)]
            text: String,
            #[serde(default)]
            words: Option<Vec<Word>>,
        }
        let parsed: Parsed =
            serde_json::from_slice(&body).map_err(|err| CoreError::Message(err.to_string()))?;
        if let Some(error) = parsed.error {
            return Err(CoreError::Message(format!(
                "Error de Groq: {}",
                error.message
            )));
        }
        let Some(words) = parsed.words else {
            return Err(CoreError::Message(
                "No se pudo transcribir el audio o no hay timestamps.".into(),
            ));
        };
        if parsed.text.is_empty() {
            return Err(CoreError::Message(
                "No se pudo transcribir el audio o no hay timestamps.".into(),
            ));
        }
        Ok((parsed.text, words))
    }

    fn analizar(&self, texto: &str) -> Result<Vec<Replacement>> {
        let content = self.llm.chat(&LlmRequest {
            messages: vec![
                json!({"role": "system", "content": SYSTEM_PROMPT}),
                json!({"role": "user", "content": texto}),
            ],
            temperature: Some(0.3),
            timeout: Some(Duration::from_secs(120)),
            http: Some(self.http.clone()),
            fallback_url: self.deepseek_url.clone(),
            fallback_model: crate::llm::FALLBACK_MODEL.into(),
            ..Default::default()
        })?;
        let content = content.replace("```json", "").replace("```", "");
        let content = content.trim();
        let analysis: Analysis =
            serde_json::from_str(content).map_err(|err| CoreError::Message(err.to_string()))?;
        Ok(analysis.replacements)
    }

    fn fail(&self, ctx: &Context, err: &CoreError) -> Result<()> {
        eprintln!("Error en addon /cordial: {err}");
        ctx.send_quoted(
            &whatsbot_core::Message::text(format!("❌ Hubo un error de procesamiento: {err}")),
            ctx.message.as_deref(),
        )?;
        ctx.react("❌")
    }

    fn process(&self, ctx: &Context) -> Result<()> {
        let dir = temp_dir();
        let _guard = TempGuard(dir.clone());
        let raw_path = dir.join("raw.ogg");
        let input_path = dir.join("input.mp3");
        let output_path = dir.join("output.ogg");

        ctx.react("👂")?;

        let buffer = match (self.pipeline.download)(ctx) {
            Ok(buffer) => buffer,
            Err(err) => return self.fail(ctx, &err),
        };
        if let Err(err) = std::fs::write(&raw_path, &buffer) {
            return self.fail(ctx, &CoreError::from(err));
        }
        if let Err(err) = (self.pipeline.convert)(&raw_path, &input_path) {
            return self.fail(ctx, &err);
        }
        let mp3 = match std::fs::read(&input_path) {
            Ok(mp3) => mp3,
            Err(err) => return self.fail(ctx, &CoreError::from(err)),
        };

        let (texto, words) = match self.transcribir(&mp3) {
            Ok(data) => data,
            Err(err) => return self.fail(ctx, &err),
        };

        ctx.react("🧠")?;

        let replacements = match self.analizar(&texto) {
            Ok(replacements) => replacements,
            Err(err) => return self.fail(ctx, &err),
        };

        if replacements.is_empty() {
            ctx.send_quoted(
                &whatsbot_core::Message::text(
                    "✨ Este audio ya es bastante cordial. No hay nada que parchear.",
                ),
                ctx.message.as_deref(),
            )?;
            return ctx.react("✅");
        }

        ctx.react("🛠️")?;

        let patches = map_patches(&words, &replacements);
        if patches.is_empty() {
            return self.fail(
                ctx,
                &CoreError::Message(
                    "DeepSeek encontró insultos pero no pude mapearlos al audio.".into(),
                ),
            );
        }

        let mut tts_paths: Vec<PathBuf> = Vec::with_capacity(patches.len());
        for (i, patch) in patches.iter().enumerate() {
            let tts_url = google_tts_url(&self.tts_endpoint, &patch.text);
            let tts = match (self.pipeline.fetch_tts)(&tts_url) {
                Ok(tts) => tts,
                Err(err) => return self.fail(ctx, &err),
            };
            let tts_path = dir.join(format!("tts_{i}.mp3"));
            if let Err(err) = std::fs::write(&tts_path, &tts) {
                return self.fail(ctx, &CoreError::from(err));
            }
            tts_paths.push(tts_path);
        }

        if let Err(err) = (self.pipeline.build)(&input_path, &tts_paths, &patches, &output_path) {
            return self.fail(ctx, &err);
        }

        let final_audio = match std::fs::read(&output_path) {
            Ok(audio) => audio,
            Err(err) => return self.fail(ctx, &CoreError::from(err)),
        };

        let seconds = match (self.pipeline.probe)(&output_path) {
            Ok(duration) if duration > 0.0 => duration.round() as u32,
            _ => 0,
        };

        if let Err(err) = ctx.send_audio(&final_audio, "audio/ogg; codecs=opus", true, seconds) {
            return self.fail(ctx, &err);
        }
        ctx.react("✨")
    }
}

impl Default for Cordial {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Cordial {
    fn commands(&self) -> Vec<String> {
        vec!["cordial".into(), "cord".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let seconds = ctx
            .quoted_message()
            .and_then(|m| m.audio.as_ref())
            .map(|a| a.seconds)
            .unwrap_or(0);
        let has_audio = ctx
            .quoted_message()
            .map(|m| m.audio.is_some())
            .unwrap_or(false);
        if !has_audio {
            return ctx.send_quoted(
                &whatsbot_core::Message::text("❌ Debes responder a un mensaje de audio."),
                ctx.message.as_deref(),
            );
        }
        if seconds > 240 {
            return ctx.send_quoted(
                &whatsbot_core::Message::text("❌ El audio es muy largo. Máximo 4 minutos."),
                ctx.message.as_deref(),
            );
        }
        self.process(ctx)
    }
}

/// Elimina el temporal de cordial al salir por cualquier ruta.
struct TempGuard(PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("cordial-{stamp}"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Formatea un float como la interpolación de JS.
pub fn num(v: f64) -> String {
    format!("{v}")
}

/// Replica `replace(/[^\w\sñáéíóú]/gi, "")` tras `toLowerCase`.
pub fn clean_word(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        match c {
            'ñ' | 'á' | 'é' | 'í' | 'ó' | 'ú' | '_' => out.push(c),
            'a'..='z' | '0'..='9' => out.push(c),
            c if c.is_whitespace() => out.push(c),
            _ => {}
        }
    }
    out
}

/// Cadena de `atempo` para un ratio.
pub fn atempo_chain(ratio: f64) -> String {
    if ratio.is_nan() || ratio.is_infinite() {
        return "anull".to_string();
    }
    let mut tempos: Vec<String> = Vec::new();
    let mut current = ratio;
    let mut steps = 0;
    while current > 2.0 && steps < 100 {
        tempos.push("atempo=2.0".into());
        current /= 2.0;
        steps += 1;
    }
    let mut steps = 0;
    while current < 0.5 && steps < 100 {
        tempos.push("atempo=0.5".into());
        current /= 0.5;
        steps += 1;
    }
    if current != 1.0 {
        tempos.push(format!("atempo={current:.2}"));
    }
    if tempos.is_empty() {
        "anull".to_string()
    } else {
        tempos.join(",")
    }
}

/// Mapea reemplazos a timestamps de Whisper.
pub fn map_patches(words: &[Word], reps: &[Replacement]) -> Vec<Patch> {
    struct WhisperWord {
        start: f64,
        end: f64,
        clean: String,
    }
    let whisper: Vec<WhisperWord> = words
        .iter()
        .map(|w| WhisperWord {
            start: w.start,
            end: w.end,
            clean: clean_word(&w.word),
        })
        .collect();

    let mut patches = Vec::new();
    for rep in reps {
        let original = clean_word(&rep.original);
        let target: Vec<&str> = original.split(' ').collect();
        if target.is_empty() || whisper.len() < target.len() {
            continue;
        }
        for i in 0..=(whisper.len() - target.len()) {
            let matched = target
                .iter()
                .enumerate()
                .all(|(j, t)| whisper[i + j].clean == *t);
            if matched {
                let start = whisper[i].start;
                let end = whisper[i + target.len() - 1].end;
                patches.push(Patch {
                    start,
                    end,
                    text: rep.replacement.clone(),
                    duration: end - start,
                });
                break;
            }
        }
    }
    patches
}

/// URL de Google TTS.
pub fn google_tts_url(endpoint: &str, text: &str) -> String {
    format!(
        "{endpoint}?ie=UTF-8&q={}&tl=es&client=tw-ob&ttsspeed=1&total=1&idx=0&textlen={}",
        query_escape(text),
        text.chars().count()
    )
}

fn convert_mp3(raw: &Path, out: &Path) -> Result<()> {
    let args: Vec<String> = vec![
        "-y".into(),
        "-i".into(),
        raw.to_string_lossy().to_string(),
        "-acodec".into(),
        "libmp3lame".into(),
        out.to_string_lossy().to_string(),
    ];
    let output = crate::sa::run_timeout("ffmpeg", &args, std::time::Duration::from_secs(120))
        .map_err(|err| CoreError::Message(format!("ffmpeg: {err}")))?;
    if !output.status.success() {
        return Err(CoreError::Message(format!(
            "ffmpeg: {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn probe_duration(path: &Path) -> Result<f64> {
    let args: Vec<String> = [
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
        &path.to_string_lossy(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let output = crate::sa::run_timeout("ffprobe", &args, std::time::Duration::from_secs(30))
        .map_err(|err| CoreError::Message(err.to_string()))?;
    if !output.status.success() {
        return Err(CoreError::Message("ffprobe falló".into()));
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .map_err(|err| CoreError::Message(err.to_string()))
}

fn build_audio(input: &Path, tts: &[PathBuf], patches: &[Patch], out: &Path) -> Result<()> {
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().to_string(),
    ];
    for path in tts {
        args.push("-i".into());
        args.push(path.to_string_lossy().to_string());
    }

    let mute_sections: Vec<String> = patches
        .iter()
        .map(|p| format!("between(t,{}, {})", num(p.start), num(p.end)))
        .collect();
    let mut filter = format!(
        "[0:a]volume=enable='{}':volume=0[muted];",
        mute_sections.join("+")
    );
    let mut mix_inputs = String::from("[muted]");
    for (i, patch) in patches.iter().enumerate() {
        let tts_duration = probe_duration(&tts[i])?;
        let ratio = tts_duration / patch.duration;
        let tempo = atempo_chain(ratio);
        let delay = (patch.start * 1000.0).floor() as i64;
        filter.push_str(&format!(
            "[{}:a]{tempo},adelay={delay}|{delay}[patch{i}];",
            i + 1
        ));
        mix_inputs.push_str(&format!("[patch{i}]"));
    }
    filter.push_str(&format!(
        "{mix_inputs}amix=inputs={}:duration=first:dropout_transition=0:normalize=0[out]",
        patches.len() + 1
    ));

    args.extend([
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[out]".into(),
        "-c:a".into(),
        "libopus".into(),
        "-b:a".into(),
        "64k".into(),
        "-vbr".into(),
        "on".into(),
        out.to_string_lossy().to_string(),
    ]);

    let output = crate::sa::run_timeout("ffmpeg", &args, std::time::Duration::from_secs(120))
        .map_err(|err| CoreError::Message(format!("ffmpeg: {err}")))?;
    if !output.status.success() {
        return Err(CoreError::Message(format!(
            "ffmpeg: {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::testserver::{Response, serve_many};
    use whatsbot_core::message::{MediaMessage, MessageInfo, ReceivedMessage};

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn ctx_audio(c: &Arc<crate::testutil::Capture>, cmd: &str, seconds: u32) -> Context {
        let mut ctx = c.ctx(cmd, &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: whatsbot_core::Message {
                extended_text: Some(whatsbot_core::message::ExtendedTextMessage {
                    text: Some(cmd.into()),
                    context_info: Some(whatsbot_core::message::ContextInfo {
                        quoted_message: Some(Box::new(whatsbot_core::Message {
                            audio: Some(MediaMessage {
                                seconds,
                                ..Default::default()
                            }),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    fn pipeline_stub(dir: &Path) -> Pipeline {
        let dir = dir.to_path_buf();
        Pipeline {
            download: Arc::new(|_| Ok(b"raw".to_vec())),
            convert: Arc::new(|_, out| {
                std::fs::write(out, b"mp3").unwrap();
                Ok(())
            }),
            fetch_tts: Arc::new(|_| Ok(b"tts".to_vec())),
            build: Arc::new(move |_, _, _, out| {
                let _ = &dir;
                std::fs::write(out, b"ogg").unwrap();
                Ok(())
            }),
            probe: Arc::new(|_| Ok(12.0)),
        }
    }

    fn json_ok(body: &str) -> Response {
        Response::ok("application/json", body.as_bytes().to_vec())
    }

    fn cordial_con(
        groq: Response,
        deepseek: Response,
    ) -> (
        Cordial,
        std::thread::JoinHandle<Vec<String>>,
        std::thread::JoinHandle<Vec<String>>,
        tempfile::TempDir,
    ) {
        let (groq_url, groq_handle) = serve_many(1, move |_| Response {
            status: groq.status,
            content_type: groq.content_type,
            body: groq.body.clone(),
        });
        let (ds_url, ds_handle) = serve_many(1, move |_| Response {
            status: deepseek.status,
            content_type: deepseek.content_type,
            body: deepseek.body.clone(),
        });
        let dir = tempfile::tempdir().unwrap();
        let cordial = Cordial::with(cliente(), groq_url, ds_url, pipeline_stub(dir.path()));
        (cordial, groq_handle, ds_handle, dir)
    }

    #[test]
    fn cordial_parse_whisper_json() {
        let raw = br#"{"transcription":[
            {"offsets":{"from":0,"to":500},"text":" hola"},
            {"offsets":{"from":500,"to":900},"text":" mundo"},
            {"offsets":{"from":900,"to":900},"text":"  "}
        ]}"#;
        let (texto, palabras) = parse_whisper_json(raw).unwrap();
        assert_eq!(texto, "hola mundo");
        assert_eq!(palabras.len(), 2);
        assert_eq!(palabras[1].word, "mundo");
        assert_eq!(palabras[1].start, 0.5);
        assert_eq!(palabras[1].end, 0.9);
        // Offsets ausentes se tratan como 0.
        let (_, palabras) = parse_whisper_json(br#"{"transcription":[{"text":"x"}]}"#).unwrap();
        assert_eq!(palabras[0].start, 0.0);
        assert!(parse_whisper_json(b"no json").is_err());
        assert!(parse_whisper_json(br#"{"transcription":[]}"#).is_err());
    }

    #[test]
    fn cordial_whisper_falla_y_usa_groq() {
        let (cordial, groq_h, ds_h, _dir) = cordial_con(
            json_ok(r#"{"text":"hola","words":[{"word":"hola","start":0,"end":1}]}"#),
            json_ok(r#"{"choices":[{"message":{"content":"{\"replacements\":[]}"}}]}"#),
        );
        // Modelo inexistente: whisper local falla y se usa Groq.
        let cordial = cordial.with_whisper(Some(std::path::PathBuf::from("/no/existe.bin")));
        let c = Arc::new(crate::testutil::Capture::default());
        cordial.handle(&ctx_audio(&c, "cordial", 10)).unwrap();
        groq_h.join().unwrap();
        ds_h.join().unwrap();
        assert!(
            c.texts().iter().any(|t| t.contains("bastante cordial")),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn cordial_commands() {
        assert_eq!(
            Cordial::new().commands(),
            vec!["cordial".to_string(), "cord".to_string()]
        );
    }

    #[test]
    fn cordial_sin_audio() {
        let c = Arc::new(crate::testutil::Capture::default());
        Cordial::new().handle(&c.ctx("cordial", &[])).unwrap();
        assert_eq!(
            c.texts(),
            vec!["❌ Debes responder a un mensaje de audio.".to_string()]
        );
        assert!(c.reactions().is_empty());
    }

    #[test]
    fn cordial_audio_largo() {
        let c = Arc::new(crate::testutil::Capture::default());
        Cordial::new().handle(&ctx_audio(&c, "cord", 241)).unwrap();
        assert_eq!(
            c.texts(),
            vec!["❌ El audio es muy largo. Máximo 4 minutos.".to_string()]
        );
    }

    #[test]
    fn cordial_sin_reemplazos() {
        let (cordial, groq_h, ds_h, _dir) = cordial_con(
            json_ok(r#"{"text":"hola que tal","words":[{"word":"hola","start":0,"end":0.5}]}"#),
            json_ok(r#"{"choices":[{"message":{"content":"{\"replacements\":[]}"}}]}"#),
        );
        let c = Arc::new(crate::testutil::Capture::default());
        cordial.handle(&ctx_audio(&c, "cordial", 10)).unwrap();
        groq_h.join().unwrap();
        ds_h.join().unwrap();
        assert_eq!(
            c.texts(),
            vec!["✨ Este audio ya es bastante cordial. No hay nada que parchear.".to_string()]
        );
        assert_eq!(
            c.reactions(),
            vec!["👂".to_string(), "🧠".to_string(), "✅".to_string()]
        );
    }

    #[test]
    fn cordial_parchea_audio() {
        let (cordial, groq_h, ds_h, _dir) = cordial_con(
            json_ok(
                r#"{"text":"eres tonto","words":[{"word":"eres","start":0,"end":0.5},{"word":"tonto","start":0.5,"end":1.0}]}"#,
            ),
            json_ok(
                r#"{"choices":[{"message":{"content":"{\"replacements\":[{\"original\":\"tonto\",\"replacement\":\"amable\"}]}"}}]}"#,
            ),
        );
        let c = Arc::new(crate::testutil::Capture::default());
        cordial.handle(&ctx_audio(&c, "cordial", 10)).unwrap();
        groq_h.join().unwrap();
        ds_h.join().unwrap();

        assert_eq!(
            c.reactions(),
            vec![
                "👂".to_string(),
                "🧠".to_string(),
                "🛠️".to_string(),
                "✨".to_string()
            ]
        );
        let messages = c.messages();
        assert!(!messages.is_empty());
        let audio = messages.last().unwrap().audio.as_ref().expect("audio");
        assert!(audio.is_ptt);
        assert_eq!(audio.seconds, 12);
    }

    #[test]
    fn cordial_error_de_mapeo() {
        let (cordial, groq_h, ds_h, _dir) = cordial_con(
            json_ok(r#"{"text":"eres tonto","words":[{"word":"eres","start":0,"end":0.5}]}"#),
            json_ok(
                r#"{"choices":[{"message":{"content":"{\"replacements\":[{\"original\":\"grosero\",\"replacement\":\"amable\"}]}"}}]}"#,
            ),
        );
        let c = Arc::new(crate::testutil::Capture::default());
        cordial.handle(&ctx_audio(&c, "cordial", 10)).unwrap();
        groq_h.join().unwrap();
        ds_h.join().unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(
            texts[0].contains("no pude mapearlos al audio"),
            "texts={texts:?}"
        );
        let reactions = c.reactions();
        assert_eq!(reactions.len(), 4);
        assert_eq!(reactions[3], "❌");
    }

    #[test]
    fn cordial_atempo_chain() {
        let casos = [
            (1.0, "anull"),
            (1.5, "atempo=1.50"),
            (0.25, "atempo=0.5,atempo=0.50"),
            (4.0, "atempo=2.0,atempo=2.00"),
        ];
        for (ratio, want) in casos {
            assert_eq!(atempo_chain(ratio), want, "ratio={ratio}");
        }
    }

    #[test]
    fn cordial_clean_word() {
        let casos = [
            ("¡Tonto!", "tonto"),
            ("  Mañana, sí.", "  mañana sí"),
            ("a_b-1", "a_b1"),
        ];
        for (entrada, want) in casos {
            assert_eq!(clean_word(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn cordial_map_patches() {
        let words = vec![
            Word {
                word: "eres".into(),
                start: 0.0,
                end: 0.4,
            },
            Word {
                word: "muy".into(),
                start: 0.4,
                end: 0.7,
            },
            Word {
                word: "tonto".into(),
                start: 0.7,
                end: 1.2,
            },
        ];
        let reps = vec![Replacement {
            original: "muy tonto".into(),
            replacement: "muy amable".into(),
        }];
        let patches = map_patches(&words, &reps);
        assert_eq!(patches.len(), 1);
        let p = &patches[0];
        assert_eq!(p.start, 0.4);
        assert_eq!(p.end, 1.2);
        assert_eq!(p.text, "muy amable");
        assert!(
            (0.79..=0.81).contains(&p.duration),
            "duración={}",
            p.duration
        );
    }

    #[test]
    fn cordial_num_tts_url_y_default() {
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(2.0), "2");
        let url = google_tts_url("https://x/tts", "hola mundo");
        assert!(url.contains("q=hola+mundo"), "url={url}");
        assert!(url.contains("textlen=10"), "url={url}");
        let cordial = Cordial::default();
        assert!(cordial.is_heavy());
        assert_eq!(atempo_chain(f64::NAN), "anull");
        assert_eq!(atempo_chain(f64::INFINITY), "anull");
    }

    #[test]
    fn cordial_map_patches_sin_coincidencias() {
        let words = vec![Word {
            word: "hola".into(),
            start: 0.0,
            end: 1.0,
        }];
        // Original vacío: no coincide con la palabra.
        let reps = vec![Replacement {
            original: String::new(),
            replacement: "x".into(),
        }];
        assert!(map_patches(&words, &reps).is_empty());
        // Más palabras pedidas que transcritas.
        let reps = vec![Replacement {
            original: "a b c".into(),
            replacement: "x".into(),
        }];
        assert!(map_patches(&words, &reps).is_empty());
    }

    #[test]
    fn cordial_pipeline_real_tts() {
        let (url, handle) = serve_many(1, |request| {
            assert!(request.starts_with("GET /tts"), "request={request:?}");
            Response::ok("audio/mpeg", b"ID3tts".to_vec())
        });
        let pipeline = Pipeline::real(cliente());
        let data = (pipeline.fetch_tts)(&format!("{url}/tts?q=hola")).unwrap();
        assert_eq!(data, b"ID3tts");
        handle.join().unwrap();
    }

    fn groq_parcheable() -> Response {
        json_ok(
            r#"{"text":"eres tonto","words":[{"word":"eres","start":0,"end":0.5},{"word":"tonto","start":0.5,"end":1.0}]}"#,
        )
    }

    fn ds_parcheable() -> Response {
        json_ok(
            r#"{"choices":[{"message":{"content":"{\"replacements\":[{\"original\":\"tonto\",\"replacement\":\"amable\"}]}"}}]}"#,
        )
    }

    fn cordial_con_pipeline(
        groq: Response,
        deepseek: Response,
        pipeline: Pipeline,
    ) -> (
        Cordial,
        std::thread::JoinHandle<Vec<String>>,
        std::thread::JoinHandle<Vec<String>>,
    ) {
        let (groq_url, groq_handle) = serve_many(1, move |_| Response {
            status: groq.status,
            content_type: groq.content_type,
            body: groq.body.clone(),
        });
        let (ds_url, ds_handle) = serve_many(1, move |_| Response {
            status: deepseek.status,
            content_type: deepseek.content_type,
            body: deepseek.body.clone(),
        });
        (
            Cordial::with(cliente(), groq_url, ds_url, pipeline),
            groq_handle,
            ds_handle,
        )
    }

    #[test]
    fn cordial_process_errores_tempranos() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(crate::testutil::Capture::default());
        let ctx = ctx_audio(&c, "cordial", 10);
        let mudo = |p: Pipeline| {
            Cordial::with(
                cliente(),
                "http://127.0.0.1:1/groq",
                "http://127.0.0.1:1/ds",
                p,
            )
        };

        let mut p = pipeline_stub(dir.path());
        p.download = Arc::new(|_| Err(CoreError::Message("sin audio".into())));
        mudo(p).handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("sin audio"));
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        let mut p = pipeline_stub(dir.path());
        p.convert = Arc::new(|_, _| Err(CoreError::Message("ffmpeg roto".into())));
        mudo(p).handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("ffmpeg roto"));

        // Groq responde con error de la API.
        let (url, handle) = serve_many(1, |_| json_ok(r#"{"error":{"message":"cuota"}}"#));
        let p = pipeline_stub(dir.path());
        Cordial::with(cliente(), url, "http://127.0.0.1:1/ds", p)
            .handle(&ctx)
            .unwrap();
        handle.join().unwrap();
        assert!(c.texts().last().unwrap().contains("Error de Groq"));
    }

    #[test]
    fn cordial_transcribir_validaciones() {
        let dir = tempfile::tempdir().unwrap();
        for (cuerpo, want) in [
            ("no json", "expected"),
            (r#"{"text":"hola"}"#, "no hay timestamps"),
            (
                r#"{"text":"","words":[{"word":"a","start":0,"end":1}]}"#,
                "no hay timestamps",
            ),
        ] {
            let (url, handle) = serve_many(1, move |_| json_ok(cuerpo));
            let cordial = Cordial::with(
                cliente(),
                url,
                "http://127.0.0.1:1/ds",
                pipeline_stub(dir.path()),
            );
            let err = cordial.transcribir(b"mp3").unwrap_err().to_string();
            handle.join().unwrap();
            assert!(
                err.to_lowercase().contains(want),
                "cuerpo={cuerpo:?} err={err}"
            );
        }
    }

    #[test]
    fn cordial_process_errores_tras_analisis() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(crate::testutil::Capture::default());
        let ctx = ctx_audio(&c, "cordial", 10);

        // Error al obtener el TTS.
        let mut p = pipeline_stub(dir.path());
        p.fetch_tts = Arc::new(|_| Err(CoreError::Message("tts caído".into())));
        let (cordial, gh, dh) = cordial_con_pipeline(groq_parcheable(), ds_parcheable(), p);
        cordial.handle(&ctx).unwrap();
        gh.join().unwrap();
        dh.join().unwrap();
        assert!(c.texts().last().unwrap().contains("tts caído"));

        // Error al mezclar.
        let mut p = pipeline_stub(dir.path());
        p.build = Arc::new(|_, _, _, _| Err(CoreError::Message("mezcla rota".into())));
        let (cordial, gh, dh) = cordial_con_pipeline(groq_parcheable(), ds_parcheable(), p);
        cordial.handle(&ctx).unwrap();
        gh.join().unwrap();
        dh.join().unwrap();
        assert!(c.texts().last().unwrap().contains("mezcla rota"));

        // Duración no disponible: se envía con 0 s.
        let mut p = pipeline_stub(dir.path());
        p.probe = Arc::new(|_| Ok(-2.0));
        let (cordial, gh, dh) = cordial_con_pipeline(groq_parcheable(), ds_parcheable(), p);
        cordial.handle(&ctx).unwrap();
        gh.join().unwrap();
        dh.join().unwrap();
        let audio = c.messages().last().unwrap().audio.clone().unwrap();
        assert_eq!(audio.seconds, 0);
        assert_eq!(c.reactions().last().map(String::as_str), Some("✨"));

        // Error al enviar el audio final: `fail` no puede responder y propaga.
        let p = pipeline_stub(dir.path());
        let (cordial, gh, dh) = cordial_con_pipeline(groq_parcheable(), ds_parcheable(), p);
        let mut ctx_malo = ctx_audio(&c, "cordial", 10);
        ctx_malo.send_hook = Some(Arc::new(|_| Err(CoreError::Message("sin envío".into()))));
        assert!(cordial.handle(&ctx_malo).is_err());
        gh.join().unwrap();
        dh.join().unwrap();
    }

    #[test]
    fn cordial_ffmpeg_real() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw.ogg");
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
            .arg(&raw)
            .status()
            .unwrap();
        assert!(status.success());

        let mp3 = dir.path().join("input.mp3");
        convert_mp3(&raw, &mp3).unwrap();
        assert!(mp3.exists());
        // Error: entrada inexistente.
        assert!(convert_mp3(&dir.path().join("nada.ogg"), &mp3).is_err());

        let dur = probe_duration(&mp3).unwrap();
        assert!((0.5..1.5).contains(&dur), "dur={dur}");
        assert!(probe_duration(&dir.path().join("nada.mp3")).is_err());

        // Mezcla real del original con un TTS.
        let tts = dir.path().join("tts0.mp3");
        std::fs::copy(&mp3, &tts).unwrap();
        let out = dir.path().join("out.ogg");
        let patches = vec![Patch {
            start: 0.0,
            end: 0.5,
            text: "amable".into(),
            duration: 0.5,
        }];
        build_audio(&mp3, &[tts], &patches, &out).unwrap();
        assert!(out.exists() && std::fs::metadata(&out).unwrap().len() > 0);

        // Error: entrada inexistente.
        assert!(build_audio(&dir.path().join("nada.mp3"), &[], &[], &out).is_err());
    }
}
