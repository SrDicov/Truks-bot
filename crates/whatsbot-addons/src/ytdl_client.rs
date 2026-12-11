//! Cliente de yt-dlp: ejecución, fallbacks, cookies, búsqueda y descarga.
//! Réplica de `addons/ytdl_client.go`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ytdl::{YtdlFormat, YtdlInfo, YtdlSearchResult, autor, truncate};
use whatsbot_core::Result;

/// Ejecuta un binario: (stdout, stderr, error).
pub type Runner = Arc<dyn Fn(&str, &[String]) -> (String, String, Option<String>) + Send + Sync>;
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
type PathsFn = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;
type RuntimeFn = Arc<dyn Fn() -> (String, String) + Send + Sync>;
type BinaryFn = Arc<dyn Fn() -> String + Send + Sync>;

/// Opciones de una ejecución de yt-dlp.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecOptions {
    /// Es una búsqueda.
    pub search: bool,
    /// Usar cookies.
    pub use_cookies: bool,
    /// Reintentar con clientes alternativos de YouTube.
    pub client_fallback: bool,
    /// Cliente de YouTube forzado.
    pub player_client: String,
    /// Perfil mínimo (sin componentes remotos ni runtime JS).
    pub minimal: bool,
}

/// Fallo clasificado de yt-dlp.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct YtdlFailure {
    /// Tipo (`private`, `cookies`, `format`, `challenge`, `network`, `other`).
    pub kind: String,
    /// Detalle legible.
    pub detail: String,
    /// stderr completo.
    pub stderr: String,
}

/// Cliente con dependencias inyectables.
pub struct YtdlClient {
    /// Ejecutor de comandos.
    pub run: Runner,
    /// Reloj en segundos epoch.
    pub clock: Clock,
    /// Rutas candidatas de cookies.
    pub cookie_paths: PathsFn,
    /// Directorio temporal base.
    pub tmp_base: PathBuf,
    /// Detección de runtimes JS: (deno, node).
    pub find_runtime: RuntimeFn,
    /// Detección del binario yt-dlp.
    pub find_binary: BinaryFn,
}

fn run_default(name: &str, args: &[String]) -> (String, String, Option<String>) {
    let output = std::process::Command::new(name)
        .args(args)
        .env("PATH", command_path())
        // PM2 inyecta su IPC; Deno lo hereda y rompe el n-challenge.
        .env_remove("NODE_CHANNEL_FD")
        .env_remove("NODE_CHANNEL_SERIALIZATION_MODE")
        .output();
    match output {
        Ok(out) => (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
            if out.status.success() {
                None
            } else {
                Some(out.status.to_string())
            },
        ),
        Err(err) => (String::new(), String::new(), Some(err.to_string())),
    }
}

