//! `.server`: estado de un servidor de Minecraft. Réplica de `addons/server.go`.
//!
//! shortcut: no se resuelve el SRV de Aternos (Rust std no tiene lookup SRV);
//! se conecta al host/puerto indicados. Añadir `hickory-resolver` si hace falta.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use whatsbot_core::{Addon, Context, CoreError, Result};

const DEFAULT_SERVER: &str = "FocaTostada.aternos.me";

type PingFn = Arc<dyn Fn(&str, u16) -> Result<ServerStatus> + Send + Sync>;

/// Addon de estado de servidor de Minecraft.
pub struct Server {
    default_server: String,
    ping: PingFn,
}

impl Server {
    /// Addon con el servidor por defecto de `MC_DEFAULT_SERVER`.
    pub fn new() -> Self {
        Self {
            default_server: std::env::var("MC_DEFAULT_SERVER").unwrap_or_default(),
            ping: Arc::new(ping),
        }
    }

    /// Addon con el servidor por defecto inyectado (tests).
    pub fn with_default(default_server: impl Into<String>) -> Self {
        Self {
            default_server: default_server.into(),
            ping: Arc::new(ping),
        }
    }

    /// Sustituye el sondeo del servidor (tests).
    pub fn with_ping(
        mut self,
        ping: impl Fn(&str, u16) -> Result<ServerStatus> + Send + Sync + 'static,
    ) -> Self {
        self.ping = Arc::new(ping);
        self
    }
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

/// Separa `ip:puerto` con 25565 por defecto.
pub fn parse_target(args: &[String], default_server: &str) -> (String, u16) {
    let mut target = if default_server.trim().is_empty() {
        DEFAULT_SERVER.to_string()
    } else {
        default_server.trim().to_string()
    };
    if let Some(first) = args.first() {
        if !first.trim().is_empty() {
            target = first.trim().to_string();
        }
    }
    let mut port = 25565u16;
    if let Some((host, raw_port)) = target.rsplit_once(':') {
        if let Ok(p) = raw_port.parse::<u16>() {
            if p > 0 {
                port = p;
                target = host.to_string();
            }
        }
    }
    (target, port)
}

/// Estado devuelto por el protocolo de status.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ServerStatus {
    /// Versión del servidor.
    #[serde(default)]
    pub version: Version,
    /// Jugadores.
    #[serde(default)]
    pub players: Players,
}

/// Versión del servidor.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Version {
    /// Nombre de la versión.
    #[serde(default)]
    pub name: String,
}

/// Jugadores conectados.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Players {
    /// En línea.
    #[serde(default)]
    pub online: i64,
    /// Máximo.
    #[serde(default)]
    pub max: i64,
    /// Muestra de jugadores.
    #[serde(default)]
    pub sample: Vec<SamplePlayer>,
}

/// Jugador de la muestra.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct SamplePlayer {
    /// Nombre.
    #[serde(default)]
    pub name: String,
}

/// Varint con signo del protocolo de Minecraft.
pub fn varint(value: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    let mut uv = value as u32;
    loop {
        let mut byte = (uv & 0x7F) as u8;
        uv >>= 7;
        if uv != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if uv == 0 || out.len() >= 5 {
            break;
        }
    }
    out
}

/// Lee un varint (máx. 5 bytes).
pub fn read_varint(reader: &mut impl Read) -> Result<i32> {
    let mut value: u32 = 0;
    for shift in (0..35).step_by(7) {
        let mut byte = [0u8; 1];
        reader
            .read_exact(&mut byte)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        value |= ((byte[0] & 0x7F) as u32) << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(value as i32);
        }
    }
    Err(CoreError::Message("varint inválido".into()))
}

/// Cadena con longitud prefijada.
pub fn server_string(s: &str) -> Vec<u8> {
    let mut out = varint(s.len() as i32);
    out.extend_from_slice(s.as_bytes());
    out
}

/// Handshake + status del protocolo de Minecraft.
pub fn ping(host: &str, port: u16) -> Result<ServerStatus> {
    let addr = format!("{host}:{port}");
    let mut conn = TcpStream::connect(&addr).map_err(|err| CoreError::Message(err.to_string()))?;
    conn.set_read_timeout(Some(Duration::from_secs(15))).ok();
    conn.set_write_timeout(Some(Duration::from_secs(15))).ok();

    // Handshake
    let mut handshake = Vec::new();
    handshake.extend(varint(0x00));
    handshake.extend(varint(767));
    handshake.extend(server_string(host));
    handshake.extend((port as u32).to_be_bytes()[2..].iter());
    handshake.extend(varint(1));
    conn.write_all(&varint(handshake.len() as i32))
        .map_err(|err| CoreError::Message(err.to_string()))?;
    conn.write_all(&handshake)
        .map_err(|err| CoreError::Message(err.to_string()))?;

    // Status request
    let mut request = varint(0x00);
    request.push(0x00);
    conn.write_all(&request)
        .map_err(|err| CoreError::Message(err.to_string()))?;

    let mut reader = conn;
    let length = read_varint(&mut reader)? as usize;
    let mut payload = vec![0u8; length];
    reader
        .read_exact(&mut payload)
        .map_err(|err| CoreError::Message(err.to_string()))?;

    let mut cursor = std::io::Cursor::new(payload);
    let _packet_id = read_varint(&mut cursor)?;
    let json_len = read_varint(&mut cursor)? as usize;
    let mut raw = vec![0u8; json_len];
    cursor
        .read_exact(&mut raw)
        .map_err(|err| CoreError::Message(err.to_string()))?;
    serde_json::from_slice(&raw).map_err(|err| CoreError::Message(err.to_string()))
}

