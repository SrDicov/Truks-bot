//! `.help` / `.ayuda`: catálogo de comandos generado con el LLM y cacheado.
//! Réplica de `addons/help.go`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use whatsbot_core::{Addon, Context, Result, paths};

use crate::llm::{Llm, LlmRequest};

// Fuentes embebidas generadas por build.rs (equivalente a `//go:embed *.go`).
include!(concat!(env!("OUT_DIR"), "/help_sources.rs"));

const CACHE_VERSION: i32 = 2;

const SYSTEM_PROMPT: &str = r#"Eres el redactor de la ayuda de un bot de WhatsApp. Tu público es una persona cualquiera que NO sabe programar, NO sabe cómo funciona un bot y NO conoce comandos de Linux.

Devuelve ÚNICAMENTE un array JSON válido, sin texto ni bloques markdown, con un objeto por comando o grupo de comandos que hagan lo mismo:
[
  {
    "command": "sa",
    "aliases": ["ss", "audio"],
    "title": "Stickers con sonido",
    "category": "stickers",
    "description": "Una o dos frases muy simples sobre lo que hace, para una persona normal.",
    "how_to": ["Paso corto uno usando {p} si hace falta.", "Paso corto dos."],
    "options": ["crop — recorta en cuadrado", "circular — forma redonda"],
    "examples": ["{p}sa respondiendo a un video", "{p}sa crop 0:02 0:05"],
    "admin_only": false,
    "hidden": false
  }
]

REGLAS ESTRICTAS:
- Usa siempre {p} donde vaya el prefijo del comando (ej: {p}st, {p}yt). Nunca escribas un punto, una exclamación ni una barra fijo delante del comando.
- "command" es el nombre real del comando sin prefijo. "aliases" son los otros nombres que lo invocan.
- "title" máximo 30 caracteres. "description" máximo 2 frases. "how_to" de 1 a 3 pasos. "examples" de 1 a 3.
- En "options" incluye TODOS los subcomandos, modos y opciones reales que el usuario puede pasar; no los recortes. Si el comando tiene muchas, lista hasta unas 12 de forma compacta.
- Si una opción o subcomando tiene versión larga y corta (o sinónimos), muestra SIEMPRE todas juntas separadas por / antes del guion. Ejemplos: crop / c — recorta en cuadrado; estirar / e — estira la imagen al cuadrado; spherical / s — forma redonda; border / b — borde redondeado; reverse / r — reproduce al revés; high / h — más calidad; fluid / f — un 25 % más de movimiento que el formato normal, que no necesita ninguna opción; auto / wave / onda — genera una onda visual desde un audio; vertical / v — formato vertical; horizontal / h — formato horizontal; color / c — mantiene la foto a color.
- El encabezado de la ficha mostrará los alias del comando principal cuando existan; por eso completa siempre "aliases" con todos los nombres cortos y sinónimos reales.
- "category" debe ser exactamente una de estas claves: stickers, downloads, ai, games, utils, groups, admin.
- Marca "admin_only": true en comandos internos de diagnóstico, del servidor o del dueño (debug-st, debug-info, debug-pp, sdebug, sysinfo, sistema, server, fetch, speed, prefix, setprefix, restart, getpp, cor, info, files, repo, git). Marca "hidden": true en los que el usuario normal nunca debe ver.
- Si un límite importa al usuario, exprésalo en lenguaje humano: "videos de hasta 5 segundos", nunca en kilobytes ni nombres de variables.

PROHIBIDO en cualquier texto que devuelvas: ffmpeg, ffprobe, webpmux, yt-dlp, Protobuf, oneof, dual-blob, WebP, EXIF, API, JSON, SQLite, PM2, Linux, variables de entorno, SA_*, *_API_KEY, addon, handler, búsqueda binaria, sesión temporal, errores internos, reacciones técnicas ni palabras en inglés. Tampoco menciones archivos, carpetas ni comandos de terminal.
Si un addon no tiene comandos, responde []."#;

/// Ficha de ayuda de un comando.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpEntry {
    /// Comando principal.
    #[serde(default)]
    pub command: String,
    /// Alias.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Título corto.
    #[serde(default)]
    pub title: String,
    /// Categoría.
    #[serde(default)]
    pub category: String,
    /// Descripción.
    #[serde(default)]
    pub description: String,
    /// Cómo usarlo.
    #[serde(default)]
    pub how_to: Vec<String>,
    /// Opciones.
    #[serde(default)]
    pub options: Vec<String>,
    /// Ejemplos.
    #[serde(default)]
    pub examples: Vec<String>,
    /// Solo administradores.
    #[serde(default)]
    pub admin_only: bool,
    /// Oculto.
    #[serde(default)]
    pub hidden: bool,
}

/// Caché generada.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HelpCacheData {
    /// Versión del esquema.
    #[serde(default)]
    pub version: i32,
    /// Momento de generación (epoch ms).
    #[serde(rename = "generatedAt", default)]
    pub generated_at: i64,
    /// Hash de las fuentes.
    #[serde(rename = "addonsHash", default)]
    pub addons_hash: String,
    /// Fichas.
    #[serde(default)]
    pub entries: Vec<HelpEntry>,
    /// Comando/alias → índice.
    #[serde(rename = "aliasMap", default)]
    pub alias_map: HashMap<String, usize>,
}