impl YtdlClient {
    /// Cliente con valores reales.
    pub fn new() -> Self {
        Self {
            run: Arc::new(run_default),
            clock: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0)
            }),
            cookie_paths: Arc::new(|| cookie_paths_default(&whatsbot_core::paths::root())),
            tmp_base: std::env::temp_dir().join("ytdl"),
            find_runtime: Arc::new(find_runtimes_default),
            find_binary: Arc::new(find_binary_default),
        }
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn binary(&self) -> String {
        let bin = (self.find_binary)();
        if bin.trim().is_empty() {
            find_binary_default()
        } else {
            bin
        }
    }

    /// Ejecuta yt-dlp con las opciones dadas.
    pub fn exec(
        &self,
        args: &[String],
        opts: &ExecOptions,
    ) -> std::result::Result<String, YtdlFailure> {
        let mut cookies_file: Option<PathBuf> = None;
        let mut temp = false;
        if opts.use_cookies {
            match self.prepare_cookies() {
                Ok((Some(path), is_temp)) => {
                    cookies_file = Some(path);
                    temp = is_temp;
                }
                Ok((None, _)) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "ytdl: no se pudieron preparar las cookies, se continúa sin ellas");
                }
            }
        }

        let (deno, node) = (self.find_runtime)();
        let run_args = build_args(
            args,
            opts,
            cookies_file
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
                .as_str(),
            &deno,
            &node,
        );

        let (stdout, stderr, err) = (self.run)(&self.binary(), &run_args);
        if temp {
            if let Some(path) = &cookies_file {
                let _ = std::fs::remove_file(path);
            }
        }

        if let Some(err) = err {
            let failure = classify_failure(&stderr, &err);
            tracing::warn!(
                kind = %failure.kind,
                detail = %failure.detail,
                player_client = player_client(&run_args),
                "ytdl: yt-dlp falló"
            );
            return Err(failure);
        }
        Ok(stdout)
    }

    /// Reintenta con clientes alternativos y perfil mínimo.
    pub fn run_with_fallback(
        &self,
        args: &[String],
        opts: &ExecOptions,
    ) -> std::result::Result<String, YtdlFailure> {
        let mut err = match self.exec(
            args,
            &ExecOptions {
                search: opts.search,
                use_cookies: opts.use_cookies,
                ..Default::default()
            },
        ) {
            Ok(out) => return Ok(out),
            Err(err) => err,
        };

        // 2) Reintento con clientes alternativos de YouTube.
        if err.kind != "private" {
            if let Ok(out) = self.exec(
                args,
                &ExecOptions {
                    search: opts.search,
                    use_cookies: opts.use_cookies,
                    client_fallback: true,
                    ..Default::default()
                },
            ) {
                return Ok(out);
            }
        }

        // 3) Último recurso conservando cookies: perfiles web_safari/web.
        match self.exec(
            args,
            &ExecOptions {
                search: opts.search,
                use_cookies: opts.use_cookies,
                player_client: "web_safari,web,default".into(),
                ..Default::default()
            },
        ) {
            Ok(out) => return Ok(out),
            Err(next) => err = next,
        }

        // 4) Perfil mínimo: sin componentes remotos ni runtime JS.
        match self.exec(
            args,
            &ExecOptions {
                use_cookies: opts.use_cookies,
                minimal: true,
                ..Default::default()
            },
        ) {
            Ok(out) => Ok(out),
            Err(_) => Err(err),
        }
    }

    /// Información de un vídeo.
    pub fn fetch_info(&self, raw_url: &str) -> std::result::Result<YtdlInfo, YtdlFailure> {
        let args = vec![
            "--dump-json".to_string(),
            "--no-warnings".to_string(),
            "--no-playlist".to_string(),
            raw_url.to_string(),
        ];
        let stdout = self.run_with_fallback(
            &args,
            &ExecOptions {
                use_cookies: true,
                ..Default::default()
            },
        )?;
        let data: YtdlFormat = serde_json::from_str(&stdout).map_err(|err| YtdlFailure {
            kind: "other".into(),
            detail: truncate(&err.to_string(), 400),
            stderr: String::new(),
        })?;
        let mut title = data.title.trim().to_string();
        if title.is_empty() {
            title = "Sin título".into();
        }
        let mut webpage = data.webpage_url.trim().to_string();
        if webpage.is_empty() {
            webpage = raw_url.to_string();
        }
        Ok(YtdlInfo {
            id: data.id.clone(),
            title,
            channel: autor(&data),
            thumbnail: thumbnail_url(&data),
            webpage_url: webpage,
            duration: data.duration,
            formats: data.formats,
        })
    }

    /// Busca hasta 6 resultados.
    pub fn search(&self, query: &str) -> std::result::Result<Vec<YtdlSearchResult>, YtdlFailure> {
        let query = query.trim();
        if query.is_empty() {
            return Err(YtdlFailure {
                kind: "other".into(),
                detail: "ytdl: búsqueda vacía".into(),
                stderr: String::new(),
            });
        }
        let args = vec![
            format!("ytsearch6:{query}"),
            "--dump-json".into(),
            "--no-warnings".into(),
            "--flat-playlist".into(),
            "--no-playlist".into(),
        ];
        let stdout = self.exec(
            &args,
            &ExecOptions {
                search: true,
                ..Default::default()
            },
        )?;

        let mut out: Vec<YtdlSearchResult> = Vec::new();
        for line in stdout.trim().split('\n') {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(data) = serde_json::from_str::<YtdlFormat>(line) else {
                continue;
            };
            let mut title = data.title.trim().to_string();
            if title.is_empty() {
                title = "Sin título".into();
            }
            let mut url = data.url.trim().to_string();
            if url.is_empty() {
                url = data.webpage_url.trim().to_string();
            }
            if url.is_empty() {
                url = format!("https://youtu.be/{}", data.id);
            }
            out.push(YtdlSearchResult {
                id: data.id.clone(),
                title,
                url,
                channel: autor(&data),
                thumbnail: thumbnail_url(&data),
                duration: data.duration,
            });
            if out.len() >= 6 {
                break;
            }
        }
        Ok(out)
    }

    /// Descarga a un directorio y devuelve la ruta resultante.
    pub fn download(
        &self,
        raw_url: &str,
        spec: &str,
        output_dir: &Path,
        audio: bool,
    ) -> std::result::Result<PathBuf, YtdlFailure> {
        let mut args = vec!["-f".to_string(), spec.to_string()];
        if audio {
            args.extend([
                "-x".to_string(),
                "--audio-format".to_string(),
                "mp3".to_string(),
                "--audio-quality".to_string(),
                "0".to_string(),
            ]);
        } else {
            args.extend(["--merge-output-format".to_string(), "mp4".to_string()]);
        }
        args.extend([
            "--no-warnings".to_string(),
            "--no-playlist".to_string(),
            "--no-part".to_string(),
            "--no-mtime".to_string(),
            "-o".to_string(),
            output_dir
                .join("%(title)s.%(ext)s")
                .to_string_lossy()
                .to_string(),
            raw_url.to_string(),
        ]);
        self.run_with_fallback(
            &args,
            &ExecOptions {
                use_cookies: true,
                ..Default::default()
            },
        )?;

        let entries = std::fs::read_dir(output_dir).map_err(|err| YtdlFailure {
            kind: "other".into(),
            detail: err.to_string(),
            stderr: String::new(),
        })?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || entry.path().is_dir() {
                continue;
            }
            return Ok(entry.path());
        }
        Err(YtdlFailure {
            kind: "other".into(),
            detail: "ytdl: no se encontró el archivo descargado".into(),
            stderr: String::new(),
        })
    }

    /// Obtiene el enlace directo de un formato sin descargarlo.
    pub fn resolve_url(
        &self,
        raw_url: &str,
        spec: &str,
        audio: bool,
    ) -> std::result::Result<String, YtdlFailure> {
        let mut args = vec![
            "-g".to_string(),
            "-f".to_string(),
            spec.to_string(),
            "--no-warnings".to_string(),
            "--no-playlist".to_string(),
        ];
        if audio {
            args.extend([
                "-x".to_string(),
                "--audio-format".to_string(),
                "mp3".to_string(),
            ]);
        }
        args.push(raw_url.to_string());
        let out = self.run_with_fallback(
            &args,
            &ExecOptions {
                use_cookies: true,
                ..Default::default()
            },
        )?;
        out.split('\n')
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
            .ok_or_else(|| YtdlFailure {
                kind: "other".into(),
                detail: "yt-dlp no devolvió un enlace directo".into(),
                stderr: String::new(),
            })
    }

    /// Prepara un archivo de cookies Netscape desde JSON si hace falta.
    pub fn prepare_cookies(&self) -> Result<(Option<PathBuf>, bool)> {
        let mut source: Option<PathBuf> = None;
        for candidate in (self.cookie_paths)() {
            if candidate.as_os_str().is_empty() {
                continue;
            }
            if candidate.exists() {
                source = Some(candidate);
                break;
            }
        }
        let Some(source) = source else {
            return Ok((None, false));
        };

        let raw = std::fs::read_to_string(&source)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok((None, false));
        }
        let es_txt = source
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("txt"))
            .unwrap_or(false);
        if es_txt || trimmed.starts_with('#') || !trimmed.starts_with('[') {
            return Ok((Some(source), false));
        }

        #[derive(serde::Deserialize)]
        struct Cookie {
            #[serde(default)]
            domain: String,
            #[serde(default)]
            name: String,
            #[serde(default)]
            value: String,
            #[serde(default)]
            path: String,
            #[serde(default)]
            secure: bool,
            #[serde(default, rename = "expirationDate")]
            expiration_date: f64,
        }
        let cookies: Vec<Cookie> = match serde_json::from_str(trimmed) {
            Ok(cookies) => cookies,
            Err(_) => return Ok((None, false)),
        };
        if cookies.is_empty() {
            return Ok((None, false));
        }

        let mut lines = vec![
            "# Netscape HTTP Cookie File".to_string(),
            "# Generado automáticamente desde JSON por yt-dlp".to_string(),
            String::new(),
        ];
        let fallback_expiry = self.now() + 10 * 365 * 86400;
        for cookie in cookies {
            if cookie.domain.is_empty() || cookie.name.is_empty() {
                continue;
            }
            let domain_flag = if cookie.domain.starts_with('.') {
                "TRUE"
            } else {
                "FALSE"
            };
            let path = if cookie.path.is_empty() {
                "/"
            } else {
                &cookie.path
            };
            let secure = if cookie.secure { "TRUE" } else { "FALSE" };
            let expiry = if cookie.expiration_date == 0.0 {
                fallback_expiry
            } else {
                cookie.expiration_date as i64
            };
            let value = cookie.value.replace(['\t', '\n', '\r'], "");
            lines.push(format!(
                "{}\t{domain_flag}\t{path}\t{secure}\t{expiry}\t{}\t{value}",
                cookie.domain, cookie.name
            ));
        }
        if lines.len() <= 3 {
            return Ok((None, false));
        }

        let dir = self.tmp_base.join("cookies");
        std::fs::create_dir_all(&dir)?;
        let out = dir.join(format!("cookies_{}.txt", self.now()));
        std::fs::write(&out, lines.join("\n") + "\n")?;
        Ok((Some(out), true))
    }
}

