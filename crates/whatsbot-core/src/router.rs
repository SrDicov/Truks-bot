//! Registro de addons y enrutado de mensajes.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::config::default_prefixes;
use crate::context::Context;
use crate::error::{CoreError, Result};
use crate::log::{LogFn, default_logger};
use crate::message::ReceivedMessage;
use crate::parse::{parse_command, wake_word_command};
use crate::store::{Store, pure_pn};
use crate::transport::Transport;

/// Función que devuelve los prefijos vigentes.
pub type PrefixFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
/// Función que sustituye a `std::process::exit` en tests.
pub type ExitFn = Arc<dyn Fn(i32) + Send + Sync>;
/// Observador de mensajes entrantes (historial, etc.). Se invoca con cada
/// mensaje recibido, antes de interpretarlo como comando.
pub type IncomingFn = Arc<dyn Fn(&Context, &ReceivedMessage) + Send + Sync>;
/// Proceso en segundo plano: recibe transporte y store opcionales.
pub type BackgroundFn =
    Arc<dyn Fn(Option<Arc<dyn Transport>>, Option<Arc<Store>>) -> Result<()> + Send + Sync>;

/// Contrato de un addon (comando registrable).
pub trait Addon: Send + Sync {
    /// Nombres de comando que atiende.
    fn commands(&self) -> Vec<String>;
    /// Ejecuta el comando.
    fn handle(&self, ctx: &Context) -> Result<()>;
    /// `true` si lanza procesos costosos (FFmpeg, yt-dlp, Chromium, TTS…).
    fn is_heavy(&self) -> bool {
        false
    }
    /// Proceso en segundo plano que arranca con el bot, si lo hay.
    fn init(&self) -> Option<BackgroundFn> {
        None
    }
}

/// Semáforo contador (equivalente al canal `heavySem` de Go).
struct Semaphore {
    permits: Mutex<usize>,
    cond: Condvar,
}

impl Semaphore {
    fn new(n: usize) -> Self {
        Self {
            permits: Mutex::new(n.max(1)),
            cond: Condvar::new(),
        }
    }

    fn try_acquire(&self) -> bool {
        let mut permits = crate::lock(&self.permits);
        if *permits > 0 {
            *permits -= 1;
            true
        } else {
            false
        }
    }

    fn acquire(&self) {
        let mut permits = crate::lock(&self.permits);
        while *permits == 0 {
            permits = self.cond.wait(permits).unwrap_or_else(|e| e.into_inner());
        }
        *permits -= 1;
    }

    fn release(&self) {
        let mut permits = crate::lock(&self.permits);
        *permits += 1;
        self.cond.notify_one();
    }
}

struct BackgroundEntry {
    name: String,
    func: BackgroundFn,
}

struct Inner {
    addons: HashMap<String, Arc<dyn Addon>>,
    started: HashSet<usize>,
    background: Vec<BackgroundEntry>,
    background_started: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    prefixes: PrefixFn,
    store: Mutex<Option<Arc<Store>>>,
    transport: Mutex<Option<Arc<dyn Transport>>>,
    exit: Mutex<ExitFn>,
    logger: Mutex<LogFn>,
    heavy: Semaphore,
    incoming: Mutex<Vec<IncomingFn>>,
}

/// Router de mensajes hacia addons. Es un handle clonable.
#[derive(Clone)]
pub struct Router {
    shared: Arc<Shared>,
}

impl Default for Router {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Router {
    /// Crea un router. Si `prefixes` es `None` se usan los defaults.
    ///
    /// La concurrencia de comandos pesados se lee de `BOT_HEAVY_CONCURRENCY`.
    pub fn new(prefixes: Option<PrefixFn>) -> Self {
        let n = heavy_concurrency_from_env();
        Self::build(prefixes, n)
    }

    /// Crea un router con una concurrencia pesada explícita (tests).
    pub fn with_heavy_concurrency(n: usize) -> Self {
        Self::build(None, n)
    }

