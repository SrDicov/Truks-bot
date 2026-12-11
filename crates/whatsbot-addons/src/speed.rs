//! `.speed`: réplica de `addons/speed.go`. Solo dueños.

use std::io::{Read, copy};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use whatsbot_core::{Addon, Context, CoreError, Result};

use crate::shared::owner_numbers;

const SPEED_MAX_BYTES: u64 = 25 * 1024 * 1024;

/// Resultado de la medición.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedResult {
    /// Megabits por segundo.
    pub mbps: f64,
    /// Latencia en milisegundos.
    pub latency_ms: f64,
}

/// Addon del speedtest.
pub struct Speed {
    url: String,
    http: Client,
    owners: Vec<String>,
}

impl Speed {
    /// Addon con la URL real y los dueños de `OWNER_NUMBERS`.
    pub fn new() -> Self {
        Self {
            url: "https://speed.cloudflare.com/__down?bytes=10000000".into(),
            http: Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .expect("cliente HTTP válido"),
            owners: owner_numbers(),
        }
    }

    /// Addon con URL, cliente y dueños inyectados (tests).
    pub fn with(url: impl Into<String>, http: Client, owners: Vec<String>) -> Self {
        Self {
            url: url.into(),
            http,
            owners,
        }
    }

    /// Descarga `url` y calcula Mbps + latencia.
    pub fn measure(&self) -> Result<SpeedResult> {
        let start = Instant::now();
        let response = self
            .http
            .get(&self.url)
            .header("User-Agent", "WhatsBotOnMySelf/1.0")
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!("HTTP {}", response.status())));
        }

        let latency = start.elapsed();
        let read_start = Instant::now();
        let n = copy(&mut response.take(SPEED_MAX_BYTES), &mut std::io::sink())
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let elapsed = read_start.elapsed().as_secs_f64().max(0.001);
        Ok(SpeedResult {
            mbps: n as f64 * 8.0 / elapsed / 1_000_000.0,
            latency_ms: latency.as_millis() as f64,
        })
    }
}