impl Default for YtdlClient {
    fn default() -> Self {
        Self::new()
    }
}

/// Cliente de YouTube usado en los argumentos.
pub fn player_client(args: &[String]) -> String {
    for (i, arg) in args.iter().enumerate() {
        if let Some(rest) = arg.strip_prefix("youtube:player_client=") {
            return rest.to_string();
        }
        if arg == "--extractor-args" {
            if let Some(next) = args.get(i + 1) {
                return next
                    .strip_prefix("youtube:player_client=")
                    .unwrap_or(next)
                    .to_string();
            }
        }
    }
    "default".to_string()
}

/// Compone los argumentos finales de yt-dlp.
pub fn build_args(
    args: &[String],
    opts: &ExecOptions,
    cookies_file: &str,
    deno_path: &str,
    node_path: &str,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(args.len() + 8);
    if opts.use_cookies && !cookies_file.is_empty() {
        out.push("--cookies".into());
        out.push(cookies_file.into());
    }
    if !opts.search && !opts.minimal {
        out.push("--remote-components".into());
        out.push("ejs:github".into());
        if !deno_path.trim().is_empty() {
            out.push("--js-runtimes".into());
            out.push(format!("deno:{deno_path}"));
        } else if !node_path.trim().is_empty() {
            out.push("--js-runtimes".into());
            out.push(format!("node:{node_path}"));
        }
    }
    if !opts.player_client.is_empty() {
        out.push("--extractor-args".into());
        out.push(format!("youtube:player_client={}", opts.player_client));
    } else if opts.client_fallback {
        out.push("--extractor-args".into());
        out.push("youtube:player_client=tv,web_safari,default".into());
    }
    out.extend(args.iter().cloned());
    out
}