    fn build(prefixes: Option<PrefixFn>, heavy: usize) -> Self {
        let prefixes = prefixes.unwrap_or_else(|| Arc::new(default_prefixes));
        Self {
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    addons: HashMap::new(),
                    started: HashSet::new(),
                    background: Vec::new(),
                    background_started: false,
                }),
                prefixes,
                store: Mutex::new(None),
                transport: Mutex::new(None),
                exit: Mutex::new(Arc::new(|code| std::process::exit(code))),
                logger: Mutex::new(default_logger()),
                heavy: Semaphore::new(heavy),
                incoming: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Registra un observador de mensajes entrantes (p. ej. el historial).
    pub fn register_incoming(&self, observer: IncomingFn) {
        crate::lock(&self.shared.incoming).push(observer);
    }

    /// Inyecta el store que recibirán los contextos.
    pub fn set_store(&self, store: Arc<Store>) {
        *crate::lock(&self.shared.store) = Some(store);
    }

    /// Store vigente, si existe.
    pub fn store(&self) -> Option<Arc<Store>> {
        crate::lock(&self.shared.store).clone()
    }

    /// Inyecta el transporte de WhatsApp.
    pub fn set_transport(&self, transport: Arc<dyn Transport>) {
        *crate::lock(&self.shared.transport) = Some(transport);
    }

    /// Transporte vigente, si existe.
    pub fn transport(&self) -> Option<Arc<dyn Transport>> {
        crate::lock(&self.shared.transport).clone()
    }

    /// Sustituye la función de salida (tests).
    pub fn set_exit(&self, exit: ExitFn) {
        *crate::lock(&self.shared.exit) = exit;
    }

    /// Sustituye el logger.
    pub fn set_logger(&self, logger: LogFn) {
        *crate::lock(&self.shared.logger) = logger;
    }

    /// Registra un addon y, si tiene `init`, su proceso en segundo plano.
    pub fn register(&self, addon: Arc<dyn Addon>) {
        let mut inner = crate::lock(&self.shared.inner);
        for command in addon.commands() {
            let name = crate::parse::normalize_command(&command);
            if name.is_empty() {
                continue;
            }
            if inner.addons.insert(name.clone(), addon.clone()).is_some() {
                drop(inner);
                self.log(&format!(
                    "comando duplicado: se queda el último registrado: comando={name}"
                ));
                inner = crate::lock(&self.shared.inner);
            }
        }
        if let Some(func) = addon.init() {
            let key = Arc::as_ptr(&addon) as *const () as usize;
            if inner.started.insert(key) {
                let name = format!("{:?}", addon.commands());
                inner.background.push(BackgroundEntry { name, func });
            }
        }
    }

    /// Registra un proceso silencioso por función.
    pub fn register_background(&self, name: &str, func: BackgroundFn) {
        crate::lock(&self.shared.inner)
            .background
            .push(BackgroundEntry {
                name: name.to_string(),
                func,
            });
    }

    /// Ejecuta los `init` registrados una sola vez.
    pub fn start_backgrounds(
        &self,
        transport: Option<Arc<dyn Transport>>,
        store: Option<Arc<Store>>,
    ) -> Result<()> {
        let entries = {
            let mut inner = crate::lock(&self.shared.inner);
            if inner.background_started {
                return Ok(());
            }
            inner.background_started = true;
            std::mem::take(&mut inner.background)
        };
        for entry in entries {
            match (entry.func)(transport.clone(), store.clone()) {
                Ok(()) => self.log(&format!(
                    "proceso en segundo plano iniciado: proceso={}",
                    entry.name
                )),
                Err(err) => self.log(&format!(
                    "fallo al iniciar proceso en segundo plano: proceso={} error={err}",
                    entry.name
                )),
            }
        }
        Ok(())
    }

    /// Comandos registrados, ordenados para salida determinista.
    pub fn commands(&self) -> Vec<String> {
        let mut out: Vec<String> = crate::lock(&self.shared.inner)
            .addons
            .keys()
            .cloned()
            .collect();
        out.sort();
        out
    }

