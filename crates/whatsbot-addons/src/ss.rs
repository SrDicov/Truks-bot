//! `.ss` / `.screenshot`: captura de una página web.
//! Réplica de `addons/ss.go`: Obscura como motor principal y Chrome/Chromium
//! como fallback.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use whatsbot_core::{Addon, Context, CoreError, Result};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 2400;
const MIN_BYTES: usize = 1000;

type ExecLookPath = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;
type LookPath = Arc<dyn Fn(&str) -> bool + Send + Sync>;
/// Ejecuta un binario y devuelve (salida combinada, éxito).
type ExecFn = Arc<dyn Fn(&str, &[String]) -> (Vec<u8>, bool) + Send + Sync>;
type ChromeShot = Arc<dyn Fn(&str, &str, &Path) -> Result<()> + Send + Sync>;
type CaptureFn = Arc<dyn Fn(&str, &Path) -> Result<()> + Send + Sync>;

/// Motor de captura con todas sus dependencias inyectables.
pub struct Engine {
    /// Resuelve un binario en PATH.
    pub exec_look_path: ExecLookPath,
    /// Comprueba que una ruta existe y no es directorio.
    pub look_path: LookPath,
    /// Ejecuta un comando.
    pub exec: ExecFn,
    /// Captura con Chrome.
    pub chrome_shot: ChromeShot,
    /// Valor de `SS_OBSCURA_BIN`.
    pub obscura_bin: String,
    /// Valor de `SS_CHROME_BIN`.
    pub chrome_bin: String,
    /// Forzar stealth (None = autodetectar).
    pub stealth: Option<bool>,
    /// Timeout de Obscura en segundos.
    pub timeout_secs: u64,
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn run_command(name: &str, args: &[String]) -> (Vec<u8>, bool) {
    match std::process::Command::new(name).args(args).output() {
        Ok(out) => {
            let mut combined = out.stdout;
            combined.extend_from_slice(&out.stderr);
            (combined, out.status.success())
        }
        Err(err) => (err.to_string().into_bytes(), false),
    }
}

fn chrome_shot_real(bin: &str, target: &str, out: &Path) -> Result<()> {
    let status = std::process::Command::new(bin)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            "--disable-dev-shm-usage",
            "--hide-scrollbars",
            &format!("--window-size={WIDTH},{HEIGHT}"),
            "--virtual-time-budget=9000",
            &format!("--screenshot={}", out.to_string_lossy()),
            target,
        ])
        .status()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    let data = std::fs::read(out).unwrap_or_default();
    if !status.success() || data.len() < MIN_BYTES {
        return Err(CoreError::Message("captura vacía".into()));
    }
    Ok(())
}