/// Clasifica el fallo por el texto de stderr.
pub fn classify_failure(stderr: &str, fallback: &str) -> YtdlFailure {
    let detail = error_detail(stderr, fallback);
    let lower = format!("{}\n{}", stderr, fallback).to_lowercase();
    let kind = if lower.contains("private video")
        || lower.contains("video unavailable")
        || lower.contains("has made this video private")
    {
        "private"
    } else if lower.contains("sign in to confirm")
        || lower.contains("http error 403")
        || lower.contains("http 403")
        || lower.contains("bot check")
        || lower.contains("cookies file must be netscape")
    {
        "cookies"
    } else if lower.contains("requested format is not available") {
        "format"
    } else if lower.contains("n challenge")
        || lower.contains("n-challenge")
        || lower.contains("nchallenge")
        || lower.contains("challenge solving failed")
        || lower.contains("unable to extract")
    {
        "challenge"
    } else if lower.contains("econnreset")
        || lower.contains("etimedout")
        || lower.contains("connection reset")
        || lower.contains("premature close")
        || lower.contains("network is unreachable")
        || lower.contains("temporary failure in name resolution")
    {
        "network"
    } else {
        "other"
    };
    YtdlFailure {
        kind: kind.to_string(),
        detail,
        stderr: stderr.to_string(),
    }
}

