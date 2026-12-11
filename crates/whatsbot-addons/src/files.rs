//! `.files` / `.f`: explorador de archivos de `files/` con navegación, subida,
//! descarga y edición. Réplica de `addons/files.go`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use whatsbot_core::{Addon, Context, Result, paths};

const PAGE_SIZE: usize = 10;
const TTL_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

#[derive(Debug, Default)]
struct Session {
    cwd: PathBuf,
    t: i64,
    items: Vec<Entry>,
    page: usize,
    msg_id: String,
}

type RootFn = Arc<dyn Fn() -> PathBuf + Send + Sync>;
type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Addon del explorador de archivos.
pub struct Files {
    root: RootFn,
    now: NowFn,
    sessions: Mutex<HashMap<String, Session>>,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Files {
    /// Addon con la raíz real `files/`.
    pub fn new() -> Self {
        Self {
            root: Arc::new(|| paths::data_path(&["files"])),
            now: Arc::new(now_millis),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Addon con raíz y reloj inyectados (tests).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            root: Arc::new(move || root.clone()),
            now: Arc::new(now_millis),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Sustituye el reloj (tests).
    pub fn with_now(mut self, now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    fn root(&self) -> PathBuf {
        (self.root)()
    }

    fn session<'a>(
        &self,
        jid: &str,
        sessions: &'a mut HashMap<String, Session>,
    ) -> &'a mut Session {
        let now = (self.now)();
        let root = self.root();
        let session = sessions.entry(jid.to_string()).or_insert_with(|| Session {
            cwd: root.clone(),
            t: now,
            ..Default::default()
        });
        if now - session.t > TTL_MS {
            *session = Session {
                cwd: root,
                t: now,
                ..Default::default()
            };
        }
        session.t = now;
        session
    }

    fn render(&self, ctx: &Context, session: &mut Session) -> Result<()> {
        session.items = sorted_entries(&session.cwd);
        self.render_items(ctx, session)
    }

    /// Repinta el listado ya preparado (sin releer el directorio).
    fn render_items(&self, ctx: &Context, session: &mut Session) -> Result<()> {
        let out = format_listing(&self.root(), session);
        let text = if out.is_empty() {
            "📂 Carpeta vacía.".to_string()
        } else {
            out
        };

        if ctx.transport.is_some() {
            if !session.msg_id.is_empty() {
                if ctx.edit(&session.msg_id, &text).is_ok() {
                    return Ok(());
                }
                session.msg_id.clear();
            }
            if let Ok(id) = ctx.send_text_id(&text) {
                session.msg_id = id;
                return Ok(());
            }
        }
        ctx.send_text(&text)
    }
}

impl Default for Files {
    fn default() -> Self {
        Self::new()
    }
}

/// Resuelve `.` y `..` de forma puramente léxica.
fn normalizar(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.file_name().is_some() {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `true` si `p` está dentro de `root` (tras resolver la ruta y los enlaces).
fn inside_root(root: &Path, p: &Path) -> bool {
    let root = normalizar(&std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf()));
    let clean = normalizar(&std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
    if clean != root && !clean.starts_with(&root) {
        return false;
    }
    // Un symlink dentro de la raíz no debe permitir salir de ella.
    match (std::fs::canonicalize(&root), std::fs::canonicalize(&clean)) {
        (Ok(root_real), Ok(clean_real)) => {
            clean_real == root_real || clean_real.starts_with(&root_real)
        }
        _ => true,
    }
}

fn less(a: &str, b: &str) -> bool {
    let (la, lb) = (a.to_lowercase(), b.to_lowercase());
    if la != lb {
        return la < lb;
    }
    a < b
}

fn sorted_entries(dir: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            Entry {
                name: entry.file_name().to_string_lossy().to_string(),
                is_dir: path.is_dir(),
                path,
            }
        })
        .collect();
    out.sort_by(|a, b| match a.is_dir.cmp(&b.is_dir).reverse() {
        std::cmp::Ordering::Equal => {
            if less(&a.name, &b.name) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        }
        other => other,
    });
    out
}

pub(crate) fn pretty_size(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{:.1} KB", bytes as f64 / 1024.0);
    }
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn relative(root: &Path, cwd: &Path) -> String {
    match cwd.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.to_string_lossy().to_string(),
        _ => ".".to_string(),
    }
}

fn format_listing(root: &Path, session: &mut Session) -> String {
    let all = &session.items;
    if all.is_empty() {
        return String::new();
    }

    let mut total = all.len().div_ceil(PAGE_SIZE);
    if total < 1 {
        total = 1;
    }
    if session.page >= total {
        session.page = total - 1;
    }
    let start = session.page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(all.len());
    let page = &all[start..end];

    let rel = relative(root, &session.cwd);
    let mut out = format!("📁 `files/{rel}/`  —  pág {}/{total}\n", session.page + 1);
    out.push_str("─────────────────\n");

    for (i, entry) in page.iter().enumerate() {
        let idx = start + i + 1;
        if entry.is_dir {
            out.push_str(&format!("[{idx}] 📂 {}/\n", entry.name));
            continue;
        }
        let size = match std::fs::metadata(&entry.path) {
            Ok(meta) => format!(" ({})", pretty_size(meta.len() as i64)),
            Err(_) => String::new(),
        };
        out.push_str(&format!("[{idx}] 📄 {}{size}\n", entry.name));
    }

    out.push_str("\nNavegar: `.f N`  `.f back`  `.f root`");
    if total > 1 {
        out.push_str("  •  pág: `.f n` / `.f p`");
    }
    out.push_str("\nArchivos: `.f get N`  `.f up`  `.f rm N`  `.f mv A B`");
    out.push_str("\nOtros: `.f find q`  `.f mkdir nom`  `.f help`");
    out
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_int_prefix(s: &str) -> i64 {
    let s = s.trim();
    let mut chars = s.chars().peekable();
    let mut sign = 1i64;
    if let Some(c) = chars.peek() {
        if *c == '+' || *c == '-' {
            if *c == '-' {
                sign = -1;
            }
            chars.next();
        }
    }
    let digits: String = chars.take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return 0;
    }
    digits.parse::<i64>().map(|n| n * sign).unwrap_or(0)
}

fn media_of(msg: &whatsbot_core::Message) -> Option<(String, String)> {
    if let Some(doc) = &msg.document {
        return Some((
            doc.filename.clone().unwrap_or_default(),
            doc.mimetype.clone().unwrap_or_default(),
        ));
    }
    for (present, mime) in [
        (msg.image.is_some(), &msg.image),
        (msg.video.is_some(), &msg.video),
        (msg.audio.is_some(), &msg.audio),
        (msg.sticker.is_some(), &msg.sticker),
    ] {
        if present {
            return Some((
                String::new(),
                mime.as_ref()
                    .and_then(|m| m.mimetype.clone())
                    .unwrap_or_default(),
            ));
        }
    }
    None
}

const HELP_TEXT: &str = "📁 *files — explorador de archivos*
Un solo mensaje se auto-actualiza al navegar/modificar.

*Navegación*
`.f`          → listar directorio actual
`.f <N>`      → entrar a carpeta [N]
`.f back`     → subir un nivel
`.f root`     → ir a la raíz `files/`
`.f n` / `.f p` → paginar (next/prev)

*Archivos*
`.f get <N...>`   → descargar archivo(s)
`.f up`           → subir archivo (responde a un documento)
`.f rm <N...>`    → eliminar archivo(s)/carpeta(s)
`.f mv <A> <B>`   → mover ítem [A] a carpeta [B]
`.f find <q>`     → buscar por nombre
`.f mkdir <nom>`  → crear carpeta";

impl Addon for Files {
    fn commands(&self) -> Vec<String> {
        vec!["files".into(), "f".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if ctx.message.is_none() {
            return Ok(());
        }
        let jid = ctx.chat_jid().to_string();
        let mut sessions = whatsbot_core::lock(&self.sessions);

        if !ctx
            .message
            .as_ref()
            .map(|m| m.info.is_from_me)
            .unwrap_or(false)
        {
            let _ = ctx.react("🚫");
            return Ok(());
        }

        let session = self.session(&jid, &mut sessions);
        session.items = sorted_entries(&session.cwd);
        let args = &ctx.args;

        if args.is_empty() {
            return self.render(ctx, session);
        }
        let sub = args[0].as_str();

        // Navegación: <N> / cd <N>
        if sub == "cd" || is_digits(sub) {
            let raw = if sub == "cd" {
                args.get(1).map(String::as_str).unwrap_or("")
            } else {
                sub
            };
            let idx = parse_int_prefix(raw) - 1;
            if idx < 0 || idx as usize >= session.items.len() || !session.items[idx as usize].is_dir
            {
                let _ = ctx.react("❓");
                return Ok(());
            }
            let target = session.items[idx as usize].clone();
            if !inside_root(&self.root(), &target.path) {
                let _ = ctx.react("🚫");
                return Ok(());
            }
            session.cwd = target.path;
            session.page = 0;
            return self.render(ctx, session);
        }

        if sub == "back" {
            let parent = session
                .cwd
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| session.cwd.clone());
            if !inside_root(&self.root(), &parent) || parent == session.cwd {
                return self.render(ctx, session);
            }
            session.cwd = parent;
            session.page = 0;
            return self.render(ctx, session);
        }

        if sub == "root" {
            session.cwd = self.root();
            session.page = 0;
            return self.render(ctx, session);
        }

        if sub == "n" || sub == "next" {
            let total = session.items.len().div_ceil(PAGE_SIZE).max(1);
            if session.page + 1 < total {
                session.page += 1;
            }
            return self.render(ctx, session);
        }

        if sub == "p" || sub == "prev" {
            if session.page > 0 {
                session.page -= 1;
            }
            return self.render(ctx, session);
        }

        // Descargar: get <idx1> [idx2...]
        if sub == "get" {
            for raw in &args[1..] {
                let idx = parse_int_prefix(raw) - 1;
                if idx < 0
                    || idx as usize >= session.items.len()
                    || session.items[idx as usize].is_dir
                {
                    let _ = ctx.react("❓");
                    continue;
                }
                let target = session.items[idx as usize].clone();
                if !inside_root(&self.root(), &target.path) {
                    let _ = ctx.react("🚫");
                    continue;
                }
                let _ = ctx.react("⏳");
                let data = match std::fs::read(&target.path) {
                    Ok(data) => data,
                    Err(err) => {
                        eprintln!("❌ [files] Error enviando {}: {err}", target.name);
                        let _ = ctx.react("❌");
                        continue;
                    }
                };
                if let Err(err) = ctx.send_document_to(ctx.chat_jid(), &target.name, &data, None) {
                    eprintln!("❌ [files] Error enviando {}: {err}", target.name);
                    let _ = ctx.react("❌");
                }
            }
            return Ok(());
        }

        // Subir archivo: up
        if sub == "up" {
            let target = ctx
                .quoted_message()
                .cloned()
                .or_else(|| ctx.message.as_ref().map(|m| m.message.clone()));
            let Some(target) = target else {
                let _ = ctx.react("❓");
                return Ok(());
            };
            let Some((name, mime)) = media_of(&target) else {
                let _ = ctx.react("❓");
                return Ok(());
            };
            let _ = ctx.react("⏳");

            let buf = match ctx.download(&target) {
                Ok(buf) => buf,
                Err(err) => {
                    eprintln!("❌ [files] Error subiendo: {err}");
                    let _ = ctx.react("❌");
                    return Ok(());
                }
            };

            let mut fname = name;
            if fname.is_empty() {
                fname = format!("file_{}", (self.now)());
            }
            if Path::new(&fname).extension().is_none() {
                let ext = if mime.is_empty() {
                    "bin".to_string()
                } else {
                    mime.split('/')
                        .nth(1)
                        .unwrap_or("bin")
                        .split(';')
                        .next()
                        .unwrap_or("bin")
                        .to_string()
                };
                fname = format!("{fname}.{ext}");
            }

            // Solo el nombre final: un nombre con "../" no puede salir de la raíz.
            fname = Path::new(&fname)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("file_{}", (self.now)()));

            if let Err(err) = std::fs::create_dir_all(&session.cwd) {
                eprintln!("❌ [files] Error subiendo: {err}");
                let _ = ctx.react("❌");
                return Ok(());
            }
            let dest = session.cwd.join(&fname);
            if !inside_root(&self.root(), &dest) {
                let _ = ctx.react("🚫");
                return Ok(());
            }
            if dest.exists() {
                let _ = ctx.react("⚠️");
                return Ok(());
            }
            if let Err(err) = std::fs::write(&dest, &buf) {
                eprintln!("❌ [files] Error subiendo: {err}");
                let _ = ctx.react("❌");
                return Ok(());
            }
            return self.render(ctx, session);
        }

