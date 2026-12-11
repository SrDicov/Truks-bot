//! Store de sesiones de `ytdl` con TTL. Réplica de `addons/ytdl_session.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ytdl::{YtdlInfo, YtdlOption, YtdlSearchResult};

/// TTL de las sesiones.
pub const SESSION_TTL: Duration = Duration::from_secs(10 * 60);

/// Sesión de descarga pendiente de selección.
#[derive(Debug, Clone, Default)]
pub struct YtdlSession {
    /// Información del vídeo.
    pub info: YtdlInfo,
    /// Opciones ofrecidas.
    pub options: Vec<YtdlOption>,
    /// ID del mensaje del menú.
    pub menu_msg_id: String,
    /// Momento de creación.
    pub created_at: Option<Instant>,
}

/// Sesión de búsqueda pendiente de selección.
#[derive(Debug, Clone, Default)]
pub struct YtdlSearchSession {
    /// Resultados ofrecidos.
    pub results: Vec<YtdlSearchResult>,
    /// ID del mensaje del menú.
    pub menu_msg_id: String,
    /// Momento de creación.
    pub created_at: Option<Instant>,
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Default)]
struct Inner {
    downloads: HashMap<String, YtdlSession>,
    searches: HashMap<String, YtdlSearchSession>,
}

/// Store de sesiones por remitente.
pub struct YtdlSessionStore {
    inner: Mutex<Inner>,
    clock: Clock,
    ttl: Duration,
}

impl YtdlSessionStore {
    /// Store con reloj inyectable (`None` = `Instant::now`).
    pub fn new(clock: Option<Clock>) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            clock: clock.unwrap_or_else(|| Arc::new(Instant::now)),
            ttl: SESSION_TTL,
        }
    }

    /// Store con TTL inyectado (tests).
    pub fn with_ttl(clock: Clock, ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            clock,
            ttl,
        }
    }

    /// Momento actual del reloj.
    pub fn now(&self) -> Instant {
        (self.clock)()
    }

    fn expired(&self, t: Instant) -> bool {
        let age = self.now().saturating_duration_since(t);
        age > self.ttl
    }

    /// Guarda la sesión de descarga, fijando la fecha si falta.
    pub fn store_download(&self, sender: &str, mut session: YtdlSession) {
        if session.created_at.is_none() {
            session.created_at = Some(self.now());
        }
        self.inner
            .lock()
            .unwrap()
            .downloads
            .insert(sender.to_string(), session);
    }

    /// Guarda la sesión de búsqueda, fijando la fecha si falta.
    pub fn store_search(&self, sender: &str, mut session: YtdlSearchSession) {
        if session.created_at.is_none() {
            session.created_at = Some(self.now());
        }
        self.inner
            .lock()
            .unwrap()
            .searches
            .insert(sender.to_string(), session);
    }

    /// Consulta la sesión de descarga sin consumirla ni expirarla.
    pub fn peek_download(&self, sender: &str) -> Option<YtdlSession> {
        whatsbot_core::lock(&self.inner)
            .downloads
            .get(sender)
            .cloned()
    }

    /// Consulta la sesión de búsqueda sin consumirla ni expirarla.
    pub fn peek_search(&self, sender: &str) -> Option<YtdlSearchSession> {
        whatsbot_core::lock(&self.inner)
            .searches
            .get(sender)
            .cloned()
    }

    /// Consume la sesión de descarga si no ha expirado.
    pub fn take_download(&self, sender: &str) -> Option<YtdlSession> {
        let session = whatsbot_core::lock(&self.inner).downloads.remove(sender)?;
        match session.created_at {
            Some(t) if !self.expired(t) => Some(session),
            _ => None,
        }
    }

    /// Consume la sesión de búsqueda si no ha expirado.
    pub fn take_search(&self, sender: &str) -> Option<YtdlSearchSession> {
        let session = whatsbot_core::lock(&self.inner).searches.remove(sender)?;
        match session.created_at {
            Some(t) if !self.expired(t) => Some(session),
            _ => None,
        }
    }

    /// Cancela ambas sesiones y devuelve los IDs de menú a revocar.
    pub fn cancel(&self, sender: &str) -> (Vec<String>, bool) {
        let mut inner = whatsbot_core::lock(&self.inner);
        let mut ids = Vec::with_capacity(2);
        let mut had = false;
        if let Some(session) = inner.downloads.remove(sender) {
            had = true;
            if !session.menu_msg_id.is_empty() {
                ids.push(session.menu_msg_id);
            }
        }
        if let Some(session) = inner.searches.remove(sender) {
            had = true;
            if !session.menu_msg_id.is_empty() {
                ids.push(session.menu_msg_id);
            }
        }
        (ids, had)
    }

    /// Elimina las sesiones expiradas.
    pub fn cleanup(&self) {
        let mut inner = whatsbot_core::lock(&self.inner);
        let downloads: Vec<String> = inner
            .downloads
            .iter()
            .filter(|(_, s)| s.created_at.map(|t| self.expired(t)).unwrap_or(false))
            .map(|(k, _)| k.clone())
            .collect();
        for key in downloads {
            inner.downloads.remove(&key);
        }
        let searches: Vec<String> = inner
            .searches
            .iter()
            .filter(|(_, s)| s.created_at.map(|t| self.expired(t)).unwrap_or(false))
            .map(|(k, _)| k.clone())
            .collect();
        for key in searches {
            inner.searches.remove(&key);
        }
    }
}

