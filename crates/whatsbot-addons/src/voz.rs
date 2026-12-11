//! `.voz` / `.tts`: texto → nota de voz con edge-tts y ffmpeg.
//! Réplica de `addons/voz.go`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use whatsbot_core::{Addon, Context, Result};

const DEFAULT_VOICE: &str = "es-VE-SebastianNeural";
const MAX_TEXT: usize = 2000;

const VOICES: [(&str, &str); 10] = [
    ("es-VE-SebastianNeural", "🇻🇪 Sebastián (por defecto)"),
    ("es-VE-PaolaNeural", "🇻🇪 Paola"),
    ("es-MX-JorgeNeural", "🇲🇽 Jorge"),
    ("es-MX-DaliaNeural", "🇲🇽 Dalia"),
    ("es-CO-SalomeNeural", "🇨🇴 Salomé"),
    ("es-ES-AlvaroNeural", "🇪🇸 Álvaro"),
    ("es-ES-ElviraNeural", "🇪🇸 Elvira"),
    ("es-US-AlonsoNeural", "🇺🇸 Alonso (neutro)"),
    ("en-US-AriaNeural", "🇺🇸 Aria (inglés)"),
    ("pt-BR-AntonioNeural", "🇧🇷 Antônio (portugués)"),
];

/// Ejecuta un binario y devuelve (salida combinada, error si lo hubo).
pub type RunFn = Arc<dyn Fn(&str, &[String]) -> (Vec<u8>, Option<String>) + Send + Sync>;
type FindFn = Arc<dyn Fn() -> String + Send + Sync>;
type NowFn = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Addon de texto a voz.
pub struct Voz {
    run: RunFn,
    find_edge_tts: FindFn,
    now: NowFn,
    cooldowns: Mutex<HashMap<String, Instant>>,
}

impl Voz {
    /// Addon con binarios y reloj reales.
    pub fn new() -> Self {
        Self {
            run: Arc::new(run_default),
            find_edge_tts: Arc::new(find_edge_tts_default),
            now: Arc::new(Instant::now),
            cooldowns: Mutex::new(HashMap::new()),
        }
    }

    /// Addon con ejecución y búsqueda de binario inyectadas (tests).
    pub fn with(
        run: impl Fn(&str, &[String]) -> (Vec<u8>, Option<String>) + Send + Sync + 'static,
        find_edge_tts: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            run: Arc::new(run),
            find_edge_tts: Arc::new(find_edge_tts),
            now: Arc::new(Instant::now),
            cooldowns: Mutex::new(HashMap::new()),
        }
    }

    /// Sustituye el reloj (tests de cooldown).
    pub fn with_clock(mut self, now: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    fn cooldown_ok(&self, jid: &str) -> bool {
        let now = (self.now)();
        let mut cooldowns = whatsbot_core::lock(&self.cooldowns);
        if let Some(last) = cooldowns.get(jid) {
            if now.duration_since(*last) < Duration::from_secs(3) {
                return false;
            }
        }
        cooldowns.insert(jid.to_string(), now);
        true
    }
}

impl Default for Voz {
    fn default() -> Self {
        Self::new()
    }
}

/// Valida `xx-XX-NombreNeural`.
pub fn voz_valida(v: &str) -> bool {
    let partes: Vec<&str> = v.split('-').collect();
    if partes.len() != 3 {
        return false;
    }
    let (lang, region, nombre) = (partes[0], partes[1], partes[2]);
    (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_lowercase())
        && region.len() == 2
        && region.chars().all(|c| c.is_ascii_uppercase())
        && nombre.ends_with("Neural")
        && nombre.chars().all(|c| c.is_ascii_alphabetic())
}

/// Lista de voces recomendadas.
pub fn lista_voces() -> String {
    let mut out = String::from("🎙️ *Voces recomendadas:*\n\n");
    for (i, (voice, desc)) in VOICES.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("• `.voz @{voice} texto`\n   {desc}"));
    }
    out.push_str(
        "\n\nTambién sirven otras de la lista oficial de Edge (formato xx-XX-NombreNeural).",
    );
    out
}