fn error_detail(stderr: &str, fallback: &str) -> String {
    for line in stderr.split('\n') {
        if let Some(idx) = line.find("ERROR:") {
            let detail = line[idx..].trim();
            if !detail.is_empty() {
                return truncate(detail, 400);
            }
        }
    }
    let mut detail = fallback.trim().to_string();
    if detail.is_empty() {
        detail = "error desconocido de yt-dlp".into();
    }
    truncate(&detail, 400)
}

/// Mensaje de error legible para el usuario.
pub fn error_text(err: Option<&YtdlFailure>, runtime_hint: &str) -> String {
    let Some(err) = err else {
        return "❌ Error desconocido.".to_string();
    };
    let detail = truncate(&err.detail, 400);
    let hint = runtime_hint.trim();
    match err.kind.as_str() {
        "challenge" => {
            let advice = if hint.is_empty() {
                "Instala Deno (curl -fsSL https://deno.land/install.sh | sh) o Node.js y reinicia el bot."
                    .to_string()
            } else {
                format!("Runtime detectado: {hint}. El challenge sigue fallando: actualiza yt-dlp.")
            };
            format!("❌ YouTube bloqueó la descarga (n-challenge).\n{advice}\nDetalle: {detail}")
        }
        "format" => format!(
            "❌ El formato solicitado no está disponible para este video.\nDetalle: {detail}"
        ),
        "cookies" => format!(
            "❌ YouTube pide inicio de sesión o detectó un bot.\nExporta cookies Netscape a `assets/www.youtube.com_cookies.json`.\nDetalle: {detail}"
        ),
        "private" => {
            format!("❌ El video es privado o no está disponible en tu región.\nDetalle: {detail}")
        }
        "network" => format!(
            "❌ Error de conexión con el proveedor del video. Reintenta en unos segundos.\nDetalle: {detail}"
        ),
        _ => format!("❌ Error: {detail}"),
    }
}

/// Empaqueta archivos en un ZIP con deflate, por nombre ordenado.
pub fn zip_bytes(files: &std::collections::HashMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let mut names: Vec<&String> = files.keys().filter(|name| !name.is_empty()).collect();
        names.sort();
        for name in names {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(name.as_str(), options)
                .map_err(|err| whatsbot_core::CoreError::Message(err.to_string()))?;
            writer
                .write_all(&files[name])
                .map_err(|err| whatsbot_core::CoreError::Message(err.to_string()))?;
        }
        writer
            .finish()
            .map_err(|err| whatsbot_core::CoreError::Message(err.to_string()))?;
    }
    Ok(cursor.into_inner())
}