    /// Busca el addon de un comando.
    pub fn lookup(&self, command: &str) -> Option<Arc<dyn Addon>> {
        crate::lock(&self.shared.inner)
            .addons
            .get(&crate::parse::normalize_command(command))
            .cloned()
    }

    /// Encola el addon correspondiente en su propio hilo.
    ///
    /// Solo devuelve error de forma síncrona para comando desconocido; el
    /// resultado de `handle` se atiende dentro del hilo.
    pub fn dispatch(&self, ctx: &Context) -> Result<()> {
        let addon = self.lookup(&ctx.command).ok_or(CoreError::UnknownCommand)?;
        let shared = self.shared.clone();
        let ctx = ctx.clone();
        thread::spawn(move || Self::run_addon(shared, ctx, addon));
        Ok(())
    }

    fn run_addon(shared: Arc<Shared>, ctx: Context, addon: Arc<dyn Addon>) {
        let heavy = addon.is_heavy();
        if heavy && !shared.heavy.try_acquire() {
            react(&shared, &ctx, "🕒");
            shared.heavy.acquire();
        }

        let result = catch_unwind(AssertUnwindSafe(|| addon.handle(&ctx)));

        if heavy {
            shared.heavy.release();
        }

        match result {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                log(
                    &shared,
                    &format!("error en addon: comando={} error={err}", ctx.command),
                );
                react(&shared, &ctx, "❌");
            }
            Err(payload) => {
                let message = panic_message(payload.as_ref());
                let backtrace = std::backtrace::Backtrace::force_capture();
                log(
                    &shared,
                    &format!(
                        "panic en addon: comando={} panic={} stack={backtrace:?}",
                        ctx.command, message
                    ),
                );
                react(&shared, &ctx, "❌");
            }
        }
    }

    /// Intercepta un mensaje: alimenta el store, detecta restart y enruta.
    pub fn process_message(&self, msg: &ReceivedMessage) {
        // Los observadores ven todo (también audios o mensajes no-comando).
        let observadores: Vec<IncomingFn> = crate::lock(&self.shared.incoming).clone();
        if !observadores.is_empty() {
            let ctx = Context {
                transport: self.transport(),
                message: Some(Arc::new(msg.clone())),
                store: self.store(),
                ..Context::default()
            };
            for observer in observadores {
                observer(&ctx, msg);
            }
        }

        let text = msg.message.extract_text();
        if text.is_empty() {
            return;
        }

        self.feed_push_name(msg);

        let Some(parsed) = parse_command(&text, &self.prefix_list())
            .or_else(|| wake_word_command(&text))
        else {
            return;
        };

        let ctx = Context {
            transport: self.transport(),
            message: Some(Arc::new(msg.clone())),
            store: self.store(),
            args: parsed.args,
            command: parsed.command,
            prefix: parsed.prefix,
            raw_text: text,
            ..Context::default()
        };

        if parsed.restart {
            let _ = ctx.react("🔄");
            self.log("🔄 Señal de reinicio recibida.");
            self.exit(1);
            return;
        }

        match self.dispatch(&ctx) {
            Ok(()) | Err(CoreError::UnknownCommand) => {}
            Err(err) => self.log(&format!(
                "error al despachar comando: comando={} error={err}",
                ctx.command
            )),
        }
    }

    fn feed_push_name(&self, msg: &ReceivedMessage) {
        let Some(store) = self.store() else {
            return;
        };
        if msg.info.push_name.is_empty() {
            return;
        }
        let sender = msg.info.sender.to_string();
        let sender = if sender.is_empty() {
            msg.info.chat.to_string()
        } else {
            sender
        };
        let pure = pure_pn(&sender);
        if pure.is_empty() {
            return;
        }
        let mut fields = serde_json::Map::new();
        fields.insert("id".into(), serde_json::Value::String(pure.clone()));
        fields.insert(
            "notify".into(),
            serde_json::Value::String(msg.info.push_name.clone()),
        );
        store.upsert(&pure, fields);
    }

