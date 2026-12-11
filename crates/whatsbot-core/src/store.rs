//! Caché de contactos persistido en JSON, réplica de `internal/store`.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use crate::error::{CoreError, Result};
use crate::log::{LogFn, default_logger};
use crate::paths::write_atomic;

/// Contacto con esquema libre: se conservan las claves desconocidas.
pub type Contact = serde_json::Map<String, serde_json::Value>;

struct AutoSave {
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

struct Inner {
    contacts: RwLock<HashMap<String, Contact>>,
    path: PathBuf,
    logger: Mutex<LogFn>,
    autosave: Mutex<Option<AutoSave>>,
}

/// Store de contactos. Es un handle clonable (equivalente al puntero Go).
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

impl Store {
    /// Crea un store vacío asociado al archivo de caché indicado.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Inner {
                contacts: RwLock::new(HashMap::new()),
                path: path.into(),
                logger: Mutex::new(default_logger()),
                autosave: Mutex::new(None),
            }),
        }
    }

    /// Sustituye el logger.
    pub fn set_logger(&self, logger: LogFn) {
        *crate::lock(&self.inner.logger) = logger;
    }

    /// Ruta del caché.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Carga el caché de disco. Si no existe, deja el store vacío sin error.
    pub fn load(&self) -> Result<()> {
        let raw = match fs::read(&self.inner.path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        if raw.is_empty() {
            return Ok(());
        }
        let loaded: HashMap<String, Contact> = serde_json::from_slice(&raw)
            .map_err(|err| CoreError::Message(format!("caché de contactos inválido: {err}")))?;
        *crate::write(&self.inner.contacts) = loaded;
        Ok(())
    }

    /// Persiste el mapa completo con indentación de 2 espacios.
    pub fn save(&self) -> Result<()> {
        let snapshot = self.snapshot();
        let mut raw = serde_json::to_vec_pretty(&snapshot)?;
        raw.push(b'\n');
        write_atomic(&self.inner.path, &raw, 0o644)
    }

    /// Número de contactos.
    pub fn len(&self) -> usize {
        crate::read(&self.inner.contacts).len()
    }

    /// `true` si no hay contactos.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Copia profunda del mapa.
    pub fn snapshot(&self) -> HashMap<String, Contact> {
        crate::read(&self.inner.contacts)
            .iter()
            .map(|(jid, contact)| (jid.clone(), contact.clone()))
            .collect()
    }

    /// Copia de un contacto.
    pub fn get(&self, jid: &str) -> Option<Contact> {
        crate::read(&self.inner.contacts).get(jid).cloned()
    }

    /// Fusiona los campos dados con el contacto existente.
    pub fn upsert(&self, jid: &str, fields: Contact) {
        if jid.is_empty() || fields.is_empty() {
            return;
        }
        let mut contacts = crate::write(&self.inner.contacts);
        contacts.entry(jid.to_string()).or_default().extend(fields);
    }

    /// Elimina un contacto.
    pub fn delete(&self, jid: &str) {
        crate::write(&self.inner.contacts).remove(jid);
    }

    /// Guarda `{id, notify}`.
    pub fn set_notify(&self, jid: &str, notify: &str) {
        if jid.is_empty() || notify.is_empty() {
            return;
        }
        let mut fields = Contact::new();
        fields.insert("id".into(), serde_json::Value::String(jid.to_string()));
        fields.insert(
            "notify".into(),
            serde_json::Value::String(notify.to_string()),
        );
        self.upsert(jid, fields);
    }

    /// `pushName` guardado para el JID ("" si no hay).
    pub fn notify(&self, jid: &str) -> String {
        crate::read(&self.inner.contacts)
            .get(jid)
            .and_then(|contact| contact.get("notify"))
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// Intenta `notify` y cae a `name`/`verifiedName`.
    pub fn name(&self, jid: &str) -> String {
        let contacts = crate::read(&self.inner.contacts);
        let Some(contact) = contacts.get(jid) else {
            return String::new();
        };
        for key in ["notify", "name", "verifiedName"] {
            if let Some(value) = contact.get(key).and_then(|v| v.as_str()) {
                if !value.is_empty() {
                    return value.to_string();
                }
            }
        }
        String::new()
    }

    /// Lanza el guardado periódico en un hilo.
    pub fn start_auto_save(&self, interval: Duration) {
        let interval = if interval.is_zero() {
            Duration::from_secs(10)
        } else {
            interval
        };
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let store = self.clone();
        thread::spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = stop_rx.recv_timeout(interval) {
                if let Err(err) = store.save() {
                    store.log(&format!(
                        "no se pudo guardar el caché de contactos: error={err}"
                    ));
                }
            }
            let _ = done_tx.send(());
        });
        *crate::lock(&self.inner.autosave) = Some(AutoSave {
            stop: stop_tx,
            done: done_rx,
        });
    }

    /// Detiene el autoguardado y hace un último guardado. Es idempotente.
    pub fn close(&self) -> Result<()> {
        let autosave = crate::lock(&self.inner.autosave).take();
        if let Some(autosave) = autosave {
            let _ = autosave.stop.send(());
            let _ = autosave.done.recv_timeout(Duration::from_secs(2));
        }
        self.save()
    }

    fn log(&self, line: &str) {
        let logger = crate::lock(&self.inner.logger).clone();
        logger(line);
    }
}