/// URL de miniatura con fallback a hqdefault.
pub fn thumbnail_url(d: &YtdlFormat) -> String {
    if !d.thumbnail.trim().is_empty() {
        return d.thumbnail.trim().to_string();
    }
    for thumb in d.thumbnails.iter().rev() {
        if !thumb.url.trim().is_empty() {
            return thumb.url.trim().to_string();
        }
    }
    if d.id.trim().is_empty() {
        return String::new();
    }
    format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", d.id)
}

/// Rutas de cookies por defecto.
pub fn cookie_paths_default(root: &Path) -> Vec<PathBuf> {
    vec![
        root.join("assets").join("www.youtube.com_cookies.json"),
        root.join("www.youtube.com_cookies.json"),
        root.join("assets").join("www.youtube.com_cookies.txt"),
        root.join("www.youtube.com_cookies.txt"),
    ]
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn es_ejecutable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|meta| !meta.is_dir() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Resuelve yt-dlp con las rutas conocidas.
pub fn find_binary(
    env_bin: Option<&str>,
    home: &str,
    look_path: impl Fn(&str) -> Option<PathBuf>,
) -> String {
    if let Some(bin) = env_bin.map(str::trim).filter(|b| !b.is_empty()) {
        return bin.to_string();
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !home.is_empty() {
        candidates.push(Path::new(home).join(".local/bin/yt-dlp"));
    }
    candidates.push(PathBuf::from("/usr/local/bin/yt-dlp"));
    for candidate in candidates {
        if es_ejecutable(&candidate) {
            return candidate.to_string_lossy().to_string();
        }
    }
    match look_path("yt-dlp") {
        Some(path) => path.to_string_lossy().to_string(),
        None => "yt-dlp".to_string(),
    }
}

fn find_binary_default() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    find_binary(
        std::env::var("YTDLP_BIN").ok().as_deref(),
        &home,
        find_in_path,
    )
}

fn command_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    if !home.is_empty() {
        parts.push(format!("{home}/.local/bin"));
        parts.push(format!("{home}/.deno/bin"));
    }
    parts.push("/usr/local/bin".into());
    if let Ok(path) = std::env::var("PATH") {
        parts.push(path);
    }
    let mut seen = std::collections::HashSet::new();
    parts
        .into_iter()
        .filter(|p| !p.is_empty() && seen.insert(p.clone()))
        .collect::<Vec<_>>()
        .join(":")
}

fn find_runtimes_default() -> (String, String) {
    let home = std::env::var("HOME").unwrap_or_default();
    let deno = find_executable(
        "deno",
        &[
            format!("{home}/.deno/bin/deno"),
            "/usr/local/bin/deno".into(),
        ],
    );
    let node = find_executable("node", &["/usr/local/bin/node".into()]);
    (deno, node)
}