/// Categoría fija.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpCategory {
    /// Clave.
    pub key: String,
    /// Nombre visible.
    pub name: String,
    /// Sinónimos.
    pub matches: Vec<String>,
    /// Solo admin.
    pub admin: bool,
}

fn categories() -> Vec<HelpCategory> {
    let mk = |key: &str, name: &str, matches: &[&str], admin: bool| HelpCategory {
        key: key.into(),
        name: name.into(),
        matches: matches.iter().map(|m| m.to_string()).collect(),
        admin,
    };
    vec![
        mk(
            "stickers",
            "🎨 Stickers y Multimedia",
            &["stickers", "sticker", "multimedia", "imagenes", "gif"],
            false,
        ),
        mk(
            "downloads",
            "📥 Descargas",
            &["descargas", "descarga", "downloads", "descargar"],
            false,
        ),
        mk(
            "ai",
            "🤖 IA y Texto",
            &["ia", "texto", "ai", "chat", "traduccion"],
            false,
        ),
        mk(
            "games",
            "🎮 Juegos y Diversión",
            &["juegos", "juego", "games", "diversion"],
            false,
        ),
        mk(
            "utils",
            "🛠️ Utilidades",
            &["utilidades", "utils", "utiles", "herramientas"],
            false,
        ),
        mk(
            "groups",
            "🛡️ Grupos y Moderación",
            &["grupos", "moderacion", "grupo"],
            false,
        ),
        mk(
            "admin",
            "⚙️ Administración",
            &["admin", "administracion"],
            true,
        ),
    ]
}

const INTERNAL_COMMANDS: [&str; 19] = [
    "debug",
    "debug-st",
    "debugpp",
    "debug-pp",
    "debug-info",
    "sdebug",
    "sysinfo",
    "sistema",
    "server",
    "fetch",
    "speed",
    "prefix",
    "setprefix",
    "getpp",
    "restart",
    "looger",
    "cor",
    "info",
    "files",
];