impl Engine {
    /// Motor configurado desde el entorno.
    pub fn from_env() -> Self {
        let stealth = match std::env::var("SS_OBSCURA_STEALTH")
            .unwrap_or_default()
            .to_lowercase()
            .trim()
        {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        };
        let timeout_secs = std::env::var("SS_OBSCURA_TIMEOUT")
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|n| *n >= 1)
            .unwrap_or(60);
        Self {
            exec_look_path: Arc::new(find_in_path),
            look_path: Arc::new(|path| Path::new(path).is_file()),
            exec: Arc::new(run_command),
            chrome_shot: Arc::new(chrome_shot_real),
            obscura_bin: std::env::var("SS_OBSCURA_BIN").unwrap_or_default(),
            chrome_bin: std::env::var("SS_CHROME_BIN").unwrap_or_default(),
            stealth,
            timeout_secs,
        }
    }

    /// Ejecuta la captura eligiendo motor.
    pub fn capture(&self, url: &str, out: &Path) -> Result<()> {
        if let Some(bin) = self.resolve_obscura() {
            return self.shot_with_obscura(&bin, url, out);
        }
        let bin = self.resolve_chrome();
        if bin.is_empty() {
            return Err(CoreError::Message(
                "no hay obscura ni navegador disponible".into(),
            ));
        }
        (self.chrome_shot)(&bin, url, out)
    }

    fn resolve_obscura(&self) -> Option<String> {
        let forced = self.obscura_bin.trim();
        if !forced.is_empty() {
            if let Some(path) = (self.exec_look_path)(forced) {
                return Some(path.to_string_lossy().to_string());
            }
            if (self.look_path)(forced) {
                return Some(forced.to_string());
            }
        }
        if let Some(path) = (self.exec_look_path)("obscura") {
            return Some(path.to_string_lossy().to_string());
        }
        for candidate in ["/usr/local/bin/obscura", "/usr/bin/obscura"] {
            if (self.look_path)(candidate) {
                return Some(candidate.to_string());
            }
        }
        None
    }

    fn resolve_chrome(&self) -> String {
        let mut candidates = vec![self.chrome_bin.clone()];
        for c in [
            "/usr/bin/google-chrome-stable",
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
        ] {
            candidates.push(c.to_string());
        }
        candidates
            .into_iter()
            .find(|c| !c.is_empty() && (self.look_path)(c))
            .unwrap_or_default()
    }

    fn stealth_enabled(&self, bin: &str) -> bool {
        if let Some(forced) = self.stealth {
            return forced;
        }
        let args = vec!["fetch".to_string(), "--help".to_string()];
        let (out, ok) = (self.exec)(bin, &args);
        ok && String::from_utf8_lossy(&out).contains("--stealth")
    }

    fn shot_with_obscura(&self, bin: &str, target: &str, out: &Path) -> Result<()> {
        let mut args = vec![
            "fetch".to_string(),
            target.to_string(),
            "--screenshot".to_string(),
            out.to_string_lossy().to_string(),
        ];
        if self.stealth_enabled(bin) {
            args.push("--stealth".to_string());
        }
        let _ = self.timeout_secs;
        let (out_bytes, ok) = (self.exec)(bin, &args);
        if !ok {
            let _ = std::fs::remove_file(out);
            return Err(CoreError::Message(format!(
                "obscura: falló: {}",
                String::from_utf8_lossy(&out_bytes).trim()
            )));
        }
        match std::fs::metadata(out) {
            Ok(meta) if !meta.is_dir() => Ok(()),
            _ => {
                let _ = std::fs::remove_file(out);
                Err(CoreError::Message("obscura no generó la captura".into()))
            }
        }
    }
}

/// Addon de captura de pantalla.
pub struct Ss {
    capture: CaptureFn,
}

impl Ss {
    /// Addon con detección de motores real.
    pub fn new() -> Self {
        let engine = Engine::from_env();
        Self {
            capture: Arc::new(move |url, out| engine.capture(url, out)),
        }
    }

    /// Addon con la captura inyectada (tests).
    pub fn with_capture(
        capture: impl Fn(&str, &Path) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            capture: Arc::new(capture),
        }
    }

    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        println!("❌ [ss]: {err}");
        ctx.react("❌")?;
        let msg = err.to_string();
        let msg = crate::voz::recortar(&msg, 150);
        ctx.reply(&format!("❌ No pude capturar esa página: {msg}"))
    }
}

impl Default for Ss {
    fn default() -> Self {
        Self::new()
    }
}

/// Normaliza la URL: añade `https://` y rechaza esquemas no HTTP.
pub fn normalize_url(raw: &str) -> String {
    let mut u = raw.trim();
    if u.is_empty() {
        return String::new();
    }
    let con_esquema: String;
    let lower = u.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        // Otro esquema explícito (ftp:, javascript:, …) se rechaza.
        if let Some((scheme, _)) = u.split_once(':') {
            let mut chars = scheme.chars();
            if chars
                .next()
                .map(|c| c.is_ascii_alphabetic())
                .unwrap_or(false)
                && chars.all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
            {
                return String::new();
            }
        }
        con_esquema = format!("https://{u}");
        u = &con_esquema;
    }
    match url::Url::parse(u) {
        Ok(parsed)
            if (parsed.scheme() == "http" || parsed.scheme() == "https")
                && !parsed.host_str().unwrap_or("").is_empty() =>
        {
            // Go normaliza el esquema a minúsculas y conserva el resto.
            match u.split_once("://") {
                Some((scheme, rest)) => format!("{}://{rest}", scheme.to_ascii_lowercase()),
                None => u.to_string(),
            }
        }
        _ => String::new(),
    }
}