    fn prefix_list(&self) -> Vec<String> {
        (self.shared.prefixes)()
    }

    fn exit(&self, code: i32) {
        let exit = crate::lock(&self.shared.exit).clone();
        exit(code);
    }

    fn log(&self, line: &str) {
        log(&self.shared, line);
    }
}

fn log(shared: &Shared, line: &str) {
    let logger = crate::lock(&shared.logger).clone();
    logger(line);
}

fn react(shared: &Shared, ctx: &Context, emoji: &str) {
    if let Err(err) = ctx.react(emoji) {
        log(
            shared,
            &format!("no se pudo reaccionar al comando: emoji={emoji} error={err}"),
        );
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "panic desconocido".to_string()
    }
}

fn heavy_concurrency_from_env() -> usize {
    match std::env::var("BOT_HEAVY_CONCURRENCY") {
        Ok(raw) => match raw.trim().parse::<usize>() {
            Ok(n) if n >= 1 => n,
            _ => 1,
        },
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::RwLock;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    struct FakeAddon {
        cmds: Vec<String>,
        err: Option<String>,
        calls: AtomicUsize,
        got: Mutex<Option<Context>>,
    }

    impl FakeAddon {
        fn new(cmds: &[&str]) -> Arc<Self> {
            Arc::new(Self {
                cmds: cmds.iter().map(|s| s.to_string()).collect(),
                err: None,
                calls: AtomicUsize::new(0),
                got: Mutex::new(None),
            })
        }

        fn with_err(cmds: &[&str], err: &str) -> Arc<Self> {
            Arc::new(Self {
                cmds: cmds.iter().map(|s| s.to_string()).collect(),
                err: Some(err.to_string()),
                calls: AtomicUsize::new(0),
                got: Mutex::new(None),
            })
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn got(&self) -> Option<Context> {
            crate::lock(&self.got).clone()
        }

        fn wait_calls(&self, want: usize) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while self.calls() < want {
                if Instant::now() > deadline {
                    panic!("esperaba {want} ejecuciones, hubo {}", self.calls());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl Addon for FakeAddon {
        fn commands(&self) -> Vec<String> {
            self.cmds.clone()
        }

        fn handle(&self, ctx: &Context) -> Result<()> {
            // El contexto se guarda antes de incrementar el contador para que
            // `wait_calls` implique que `got` ya está disponible.
            *crate::lock(&self.got) = Some(ctx.clone());
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.err {
                Some(err) => Err(CoreError::Message(err.clone())),
                None => Ok(()),
            }
        }
    }

    struct FuncAddon {
        cmds: Vec<String>,
        run: AddonRun,
        heavy: bool,
    }

    type AddonRun = Box<dyn Fn(&Context) -> Result<()> + Send + Sync>;

    impl FuncAddon {
        fn new(
            cmds: &[&str],
            run: impl Fn(&Context) -> Result<()> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                cmds: cmds.iter().map(|s| s.to_string()).collect(),
                run: Box::new(run),
                heavy: false,
            })
        }

        fn heavy(
            cmds: &[&str],
            run: impl Fn(&Context) -> Result<()> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                cmds: cmds.iter().map(|s| s.to_string()).collect(),
                run: Box::new(run),
                heavy: true,
            })
        }
    }

    impl Addon for FuncAddon {
        fn commands(&self) -> Vec<String> {
            self.cmds.clone()
        }

        fn handle(&self, ctx: &Context) -> Result<()> {
            (self.run)(ctx)
        }

        fn is_heavy(&self) -> bool {
            self.heavy
        }
    }

    #[test]
    fn register_y_lookup() {
        let router = Router::new(None);
        router.register(FakeAddon::new(&["Dado", " moneda "]));
        assert_eq!(router.commands().len(), 2);
        assert!(router.lookup("dado").is_some());
        assert!(router.lookup("moneda").is_some());
        assert!(router.lookup("otro").is_none());
    }

    #[test]
    fn registro_duplicado_gana_el_ultimo() {
        let router = Router::new(None);
        let primero = FakeAddon::new(&["eco"]);
        let segundo = FakeAddon::new(&["eco"]);
        router.register(primero.clone());
        router.register(segundo.clone());

        router
            .dispatch(&Context {
                command: "eco".into(),
                ..Default::default()
            })
            .unwrap();
        segundo.wait_calls(1);
        assert_eq!(primero.calls(), 0);
    }

    #[test]
    fn dispatch_desconocido() {
        let router = Router::new(None);
        let err = router
            .dispatch(&Context {
                command: "nada".into(),
                ..Default::default()
            })
            .unwrap_err();
        assert!(matches!(err, CoreError::UnknownCommand));
    }

    #[test]
    fn dispatch_handle_no_bloquea_ni_propaga_error() {
        let router = Router::new(None);
        let addon = FakeAddon::with_err(&["falla"], "boom");
        router.register(addon.clone());

        let (tx, rx) = mpsc::channel();
        let ctx = Context {
            command: "falla".into(),
            react_hook: Some(Arc::new(move |emoji: &str| {
                tx.send(emoji.to_string()).unwrap();
                Ok(())
            })),
            ..Default::default()
        };
        router.dispatch(&ctx).unwrap();
        addon.wait_calls(1);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            "❌",
            "el error del addon debió reaccionar con ❌"
        );
    }

    #[test]
    fn process_message_enruta_y_alimenta_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(dir.path().join("baileys_store_cache.json")));
        let prefixes = Arc::new(RwLock::new(vec![",".to_string()]));
        let router = Router::new(Some({
            let prefixes = prefixes.clone();
            Arc::new(move || prefixes.read().unwrap().clone())
        }));
        router.set_store(store.clone());

        let addon = FakeAddon::new(&["dado"]);
        router.register(addon.clone());

        let msg = ReceivedMessage {
            info: crate::message::MessageInfo {
                chat: crate::jid::Jid::new("120363000000000000", crate::jid::GROUP_SERVER),
                sender: crate::jid::Jid::new("58412345678", crate::jid::DEFAULT_USER_SERVER),
                push_name: "Luis".into(),
                id: "ABC123".into(),
                is_from_me: false,
                sender_alt: Default::default(),
                is_group: true,
                timestamp_ms: 0,
            },
            message: crate::message::Message::text(",dado 20"),
        };
        router.process_message(&msg);

        addon.wait_calls(1);
        let got = addon.got().unwrap();
        assert_eq!(got.command, "dado");
        assert_eq!(got.prefix, ",");
        assert_eq!(got.args, vec!["20".to_string()]);
        assert_eq!(got.raw_text, ",dado 20");
        assert_eq!(store.notify("58412345678@s.whatsapp.net"), "Luis");
    }

    #[test]
    fn process_message_ignora_sin_texto() {
        let router = Router::new(None);
        let addon = FakeAddon::new(&["dado"]);
        router.register(addon.clone());

        router.process_message(&ReceivedMessage {
            message: crate::message::Message {
                image: Some(crate::message::MediaMessage::default()),
                ..Default::default()
            },
            ..Default::default()
        });
        router.process_message(&ReceivedMessage::default());
        assert_eq!(addon.calls(), 0);
    }

    #[test]
    fn process_message_avisa_a_los_observadores() {
        let router = Router::new(None);
        let vistos = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let registro = vistos.clone();
        router.register_incoming(Arc::new(move |_ctx, msg| {
            registro.lock().unwrap().push(msg.message.extract_text());
        }));
        router.process_message(&ReceivedMessage {
            info: Default::default(),
            message: crate::message::Message::text(",ping"),
        });
        // Un audio sin texto también se avisa (historial/transcripción).
        router.process_message(&ReceivedMessage {
            info: Default::default(),
            message: crate::message::Message {
                audio: Some(crate::message::MediaMessage::default()),
                ..Default::default()
            },
        });
        assert_eq!(
            *vistos.lock().unwrap(),
            vec![",ping".to_string(), String::new()]
        );
    }

    #[test]
    fn router_default_duplicado_y_backgrounds() {
        struct Falso(&'static str);
        impl Addon for Falso {
            fn commands(&self) -> Vec<String> {
                vec![self.0.to_string()]
            }
            fn handle(&self, _ctx: &Context) -> Result<()> {
                Ok(())
            }
        }

        let router = Router::default();
        assert!(router.commands().is_empty());
        router.register(Arc::new(Falso("dup")));
        router.register(Arc::new(Falso("dup")));
        assert_eq!(router.commands().len(), 1, "el duplicado se reemplaza");

        // Un proceso correcto y otro que falla: ambos se registran.
        router.register_background("bien", Arc::new(|_, _| Ok(())));
        router.register_background(
            "mal",
            Arc::new(|_, _| Err(CoreError::Message("boom".into()))),
        );
        router.start_backgrounds(None, None).unwrap();
        // La segunda vez no repite.
        router.start_backgrounds(None, None).unwrap();
    }

    #[test]
    fn process_message_restart() {
        let router = Router::new(None);
        let addon = FakeAddon::new(&["dado"]);
        router.register(addon.clone());

        let salida = Arc::new(AtomicI32::new(0));
        {
            let salida = salida.clone();
            router.set_exit(Arc::new(move |code| salida.store(code, Ordering::SeqCst)));
        }

        router.process_message(&ReceivedMessage {
            info: crate::message::MessageInfo {
                chat: crate::jid::Jid::new("1", crate::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: crate::message::Message::text("  !restart "),
        });

        assert_eq!(salida.load(Ordering::SeqCst), 1);
        assert_eq!(addon.calls(), 0);
    }

    #[test]
    fn prefijos_dinamicos() {
        let actuales = Arc::new(RwLock::new(vec![",".to_string()]));
        let router = Router::new(Some({
            let actuales = actuales.clone();
            Arc::new(move || actuales.read().unwrap().clone())
        }));
        let addon = FakeAddon::new(&["dado"]);
        router.register(addon.clone());

        let msg = ReceivedMessage {
            message: crate::message::Message::text("#dado"),
            ..Default::default()
        };
        router.process_message(&msg);
        assert_eq!(addon.calls(), 0);

        *actuales.write().unwrap() = vec!["#".to_string()];
        router.process_message(&msg);
        addon.wait_calls(1);
        assert_eq!(addon.calls(), 1);
    }

    #[test]
    fn register_background_se_ejecuta() {
        let router = Router::new(None);
        let ejecutado = Arc::new(AtomicUsize::new(0));
        {
            let ejecutado = ejecutado.clone();
            router.register_background(
                "prueba",
                Arc::new(move |_, _| {
                    ejecutado.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
            );
        }
        let dir = tempfile::tempdir().unwrap();
        router
            .start_backgrounds(None, Some(Arc::new(Store::new(dir.path().join("c.json")))))
            .unwrap();
        assert_eq!(ejecutado.load(Ordering::SeqCst), 1);
    }

    struct InitAddon {
        veces: Arc<AtomicUsize>,
    }

    impl Addon for InitAddon {
        fn commands(&self) -> Vec<String> {
            vec!["initdemo".into()]
        }

        fn handle(&self, _ctx: &Context) -> Result<()> {
            Ok(())
        }

        fn init(&self) -> Option<BackgroundFn> {
            let veces = self.veces.clone();
            Some(Arc::new(move |_, _| {
                veces.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }))
        }
    }

    #[test]
    fn register_background_acepta_addon_con_init() {
        let router = Router::new(None);
        let veces = Arc::new(AtomicUsize::new(0));
        let addon = Arc::new(InitAddon {
            veces: veces.clone(),
        });
        router.register(addon.clone());
        router.start_backgrounds(None, None).unwrap();
        assert_eq!(veces.load(Ordering::SeqCst), 1);

        router.register(addon);
        router.start_backgrounds(None, None).unwrap();
        assert_eq!(veces.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dispatch_heavy_no_bloquea_ligero() {
        let router = Router::new(None);

        let (entro_tx, entro_rx) = mpsc::channel();
        let (liberar_tx, liberar_rx) = mpsc::channel::<()>();
        let liberar_rx = Arc::new(Mutex::new(liberar_rx));
        let pesado = FuncAddon::heavy(&["pesado"], move |_| {
            entro_tx.send(()).unwrap();
            liberar_rx.lock().unwrap().recv().unwrap();
            Ok(())
        });

        let (ligero_tx, ligero_rx) = mpsc::channel();
        let ligero = FuncAddon::new(&["ping"], move |_| {
            ligero_tx.send(()).unwrap();
            Ok(())
        });

        router.register(pesado);
        router.register(ligero);

        router
            .dispatch(&Context {
                command: "pesado".into(),
                ..Default::default()
            })
            .unwrap();
        entro_rx.recv_timeout(Duration::from_secs(3)).unwrap();

        router
            .dispatch(&Context {
                command: "ping".into(),
                ..Default::default()
            })
            .unwrap();
        ligero_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        liberar_tx.send(()).unwrap();
    }

    #[test]
    fn dispatch_heavy_exclusion_mutua() {
        let router = Router::with_heavy_concurrency(1);

        let actual = Arc::new(AtomicUsize::new(0));
        let maximo = Arc::new(AtomicUsize::new(0));
        let (entro_tx, entro_rx) = mpsc::channel();
        let liberar = Arc::new((Mutex::new(false), Condvar::new()));

        let pesado = FuncAddon::heavy(&["pesado"], {
            let actual = actual.clone();
            let maximo = maximo.clone();
            let liberar = liberar.clone();
            move |_| {
                let ahora = actual.fetch_add(1, Ordering::SeqCst) + 1;
                maximo.fetch_max(ahora, Ordering::SeqCst);
                entro_tx.send(()).unwrap();
                let (lock, cond) = &*liberar;
                let mut abierto = lock.lock().unwrap();
                while !*abierto {
                    abierto = cond.wait(abierto).unwrap();
                }
                actual.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            }
        });
        router.register(pesado);

        let (reaccion_tx, reaccion_rx) = mpsc::channel();
        let nuevo_ctx = || Context {
            command: "pesado".into(),
            react_hook: Some(Arc::new({
                let reaccion_tx = reaccion_tx.clone();
                move |emoji: &str| {
                    reaccion_tx.send(emoji.to_string()).unwrap();
                    Ok(())
                }
            })),
            ..Default::default()
        };

        router.dispatch(&nuevo_ctx()).unwrap();
        entro_rx.recv_timeout(Duration::from_secs(3)).unwrap();

        router.dispatch(&nuevo_ctx()).unwrap();
        assert_eq!(
            reaccion_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            "🕒"
        );
        assert!(
            entro_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "los dos comandos pesados corrieron a la vez"
        );

        let (lock, cond) = &*liberar;
        *lock.lock().unwrap() = true;
        cond.notify_all();

        entro_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(maximo.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dispatch_recupera_panic() {
        let router = Router::new(None);
        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        {
            let logs = logs.clone();
            router.set_logger(Arc::new(move |line| {
                logs.lock().unwrap().push(line.to_string());
            }));
        }

        router.register(FuncAddon::new(&["panico"], |_| panic!("boom")));

        let (tx, rx) = mpsc::channel();
        let ctx = Context {
            command: "panico".into(),
            react_hook: Some(Arc::new(move |emoji: &str| {
                tx.send(emoji.to_string()).unwrap();
                Ok(())
            })),
            ..Default::default()
        };
        router.dispatch(&ctx).unwrap();

        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            "❌",
            "el panic debió reaccionar con ❌"
        );

        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let joined = logs.lock().unwrap().join("\n");
            if joined.contains("panic en addon") && joined.contains("boom") {
                break;
            }
            assert!(Instant::now() < deadline, "log incompleto: {joined}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