/// Normaliza texto (minúsculas, sin acentos, solo letras/números).
pub fn normalize(s: &str) -> String {
    s.to_lowercase()
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn category_by_key(key: &str) -> Option<HelpCategory> {
    let q = normalize(key);
    for category in categories() {
        if normalize(&category.key) == q || normalize(&category.name) == q {
            return Some(category);
        }
        if category.matches.iter().any(|m| normalize(m) == q) {
            return Some(category);
        }
    }
    None
}

/// Resuelve una categoría por clave, nombre, alias o subcadena.
pub fn resolve_category(query: &str) -> Option<HelpCategory> {
    let q = normalize(query);
    if q.is_empty() {
        return None;
    }
    for category in categories() {
        if normalize(&category.key) == q || normalize(&category.name) == q {
            return Some(category);
        }
        if category.matches.iter().any(|m| normalize(m) == q) {
            return Some(category);
        }
    }
    for category in categories() {
        let full = normalize(&category.name);
        if full.contains(&q) || q.contains(&full) {
            return Some(category);
        }
    }
    None
}

/// Categoría canónica (`utils` si no existe).
pub fn canonical_category(raw: &str) -> String {
    category_by_key(raw)
        .map(|c| c.key)
        .unwrap_or_else(|| "utils".to_string())
}

/// Emoji de la categoría.
pub fn category_emoji(key: &str) -> String {
    match category_by_key(key) {
        Some(c) => match c.name.find(' ') {
            Some(i) if i > 0 => c.name[..i].to_string(),
            _ => c.name,
        },
        None => "🤖".to_string(),
    }
}

/// `true` si el comando es interno.
pub fn is_internal(command: &str) -> bool {
    INTERNAL_COMMANDS.contains(&normalize(command).as_str())
}

/// Limpia un nombre de comando.
pub fn clean_command(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .trim_start_matches(['.', '!', '/'])
        .to_string()
}

/// Recorta y limpia una lista de textos.
pub fn limit(list: &[String], max: usize) -> Vec<String> {
    list.iter()
        .take(max)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Normaliza una ficha.
pub fn normalize_entry(mut entry: HelpEntry) -> HelpEntry {
    entry.command = clean_command(&entry.command);
    entry.aliases = entry.aliases.iter().map(|a| clean_command(a)).collect();
    entry.title = entry.title.trim().to_string();
    entry.description = entry.description.trim().to_string();
    entry.category = canonical_category(&entry.category);
    entry.how_to = limit(&entry.how_to, 3);
    entry.options = limit(&entry.options, 12);
    entry.examples = limit(&entry.examples, 3);
    if entry.title.is_empty() {
        entry.title = entry.command.clone();
    }
    if entry.description.is_empty() {
        entry.description = apply_prefix(
            &format!("Muestra lo que puedes hacer con {{p}}{}.", entry.command),
            ".",
        );
    }
    if is_internal(&entry.command) || entry.category == "admin" {
        entry.admin_only = true;
    }
    entry
}

/// Construye el mapa de alias.
pub fn build_alias_map(entries: &[HelpEntry]) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for (i, entry) in entries.iter().enumerate() {
        for key in std::iter::once(&entry.command).chain(entry.aliases.iter()) {
            let k = normalize(key);
            if k.is_empty() {
                continue;
            }
            out.insert(k.clone(), i);
            out.insert(format!(".{k}"), i);
        }
    }
    out
}

/// `true` si el comando está vivo.
pub fn command_exists(command: &str, live: &[String]) -> bool {
    let c = normalize(command);
    live.iter().any(|l| normalize(l) == c)
}

/// Parsea el JSON devuelto por el LLM limpiando fences.
pub fn parse_llm_entries(content: &str) -> std::result::Result<Vec<HelpEntry>, serde_json::Error> {
    let content = content.replace("```json", "").replace("```", "");
    let content = content.trim().to_string();
    let content = match (content.find('['), content.rfind(']')) {
        (Some(i), Some(j)) if j > i => &content[i..=j],
        _ => &content,
    };
    serde_json::from_str(content)
}

/// Aplica el prefijo a los `{p}`.
pub fn apply_prefix(text: &str, prefix: &str) -> String {
    let prefix = if prefix.is_empty() { "." } else { prefix };
    text.replace("{p}", prefix)
}

/// Etiqueta del comando con prefijo.
pub fn command_label(command: &str, prefix: &str) -> String {
    apply_prefix(&format!("{{p}}{command}"), prefix)
}

fn entries_in_category(
    data: &HelpCacheData,
    cat: &HelpCategory,
    include_admin: bool,
) -> Vec<HelpEntry> {
    data.entries
        .iter()
        .filter(|e| !e.hidden && (!e.admin_only || include_admin))
        .filter(|e| !(cat.key == "admin" && !e.admin_only))
        .filter(|e| canonical_category(&e.category) == cat.key)
        .cloned()
        .collect()
}

/// Menú general.
pub fn render_menu(data: &HelpCacheData, prefix: &str) -> String {
    let mut out = String::from("📖 Comandos del bot");
    for cat in categories() {
        if cat.admin {
            continue;
        }
        let entries = entries_in_category(data, &cat, false);
        if entries.is_empty() {
            continue;
        }
        let labels: Vec<String> = entries
            .iter()
            .map(|e| command_label(&e.command, prefix))
            .collect();
        out.push_str(&format!("\n\n{}\n{}", cat.name, labels.join(" • ")));
    }
    out.push_str(&format!(
        "\n\n{}",
        apply_prefix(
            "💡 Escribe {p}help <comando> para ver cómo usarlo (ej: {p}help st).",
            prefix
        )
    ));
    out.push_str(&format!(
        "\n{}",
        apply_prefix(
            "📂 También puedes ver una categoría: {p}help stickers.",
            prefix
        )
    ));
    out
}

/// Menú de una categoría.
pub fn render_category(data: &HelpCacheData, prefix: &str, cat: &HelpCategory) -> String {
    let entries = entries_in_category(data, cat, true);
    let mut out = cat.name.clone();
    if entries.is_empty() {
        out.push_str("\n\nAún no hay comandos en esta categoría.");
    } else {
        for entry in &entries {
            out.push_str(&format!(
                "\n{} — {}",
                command_label(&entry.command, prefix),
                entry.title
            ));
        }
    }
    out.push_str(&format!(
        "\n\n{}",
        apply_prefix("💡 Escribe {p}help <comando> para ver cómo usarlo.", prefix)
    ));
    out
}

/// Ficha de un comando.
pub fn render_entry(entry: &HelpEntry, prefix: &str) -> String {
    let mut out = format!(
        "{} {}",
        category_emoji(&entry.category),
        command_label(&entry.command, prefix)
    );
    let aliases: Vec<String> = entry
        .aliases
        .iter()
        .filter(|a| **a != entry.command)
        .map(|a| command_label(a, prefix))
        .collect();
    if !aliases.is_empty() {
        out.push_str(&format!(" (también: {})", aliases.join(", ")));
    }
    out.push_str(&format!(" — {}", entry.title));
    if !entry.description.is_empty() {
        out.push('\n');
        out.push_str(&apply_prefix(&entry.description, prefix));
    }
    if !entry.how_to.is_empty() {
        out.push_str("\n\nCómo usarlo:");
        for step in &entry.how_to {
            out.push_str(&format!("\n• {}", apply_prefix(step, prefix)));
        }
    }
    if !entry.options.is_empty() {
        out.push_str("\n\nOpciones útiles:");
        for option in &entry.options {
            out.push_str(&format!("\n• {}", apply_prefix(option, prefix)));
        }
    }
    if !entry.examples.is_empty() {
        out.push_str("\n\nEjemplos:");
        for example in &entry.examples {
            out.push_str(&format!("\n• {}", apply_prefix(example, prefix)));
        }
    }
    out
}

/// Resultado de resolver una consulta.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HelpResolution {
    /// Índice de ficha (-1 si no hay).
    pub entry_index: i64,
    /// Categoría resuelta.
    pub category: Option<HelpCategory>,
}