/// Réplica del cálculo del remitente original:
/// `sender.split('@')[0].split(':')[0] + '@s.whatsapp.net'`.
pub fn pure_pn(jid: &str) -> String {
    if jid.is_empty() {
        return String::new();
    }
    let base = jid.split_once('@').map(|(base, _)| base).unwrap_or(jid);
    let base = base.split_once(':').map(|(base, _)| base).unwrap_or(base);
    if base.is_empty() {
        return String::new();
    }
    format!("{base}@s.whatsapp.net")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> Contact {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
            .collect()
    }

    #[test]
    fn load_archivo_inexistente() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("no-existe.json"));
        store.load().unwrap();
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn load_carga_esquema_existente() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baileys_store_cache.json");
        let datos = serde_json::json!({
            "13172681498808@lid": {"id": "13172681498808@lid", "notify": "Carlos"},
            "58412345678@s.whatsapp.net": {"id": "58412345678@s.whatsapp.net", "notify": "Luis", "name": "Luis Pérez"}
        });
        fs::write(&path, serde_json::to_vec(&datos).unwrap()).unwrap();

        let store = Store::new(&path);
        store.load().unwrap();
        assert_eq!(store.len(), 2);
        assert_eq!(store.notify("13172681498808@lid"), "Carlos");
        assert_eq!(store.name("58412345678@s.whatsapp.net"), "Luis");
    }

    #[test]
    fn load_json_invalido() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        fs::write(&path, b"{no-json").unwrap();
        let store = Store::new(&path);
        assert!(store.load().is_err());
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn upsert_get_name_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cache.json"));

        store.upsert(
            "a@s.whatsapp.net",
            fields(&[("id", "a@s.whatsapp.net"), ("notify", "Ana")]),
        );
        store.upsert("a@s.whatsapp.net", fields(&[("name", "Ana María")]));

        let mut contact = store
            .get("a@s.whatsapp.net")
            .expect("el contacto debe existir");
        assert_eq!(contact["notify"], "Ana");
        assert_eq!(contact["name"], "Ana María");

        contact.insert("notify".into(), "Hackeado".into());
        assert_eq!(store.notify("a@s.whatsapp.net"), "Ana");

        store.set_notify("b@s.whatsapp.net", "Beto");
        assert_eq!(store.name("b@s.whatsapp.net"), "Beto");

        store.delete("a@s.whatsapp.net");
        assert!(store.get("a@s.whatsapp.net").is_none());
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn upsert_ignora_vacios() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cache.json"));
        store.upsert("", fields(&[("notify", "x")]));
        store.upsert("a@s.whatsapp.net", Contact::new());
        store.set_notify("b@s.whatsapp.net", "");
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn save_y_recarga_conserva_esquema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baileys_store_cache.json");
        let store = Store::new(&path);
        store.upsert(
            "58412345678@s.whatsapp.net",
            fields(&[
                ("id", "58412345678@s.whatsapp.net"),
                ("notify", "Luis"),
                ("customField", "se-conserva"),
            ]),
        );
        store.save().unwrap();

        let raw = fs::read(&path).unwrap();
        let parsed: HashMap<String, Contact> = serde_json::from_slice(&raw).unwrap();
        let contacto = &parsed["58412345678@s.whatsapp.net"];
        assert_eq!(contacto["id"], "58412345678@s.whatsapp.net");
        assert_eq!(contacto["notify"], "Luis");
        assert_eq!(contacto["customField"], "se-conserva");

        let otro = Store::new(&path);
        otro.load().unwrap();
        assert_eq!(otro.len(), 1);
        assert_eq!(otro.notify("58412345678@s.whatsapp.net"), "Luis");
    }

    #[test]
    fn pure_pn_tabla() {
        let casos = [
            ("58412345678@s.whatsapp.net", "58412345678@s.whatsapp.net"),
            (
                "58412345678:12@s.whatsapp.net",
                "58412345678@s.whatsapp.net",
            ),
            ("13172681498808@lid", "13172681498808@s.whatsapp.net"),
            (
                "120363000000000000@g.us",
                "120363000000000000@s.whatsapp.net",
            ),
            ("", ""),
        ];
        for (entrada, esperado) in casos {
            assert_eq!(pure_pn(entrada), esperado, "PurePN({entrada:?})");
        }
    }

    #[test]
    fn concurrencia() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cache.json"));
        let mut handles = Vec::new();
        for _ in 0..32 {
            let store = store.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..100 {
                    store.upsert("a@s.whatsapp.net", fields(&[("notify", "x")]));
                    let _ = store.notify("a@s.whatsapp.net");
                    let _ = store.name("a@s.whatsapp.net");
                    let _ = store.snapshot();
                    let _ = store.len();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn autosave_y_close() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let store = Store::new(&path);
        store.start_auto_save(Duration::from_millis(10));
        store.upsert(
            "a@s.whatsapp.net",
            fields(&[("id", "a@s.whatsapp.net"), ("notify", "Ana")]),
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !path.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "el autoguardado no creó el archivo"
            );
            thread::sleep(Duration::from_millis(5));
        }

        store.close().unwrap();

        let recargado = Store::new(&path);
        recargado.load().unwrap();
        assert_eq!(recargado.notify("a@s.whatsapp.net"), "Ana");

        store.close().unwrap();
    }

    #[test]
    fn save_crea_directorios() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("dir").join("cache.json");
        let store = Store::new(&path);
        store.upsert("a@s.whatsapp.net", fields(&[("id", "a@s.whatsapp.net")]));
        store.save().unwrap();
        assert!(path.exists());
    }

    #[test]
    fn autosave_solo_una_vez() {
        // Caracterización: close consume el autosave y es idempotente.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cache.json"));
        store.start_auto_save(Duration::from_millis(5));
        store.start_auto_save(Duration::from_millis(5));
        thread::sleep(Duration::from_millis(20));
        store.close().unwrap();
        assert!(
            store.inner.autosave.lock().unwrap().is_none(),
            "close debe consumir el autosave"
        );
    }

    #[test]
    fn store_logger_ruta_errores_y_autosave() {
        use std::sync::Mutex;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let store = Store::new(&path);
        assert_eq!(store.path(), path.as_path());

        let visto = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = visto.clone();
        store.set_logger(Arc::new(move |line| {
            registro.lock().unwrap().push(line.to_string());
        }));

        // load sin fichero y con fichero vacío: Ok y vacío.
        store.load().unwrap();
        assert!(store.is_empty());
        std::fs::write(&path, b"").unwrap();
        store.load().unwrap();

        // Error de lectura distinto de NotFound (la ruta es un directorio).
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        assert!(store.load().is_err());

        // name: contacto con clave y sin contacto.
        let mut contacto = Contact::new();
        contacto.insert("notify".into(), serde_json::json!("Luis"));
        store.upsert("1@s.whatsapp.net", contacto);
        assert_eq!(store.name("1@s.whatsapp.net"), "Luis");
        assert_eq!(store.name("2@s.whatsapp.net"), "");

        // Autosave con error de guardado: lo registra el logger.
        let dir2 = tempfile::tempdir().unwrap();
        let ruta_mala = dir2.path().join("cache.json");
        std::fs::create_dir_all(&ruta_mala).unwrap();
        let store2 = Store::new(&ruta_mala);
        let visto2 = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro2 = visto2.clone();
        store2.set_logger(Arc::new(move |line| {
            registro2.lock().unwrap().push(line.to_string());
        }));
        store2.start_auto_save(std::time::Duration::from_millis(10));
        std::thread::sleep(std::time::Duration::from_millis(60));
        let _ = store2.close();
        assert!(
            visto2
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("no se pudo guardar")),
            "{:?}",
            visto2.lock().unwrap()
        );
    }
}