/// Argumentos de ffmpeg (`.noVideo().audioFrequency(48000).toFormat('ogg')…`).
pub fn ffmpeg_args(input: &str, output: &str) -> Vec<String> {
    vec![
        "-y".into(),
        "-i".into(),
        input.into(),
        "-vn".into(),
        "-ar".into(),
        "48000".into(),
        "-c:a".into(),
        "libopus".into(),
        "-f".into(),
        "ogg".into(),
        output.into(),
    ]
}

/// Timeout de cada proceso en `run_default` según el binario.
fn timeout_run(name: &str) -> Duration {
    if name.contains("ffmpeg") {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(120)
    }
}

fn run_default(name: &str, args: &[String]) -> (Vec<u8>, Option<String>) {
    match crate::sa::run_timeout(name, args, timeout_run(name)) {
        Ok(out) => {
            let mut combined = out.stdout;
            combined.extend_from_slice(&out.stderr);
            if out.status.success() {
                (combined, None)
            } else {
                let err = out.status.to_string();
                (combined, Some(err))
            }
        }
        Err(err) => (Vec::new(), Some(err.to_string())),
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn find_edge_tts_default() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(bin) = std::env::var("ANYVOICE_BIN") {
        candidates.push(bin);
    }
    // anyvoice es Rust nativo; edge-tts (Python) queda como respaldo.
    candidates.push("anyvoice".into());
    candidates.push(format!("{home}/.cargo/bin/anyvoice"));
    if let Ok(bin) = std::env::var("EDGE_TTS_BIN") {
        candidates.push(bin);
    }
    candidates.push("edge-tts".into());
    candidates.push(format!("{home}/.local/bin/edge-tts"));
    candidates.push(format!("{home}/.pyenv/versions/3.10.14/bin/edge-tts"));
    candidates.push("/usr/local/bin/edge-tts".into());

    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        if !candidate.contains('/') {
            if find_in_path(&candidate).is_some() {
                return candidate;
            }
            continue;
        }
        if std::path::Path::new(&candidate).exists() {
            return candidate;
        }
    }
    String::new()
}

