//! Configuración de prefijos en `assets/config.json`, réplica de `internal/config`.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::paths::write_atomic;

/// Prefijos por defecto del bot.
pub fn default_prefixes() -> Vec<String> {
    vec![",".into(), "!".into(), "/".into()]
}

/// Contenido de `assets/config.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Prefijos de comando.
    #[serde(default)]
    pub prefixes: Vec<String>,
}

impl Config {
    /// Configuración con los prefijos por defecto.
    pub fn new() -> Self {
        Self {
            prefixes: default_prefixes(),
        }
    }

    /// Garantiza que siempre haya prefijos utilizables.
    fn normalize(&mut self) {
        if self.prefixes.is_empty() {
            self.prefixes = default_prefixes();
        }
    }
}

/// Lee el archivo indicado. Si no existe lo crea con los defaults.
///
/// Un JSON inválido no impide arrancar: devuelve los prefijos por defecto y el
/// error de parseo, igual que el original.
pub fn load(path: &Path) -> (Config, Option<CoreError>) {
    let cfg = Config::new();

    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return match save(path, Some(&cfg)) {
                Ok(()) => (cfg, None),
                Err(err) => (cfg, Some(err)),
            };
        }
        Err(err) => return (cfg, Some(err.into())),
    };

    match serde_json::from_slice::<Config>(&raw) {
        Ok(mut parsed) => {
            parsed.normalize();
            (parsed, None)
        }
        Err(err) => (
            cfg,
            Some(CoreError::Message(format!("config.json inválido: {err}"))),
        ),
    }
}

/// Escribe la configuración con indentación de 2 espacios y salto final.
/// Con `None` escribe los valores por defecto.
pub fn save(path: &Path, cfg: Option<&Config>) -> Result<()> {
    let mut cfg = cfg.cloned().unwrap_or_else(Config::new);
    cfg.normalize();

    let mut raw = serde_json::to_vec_pretty(&cfg)?;
    raw.push(b'\n');
    write_atomic(path, &raw, 0o644)
}

/// Crea el archivo si no existe y devuelve la configuración vigente.
pub fn ensure(path: &Path) -> (Config, Option<CoreError>) {
    load(path)
}

/// Acceso concurrente a la configuración.
pub struct Manager {
    path: PathBuf,
    cfg: RwLock<Config>,
}

impl Manager {
    /// Carga (o crea) la configuración del path indicado.
    pub fn new(path: impl Into<PathBuf>) -> (Self, Option<CoreError>) {
        let path = path.into();
        let (cfg, err) = load(&path);
        (
            Self {
                path,
                cfg: RwLock::new(cfg),
            },
            err,
        )
    }

    /// Ruta del archivo gestionado.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copia segura de la lista actual.
    pub fn prefixes(&self) -> Vec<String> {
        crate::read(&self.cfg).prefixes.clone()
    }

    /// Reemplaza la lista, la normaliza y la persiste.
    pub fn set_prefixes(&self, list: &[String]) -> Result<()> {
        let mut cfg = Config {
            prefixes: list.to_vec(),
        };
        cfg.normalize();
        *crate::write(&self.cfg) = cfg.clone();
        save(&self.path, Some(&cfg))
    }

    /// Copia de la configuración vigente.
    pub fn config(&self) -> Config {
        crate::read(&self.cfg).clone()
    }
}

static DEFAULT_MANAGER: OnceLock<Mutex<Option<Arc<Manager>>>> = OnceLock::new();

fn default_slot() -> &'static Mutex<Option<Arc<Manager>>> {
    DEFAULT_MANAGER.get_or_init(|| Mutex::new(None))
}

/// Registra el Manager global que usan los addons (p. ej. `.prefix`) para
/// cambiar los prefijos en caliente sin reiniciar.
pub fn set_default(manager: Option<Arc<Manager>>) {
    *crate::lock(default_slot()) = manager;
}

/// Manager global, si ya se registró.
pub fn default_manager() -> Option<Arc<Manager>> {
    crate::lock(default_slot()).clone()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use super::*;

    #[test]
    fn load_crea_archivo_con_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("assets").join("config.json");

        let (cfg, err) = load(&path);
        assert!(err.is_none());
        assert_eq!(cfg.prefixes, default_prefixes());

        let raw = fs::read(&path).expect("el archivo no se creó");
        let en_disco: Config = serde_json::from_slice(&raw).unwrap();
        assert_eq!(en_disco.prefixes, default_prefixes());
    }

    #[test]
    fn load_lee_config_existente() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, br##"{"prefixes":["#","."]}"##).unwrap();

        let (cfg, err) = load(&path);
        assert!(err.is_none());
        assert_eq!(cfg.prefixes, vec!["#".to_string(), ".".to_string()]);
    }

    #[test]
    fn load_json_invalido_usa_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"{esto no es json").unwrap();

        let (cfg, err) = load(&path);
        assert!(err.is_some(), "esperaba error de parseo");
        assert_eq!(cfg.prefixes, default_prefixes());
    }

    #[test]
    fn load_lista_vacia_usa_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, br#"{"prefixes":[]}"#).unwrap();

        let (cfg, err) = load(&path);
        assert!(err.is_none());
        assert_eq!(cfg.prefixes, default_prefixes());
    }

    #[test]
    fn save_formato_dos_espacios() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        save(
            &path,
            Some(&Config {
                prefixes: vec!["!".into(), "/".into()],
            }),
        )
        .unwrap();

        let texto = fs::read_to_string(&path).unwrap();
        assert!(texto.contains("\n  \"prefixes\""), "archivo:\n{texto}");
        assert!(texto.ends_with('\n'));
    }

    #[test]
    fn save_nil_usa_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        save(&path, None).unwrap();
        let (cfg, err) = load(&path);
        assert!(err.is_none());
        assert_eq!(cfg.prefixes, default_prefixes());
    }

    #[test]
    fn ensure_crea_y_reutiliza() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let (cfg, err) = ensure(&path);
        assert!(err.is_none());
        assert_eq!(cfg.prefixes, default_prefixes());
        assert!(path.exists());
    }

    #[test]
    fn manager_set_prefixes_persiste() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let (manager, err) = Manager::new(&path);
        assert!(err.is_none());

        manager.set_prefixes(&["#".to_string()]).unwrap();
        assert_eq!(manager.prefixes(), vec!["#".to_string()]);

        let (otro, err) = load(&path);
        assert!(err.is_none());
        assert_eq!(otro.prefixes, vec!["#".to_string()]);

        manager.set_prefixes(&[]).unwrap();
        assert_eq!(manager.prefixes(), default_prefixes());
    }

    #[test]
    fn manager_lectura_concurrente() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, err) = Manager::new(dir.path().join("config.json"));
        assert!(err.is_none());
        let manager = Arc::new(manager);

        let mut handles = Vec::new();
        for _ in 0..20 {
            let lector = manager.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..50 {
                    let _ = lector.prefixes();
                }
            }));
            let escritor = manager.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..5 {
                    let _ = escritor.set_prefixes(&["!".to_string(), "/".to_string()]);
                    let _ = escritor.config();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let cfg = manager.config();
        assert_eq!(cfg.prefixes.len(), 2);

        let mut mutado = cfg;
        mutado.prefixes[0] = "MUTADO".into();
        assert_ne!(manager.config().prefixes[0], "MUTADO");
    }
}