impl Addon for Ss {
    fn commands(&self) -> Vec<String> {
        vec!["ss".into(), "screenshot".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let raw = ctx.args.join(" ").trim().to_string();
        let target = normalize_url(&raw);
        if target.is_empty() {
            ctx.react("⚠️")?;
            return ctx.reply(
                "📸 Captura páginas web.\n\n• `.ss google.com`\n• `.ss https://x.com/usuario`",
            );
        }

        ctx.react("📸")?;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_dir = std::env::temp_dir().join(format!("ss_{stamp}"));
        if let Err(err) = std::fs::create_dir_all(&tmp_dir) {
            return Self::fail(ctx, &CoreError::from(err));
        }
        let out_path = tmp_dir.join("shot.png");

        let resultado = (self.capture)(&target, &out_path);
        let resultado = match resultado {
            Ok(()) => match std::fs::read(&out_path) {
                Ok(data) if data.len() >= MIN_BYTES => ctx
                    .send_image(&data, &format!("📸 {target}"))
                    .and_then(|_| ctx.react("✅")),
                Ok(_) => Err(CoreError::Message("captura vacía".into())),
                Err(err) => Err(CoreError::from(err)),
            },
            Err(err) => Err(err),
        };

        let _ = std::fs::remove_dir_all(&tmp_dir);
        match resultado {
            Ok(()) => Ok(()),
            Err(err) => Self::fail(ctx, &err),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;

    #[test]
    fn ss_commands() {
        assert_eq!(
            Ss::new().commands(),
            vec!["ss".to_string(), "screenshot".to_string()]
        );
    }

    #[test]
    fn ss_normalize_url() {
        let casos = [
            ("google.com", "https://google.com"),
            ("https://x.com/u", "https://x.com/u"),
            ("HTTP://EJEMPLO.TEST", "http://EJEMPLO.TEST"),
            ("", ""),
            ("ftp://x.com", ""),
            ("javascript:alert(1)", ""),
        ];
        for (entrada, want) in casos {
            assert_eq!(normalize_url(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn ss_ayuda_sin_url() {
        let c = Arc::new(Capture::default());
        Ss::new().handle(&c.ctx("ss", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["⚠️".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Captura páginas web"));
    }

    #[test]
    fn ss_captura_y_envia() {
        let capturada = Arc::new(Mutex::new(String::new()));
        let registro = capturada.clone();
        let ss = Ss::with_capture(move |url, out| {
            *registro.lock().unwrap() = url.to_string();
            std::fs::write(out, vec![0u8; MIN_BYTES + 10]).unwrap();
            Ok(())
        });
        let c = Arc::new(Capture::default());
        ss.handle(&c.ctx("ss", &["example.com"])).unwrap();
        assert_eq!(*capturada.lock().unwrap(), "https://example.com");
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let caption = messages[0]
            .image
            .as_ref()
            .and_then(|i| i.caption.clone())
            .unwrap_or_default();
        assert!(caption.contains("https://example.com"));
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn ss_falla_captura() {
        let ss = Ss::with_capture(|_, _| Err(CoreError::Message("sin chrome".into())));
        let c = Arc::new(Capture::default());
        ss.handle(&c.ctx("ss", &["example.com"])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn ss_captura_vacia() {
        let ss = Ss::with_capture(|_, out| {
            std::fs::write(out, b"x").unwrap();
            Ok(())
        });
        let c = Arc::new(Capture::default());
        ss.handle(&c.ctx("ss", &["example.com"])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn ss_is_heavy() {
        assert!(Ss::new().is_heavy());
    }

    fn engine(
        exec: ExecFn,
        chrome: ChromeShot,
        exec_look: ExecLookPath,
        look_path: LookPath,
    ) -> Engine {
        Engine {
            exec_look_path: exec_look,
            look_path,
            exec,
            chrome_shot: chrome,
            obscura_bin: String::new(),
            chrome_bin: String::new(),
            stealth: Some(true),
            timeout_secs: 60,
        }
    }

    #[test]
    fn ss_obscura_es_motor_principal() {
        let args_reg = Arc::new(Mutex::new(Vec::<String>::new()));
        let args = args_reg.clone();
        let exec: ExecFn = Arc::new(move |_bin, got| {
            *args.lock().unwrap() = got.to_vec();
            if let Some(pos) = got.iter().position(|a| a == "--screenshot") {
                if let Some(out) = got.get(pos + 1) {
                    std::fs::write(out, vec![0u8; MIN_BYTES]).unwrap();
                }
            }
            (Vec::new(), true)
        });
        let chrome_llamado = Arc::new(AtomicBool::new(false));
        let chrome_flag = chrome_llamado.clone();
        let chrome: ChromeShot = Arc::new(move |_, _, _| {
            chrome_flag.store(true, Ordering::SeqCst);
            Err(CoreError::Message("no debió usar Chromium".into()))
        });
        let exec_look: ExecLookPath =
            Arc::new(|name| (name == "obscura").then(|| PathBuf::from("/fake/obscura")));
        let look_path: LookPath = Arc::new(|_| false);
        let engine = engine(exec, chrome, exec_look, look_path);

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shot.png");
        engine.capture("https://example.com", &out).unwrap();
        assert!(!chrome_llamado.load(Ordering::SeqCst));
        let meta = std::fs::metadata(&out).unwrap();
        assert!(meta.len() >= MIN_BYTES as u64);

        let args = args_reg.lock().unwrap();
        for want in [
            "fetch",
            "https://example.com",
            "--screenshot",
            "--stealth",
            out.to_string_lossy().as_ref(),
        ] {
            assert!(args.iter().any(|a| a == want), "faltó {want:?} en {args:?}");
        }
    }

    #[test]
    fn ss_fallback_chromium_sin_obscura() {
        let exec: ExecFn = Arc::new(|_, _| (Vec::new(), false));
        let llamado = Arc::new(Mutex::new(String::new()));
        let registro = llamado.clone();
        let chrome: ChromeShot = Arc::new(move |bin, target, out| {
            *registro.lock().unwrap() = format!("{bin}|{target}");
            std::fs::write(out, vec![0u8; MIN_BYTES + 1]).unwrap();
            Ok(())
        });
        let exec_look: ExecLookPath = Arc::new(|_| None);
        let look_path: LookPath = Arc::new(|path| path == "/usr/bin/chromium");
        let engine = engine(exec, chrome, exec_look, look_path);

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shot.png");
        engine.capture("https://example.com", &out).unwrap();
        assert_eq!(
            *llamado.lock().unwrap(),
            "/usr/bin/chromium|https://example.com"
        );
    }

    #[test]
    fn ss_obscura_falla_sin_caer_a_chromium() {
        let exec: ExecFn = Arc::new(|_, _| (b"fallo".to_vec(), false));
        let chrome_llamado = Arc::new(AtomicBool::new(false));
        let chrome_flag = chrome_llamado.clone();
        let chrome: ChromeShot = Arc::new(move |_, _, _| {
            chrome_flag.store(true, Ordering::SeqCst);
            Ok(())
        });
        let exec_look: ExecLookPath =
            Arc::new(|name| (name == "obscura").then(|| PathBuf::from("/fake/obscura")));
        let look_path: LookPath = Arc::new(|_| false);
        let engine = engine(exec, chrome, exec_look, look_path);

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shot.png");
        std::fs::write(&out, b"x").unwrap();
        let err = engine.capture("https://example.com", &out).unwrap_err();
        assert!(err.to_string().contains("obscura"), "err={err}");
        assert!(!chrome_llamado.load(Ordering::SeqCst));
        assert!(!out.exists(), "el temporal debe limpiarse tras el fallo");
        let _ = Jid::empty();
    }
}