        // Eliminar: rm <idx1> [idx2...]
        if sub == "rm" {
            let mut deleted = Vec::new();
            for raw in &args[1..] {
                let idx = parse_int_prefix(raw) - 1;
                if idx < 0 || idx as usize >= session.items.len() {
                    continue;
                }
                let target = session.items[idx as usize].clone();
                if !inside_root(&self.root(), &target.path) {
                    continue;
                }
                let result = if target.is_dir {
                    std::fs::remove_dir_all(&target.path)
                } else {
                    std::fs::remove_file(&target.path)
                };
                if let Err(err) = result {
                    eprintln!("❌ [files] Error eliminando {}: {err}", target.name);
                    continue;
                }
                deleted.push(target.name);
            }
            if deleted.is_empty() {
                let _ = ctx.react("❓");
                return Ok(());
            }
            let _ = ctx.react("🗑️");
            return self.render(ctx, session);
        }

        // Mover: mv <idx> <destIdx>
        if sub == "mv" {
            let src_idx = args.get(1).map(|s| parse_int_prefix(s) - 1).unwrap_or(-1);
            let dest_idx = args.get(2).map(|s| parse_int_prefix(s) - 1).unwrap_or(-1);
            if src_idx < 0
                || src_idx as usize >= session.items.len()
                || dest_idx < 0
                || dest_idx as usize >= session.items.len()
                || !session.items[dest_idx as usize].is_dir
            {
                let _ = ctx.react("❓");
                return Ok(());
            }
            let src = session.items[src_idx as usize].clone();
            let dest = session.items[dest_idx as usize].clone();
            let new_path = dest.path.join(&src.name);
            if !inside_root(&self.root(), &src.path) || !inside_root(&self.root(), &new_path) {
                let _ = ctx.react("🚫");
                return Ok(());
            }
            if new_path.exists() {
                let _ = ctx.react("⚠️");
                return Ok(());
            }
            if let Err(err) = std::fs::rename(&src.path, &new_path) {
                eprintln!("❌ [files] Error moviendo: {err}");
                let _ = ctx.react("❌");
                return Ok(());
            }
            return self.render(ctx, session);
        }