/// Recorta a `n` bytes sin partir un carácter.
pub fn recortar(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut end = n;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Elimina el temporal de voz al salir por cualquier ruta.
struct TempGuard(PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Directorio temporal único.
fn temp_dir() -> std::io::Result<PathBuf> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("voz_{stamp}"));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

impl Addon for Voz {
    fn commands(&self) -> Vec<String> {
        vec!["voz".into(), "tts".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !self.cooldown_ok(&ctx.chat_jid().to_string()) {
            return ctx.react("⏳");
        }

        let mut voice = DEFAULT_VOICE.to_string();
        let mut rest: Vec<String> = ctx.args.clone();

        if let Some(first) = rest.first().filter(|a| a.starts_with('@')).cloned() {
            let v = first.trim_start_matches('@').to_string();
            if !voz_valida(&v) {
                ctx.react("⚠️")?;
                return ctx.send_quoted(
                    &whatsbot_core::Message::text(
                        "❌ Voz inválida. Formato: `@es-MX-DaliaNeural`. Mira `.voz voces`.",
                    ),
                    ctx.message.as_deref(),
                );
            }
            voice = v;
            rest.remove(0);
        }

        if rest.first().map(|a| a.to_lowercase()) == Some("voces".to_string()) {
            return ctx.send_quoted(
                &whatsbot_core::Message::text(lista_voces()),
                ctx.message.as_deref(),
            );
        }

        let mut text = rest.join(" ").trim().to_string();
        if text.is_empty() {
            ctx.react("⚠️")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text(
                    "🎙️ Convierte texto a nota de voz.\n\n• `.voz hola, esto es una prueba`\n• `.voz @es-MX-DaliaNeural hola`\n• `.voz voces` para ver voces",
                ),
                ctx.message.as_deref(),
            );
        }

        let bin = (self.find_edge_tts)();
        if bin.is_empty() {
            ctx.react("❌")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text(
                    "❌ edge-tts no está instalado en el servidor.\nInstálalo con: `pip install edge-tts`",
                ),
                ctx.message.as_deref(),
            );
        }

        text = recortar(&text, MAX_TEXT);

        let dir = match temp_dir() {
            Ok(dir) => dir,
            Err(err) => {
                ctx.react("❌")?;
                return ctx.send_quoted(
                    &whatsbot_core::Message::text(format!("❌ No pude generar la voz: {err}")),
                    ctx.message.as_deref(),
                );
            }
        };
        let mp3 = dir.join("out.mp3");
        let ogg = dir.join("out.ogg");
        let _guard = TempGuard(dir.clone());

        ctx.react("🎙️")?;

        let args: Vec<String> = if bin.contains("anyvoice") {
            vec![
                "synthesize".into(),
                "-p".into(),
                "edge".into(),
                "-v".into(),
                voice.clone(),
                "-o".into(),
                mp3.to_string_lossy().to_string(),
                text,
            ]
        } else {
            vec![
                "--voice".into(),
                voice.clone(),
                "--text".into(),
                text,
                "--write-media".into(),
                mp3.to_string_lossy().to_string(),
            ]
        };
        let (out, err) = (self.run)(&bin, &args);
        if let Some(err) = err {
            let suffix = if voice != DEFAULT_VOICE {
                " (¿voz existente?)"
            } else {
                ""
            };
            let mut msg = String::from_utf8_lossy(&out).trim().to_string();
            if msg.is_empty() {
                msg = err;
            }
            let msg = recortar(&msg, 120);
            ctx.react("❌")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text(format!(
                    "❌ No pude generar la voz: edge-tts falló{suffix}: {msg}"
                )),
                ctx.message.as_deref(),
            );
        }

        match std::fs::metadata(&mp3) {
            Ok(meta) if meta.len() >= 100 => {}
            _ => {
                ctx.react("❌")?;
                return ctx.send_quoted(
                    &whatsbot_core::Message::text(
                        "❌ No pude generar la voz: audio vacío generado",
                    ),
                    ctx.message.as_deref(),
                );
            }
        }

        ctx.react("⏳")?;
        let args = ffmpeg_args(&mp3.to_string_lossy(), &ogg.to_string_lossy());
        let (out, err) = (self.run)("ffmpeg", &args);
        if let Some(err) = err {
            let mut msg = String::from_utf8_lossy(&out).trim().to_string();
            if msg.is_empty() {
                msg = err;
            }
            ctx.react("❌")?;
            return ctx.send_quoted(
                &whatsbot_core::Message::text(format!(
                    "❌ No pude generar la voz: {}",
                    recortar(&msg, 120)
                )),
                ctx.message.as_deref(),
            );
        }

        let buf = match std::fs::read(&ogg) {
            Ok(buf) => buf,
            Err(err) => {
                ctx.react("❌")?;
                return ctx.send_quoted(
                    &whatsbot_core::Message::text(format!("❌ No pude generar la voz: {err}")),
                    ctx.message.as_deref(),
                );
            }
        };
        let _ = std::fs::remove_dir_all(&dir);

        ctx.send_audio(&buf, "audio/ogg; codecs=opus", true, 0)?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::MessageInfo;
    use whatsbot_core::message::ReceivedMessage;

    fn ctx_voz(c: &Arc<Capture>, args: &[&str]) -> Context {
        let mut ctx = c.ctx("voz", args);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn voz_commands() {
        assert_eq!(
            Voz::new().commands(),
            vec!["voz".to_string(), "tts".to_string()]
        );
    }

    #[test]
    fn voz_texto_vacio() {
        let c = Arc::new(Capture::default());
        Voz::new().handle(&ctx_voz(&c, &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Convierte texto a nota de voz"));
    }

    #[test]
    fn voz_invalida() {
        let c = Arc::new(Capture::default());
        Voz::new().handle(&ctx_voz(&c, &["@nope", "hola"])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Voz inválida"));
    }

    #[test]
    fn voz_lista_voces() {
        let c = Arc::new(Capture::default());
        Voz::new().handle(&ctx_voz(&c, &["voces"])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Voces recomendadas"));
        assert!(texts[0].contains("es-VE-SebastianNeural"));
    }

    #[test]
    fn voz_binario_faltante() {
        let c = Arc::new(Capture::default());
        Voz::with(|_, _| (Vec::new(), None), String::new)
            .handle(&ctx_voz(&c, &["hola", "mundo"]))
            .unwrap();
        assert_eq!(c.reactions(), vec!["❌".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("edge-tts no está instalado"));
    }

    #[test]
    fn voz_sintetiza_y_envia_audio() {
        let voz = Voz::with(
            |name, args| {
                let base = std::path::Path::new(name)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if base == "edge-tts" {
                    for (i, arg) in args.iter().enumerate() {
                        if arg == "--write-media" && i + 1 < args.len() {
                            std::fs::write(&args[i + 1], vec![0u8; 300]).unwrap();
                            return (Vec::new(), None);
                        }
                    }
                    return (Vec::new(), Some("sin --write-media".into()));
                }
                if base == "ffmpeg" {
                    let out = args.last().unwrap();
                    let mut data = b"OggS".to_vec();
                    data.extend(std::iter::repeat_n(0x01, 300));
                    std::fs::write(out, data).unwrap();
                    return (Vec::new(), None);
                }
                (Vec::new(), Some("binario inesperado".into()))
            },
            || "/fake/edge-tts".to_string(),
        );

        let c = Arc::new(Capture::default());
        voz.handle(&ctx_voz(&c, &["@es-MX-DaliaNeural", "hola"]))
            .unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1, "reacciones={:?}", c.reactions());
        let audio = messages[0].audio.as_ref().expect("audio");
        assert!(audio.is_ptt, "el audio debe ser nota de voz");
        assert_eq!(audio.mimetype.as_deref(), Some("audio/ogg; codecs=opus"));
    }

    #[test]
    fn voz_error_edge() {
        let c = Arc::new(Capture::default());
        Voz::with(
            |_, _| (b"boom".to_vec(), Some("exit 1".into())),
            || "/fake/edge-tts".to_string(),
        )
        .handle(&ctx_voz(&c, &["@es-MX-DaliaNeural", "hola"]))
        .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("edge-tts falló (¿voz existente?)"));
    }

    #[test]
    fn voz_cooldown() {
        let fijo = Instant::now();
        let voz = Voz::with(|_, _| (Vec::new(), None), String::new).with_clock(move || fijo);
        let c = Arc::new(Capture::default());
        voz.handle(&ctx_voz(&c, &["hola"])).unwrap();
        let c2 = Arc::new(Capture::default());
        voz.handle(&ctx_voz(&c2, &["hola"])).unwrap();
        assert_eq!(c2.reactions(), vec!["⏳".to_string()]);
    }

    #[test]
    fn voz_ffmpeg_args() {
        let args = ffmpeg_args("in.mp3", "out.ogg").join(" ");
        for want in [
            "-i in.mp3",
            "-vn",
            "-ar 48000",
            "-c:a libopus",
            "-f ogg",
            "out.ogg",
        ] {
            assert!(
                args.contains(want),
                "faltan argumentos {want:?} en {args:?}"
            );
        }
    }

    #[test]
    fn voz_valida_y_recortar() {
        for (v, want) in [
            ("es-VE-SebastianNeural", true),
            ("en-US-AriaNeural", true),
            ("es-VE-Sebastian", false),         // sin sufijo Neural
            ("es-VE-sebastianNeural", true),    // el nombre no se exige en mayúsculas
            ("es-ve-SebastianNeural", false),   // región no válida
            ("s-VE-SebastianNeural", false),    // idioma de 3 letras
            ("es-V1-SebastianNeural", false),   // región no alfabética
            ("es-VE-SebastianNeural-x", false), // 4 partes
            ("Ees-VE-SebastianNeural", false),  // idioma con mayúscula
            ("es-VE-Sebast1anNeural", false),   // nombre no alfabético
        ] {
            assert_eq!(voz_valida(v), want, "voz={v:?}");
        }

        assert_eq!(recortar("corto", 10), "corto");
        // No parte el emoji (4 bytes): n=2 cae dentro.
        assert_eq!(recortar("a😺b", 2), "a");
        assert_eq!(recortar("a😺b", 5), "a😺");
        assert!(Voz::new().is_heavy());
    }

    #[test]
    fn voz_cooldown_expira() {
        let reloj = Arc::new(Mutex::new(Instant::now()));
        let r = reloj.clone();
        let voz = Voz::with(|_, _| (Vec::new(), None), String::new)
            .with_clock(move || *r.lock().unwrap());
        assert!(voz.cooldown_ok("chat"));
        assert!(!voz.cooldown_ok("chat"), "antes de 3 s bloquea");
        *reloj.lock().unwrap() += Duration::from_secs(4);
        assert!(voz.cooldown_ok("chat"), "pasados 3 s permite");
    }

    #[test]
    fn voz_run_y_find_reales() {
        // Ejecutable que existe.
        let (out, err) = run_default("echo", &["hola".to_string()]);
        assert!(err.is_none(), "err={err:?}");
        assert!(String::from_utf8_lossy(&out).contains("hola"));

        // Código de salida no cero.
        let (_, err) = run_default("false", &[]);
        assert!(err.is_some());

        // Binario inexistente.
        let (out, err) = run_default("binario-que-no-existe-xyz", &[]);
        assert!(out.is_empty() && err.is_some());

        assert!(find_in_path("sh").is_some());
        assert!(find_in_path("binario-que-no-existe-xyz").is_none());
        // Solo comprueba que recorre los candidatos sin romperse.
        let _ = find_edge_tts_default();
    }

    #[test]
    fn voz_errores_de_generacion() {
        let c = Arc::new(Capture::default());

        // edge-tts "ok" pero no escribe el mp3.
        Voz::with(|_, _| (Vec::new(), None), || "/fake/edge-tts".to_string())
            .handle(&ctx_voz(&c, &["hola"]))
            .unwrap();
        assert!(
            c.texts().last().unwrap().contains("audio vacío generado"),
            "{:?}",
            c.texts()
        );

        let voz = Voz::with(
            |name, args| {
                if name == "edge-tts" {
                    if let Some(i) = args.iter().position(|a| a == "--write-media") {
                        std::fs::write(&args[i + 1], vec![0u8; 300]).unwrap();
                    }
                    (Vec::new(), None)
                } else {
                    (b"ffmpeg boom".to_vec(), Some("exit 1".into()))
                }
            },
            || "/fake/edge-tts".to_string(),
        );

        // ffmpeg falla.
        voz.handle(&ctx_voz(&c, &["hola"])).unwrap();
        assert!(
            c.texts().last().unwrap().contains("ffmpeg boom"),
            "{:?}",
            c.texts()
        );

        // ffmpeg "ok" pero no crea el ogg.
        let mudo = Voz::with(
            |name, args| {
                if name == "edge-tts" {
                    if let Some(i) = args.iter().position(|a| a == "--write-media") {
                        std::fs::write(&args[i + 1], vec![0u8; 300]).unwrap();
                    }
                }
                (Vec::new(), None)
            },
            || "/fake/edge-tts".to_string(),
        );
        mudo.handle(&ctx_voz(&c, &["hola"])).unwrap();
        assert!(
            c.texts().last().unwrap().contains("No pude generar la voz"),
            "{:?}",
            c.texts()
        );

        // Voz por defecto y salida vacía: el mensaje usa el error del proceso.
        Voz::with(
            |_, _| (Vec::new(), Some("exit 2".into())),
            || "/fake/edge-tts".to_string(),
        )
        .handle(&ctx_voz(&c, &["hola"]))
        .unwrap();
        assert!(
            c.texts().last().unwrap().contains("edge-tts falló: exit 2"),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn voz_con_anyvoice() {
        let c = Arc::new(Capture::default());
        let visto = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = visto.clone();
        Voz::with(
            move |name, args| {
                let base = std::path::Path::new(name)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if base == "anyvoice" {
                    registro.lock().unwrap().extend(args.iter().cloned());
                    if let Some(i) = args.iter().position(|a| a == "-o") {
                        std::fs::write(&args[i + 1], vec![0u8; 300]).unwrap();
                    }
                    return (Vec::new(), None);
                }
                // ffmpeg: escribe el ogg de salida.
                std::fs::write(args.last().unwrap(), b"OggS").unwrap();
                (Vec::new(), None)
            },
            || "/fake/anyvoice".to_string(),
        )
        .handle(&ctx_voz(&c, &["hola"]))
        .unwrap();
        let args = visto.lock().unwrap();
        assert_eq!(args[0], "synthesize");
        assert!(args.contains(&"-p".to_string()));
        assert!(args.contains(&"edge".to_string()));
        assert!(args.contains(&"-v".to_string()));
        assert_eq!(c.messages().len(), 1, "reacciones={:?}", c.reactions());
    }
}