fn find_executable(name: &str, candidates: &[String]) -> String {
    if let Some(path) = find_in_path(name) {
        return path.to_string_lossy().to_string();
    }
    for candidate in candidates {
        if !candidate.is_empty() && es_ejecutable(Path::new(candidate)) {
            return candidate.clone();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    fn cliente(run: Runner) -> YtdlClient {
        let mut client = YtdlClient::new();
        client.run = run;
        client.cookie_paths = Arc::new(Vec::new);
        client.find_runtime = Arc::new(|| (String::new(), String::new()));
        client.find_binary = Arc::new(|| "yt-dlp".to_string());
        client
    }

    #[test]
    fn zip_bytes_portado() {
        let files = HashMap::from([("video.mp4".to_string(), b"contenido zip".to_vec())]);
        let data = zip_bytes(&files).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
        assert_eq!(archive.len(), 1);
        assert_eq!(archive.by_index(0).unwrap().name(), "video.mp4");
        let mut contenido = String::new();
        use std::io::Read;
        archive
            .by_index(0)
            .unwrap()
            .read_to_string(&mut contenido)
            .unwrap();
        assert_eq!(contenido, "contenido zip");
    }

    #[test]
    fn thumbnail_fallback_hqdefault() {
        let client = cliente(Arc::new(|_, _| {
            (
                r#"{"id":"abc","title":"Sin miniatura"}"#.to_string(),
                String::new(),
                None,
            )
        }));
        let results = client.search("prueba").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].thumbnail,
            "https://i.ytimg.com/vi/abc/hqdefault.jpg"
        );
        assert_eq!(results[0].channel, "YouTube");
    }

    #[test]
    fn cookies_json_a_netscape() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cookies.json");
        let raw = r#"[{"domain":".youtube.com","name":"SID","value":"a\tb\nc","path":"/","secure":true}]"#;
        std::fs::write(&source, raw).unwrap();

        let mut client = cliente(Arc::new(|_, _| (String::new(), String::new(), None)));
        client.cookie_paths = Arc::new(move || vec![source.clone()]);
        client.tmp_base = dir.path().to_path_buf();
        client.clock = Arc::new(|| 1_700_000_000);

        let (path, temp) = client.prepare_cookies().unwrap();
        assert!(temp);
        let path = path.expect("archivo temporal");
        let text = std::fs::read_to_string(path).unwrap();
        let want_expiry = 1_700_000_000 + 10 * 365 * 86400;
        assert!(
            text.contains(&format!(
                ".youtube.com\tTRUE\t/\tTRUE\t{want_expiry}\tSID\tabc\n"
            )),
            "cookies convertidos incorrectamente: {text:?}"
        );
    }

    #[test]
    fn fallback_perfil_minimo() {
        let intentos = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let registro = intentos.clone();
        let client = cliente(Arc::new(move |_, args| {
            let mut intentos = registro.lock().unwrap();
            intentos.push(args.to_vec());
            if intentos.len() < 4 {
                (
                    String::new(),
                    "ERROR: Requested format is not available".to_string(),
                    Some("exit status 1".to_string()),
                )
            } else {
                (
                    r#"{"id":"minimal","title":"Video minimal","duration":125,"channel":"Canal","webpage_url":"https://youtu.be/minimal","thumbnail":"https://img.test/minimal.jpg","formats":[]}"#.to_string(),
                    String::new(),
                    None,
                )
            }
        }));
        client.fetch_info("https://youtu.be/minimal").unwrap();
        let intentos = intentos.lock().unwrap();
        assert_eq!(intentos.len(), 4);
        let joined = intentos[3].join(" ");
        assert!(!joined.contains("--remote-components"), "{:?}", intentos[3]);
        assert!(!joined.contains("--js-runtimes"), "{:?}", intentos[3]);
    }

    #[test]
    fn command_path_incluye_bin_conocidos() {
        let path = command_path();
        assert!(path.contains("/usr/local/bin"), "PATH={path}");
        let partes: Vec<&str> = path.split(':').collect();
        assert!(partes.contains(&"/usr/local/bin"), "PATH={path}");
    }

    #[test]
    fn find_binary_portado() {
        assert_eq!(
            find_binary(Some("/ruta/custom/yt-dlp"), "", |_| None),
            "/ruta/custom/yt-dlp"
        );

        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".local/bin");
        std::fs::create_dir_all(&dir).unwrap();
        let want = dir.join("yt-dlp");
        std::fs::write(&want, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&want, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            find_binary(None, &home.path().to_string_lossy(), |_| None),
            want.to_string_lossy().to_string()
        );
    }

    #[test]
    fn solo_audio_usa_mp3() {
        let args = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = args.clone();
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().to_path_buf();
        let client = cliente(Arc::new(move |_, got| {
            *registro.lock().unwrap() = got.to_vec();
            std::fs::write(out_dir.join("audio.mp3"), b"mp3").unwrap();
            (String::new(), String::new(), None)
        }));
        client
            .download("https://youtu.be/x", "bestaudio/best", dir.path(), true)
            .unwrap();
        let args = args.lock().unwrap().join(" ");
        assert!(args.contains("--audio-format mp3"), "{args}");
        assert!(!args.contains("--merge-output-format"), "{args}");
    }

    #[test]
    fn prepare_cookies_bordes() {
        let dir = tempfile::tempdir().unwrap();
        let mut client = cliente(Arc::new(|_, _| (String::new(), String::new(), None)));
        client.tmp_base = dir.path().to_path_buf();

        // Sin archivos → nada.
        client.cookie_paths = Arc::new(Vec::new);
        assert_eq!(client.prepare_cookies().unwrap(), (None, false));

        // Archivo vacío → nada.
        let vacio = dir.path().join("vacio.json");
        std::fs::write(&vacio, b"   ").unwrap();
        client.cookie_paths = Arc::new(move || vec![vacio.clone()]);
        assert_eq!(client.prepare_cookies().unwrap(), (None, false));

        // JSON inválido → nada.
        let roto = dir.path().join("roto.json");
        std::fs::write(&roto, b"[{\"no\": }").unwrap();
        client.cookie_paths = Arc::new(move || vec![roto.clone()]);
        assert_eq!(client.prepare_cookies().unwrap(), (None, false));

        // Netscape .txt se usa tal cual.
        let netscape = dir.path().join("cookies.txt");
        std::fs::write(
            &netscape,
            b"# Netscape HTTP Cookie File\n.y.com\tTRUE\t/\tFALSE\t1\tN\tV\n",
        )
        .unwrap();
        client.cookie_paths = Arc::new(move || vec![netscape.clone()]);
        let (path, temp) = client.prepare_cookies().unwrap();
        assert!(!temp);
        assert_eq!(path.unwrap().extension().unwrap(), "txt");
    }

    #[test]
    fn resolve_url_y_download_bordes() {
        let dir = tempfile::tempdir().unwrap();
        let client = cliente(Arc::new(|_, _| {
            ("https://cdn/x.mp4\n".to_string(), String::new(), None)
        }));
        assert_eq!(
            client.resolve_url("https://y", "best", false).unwrap(),
            "https://cdn/x.mp4"
        );

        let vacio = cliente(Arc::new(|_, _| ("\n\n".to_string(), String::new(), None)));
        assert!(vacio.resolve_url("https://y", "best", true).is_err());

        // Descarga sin archivo resultante → error.
        let client = cliente(Arc::new(|_, _| (String::new(), String::new(), None)));
        assert!(
            client
                .download("https://y", "best", dir.path(), false)
                .is_err()
        );

        // binary() con find_binary vacío cae a la detección real.
        let mut sin_bin = cliente(Arc::new(|_, _| (String::new(), String::new(), None)));
        sin_bin.find_binary = Arc::new(|| "   ".to_string());
        assert!(!sin_bin.binary().is_empty());
    }

    #[test]
    fn clasifica_todos_los_fallos() {
        let casos = [
            ("ERROR: Private video", "private"),
            ("Sign in to confirm you are not a bot", "cookies"),
            ("ERROR: Requested format is not available", "format"),
            ("n challenge solving failed", "challenge"),
            ("connection reset by peer", "network"),
            ("algo raro", "other"),
        ];
        for (stderr, kind) in casos {
            assert_eq!(classify_failure(stderr, "fallback").kind, kind, "{stderr}");
        }

        let format = classify_failure("Requested format is not available", "exit 1");
        assert!(error_text(Some(&format), "").contains("formato"));
        let challenge = classify_failure("n challenge", "x");
        assert!(error_text(Some(&challenge), "Deno: /bin/deno").contains("Runtime detectado"));
        let privado = classify_failure("private video", "x");
        assert!(error_text(Some(&privado), "").contains("privado"));
        let red = classify_failure("ECONNRESET", "x");
        assert!(error_text(Some(&red), "").contains("conexión"));
        let otro = classify_failure("otro", "x");
        assert!(error_text(Some(&otro), "").starts_with("❌ Error:"));
    }

    #[test]
    fn error_text_clasifica() {
        let failure = classify_failure("ERROR: Sign in to confirm you are not a bot", "exit");
        assert_eq!(failure.kind, "cookies");
        assert!(error_text(Some(&failure), "").contains("inicio de sesión"));
        assert_eq!(error_text(None, ""), "❌ Error desconocido.");
    }
}