/// Prioriza comandos y alias sobre categorías.
pub fn resolve_query(data: &HelpCacheData, query: &str) -> HelpResolution {
    let key = normalize(query);
    if let Some(idx) = data.alias_map.get(&key) {
        if *idx < data.entries.len() {
            return HelpResolution {
                entry_index: *idx as i64,
                category: None,
            };
        }
    }
    if let Some(cat) = resolve_category(query) {
        return HelpResolution {
            entry_index: -1,
            category: Some(cat),
        };
    }
    HelpResolution {
        entry_index: -1,
        category: None,
    }
}

/// Respuesta para consultas desconocidas.
pub fn render_unknown(query: &str, prefix: &str) -> String {
    format!(
        "❓ No encontré ayuda para \"{query}\".\n{}",
        apply_prefix(
            "💡 Escribe {p}help para ver todo lo que puedes hacer.",
            prefix
        )
    )
}

/// Orden de la categoría.
pub fn category_order(key: &str) -> usize {
    categories()
        .iter()
        .position(|c| c.key == key)
        .unwrap_or_else(|| categories().len())
}

/// Addon de ayuda.
pub struct Help {
    cache_path: PathBuf,
    src_dir: Option<PathBuf>,
    api_url: String,
    live_commands: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    llm: Llm,
    data: Mutex<Option<HelpCacheData>>,
}

impl Help {
    /// Addon con valores reales.
    pub fn new() -> Self {
        Self {
            cache_path: paths::data_path(&["help_cache.json"]),
            src_dir: None,
            api_url: "https://api.deepseek.com/v1/chat/completions".into(),
            live_commands: Arc::new(Vec::new),
            llm: Llm::new(),
            data: Mutex::new(None),
        }
    }

    /// Addon con caché, fuentes y comandos vivos inyectados (tests).
    pub fn with(cache_path: impl Into<PathBuf>, src_dir: Option<PathBuf>) -> Self {
        Self {
            cache_path: cache_path.into(),
            src_dir,
            api_url: "https://api.deepseek.com/v1/chat/completions".into(),
            live_commands: Arc::new(Vec::new),
            llm: Llm::new(),
            data: Mutex::new(None),
        }
    }

    /// Sustituye el LLM (tests).
    pub fn with_llm(mut self, llm: Llm) -> Self {
        self.llm = llm;
        self
    }

    /// Sustituye la URL de la API de respaldo (tests).
    pub fn with_api_url(mut self, url: impl Into<String>) -> Self {
        self.api_url = url.into();
        self
    }

    /// Sustituye la lista de comandos vivos (tests).
    pub fn with_live_commands(
        mut self,
        live: impl Fn() -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        self.live_commands = Arc::new(live);
        self
    }

    /// Ruta de la caché.
    pub fn cache_path(&self) -> &std::path::Path {
        &self.cache_path
    }