impl Default for YtdlSessionStore {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn reloj_controlado() -> (Arc<Mutex<Instant>>, Clock) {
        let base = Instant::now();
        let estado = Arc::new(Mutex::new(base));
        let reloj = estado.clone();
        let clock: Clock = Arc::new(move || *reloj.lock().unwrap());
        (estado, clock)
    }

    fn sesion() -> YtdlSession {
        YtdlSession {
            menu_msg_id: "MENU1".into(),
            ..Default::default()
        }
    }

    #[test]
    fn guarda_consulta_y_consume() {
        let (_reloj, clock) = reloj_controlado();
        let store = YtdlSessionStore::new(Some(clock));
        store.store_download("u1", sesion());
        assert_eq!(store.peek_download("u1").unwrap().menu_msg_id, "MENU1");
        // Peek no consume.
        assert!(store.peek_download("u1").is_some());
        let taken = store.take_download("u1").unwrap();
        assert_eq!(taken.menu_msg_id, "MENU1");
        assert!(store.take_download("u1").is_none());
    }

    #[test]
    fn expira_tras_ttl() {
        let (reloj, clock) = reloj_controlado();
        let store = YtdlSessionStore::with_ttl(clock, Duration::from_secs(10));
        store.store_download("u1", sesion());
        *reloj.lock().unwrap() += Duration::from_secs(11);
        assert!(store.take_download("u1").is_none());
    }

    #[test]
    fn cancel_devuelve_ids_y_estado() {
        let (_reloj, clock) = reloj_controlado();
        let store = YtdlSessionStore::new(Some(clock));
        store.store_download("u1", sesion());
        store.store_search(
            "u1",
            YtdlSearchSession {
                menu_msg_id: "MENU2".into(),
                ..Default::default()
            },
        );
        let (ids, had) = store.cancel("u1");
        assert!(had);
        assert_eq!(ids, vec!["MENU1".to_string(), "MENU2".to_string()]);
        let (ids, had) = store.cancel("u1");
        assert!(!had);
        assert!(ids.is_empty());
    }

    #[test]
    fn cancel_sin_menu_id() {
        let (_reloj, clock) = reloj_controlado();
        let store = YtdlSessionStore::new(Some(clock));
        store.store_download(
            "u1",
            YtdlSession {
                ..Default::default()
            },
        );
        let (ids, had) = store.cancel("u1");
        assert!(had, "la sesión existía aunque no tuviera MenuMsgID");
        assert!(ids.is_empty());
    }

    #[test]
    fn cleanup_elimina_expiradas() {
        let (reloj, clock) = reloj_controlado();
        let store = YtdlSessionStore::with_ttl(clock, Duration::from_secs(10));
        store.store_download("u1", sesion());
        *reloj.lock().unwrap() += Duration::from_secs(11);
        store.cleanup();
        assert!(store.peek_download("u1").is_none());
    }
}