impl Default for Speed {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Speed {
    fn commands(&self) -> Vec<String> {
        vec!["speed".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        // La propia cuenta del bot es dueña aunque el remitente llegue como LID.
        if !crate::shared::sender_is_self(ctx)
            && !self
                .owners
                .iter()
                .any(|owner| *owner == ctx.sender_jid().user)
        {
            return ctx.react("⛔");
        }

        let mut texto_id = String::new();
        if ctx.send_id_hook.is_some() || ctx.transport.is_some() {
            if let Ok(id) = ctx.send_text_id("🚀 Iniciando Speedtest...") {
                texto_id = id;
            }
        } else {
            let _ = ctx.reply("🚀 Iniciando Speedtest...");
        }

        let result = self.measure();
        match result {
            Err(err) => {
                tracing::error!(error = %err, "error del test de velocidad");
                ctx.edit(&texto_id, "❌ Error al ejecutar el test.")
            }
            Ok(result) => {
                let text = format!(
                    "📊 *Resultado Speedtest*\n\n\
                     ⬇️ Descarga: *{:.2} Mbps*\n\
                     ⬆️ Subida: *{:.2} Mbps*\n\
                     ⏱️ Latencia: *{:.0} ms*",
                    result.mbps, result.mbps, result.latency_ms
                );
                ctx.edit(&texto_id, &text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::testserver::{Response, serve_once};
    use whatsbot_core::message::{Message, MessageInfo, ReceivedMessage};

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn ctx_speed(
        sender: &str,
        texts: Arc<Mutex<Vec<String>>>,
        reactions: Arc<Mutex<Vec<String>>>,
    ) -> Context {
        Context {
            command: "speed".into(),
            message: Some(Arc::new(ReceivedMessage {
                info: MessageInfo {
                    sender: whatsbot_core::Jid::new(
                        sender,
                        whatsbot_core::jid::DEFAULT_USER_SERVER,
                    ),
                    ..Default::default()
                },
                ..Default::default()
            })),
            send_hook: Some(Arc::new(move |msg: &Message| {
                texts.lock().unwrap().push(msg.extract_text());
                Ok(())
            })),
            react_hook: Some(Arc::new(move |emoji: &str| {
                reactions.lock().unwrap().push(emoji.to_string());
                Ok(())
            })),
            ..Default::default()
        }
    }

    #[test]
    fn speed_commands() {
        assert_eq!(Speed::new().commands(), vec!["speed".to_string()]);
    }

    #[test]
    fn speed_measure() {
        let (url, _handle) = serve_once(Response::ok(
            "application/octet-stream",
            vec![0u8; 1024 * 1024],
        ));
        let speed = Speed::with(url, cliente(), vec![]);
        let res = speed.measure().unwrap();
        assert!(res.mbps > 0.0, "Mbps inválido: {res:?}");
        assert!(res.latency_ms >= 0.0);
    }

    #[test]
    fn speed_propia_cuenta_lid() {
        let (url, _handle) = serve_once(Response::ok(
            "application/octet-stream",
            vec![0u8; 64 * 1024],
        ));
        let texts = Arc::new(Mutex::new(Vec::new()));
        let reactions = Arc::new(Mutex::new(Vec::new()));
        let mut ctx = ctx_speed("150247066079486", texts.clone(), reactions.clone());
        if let Some(message) = ctx.message.clone() {
            ctx.message = Some(Arc::new(ReceivedMessage {
                info: MessageInfo {
                    is_from_me: true,
                    ..message.info.clone()
                },
                ..Default::default()
            }));
        }
        Speed::with(url, cliente(), vec![]).handle(&ctx).unwrap();
        assert!(
            !reactions.lock().unwrap().contains(&"⛔".to_string()),
            "la propia cuenta no debe ser rechazada"
        );
        assert!(
            texts
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("Resultado Speedtest")
        );
    }

    #[test]
    fn speed_no_owner() {
        let texts = Arc::new(Mutex::new(Vec::new()));
        let reactions = Arc::new(Mutex::new(Vec::new()));
        let ctx = ctx_speed("584000000000", texts.clone(), reactions.clone());
        Speed::with("http://127.0.0.1:1", cliente(), vec!["584111".into()])
            .handle(&ctx)
            .unwrap();
        assert_eq!(reactions.lock().unwrap().clone(), vec!["⛔".to_string()]);
    }

    #[test]
    fn speed_handler_texto() {
        let (url, _handle) = serve_once(Response::ok(
            "application/octet-stream",
            vec![0u8; 256 * 1024],
        ));
        let texts = Arc::new(Mutex::new(Vec::new()));
        let reactions = Arc::new(Mutex::new(Vec::new()));
        let ctx = ctx_speed("58412345678", texts.clone(), reactions);

        Speed::with(url, cliente(), vec!["58412345678".into()])
            .handle(&ctx)
            .unwrap();
        let texts = texts.lock().unwrap();
        assert!(texts.len() >= 2);
        assert!(texts.last().unwrap().contains("Resultado Speedtest"));
    }

    #[test]
    fn speed_edita_resultado() {
        let (url, _handle) = serve_once(Response::ok(
            "application/octet-stream",
            vec![0u8; 128 * 1024],
        ));
        let editado = Arc::new(Mutex::new(String::new()));
        let ctx = Context {
            command: "speed".into(),
            message: Some(Arc::new(ReceivedMessage {
                info: MessageInfo {
                    sender: whatsbot_core::Jid::new(
                        "58412345678",
                        whatsbot_core::jid::DEFAULT_USER_SERVER,
                    ),
                    ..Default::default()
                },
                ..Default::default()
            })),
            send_id_hook: Some(Arc::new(|_| Ok("ID-SPEED".to_string()))),
            edit_hook: Some({
                let editado = editado.clone();
                Arc::new(move |id: &str, texto: &str| {
                    *editado.lock().unwrap() = format!("{id}|{texto}");
                    Ok(())
                })
            }),
            ..Default::default()
        };
        Speed::with(url, cliente(), vec!["58412345678".into()])
            .handle(&ctx)
            .unwrap();
        let editado = editado.lock().unwrap().clone();
        assert!(
            editado.starts_with("ID-SPEED|📊 *Resultado Speedtest*"),
            "edición inesperada: {editado:?}"
        );
    }
}