    /// Fuentes a analizar: directorio alternativo o las embebidas.
    pub fn sources(&self) -> Result<Vec<(String, String)>> {
        if let Some(dir) = &self.src_dir {
            let mut out = Vec::new();
            let entries = std::fs::read_dir(dir)?;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if entry.path().is_dir() || !is_analyzed(&name) {
                    continue;
                }
                let Ok(code) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                out.push((name, code));
            }
            return Ok(out);
        }
        Ok(SOURCES
            .iter()
            .filter(|(name, _)| is_analyzed(name))
            .map(|(name, code)| (name.to_string(), code.to_string()))
            .collect())
    }

    /// Hash md5 estable de las fuentes analizadas.
    pub fn compute_hash(&self) -> Result<String> {
        let sources = self.sources()?;
        let mut buf: Vec<u8> = Vec::new();
        for (name, code) in sources {
            buf.extend_from_slice(format!("{name}:{}:", code.len()).as_bytes());
            buf.extend_from_slice(code.as_bytes());
        }
        Ok(format!("{:x}", md5::compute(&buf)))
    }

    /// Carga la caché de disco (solo la versión vigente).
    pub fn load_cache(&self) -> Option<HelpCacheData> {
        let raw = std::fs::read(&self.cache_path).ok()?;
        let mut data: HelpCacheData = serde_json::from_slice(&raw).ok()?;
        if data.version != CACHE_VERSION {
            return None;
        }
        if data.alias_map.is_empty() {
            data.alias_map = build_alias_map(&data.entries);
        }
        Some(data)
    }

    #[cfg(test)]
    fn analyze_file(&self, code: &str) -> Result<Vec<HelpEntry>> {
        self.analyze_sources(&[("addon.rs".to_string(), code.to_string())])
    }

    /// Analiza varios ficheros en una sola petición (menos llamadas y más rápidas).
    fn analyze_sources(&self, sources: &[(String, String)]) -> Result<Vec<HelpEntry>> {
        let mut texto = String::new();
        for (name, code) in sources {
            texto.push_str(&format!("### Archivo: {name}\n{code}\n\n"));
        }
        let content = self.llm.chat(&LlmRequest {
            messages: vec![
                serde_json::json!({"role": "system", "content": SYSTEM_PROMPT}),
                serde_json::json!({"role": "user", "content": format!("Código de los addons:\n\n{texto}")}),
            ],
            temperature: Some(0.2),
            timeout: Some(std::time::Duration::from_secs(300)),
            fallback_url: self.api_url.clone(),
            fallback_model: crate::llm::FALLBACK_MODEL.into(),
            ..Default::default()
        })?;
        parse_llm_entries(&content)
            .map_err(|err| whatsbot_core::CoreError::Message(err.to_string()))
    }

    /// Genera (o reutiliza) la caché.
    pub fn generate_cache(&self, force: bool) -> Result<HelpCacheData> {
        if !force {
            if let Some(data) = whatsbot_core::lock(&self.data).clone() {
                return Ok(data);
            }
        }
        if !self.llm.available() {
            return Err(whatsbot_core::CoreError::Message(
                "configura LLM_BASE_URL/LLM_API_KEY o DEEPSEEK_API_KEY".into(),
            ));
        }
        let hash = self.compute_hash()?;
        if !force {
            if let Some(data) = whatsbot_core::lock(&self.data).as_ref() {
                if data.addons_hash == hash {
                    return Ok(data.clone());
                }
            }
        }

        let sources = self.sources()?;
        let live = (self.live_commands)();
        let mut entries: Vec<HelpEntry> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

        // Pocas llamadas al LLM: se agrupan las fuentes en lotes.
        const LOTE_MAX: usize = 400_000;
        let mut lotes: Vec<Vec<(String, String)>> = Vec::new();
        let mut lote: Vec<(String, String)> = Vec::new();
        let mut tamano = 0usize;
        for (name, code) in sources {
            tamano += name.len() + code.len();
            lote.push((name, code));
            if tamano >= LOTE_MAX {
                lotes.push(std::mem::take(&mut lote));
                tamano = 0;
            }
        }
        if !lote.is_empty() {
            lotes.push(lote);
        }

        let mut hubo_error = false;
        for lote in lotes {
            let parsed = match self.analyze_sources(&lote) {
                Ok(parsed) => parsed,
                Err(err) => {
                    tracing::error!(error = %err, "Error generando ayuda");
                    hubo_error = true;
                    continue;
                }
            };
            for entry in parsed {
                let entry = normalize_entry(entry);
                if entry.command.is_empty()
                    || seen.contains(&entry.command)
                    || !command_exists(&entry.command, &live)
                {
                    continue;
                }
                seen.insert(entry.command.clone());
                entries.push(entry);
            }
        }
        if entries.is_empty() && hubo_error {
            return Err(whatsbot_core::CoreError::Message(
                "no se pudo generar la ayuda con el LLM".into(),
            ));
        }
        entries.sort_by(|a, b| {
            let (pa, pb) = (category_order(&a.category), category_order(&b.category));
            pa.cmp(&pb).then_with(|| a.command.cmp(&b.command))
        });

        let alias_map = build_alias_map(&entries);
        let data = HelpCacheData {
            version: CACHE_VERSION,
            generated_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            addons_hash: hash,
            entries,
            alias_map,
        };
        *whatsbot_core::lock(&self.data) = Some(data.clone());
        paths::write_json(&self.cache_path, &data)?;
        Ok(data)
    }
}

impl Default for Help {
    fn default() -> Self {
        Self::new()
    }
}

fn is_analyzed(name: &str) -> bool {
    name.ends_with(".rs") && name != "help.rs" && !name.ends_with("_test.rs")
}