fn limpiar_colores(texto: &str) -> String {
    let mut out = String::with_capacity(texto.len());
    let mut chars = texto.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            let _ = chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

impl Addon for Server {
    fn commands(&self) -> Vec<String> {
        vec!["server".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let (target_ip, target_port) = parse_target(&ctx.args, &self.default_server);
        ctx.react("⏳")?;

        let result = (self.ping)(&target_ip, target_port);
        let status = match result {
            Ok(status) => status,
            Err(_) => {
                let _ = ctx.reply(&format!(
                    "🔴 El servidor *{target_ip}* está apagado o es inaccesible.\n\n_Aternos bloquea activamente las consultas desde la IP del VPS._"
                ));
                return ctx.react("❌");
            }
        };

        let mut out = String::new();
        out.push_str("🟢 *Servidor Activo* 🟢\n\n");
        out.push_str(&format!("*IP:* {target_ip}\n"));
        out.push_str(&format!("*Puerto Real:* {target_port}\n"));
        out.push_str(&format!("*Versión:* {}\n", status.version.name));
        out.push_str(&format!(
            "*Jugadores:* {} / {}\n",
            status.players.online, status.players.max
        ));
        if !status.players.sample.is_empty() {
            out.push_str("\n*Jugadores conectados:*\n");
            for player in &status.players.sample {
                out.push_str(&format!("🎮 {}\n", limpiar_colores(&player.name)));
            }
        }
        ctx.reply(&out)?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};
    use std::sync::Arc;

    use crate::testutil::Capture;

    use super::*;

    #[test]
    fn server_commands() {
        assert_eq!(Server::new().commands(), vec!["server".to_string()]);
    }

    #[test]
    fn server_parse_target() {
        let (host, port) = parse_target(&[], "");
        assert_eq!((host.as_str(), port), (DEFAULT_SERVER, 25565));

        let (host, port) = parse_target(&["mc.example.com:25570".to_string()], "");
        assert_eq!((host.as_str(), port), ("mc.example.com", 25570));

        let (host, port) = parse_target(&["mc.example.com:abc".to_string()], "");
        assert_eq!((host.as_str(), port), ("mc.example.com:abc", 25565));
    }

    #[test]
    fn server_varint_roundtrip() {
        for valor in [0, 1, 127, 128, 255, 300, 767, 65535] {
            let raw = varint(valor);
            let got = read_varint(&mut Cursor::new(raw)).unwrap();
            assert_eq!(got, valor, "varint {valor}");
        }
    }

    #[test]
    fn server_string_prefija_longitud() {
        let raw = server_string("hola");
        assert_eq!(raw.len(), 5);
        assert_eq!(raw[0], 4);
        assert_eq!(&raw[1..], b"hola");
    }

    fn servidor_falso() -> (u16, std::thread::JoinHandle<()>) {
        use std::io::Write as _;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let json = br#"{"version":{"name":"1.21"},"players":{"online":3,"max":20,"sample":[{"name":"Ana"}]}}"#;
            let mut payload = varint(0);
            payload.extend(varint(json.len() as i32));
            payload.extend_from_slice(json);
            let mut out = varint(payload.len() as i32);
            out.extend(payload);
            let _ = stream.write_all(&out);
        });
        (port, handle)
    }

    #[test]
    fn server_handle_muestra_estado() {
        let (port, _h) = servidor_falso();
        let c = Arc::new(Capture::default());
        let ctx = c.ctx("server", &[]);
        Server::with_default(format!("127.0.0.1:{port}"))
            .handle(&ctx)
            .unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("Servidor Activo"), "{textos:?}");
        assert!(textos[0].contains("1.21"), "{textos:?}");
        assert!(textos[0].contains("3 / 20"), "{textos:?}");
        assert!(textos[0].contains("🎮 Ana"), "{textos:?}");
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn server_handle_inaccesible() {
        let c = Arc::new(Capture::default());
        let ctx = c.ctx("server", &[]);
        Server::with_default("127.0.0.1:1").handle(&ctx).unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("apagado o es inaccesible"), "{textos:?}");
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn varint_invalido() {
        let mut r = std::io::Cursor::new(vec![0x80u8, 0x80, 0x80, 0x80, 0x80, 0x80]);
        assert!(read_varint(&mut r).is_err());
    }

    #[test]
    fn server_ping_servidor_local() {
        use std::io::Write as _;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let json = br#"{"version":{"name":"1.21"},"players":{"online":3,"max":20,"sample":[{"name":"Ana"}]}}"#;
            let mut payload = varint(0);
            payload.extend(varint(json.len() as i32));
            payload.extend_from_slice(json);
            let mut out = varint(payload.len() as i32);
            out.extend(payload);
            let _ = stream.write_all(&out);
        });

        let status = ping("127.0.0.1", addr.port()).unwrap();
        assert_eq!(status.version.name, "1.21");
        assert_eq!(status.players.online, 3);
        assert_eq!(status.players.sample[0].name, "Ana");
    }
}