        // Buscar: find <palabra>
        if sub == "find" {
            let q = args[1..].join(" ").to_lowercase();
            if q.is_empty() {
                let _ = ctx.react("❓");
                return Ok(());
            }
            let filtered: Vec<Entry> = sorted_entries(&session.cwd)
                .into_iter()
                .filter(|e| e.name.to_lowercase().contains(&q))
                .collect();
            if filtered.is_empty() {
                return ctx.send_text(&format!("🔍 Sin resultados para \"{q}\"."));
            }
            session.items = filtered;
            session.page = 0;
            return self.render_items(ctx, session);
        }

        // Crear carpeta: mkdir <nombre>
        if sub == "mkdir" {
            let name = args[1..].join(" ");
            if name.is_empty() {
                let _ = ctx.react("❓");
                return Ok(());
            }
            let dir_path = session.cwd.join(&name);
            if !inside_root(&self.root(), &dir_path) {
                let _ = ctx.react("🚫");
                return Ok(());
            }
            if dir_path.exists() {
                let _ = ctx.react("⚠️");
                return Ok(());
            }
            if let Err(err) = std::fs::create_dir_all(&dir_path) {
                eprintln!("❌ [files] Error creando carpeta: {err}");
                let _ = ctx.react("❌");
                return Ok(());
            }
            return self.render(ctx, session);
        }