impl Addon for Help {
    fn commands(&self) -> Vec<String> {
        vec!["help".into(), "ayuda".into(), "menu".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let prefix = if ctx.prefix.is_empty() {
            ".".to_string()
        } else {
            ctx.prefix.clone()
        };
        let sub = ctx
            .args
            .first()
            .map(|a| a.to_lowercase())
            .unwrap_or_default();

        if sub == "update" || sub == "--update" || sub == "-u" {
            let _ = ctx.react("⏳");
            let _ = std::fs::remove_file(&self.cache_path);
            *whatsbot_core::lock(&self.data) = None;
            match self.generate_cache(true) {
                Err(err) => {
                    tracing::error!(error = %err, "error actualizando ayuda");
                    let _ = ctx.send_quoted(
                        &whatsbot_core::Message::text(
                            "❌ No pude actualizar la ayuda ahora mismo.",
                        ),
                        ctx.message.as_deref(),
                    );
                    let _ = ctx.react("❌");
                }
                Ok(_) => {
                    let _ = ctx.send_quoted(
                        &whatsbot_core::Message::text("✅ La ayuda ya está al día."),
                        ctx.message.as_deref(),
                    );
                    let _ = ctx.react("✅");
                }
            }
            return Ok(());
        }

        // Se suelta el guard antes del match: generate_cache vuelve a bloquear.
        let cacheado = whatsbot_core::lock(&self.data).clone();
        let data = match cacheado {
            Some(data) => data,
            None => match self.load_cache() {
                Some(data) => {
                    *whatsbot_core::lock(&self.data) = Some(data.clone());
                    data
                }
                None => {
                    let _ = ctx.react("⏳");
                    match self.generate_cache(false) {
                        Ok(data) => data,
                        Err(_) => {
                            // Sin LLM: al menos lista los comandos registrados.
                            let mut cmds = (self.live_commands)();
                            cmds.sort();
                            cmds.dedup();
                            let lista = cmds
                                .iter()
                                .map(|cmd| format!("• {prefix}{cmd}"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            return ctx.send_text(&format!(
                                "📖 *Comandos disponibles ({})*\n\n{lista}",
                                cmds.len()
                            ));
                        }
                    }
                }
            },
        };

        if sub.is_empty() {
            ctx.send_quoted(
                &whatsbot_core::Message::text(render_menu(&data, &prefix)),
                ctx.message.as_deref(),
            )?;
            return ctx.react("📖");
        }

        let res = resolve_query(&data, &sub);
        if res.entry_index >= 0 {
            let entry = &data.entries[res.entry_index as usize];
            ctx.send_quoted(
                &whatsbot_core::Message::text(render_entry(entry, &prefix)),
                ctx.message.as_deref(),
            )?;
            return ctx.react("ℹ️");
        }
        if let Some(cat) = res.category {
            ctx.send_quoted(
                &whatsbot_core::Message::text(render_category(&data, &prefix, &cat)),
                ctx.message.as_deref(),
            )?;
            return ctx.react("📂");
        }

        let _ = ctx.send_quoted(
            &whatsbot_core::Message::text(render_unknown(
                ctx.args.first().map(String::as_str).unwrap_or(""),
                &prefix,
            )),
            ctx.message.as_deref(),
        );
        ctx.react("❓")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;

    fn entries() -> Vec<HelpEntry> {
        vec![
            HelpEntry {
                command: "sa".into(),
                aliases: vec!["sticker".into(), "s".into()],
                title: "Stickers con sonido".into(),
                category: "stickers".into(),
                description: "Crea stickers que reproducen audio al tocarlos.".into(),
                how_to: vec![
                    "Responde a un video corto con {p}sa".into(),
                    "O envía una foto con {p}sa y luego el audio".into(),
                ],
                options: vec![
                    "crop — recorta en cuadrado".into(),
                    "circular — forma redonda".into(),
                ],
                examples: vec![
                    "{p}sa (respondiendo a un video)".into(),
                    "{p}sa crop 0:02 0:05".into(),
                ],
                ..Default::default()
            },
            HelpEntry {
                command: "yt".into(),
                title: "Videos de YouTube".into(),
                category: "downloads".into(),
                description: "Descarga un video para compartirlo.".into(),
                examples: vec!["{p}yt <enlace>".into()],
                ..Default::default()
            },
            HelpEntry {
                command: "dado".into(),
                title: "Tirar dados".into(),
                category: "games".into(),
                description: "Tira dados y muestra el resultado.".into(),
                ..Default::default()
            },
            HelpEntry {
                command: "debug-st".into(),
                title: "Diagnóstico interno".into(),
                category: "admin".into(),
                description: "Revisión interna del bot.".into(),
                admin_only: true,
                ..Default::default()
            },
            HelpEntry {
                command: "secreto".into(),
                title: "Oculto".into(),
                category: "utils".into(),
                description: "No visible.".into(),
                hidden: true,
                ..Default::default()
            },
            HelpEntry {
                command: "st".into(),
                aliases: vec!["sticker".into(), "s".into()],
                title: "Crear stickers".into(),
                category: "stickers".into(),
                description: "Convierte fotos o videos en stickers.".into(),
                how_to: vec!["Envía una foto con {p}st".into()],
                examples: vec!["{p}st".into()],
                ..Default::default()
            },
        ]
    }

    fn data() -> HelpCacheData {
        let entries = entries();
        HelpCacheData {
            version: CACHE_VERSION,
            generated_at: 1,
            addons_hash: "abc".into(),
            alias_map: build_alias_map(&entries),
            entries,
        }
    }

    #[test]
    fn help_commands() {
        assert_eq!(
            Help::new().commands(),
            vec!["help".to_string(), "ayuda".to_string(), "menu".to_string()]
        );
    }

    #[test]
    fn help_compute_hash_cambia_con_el_contenido() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("uno.rs"), "// uno").unwrap();
        let help = Help::with(
            dir.path().join("cache.json"),
            Some(dir.path().to_path_buf()),
        );

        let h1 = help.compute_hash().unwrap();
        std::fs::write(dir.path().join("uno.rs"), "// uno más contenido").unwrap();
        let h2 = help.compute_hash().unwrap();
        assert_ne!(h1, h2, "el hash debe cambiar cuando cambia el código");

        std::fs::write(dir.path().join("help.rs"), "// distinto").unwrap();
        std::fs::write(dir.path().join("x_test.rs"), "// test").unwrap();
        let h3 = help.compute_hash().unwrap();
        assert_eq!(h3, h2, "help.rs y *_test.rs no deben afectar al hash");
    }

    #[test]
    fn help_load_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("help_cache.json");
        paths::write_json(&path, &data()).unwrap();
        let help = Help::with(&path, None);

        let loaded = help.load_cache().expect("caché válida");
        assert_eq!(loaded.version, CACHE_VERSION);
        assert_eq!(loaded.entries.len(), 6);
        assert_eq!(loaded.alias_map["sa"], 0);
        assert_eq!(loaded.alias_map[".sticker"], 5);

        let old = r#"{"generatedAt":1,"addonsHash":"abc","groups":[{"commands":[".dado"],"preview":"dado","technical":"t"}],"aliasMap":{}}"#;
        std::fs::write(&path, old).unwrap();
        assert!(
            help.load_cache().is_none(),
            "una caché anterior a v2 se regenera"
        );

        std::fs::write(&path, "{roto").unwrap();
        assert!(
            help.load_cache().is_none(),
            "una caché inválida devuelve None"
        );
    }

    #[test]
    fn help_parse_llm_json_limpieza() {
        let contenido = "Aquí tienes:\n```json\n[{\"command\":\".SA\",\"aliases\":[\".s\"],\"title\":\"Prueba\",\"category\":\"inventada\",\"description\":\"Hace algo.\",\"how_to\":[\"Usa {p}sa\"],\"options\":[],\"examples\":[\"{p}sa\"]}]\n```\nFin.";
        let parsed = parse_llm_entries(contenido).unwrap();
        assert_eq!(parsed.len(), 1);
        let entry = normalize_entry(parsed[0].clone());
        assert_eq!(entry.command, "sa");
        assert_eq!(entry.category, "utils");
        assert_eq!(entry.aliases[0], "s");
        assert!(parse_llm_entries("no es json").is_err());
    }

    fn help_con_llm(api_url: String, cache: std::path::PathBuf) -> Help {
        let llm = Llm::with(
            reqwest::blocking::Client::builder().build().unwrap(),
            crate::llm::LlmConfig::default(),
        );
        Help::with(cache, None).with_llm(llm).with_api_url(api_url)
    }

    #[test]
    fn help_analyze_file() {
        let contenido = r#"```json
[{"command":"demo","aliases":["d"],"title":"Demo","category":"utils","description":"Hace algo simple.","how_to":["Escribe {p}demo"],"options":[],"examples":["{p}demo"]}]
```"#;
        let (server, _h) = serve_many(1, move |_| {
            Response::ok(
                "application/json",
                serde_json::json!({"choices":[{"message":{"content": contenido}}]})
                    .to_string()
                    .into_bytes(),
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let help = help_con_llm(server, dir.path().join("cache.json"));
        let parsed = help.analyze_file("// commands: demo, d").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].command, "demo");
        assert_eq!(parsed[0].title, "Demo");
        assert_eq!(parsed[0].aliases, vec!["d".to_string()]);
    }

    #[test]
    fn help_analyze_file_error_http() {
        let (server, _h) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        let dir = tempfile::tempdir().unwrap();
        let help = help_con_llm(server, dir.path().join("cache.json"));
        let err = help.analyze_file("code").unwrap_err();
        assert!(err.to_string().contains("500"), "err={err}");
    }

    #[test]
    fn help_limpia_comandos_borrados_al_actualizar() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sa.rs"), "// sa").unwrap();
        let cache = tempfile::tempdir().unwrap().path().join("help_cache.json");

        let (server, _h) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                serde_json::json!({"choices":[{"message":{"content":"[{\"command\":\"sa\",\"title\":\"Stickers con sonido\",\"category\":\"stickers\",\"description\":\"Crea stickers con audio.\"},{\"command\":\"borrado\",\"title\":\"Ya no existe\",\"category\":\"utils\",\"description\":\"Este comando se eliminó.\"}]"}}]})
                    .to_string()
                    .into_bytes(),
            )
        });

        let llm = Llm::with(
            reqwest::blocking::Client::builder().build().unwrap(),
            crate::llm::LlmConfig {
                deepseek_key: "prueba".into(),
                ..Default::default()
            },
        );
        let help = Help::with(&cache, Some(dir.path().to_path_buf()))
            .with_llm(llm)
            .with_api_url(server)
            .with_live_commands(|| vec!["sa".to_string(), "other".to_string()]);

        let data = help.generate_cache(true).unwrap();
        assert_eq!(data.entries.len(), 1);
        assert_eq!(data.entries[0].command, "sa");
        assert!(!data.alias_map.contains_key("borrado"));
        assert_eq!(data.version, CACHE_VERSION);
    }

    #[test]
    fn help_apply_prefix() {
        for prefix in ["!", ".", "/"] {
            assert_eq!(
                apply_prefix("{p}sa y {p}help", prefix),
                format!("{prefix}sa y {prefix}help")
            );
        }
        assert_eq!(apply_prefix("{p}sa", ""), ".sa");
    }

    #[test]
    fn help_render_menu_oculta_admin() {
        let menu = render_menu(&data(), "!");
        for want in [
            "📖 Comandos del bot",
            "🎨 Stickers y Multimedia",
            "!sa",
            "!yt",
            "!dado",
            "💡 Escribe !help <comando>",
            "📂 También puedes ver una categoría: !help stickers",
        ] {
            assert!(menu.contains(want), "falta {want:?} en el menú:\n{menu}");
        }
        for hidden in ["!debug-st", "!secreto", "⚙️ Administración"] {
            assert!(
                !menu.contains(hidden),
                "el menú no debe contener {hidden:?}"
            );
        }
    }

    #[test]
    fn help_render_category() {
        let data = data();
        let cat = resolve_category("juegos").expect("juegos");
        assert_eq!(cat.key, "games");
        let got = render_category(&data, "!", &cat);
        assert!(got.contains("🎮 Juegos y Diversión"));
        assert!(got.contains("!dado — Tirar dados"));

        let cat = resolve_category("descargas").expect("descargas");
        assert_eq!(cat.key, "downloads");
        assert!(render_category(&data, ".", &cat).contains(".yt — Videos de YouTube"));

        let cat = resolve_category("admin").expect("admin");
        assert!(cat.admin);
        let got = render_category(&data, "!", &cat);
        assert!(got.contains("!debug-st — Diagnóstico interno"));
        assert!(!got.contains("!sa"));
    }

    #[test]
    fn help_busqueda_por_comando_alias_y_categoria() {
        let data = data();
        for (query, want) in [("sa", "sa"), ("sticker", "st"), ("s", "st"), ("st", "st")] {
            let idx = data.alias_map[&normalize(query)];
            assert_eq!(data.entries[idx].command, want, "búsqueda {query:?}");
        }
        for query in [
            "stickers",
            "STICKERS Y MULTIMEDIA",
            "juegos",
            "descargas",
            "admin",
        ] {
            assert!(
                resolve_category(query).is_some(),
                "no se resolvió {query:?}"
            );
        }
        assert!(resolve_category("noexiste").is_none());
    }

    #[test]
    fn help_render_entry_plantilla() {
        let got = render_entry(&entries()[0], "!");
        for want in [
            "🎨 !sa (también: !sticker, !s) — Stickers con sonido",
            "Crea stickers que reproducen audio al tocarlos.",
            "Cómo usarlo:",
            "• Responde a un video corto con !sa",
            "Opciones útiles:",
            "• crop — recorta en cuadrado",
            "Ejemplos:",
            "• !sa crop 0:02 0:05",
        ] {
            assert!(got.contains(want), "falta {want:?} en la ficha:\n{got}");
        }
        assert!(!got.contains("{p}"), "quedó un marcador sin reemplazar");
    }

    #[test]
    fn help_render_unknown() {
        let got = render_unknown("nope", "/");
        assert!(got.contains("❓ No encontré ayuda para \"nope\"."));
        assert!(got.contains("/help"));
    }

    #[test]
    fn help_sources_embebidas() {
        let help = Help::with("cache.json", None);
        let sources = help.sources().unwrap();
        assert!(!sources.is_empty(), "no se embebió ninguna fuente");
        for (name, code) in &sources {
            assert_ne!(name, "help.rs");
            assert!(!name.ends_with("_test.rs"));
            assert!(!code.is_empty());
        }
        assert!(
            sources.iter().any(|(name, _)| name == "sa.rs"),
            "faltó sa.rs"
        );
        assert!(help.compute_hash().is_ok());
    }

    #[test]
    fn help_prioridad_comando_sobre_categoria() {
        let data = data();
        let res = resolve_query(&data, "st");
        assert!(res.category.is_none());
        assert!(res.entry_index >= 0);
        assert_eq!(data.entries[res.entry_index as usize].command, "st");

        let ficha = render_entry(&data.entries[res.entry_index as usize], "!");
        assert!(ficha.contains("!st (también: !sticker, !s) — Crear stickers"));
        assert!(!ficha.contains("🎨 Stickers y Multimedia\n"));

        let cat = resolve_query(&data, "stickers");
        let texto = render_category(
            &data,
            "!",
            res.category.as_ref().unwrap_or(&cat.category.unwrap()),
        );
        assert!(texto.contains("🎨 Stickers y Multimedia"));
        assert!(!texto.contains("(también:"));
    }

    #[test]
    fn help_opciones_largas_y_cortas() {
        let opciones: Vec<String> = [
            "crop / c — recorta en cuadrado",
            "estirar / e — estira la imagen al cuadrado",
            "spherical / s — forma redonda",
            "border / b — borde redondeado",
            "reverse / r — reproduce al revés",
            "high / h — más calidad",
            "auto / wave / onda — genera una onda visual desde un audio",
            "vertical / v — formato vertical",
            "horizontal / h — formato horizontal",
            "color / c — mantiene la foto a color",
            "audio — saca el audio de un sticker",
            "invertir — invierte los colores",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let entry = normalize_entry(HelpEntry {
            command: "st".into(),
            options: opciones.clone(),
            ..Default::default()
        });
        assert_eq!(entry.options.len(), opciones.len(), "opciones recortadas");

        let ficha = render_entry(&entry, "!");
        assert!(ficha.contains("• crop / c — recorta en cuadrado"));
        assert!(ficha.contains("• auto / wave / onda — genera una onda visual desde un audio"));
        assert!(SYSTEM_PROMPT.contains("crop / c — recorta en cuadrado"));
        assert!(!SYSTEM_PROMPT.contains("máximo 6"));
        let _ = Arc::new(Capture::default());
    }

    #[test]
    fn help_sin_llm_lista_comandos() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("help_cache.json");
        let help = Help::with(&cache, None)
            .with_llm(Llm::with(
                reqwest::blocking::Client::builder().build().unwrap(),
                crate::llm::LlmConfig::default(),
            ))
            .with_live_commands(|| vec!["sa".to_string(), "ping".to_string()]);
        let c = Arc::new(crate::testutil::Capture::default());
        help.handle(&c.ctx("ayuda", &[])).unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("Comandos disponibles"), "{textos:?}");
        assert!(textos[0].contains(".sa"), "{textos:?}");
        assert!(textos[0].contains(".ping"), "{textos:?}");
    }
}
