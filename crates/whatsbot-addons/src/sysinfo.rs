//! `.sysinfo` / `.sistema`: estado del bot. Réplica de `addons/sysinfo.go`.
//!
//! Diferencia deliberada: en Rust no hay runtime con GC; se informa la versión
//! del crate, la plataforma y el uso de memoria del proceso leído de
//! `/proc/self/status` (RSS y datos).

use std::sync::Arc;
use std::time::Instant;

use whatsbot_core::{Addon, Context, Result};

type MemFn = Arc<dyn Fn() -> (u64, u64) + Send + Sync>;
type NowFn = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Addon de estado del sistema.
pub struct Sysinfo {
    start: Instant,
    now: NowFn,
    mem: MemFn,
}

impl Sysinfo {
    /// Addon con reloj y memoria reales.
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            now: Arc::new(Instant::now),
            mem: Arc::new(mem_info),
        }
    }

    /// Addon con reloj y memoria inyectados (tests).
    pub fn with(start: Instant, now: NowFn, mem: MemFn) -> Self {
        Self { start, now, mem }
    }
}

impl Default for Sysinfo {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Sysinfo {
    fn commands(&self) -> Vec<String> {
        vec!["sysinfo".into(), "sistema".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let (rss, heap) = (self.mem)();
        let uptime = (self.now)().duration_since(self.start).as_secs_f64() / 3600.0;
        let uptime = (uptime * 100.0).round() / 100.0;

        let text = format!(
            "🤖 *Bot Status*\n\n\
             ⚙️ *Sistema*\n\
             • Rust: {}\n\
             • Plataforma: {}\n\n\
             💾 *Memoria*\n\
             • RSS: {:.2} MB\n\
             • Datos (VmData): {:.2} MB\n\n\
             🕒 *Uptime*: {uptime:.2} horas",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            rss as f64 / 1024.0 / 1024.0,
            heap as f64 / 1024.0 / 1024.0
        );

        if ctx.reply(&text).is_err() {
            return ctx.react("❌");
        }
        Ok(())
    }
}

/// Memoria del proceso en bytes: (RSS, datos). En sistemas sin `/proc`
/// devuelve ceros.
fn mem_info() -> (u64, u64) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (0, 0);
    };
    let leer = |clave: &str| -> u64 {
        status
            .lines()
            .find(|line| line.starts_with(clave))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|kb| kb.parse::<u64>().ok())
            .map(|kb| kb * 1024)
            .unwrap_or(0)
    };
    (leer("VmRSS:"), leer("VmData:"))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testutil::Capture;

    #[test]
    fn sysinfo_commands() {
        assert_eq!(
            Sysinfo::new().commands(),
            vec!["sysinfo".to_string(), "sistema".to_string()]
        );
    }

    #[test]
    fn sysinfo_handle() {
        let start = Instant::now();
        let sysinfo = Sysinfo::with(
            start,
            Arc::new(move || start + Duration::from_secs(2 * 3600)),
            Arc::new(|| (10 * 1024 * 1024, 4 * 1024 * 1024)),
        );
        let c = Arc::new(Capture::default());
        sysinfo.handle(&c.ctx("sysinfo", &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        for want in ["Bot Status", "Rust:", "RSS:", "Uptime"] {
            assert!(texts[0].contains(want), "texto sin {want:?}: {}", texts[0]);
        }
        assert!(texts[0].contains("Uptime*: 2.00 horas"));
    }

    #[test]
    fn sysinfo_default_y_memoria_real() {
        assert_eq!(Sysinfo::default().commands().len(), 2);
        let (rss, datos) = mem_info();
        assert!(rss > 0, "RSS real debe ser positivo en Linux");
        assert!(datos > 0, "los datos reales deben ser positivos en Linux");
    }

    #[test]
    fn sysinfo_reacciona_si_no_puede_responder() {
        let start = Instant::now();
        let sysinfo = Sysinfo::with(start, Arc::new(move || start), Arc::new(|| (0, 0)));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("sysinfo", &[]);
        ctx.send_hook = Some(Arc::new(|_| {
            Err(whatsbot_core::CoreError::Message("sin transporte".into()))
        }));
        sysinfo.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["❌".to_string()]);
    }
}