        if sub == "help" || sub == "h" || sub == "?" {
            return ctx.send_text(HELP_TEXT);
        }

        self.render(ctx, session)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    // ponytail: root ignora modos 0o500; leer Euid de /proc/self/status sin libc, techo: solo Linux
    fn es_root() -> bool {
        std::fs::read_to_string("/proc/self/status")
            .map(|s| {
                s.lines()
                    .find(|l| l.starts_with("Uid:"))
                    .and_then(|l| l.split_whitespace().nth(2))
                    .map(|u| u == "0")
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    fn setup() -> (Files, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("files");
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.txt"), b"0123456789").unwrap();
        std::fs::write(base.join("B.txt"), b"bb").unwrap();
        (Files::with_root(base), dir)
    }

    fn ctx(c: &Arc<Capture>, from_me: bool, args: &[&str]) -> Context {
        let mut ctx = c.ctx("f", args);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: whatsbot_core::Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                sender: whatsbot_core::Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_from_me: from_me,
                id: "F1".into(),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn files_solo_owner() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, false, &[])).unwrap();
        assert_eq!(c.reactions(), vec!["🚫".to_string()]);
        assert!(c.texts().is_empty());
    }

    #[test]
    fn files_listado() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        for want in [
            "📁 `files/./`  —  pág 1/1",
            "[1] 📂 sub/",
            "[2] 📄 a.txt (10 B)",
            "[3] 📄 B.txt (2 B)",
        ] {
            assert!(
                texts[0].contains(want),
                "listado sin {want:?}:\n{}",
                texts[0]
            );
        }
    }

