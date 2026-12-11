//! Raíz de datos, rutas y helpers JSON con escritura atómica.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{CoreError, Result};

static ROOT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn root_slot() -> &'static Mutex<Option<PathBuf>> {
    ROOT.get_or_init(|| Mutex::new(None))
}

/// Raíz del proyecto (donde viven `assets/`, `cache/`, `statistics/`…).
///
/// Respeta `BOT_ROOT`; si no, sube desde el ejecutable o el directorio actual
/// hasta encontrar la raíz del bot.
pub fn root() -> PathBuf {
    let mut slot = crate::lock(root_slot());
    if let Some(path) = slot.as_ref() {
        return path.clone();
    }
    let resolved = resolve_root();
    *slot = Some(resolved.clone());
    resolved
}

/// Fuerza la raíz (útil en tests).
pub fn set_root(path: impl Into<PathBuf>) {
    *crate::lock(root_slot()) = Some(path.into());
}

/// Une la raíz de datos con las partes indicadas.
pub fn data_path(parts: &[&str]) -> PathBuf {
    let mut path = root();
    for part in parts {
        path.push(part);
    }
    path
}

/// Lee un JSON de disco.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let raw = fs::read(path)?;
    Ok(serde_json::from_slice(&raw)?)
}

/// Escribe JSON con indentación de 2 espacios y salto final, de forma atómica.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut raw = serde_json::to_vec_pretty(value)?;
    raw.push(b'\n');
    write_atomic(path, &raw, 0o644)
}

/// Escritura atómica: temporal en el mismo directorio y `rename`.
pub(crate) fn write_atomic(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir)?;

    let pid = std::process::id();
    let (tmp_path, mut file) = {
        let mut attempt = 0u32;
        loop {
            let candidate = dir.join(format!(".tmp-{pid}-{attempt}"));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => break (candidate, file),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    attempt += 1;
                    continue;
                }
                Err(err) => return Err(err.into()),
            }
        }
    };

    let result = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        set_mode(&file, mode)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result.map_err(CoreError::from)
}

#[cfg(unix)]
fn set_mode(file: &fs::File, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_file: &fs::File, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

fn resolve_root() -> PathBuf {
    if let Ok(env) = std::env::var("BOT_ROOT") {
        if !env.is_empty() {
            return fs::canonicalize(&env).unwrap_or_else(|_| PathBuf::from(env));
        }
    }

    // 1) Directorio del ejecutable.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(found) = search_bot_root(dir) {
                return found;
            }
        }
    }

    // 2) Directorio actual y sus padres.
    let Ok(cwd) = std::env::current_dir() else {
        return PathBuf::from(".");
    };
    search_bot_root(&cwd).unwrap_or(cwd)
}

/// Sube como máximo 6 niveles buscando la raíz del bot.
fn search_bot_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    for _ in 0..6 {
        if is_bot_root(&dir) {
            return Some(dir);
        }
        let parent = dir.parent()?.to_path_buf();
        dir = parent;
    }
    None
}

fn is_bot_root(dir: &Path) -> bool {
    // Raíz de datos/documentación del repositorio actual.
    if dir.join("assets").join("config.json").exists() {
        return true;
    }
    // Estructura del bot Go en la raíz del repositorio.
    if dir.join("go.mod").exists() && dir.join("cmd").join("bot").is_dir() {
        return true;
    }
    // Compatibilidad con el bot Node.js (tag v1-nodejs-legacy).
    dir.join("index.js").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_json_y_read_json_redondean() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("datos.json");
        let valor = serde_json::json!({"a": 1, "b": ["x", "y"]});
        write_json(&path, &valor).unwrap();
        let leido: serde_json::Value = read_json(&path).unwrap();
        assert_eq!(leido, valor);

        let texto = fs::read_to_string(&path).unwrap();
        assert!(texto.ends_with('\n'));
    }

    #[test]
    fn data_path_usa_la_raiz() {
        let dir = tempfile::tempdir().unwrap();
        set_root(dir.path());
        assert_eq!(
            data_path(&["assets", "config.json"]),
            dir.path().join("assets").join("config.json")
        );
    }
}