    #[test]
    fn files_navegacion() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &["1"])).unwrap();
        assert!(c.texts()[0].contains("📂 Carpeta vacía."));

        let back = Arc::new(Capture::default());
        files.handle(&ctx(&back, true, &["back"])).unwrap();
        assert!(back.texts()[0].contains("📁 `files/./`"));

        let root = Arc::new(Capture::default());
        files.handle(&ctx(&root, true, &["root"])).unwrap();
        assert!(root.texts()[0].contains("📁 `files/./`"));
    }

    #[test]
    fn files_descargar() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &["get", "2"])).unwrap();
        assert_eq!(c.reactions()[0], "⏳");
        let messages = c.messages();
        assert!(messages.iter().any(|m| {
            m.document
                .as_ref()
                .map(|d| d.filename.as_deref() == Some("a.txt"))
                .unwrap_or(false)
        }));

        let bad = Arc::new(Capture::default());
        files.handle(&ctx(&bad, true, &["get", "99"])).unwrap();
        assert_eq!(bad.reactions()[0], "❓");
    }

    #[test]
    fn files_subir_sin_media() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &["up"])).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn files_eliminar_mover_mkdir_find() {
        let (files, dir) = setup();
        let base = dir.path().join("files");

        let rm = Arc::new(Capture::default());
        files.handle(&ctx(&rm, true, &["rm", "2"])).unwrap();
        assert_eq!(rm.reactions()[0], "🗑️");
        assert!(!base.join("a.txt").exists(), "a.txt debió eliminarse");

        let mk = Arc::new(Capture::default());
        files.handle(&ctx(&mk, true, &["mkdir", "nueva"])).unwrap();
        assert!(base.join("nueva").exists(), "no se creó la carpeta");

        // Listado actual: nueva/, sub/, B.txt
        let mv = Arc::new(Capture::default());
        files.handle(&ctx(&mv, true, &["mv", "3", "1"])).unwrap();
        assert!(
            base.join("nueva").join("B.txt").exists(),
            "B.txt no se movió"
        );

        let find = Arc::new(Capture::default());
        files.handle(&ctx(&find, true, &["find", "zzz"])).unwrap();
        assert_eq!(
            find.texts(),
            vec!["🔍 Sin resultados para \"zzz\".".to_string()]
        );
    }

    #[test]
    fn files_help_y_comandos() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &["help"])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("📁 *files — explorador de archivos*"));

        assert_eq!(
            Files::new().commands(),
            vec!["files".to_string(), "f".to_string()]
        );
    }

    #[test]
    fn files_pretty_size() {
        let casos = [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KB"),
            (1536, "1.5 KB"),
            (1024 * 1024, "1.0 MB"),
            (3 * 1024 * 1024 / 2, "1.5 MB"),
        ];
        for (n, want) in casos {
            assert_eq!(pretty_size(n), want, "pretty_size({n})");
        }
    }

    use std::os::unix::fs::PermissionsExt;

    use whatsbot_core::Message;
    use whatsbot_core::message::MediaMessage;

    #[test]
    fn files_sin_mensaje_y_default() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&c.ctx("f", &[])).unwrap();
        assert!(c.texts().is_empty() && c.reactions().is_empty());
        assert_eq!(Files::default().commands().len(), 2);
        let _ = now_millis();
    }

    #[test]
    fn files_navegacion_invalida_y_cd() {
        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &["99"])).unwrap();
        files.handle(&ctx(&c, true, &["cd"])).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string(), "❓".to_string()]);

        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &["cd", "1"])).unwrap();
        assert!(c.texts()[0].contains("📂 Carpeta vacía."));
        files.handle(&ctx(&c, true, &["back"])).unwrap();
        assert!(c.texts()[1].contains("📁 `files/./`"));
        // `back` en la raíz se queda en la raíz.
        files.handle(&ctx(&c, true, &["back"])).unwrap();
        assert!(c.texts()[2].contains("📁 `files/./`"));
    }

    #[test]
    fn files_paginacion() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("files");
        std::fs::create_dir_all(&base).unwrap();
        for i in 0..PAGE_SIZE + 1 {
            std::fs::write(base.join(format!("f{i:02}.txt")), b"x").unwrap();
        }
        let files = Files::with_root(&base);
        let c = Arc::new(Capture::default());
        files.handle(&ctx(&c, true, &[])).unwrap();
        assert!(c.texts()[0].contains("pág 1/2"));
        files.handle(&ctx(&c, true, &["n"])).unwrap();
        assert!(c.texts()[1].contains("pág 2/2"));
        files.handle(&ctx(&c, true, &["p"])).unwrap();
        assert!(c.texts()[2].contains("pág 1/2"));
        // Prev en la primera página no baja más.
        files.handle(&ctx(&c, true, &["p"])).unwrap();
        assert!(c.texts()[3].contains("pág 1/2"));
        // Next en la última no sube más.
        files.handle(&ctx(&c, true, &["n"])).unwrap();
        files.handle(&ctx(&c, true, &["n"])).unwrap();
        assert!(c.texts()[5].contains("pág 2/2"));
    }

    #[test]
    fn files_sesion_expira() {
        let (files, _dir) = setup();
        let reloj = Arc::new(Mutex::new(0i64));
        let r = reloj.clone();
        let files = files.with_now(move || *r.lock().unwrap());
        let c = Arc::new(Capture::default());

        files.handle(&ctx(&c, true, &["1"])).unwrap(); // entra en sub/
        assert!(c.texts()[0].contains("📂 Carpeta vacía."));
        *reloj.lock().unwrap() += TTL_MS + 1;
        files.handle(&ctx(&c, true, &[])).unwrap();
        // La sesión se reinició en la raíz.
        assert!(c.texts()[1].contains("📁 `files/./`"), "{:?}", c.texts());
    }

    #[test]
    fn files_render_con_transporte_y_edicion() {
        use crate::testutil::RecordingTransport;

        let (files, _dir) = setup();
        let c = Arc::new(Capture::default());
        let mut ctx1 = ctx(&c, true, &[]);
        ctx1.transport = Some(Arc::new(RecordingTransport::new(None)));
        let ids = Arc::new(Mutex::new(0usize));
        let contador = ids.clone();
        ctx1.send_id_hook = Some(Arc::new(move |_| {
            *contador.lock().unwrap() += 1;
            Ok("ID1".into())
        }));
        files.handle(&ctx1).unwrap();
        files.handle(&ctx1).unwrap(); // con msg_id intenta editar
        assert_eq!(*ids.lock().unwrap(), 1, "la segunda vez se edita");

        // Edición fallida y reenvío imposible: el error se propaga.
        let c2 = Arc::new(Capture::default());
        let mut ctx2 = ctx(&c2, true, &[]);
        ctx2.transport = Some(Arc::new(RecordingTransport::new(None)));
        ctx2.send_id_hook = Some(Arc::new(|_| Ok("ID1".into())));
        files.handle(&ctx2).unwrap();
        ctx2.send_id_hook = None;
        ctx2.send_hook = Some(Arc::new(|_| {
            Err(whatsbot_core::CoreError::Message("sin red".into()))
        }));
        ctx2.edit_hook = Some(Arc::new(|_, _| {
            Err(whatsbot_core::CoreError::Message("sin edición".into()))
        }));
        assert!(files.handle(&ctx2).is_err());
    }

    #[test]
    fn files_orden_y_entradas_raras() {
        assert!(less("a", "B"), "sin distinguir mayúsculas a < b");
        assert!(!less("b", "A"));
        // Mismo nombre sin distinguir mayúsculas: gana el orden de bytes.
        assert!(less("A.txt", "a.txt"));

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"a").unwrap();
        std::fs::write(dir.path().join("A.txt"), b"A").unwrap();
        std::fs::write(dir.path().join("b.txt"), b"b").unwrap();
        std::os::unix::fs::symlink("/no/existe", dir.path().join("roto")).unwrap();
        let nombres: Vec<String> = sorted_entries(dir.path())
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(nombres, vec!["A.txt", "a.txt", "b.txt", "roto"]);

        // La ruta inexistente no rompe.
        assert!(sorted_entries(&dir.path().join("nada")).is_empty());

        // Un enlace roto no tiene tamaño legible.
        let mut session = Session {
            cwd: dir.path().to_path_buf(),
            items: sorted_entries(dir.path()),
            ..Default::default()
        };
        let texto = format_listing(dir.path(), &mut session);
        let linea = texto.lines().find(|l| l.contains("roto")).unwrap();
        assert!(!linea.contains(" ("), "linea={linea:?}");

        // Página fuera de rango se recorta.
        session.page = 99;
        let _ = format_listing(dir.path(), &mut session);
        assert_eq!(session.page, 0);
    }

    #[test]
    fn files_parse_int_prefix() {
        assert_eq!(parse_int_prefix("+5"), 5);
        assert_eq!(parse_int_prefix("-3"), -3);
        assert_eq!(parse_int_prefix(" 7x"), 7);
        assert_eq!(parse_int_prefix("abc"), 0);
    }

    #[test]
    fn files_media_of() {
        let doc = Message {
            document: Some(MediaMessage {
                filename: Some("d.pdf".into()),
                mimetype: Some("application/pdf".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            media_of(&doc),
            Some(("d.pdf".to_string(), "application/pdf".to_string()))
        );
        let img = Message {
            image: Some(MediaMessage {
                mimetype: Some("image/png".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(media_of(&img), Some((String::new(), "image/png".into())));
        let sticker = Message {
            sticker: Some(MediaMessage::default()),
            ..Default::default()
        };
        assert_eq!(media_of(&sticker), Some((String::new(), String::new())));
        for m in [
            Message {
                video: Some(MediaMessage::default()),
                ..Default::default()
            },
            Message {
                audio: Some(MediaMessage::default()),
                ..Default::default()
            },
        ] {
            assert!(media_of(&m).is_some());
        }
        assert_eq!(media_of(&Message::default()), None);
    }

    #[test]
    fn files_descargar_errores() {
        let (files, dir) = setup();
        let base = dir.path().join("files");
        std::os::unix::fs::symlink("/no/existe", base.join("roto")).unwrap();
        let idx_roto = sorted_entries(&base)
            .iter()
            .position(|e| e.name == "roto")
            .unwrap()
            + 1;
        let idx_dir = sorted_entries(&base)
            .iter()
            .position(|e| e.name == "sub")
            .unwrap()
            + 1;

        let c = Arc::new(Capture::default());
        files
            .handle(&ctx(&c, true, &["get", &idx_dir.to_string()]))
            .unwrap();
        files
            .handle(&ctx(&c, true, &["get", &idx_roto.to_string()]))
            .unwrap();
        assert_eq!(
            c.reactions(),
            vec!["❓".to_string(), "⏳".to_string(), "❌".to_string()]
        );

        // Error al enviar el documento.
        let idx_a = sorted_entries(&base)
            .iter()
            .position(|e| e.name == "a.txt")
            .unwrap()
            + 1;
        let c = Arc::new(Capture::default());
        let mut ctx = ctx(&c, true, &["get", &idx_a.to_string()]);
        ctx.send_hook = Some(Arc::new(|_| {
            Err(whatsbot_core::CoreError::Message("sin red".into()))
        }));
        files.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn files_subir_documento() {
        let (files, dir) = setup();
        let base = dir.path().join("files");
        let c = Arc::new(Capture::default());

        // Documento con nombre y mime.
        let mut ctx1 = ctx(&c, true, &["up"]);
        ctx1.download_hook = Some(Arc::new(|_| Ok(b"datos".to_vec())));
        ctx1.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: whatsbot_core::Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_from_me: true,
                ..Default::default()
            },
            message: Message {
                document: Some(MediaMessage {
                    filename: Some("subido.pdf".into()),
                    mimetype: Some("application/pdf".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        files.handle(&ctx1).unwrap();
        assert!(base.join("subido.pdf").exists());
        // Repetir el mismo nombre avisa.
        files.handle(&ctx1).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("⚠️"));

        // Sin nombre ni mime: nombre generado + extensión bin.
        let mut ctx2 = ctx(&c, true, &["up"]);
        ctx2.download_hook = Some(Arc::new(|_| Ok(b"x".to_vec())));
        ctx2.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: whatsbot_core::Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_from_me: true,
                ..Default::default()
            },
            message: Message {
                image: Some(MediaMessage::default()),
                ..Default::default()
            },
        }));
        files.handle(&ctx2).unwrap();
        let generado = std::fs::read_dir(&base)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .find(|n| n.starts_with("file_"))
            .expect("archivo generado");
        assert!(generado.ends_with(".bin"), "generado={generado}");
    }

    #[test]
    fn files_eliminar_y_mover_bordes() {
        let (files, dir) = setup();
        let base = dir.path().join("files");
        std::fs::create_dir_all(base.join("vacia")).unwrap();
        let c = Arc::new(Capture::default());

        // rm inválido.
        files.handle(&ctx(&c, true, &["rm", "99"])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❓"));

        // rm de una carpeta.
        let idx = sorted_entries(&base)
            .iter()
            .position(|e| e.name == "vacia")
            .unwrap()
            + 1;
        files
            .handle(&ctx(&c, true, &["rm", &idx.to_string()]))
            .unwrap();
        assert!(!base.join("vacia").exists());
        assert_eq!(c.reactions().last().map(String::as_str), Some("🗑️"));

        // mv inválido y destino que no es carpeta.
        files.handle(&ctx(&c, true, &["mv"])).unwrap();
        files.handle(&ctx(&c, true, &["mv", "1", "99"])).unwrap();
        let idx_archivo = sorted_entries(&base)
            .iter()
            .position(|e| !e.is_dir)
            .unwrap()
            + 1;
        files
            .handle(&ctx(&c, true, &["mv", "1", &idx_archivo.to_string()]))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❓"));

        // Destino con el mismo nombre: aviso.
        std::fs::create_dir_all(base.join("destino")).unwrap();
        std::fs::write(base.join("destino").join("B.txt"), b"y").unwrap();
        let items = sorted_entries(&base);
        let idx_b = items.iter().position(|e| e.name == "B.txt").unwrap() + 1;
        let idx_dest = items.iter().position(|e| e.name == "destino").unwrap() + 1;
        files
            .handle(&ctx(
                &c,
                true,
                &["mv", &idx_b.to_string(), &idx_dest.to_string()],
            ))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("⚠️"));

        // Error al mover (destino sin permisos de escritura); se usa otro
        // origen para no chocar antes con el aviso de "ya existe".
        // ponytail: como root, 0o500 no deniega escritura; omitir solo la aserción de error
        if !es_root() {
            let idx_a = sorted_entries(&base)
                .iter()
                .position(|e| e.name == "a.txt")
                .unwrap()
                + 1;
            std::fs::set_permissions(base.join("destino"), std::fs::Permissions::from_mode(0o500))
                .unwrap();
            files
                .handle(&ctx(
                    &c,
                    true,
                    &["mv", &idx_a.to_string(), &idx_dest.to_string()],
                ))
                .unwrap();
            assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
        }
        std::fs::set_permissions(base.join("destino"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
    }

    #[test]
    fn files_buscar_crear_y_desconocido() {
        let (files, dir) = setup();
        let base = dir.path().join("files");
        let c = Arc::new(Capture::default());

        // find sin texto y con coincidencias.
        files.handle(&ctx(&c, true, &["find"])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❓"));
        // Con coincidencias el listado queda filtrado (mejora sobre Go, que
        // descartaba el filtro al repintar).
        files.handle(&ctx(&c, true, &["find", "b"])).unwrap();
        let texto = c.texts().last().unwrap().clone();
        assert!(texto.contains("B.txt"), "texto={texto}");
        assert!(!texto.contains("a.txt"), "texto={texto}");

        // mkdir sin nombre y existente.
        files.handle(&ctx(&c, true, &["mkdir"])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❓"));
        files.handle(&ctx(&c, true, &["mkdir", "sub"])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("⚠️"));

        // mkdir con error de permisos (root ignora el modo 0o500).
        if !es_root() {
            std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o500)).unwrap();
            files.handle(&ctx(&c, true, &["mkdir", "nueva"])).unwrap();
            assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
            std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        // Subcomando desconocido: solo repinta.
        let antes = c.texts().len();
        files.handle(&ctx(&c, true, &["zzz"])).unwrap();
        assert_eq!(c.texts().len(), antes + 1);
    }

    #[test]
    fn files_no_sale_de_la_raiz() {
        let (files, dir) = setup();
        let base = dir.path().join("files");
        std::os::unix::fs::symlink("/etc/hostname", base.join("fuera")).unwrap();
        let c = Arc::new(Capture::default());

        // Descargar a través de un symlink que apunta fuera se rechaza.
        let idx = sorted_entries(&base)
            .iter()
            .position(|e| e.name == "fuera")
            .unwrap()
            + 1;
        files
            .handle(&ctx(&c, true, &["get", &idx.to_string()]))
            .unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("🚫"));

        // Crear una carpeta fuera de la raíz se rechaza.
        files
            .handle(&ctx(&c, true, &["mkdir", "../fuera2"]))
            .unwrap();
        assert!(!dir.path().join("fuera2").exists());
        assert_eq!(c.reactions().last().map(String::as_str), Some("🚫"));

        // Subir con nombre que intenta escapar: se guarda solo el nombre base.
        let mut ctx = ctx(&c, true, &["up"]);
        ctx.download_hook = Some(Arc::new(|_| Ok(b"x".to_vec())));
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: whatsbot_core::Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                is_from_me: true,
                ..Default::default()
            },
            message: Message {
                document: Some(MediaMessage {
                    filename: Some("../../evil.txt".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        files.handle(&ctx).unwrap();
        assert!(base.join("evil.txt").exists());
        assert!(!dir.path().join("evil.txt").exists());
    }
}
