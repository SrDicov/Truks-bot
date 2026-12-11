//! Descarga a disco con presupuesto: base compartida de `dl` y `twitter`.
//! Réplica de `addons/dl_disk.go`.

use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use reqwest::blocking::Client;
use whatsbot_core::Jid;

const FREE_RATIO: i64 = 60;

/// Tamaño a partir del cual se avisa y se envía como documento.
pub const WARN_SIZE: i64 = 60 * 1024 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; WhatsBotOnMySelf)";

/// Error de descarga con semántica de los errores centinela de Go.
#[derive(Debug, thiserror::Error)]
pub enum DlError {
    /// La URL devuelve una página HTML, no un archivo.
    #[error("la URL devuelve una página, no un archivo")]
    Html,
    /// El archivo es demasiado grande para enviarlo.
    #[error("el archivo es demasiado grande para enviarlo")]
    TooBigToSend,
    /// Cualquier otro error con mensaje.
    #[error("{0}")]
    Message(String),
}

/// Archivo descargado en disco.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DlFile {
    /// Ruta temporal.
    pub path: PathBuf,
    /// Nombre del archivo.
    pub filename: String,
    /// Tipo de contenido.
    pub content_type: String,
    /// Tamaño en bytes.
    pub size: i64,
}

/// Descargador a disco con topes configurables.
pub struct DlDisk {
    /// Directorio de descargas temporales.
    pub temp_root: PathBuf,
    /// Tope duro en bytes.
    pub hard_cap: i64,
    /// Tope para enviar por WhatsApp.
    pub send_max: i64,
    bloquear_privados: bool,
    http: Client,
}

fn puerto_conocido(url: &url::Url) -> u16 {
    url.port()
        .unwrap_or(if url.scheme() == "http" { 80 } else { 443 })
}

/// `true` si una IP no puede ser destino legítimo de una URL pública
/// (privada, loopback, link-local, multicast, no especificada ni de documentación).
pub(crate) fn ip_es_privada(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 100 && (96..=127).contains(&v4.octets()[1])
                || v4.octets()[0] == 192 && v4.octets()[1] == 0 && v4.octets()[2] == 0
                || v4.octets()[0] == 198 && (18..=19).contains(&v4.octets()[1])
                || v4.octets()[0] == 240
                || v4.octets()[0..3] == [192, 0, 2]
                || v4.octets()[0..3] == [198, 51, 100]
                || v4.octets()[0..3] == [203, 0, 113]
        }
        IpAddr::V6(v6) => {
            v6.is_unique_local()
                || v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unspecified()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| ip_es_privada(IpAddr::V4(v4)))
                || v6.segments()[0..6] == [0, 0, 0, 0, 0, 0]
                    && v6.segments()[6] != 0
                    && v6.segments()[7] != 0
                    && {
                        let o = v6.octets();
                        ip_es_privada(IpAddr::V4(std::net::Ipv4Addr::new(
                            o[12], o[13], o[14], o[15],
                        )))
                    }
        }
    }
}

fn host_resuelve_privado(host: &str, port: u16) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    if host.is_empty() {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip_es_privada(ip);
    }
    match (host, port).to_socket_addrs() {
        Ok(mut addrs) => addrs.any(|a| ip_es_privada(a.ip())),
        Err(_) => false,
    }
}

/// `true` si la URL apunta a un host privado/reservado (literal o resuelto).
pub(crate) fn url_es_privada(url: &url::Url) -> bool {
    if url.scheme() != "http" && url.scheme() != "https" {
        return false;
    }
    let host = url.host_str().unwrap_or("").to_string();
    if host.is_empty() {
        return false;
    }
    if let Some(parsed_host) = url.host() {
        match parsed_host {
            url::Host::Ipv4(ip) => return ip_es_privada(IpAddr::V4(ip)),
            url::Host::Ipv6(ip) => return ip_es_privada(IpAddr::V6(ip)),
            url::Host::Domain(_) => {}
        }
    }
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return true;
    }
    host_resuelve_privado(&host, puerto_conocido(url))
}

fn cliente_http(bloquear_privados: bool) -> Client {
    let builder = Client::builder().timeout(Duration::from_secs(5 * 60));
    let builder = if bloquear_privados {
        builder.redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            let host = url.host_str().unwrap_or("");
            if !host.is_empty() && url_es_privada(url) {
                attempt.error("redirección a host privado rechazada")
            } else if attempt.previous().len() >= 10 {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
    } else {
        builder
    };
    builder.build().expect("cliente HTTP válido")
}

impl DlDisk {
    /// Descargador con los valores del original.
    pub fn new() -> Self {
        Self {
            temp_root: std::env::temp_dir().join("dl"),
            hard_cap: 2 * 1024 * 1024 * 1024,
            send_max: 200 * 1024 * 1024,
            bloquear_privados: true,
            http: cliente_http(true),
        }
    }

    /// Descargador con raíz temporal inyectada (tests).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        let mut disk = Self::new();
        disk.temp_root = root.into();
        disk.sin_bloqueo_privados()
    }

    /// Desactiva el bloqueo de hosts privados (tests con servidor local).
    pub fn sin_bloqueo_privados(mut self) -> Self {
        if self.bloquear_privados {
            self.bloquear_privados = false;
            self.http = cliente_http(false);
        }
        self
    }

    /// Presupuesto disponible: mínimo entre el tope duro y el 60 % libre.
    pub fn budget(&self) -> std::result::Result<i64, DlError> {
        std::fs::create_dir_all(&self.temp_root)
            .map_err(|err| DlError::Message(err.to_string()))?;
        let free = fs2::available_space(&self.temp_root)
            .map_err(|err| DlError::Message(err.to_string()))? as i64;
        let mut budget = self.hard_cap;
        let ratio = free * FREE_RATIO / 100;
        if ratio < budget {
            budget = ratio;
        }
        if budget <= 0 {
            return Err(DlError::Message("sin espacio libre suficiente".into()));
        }
        Ok(budget)
    }

    /// Descarga una URL directa con tope de disco.
    pub fn direct(&self, raw_url: &str) -> std::result::Result<DlFile, DlError> {
        let url = url::Url::parse(raw_url).map_err(|_| DlError::Message("URL inválida".into()))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(DlError::Message("URL inválida".into()));
        }
        if self.bloquear_privados && url_es_privada(&url) {
            return Err(DlError::Message("destino privado rechazado".into()));
        }
        let budget = self.budget()?;

        let response = self
            .http
            .get(raw_url)
            .header("User-Agent", USER_AGENT)
            .send()
            .map_err(|err| DlError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(DlError::Message(format!("HTTP {}", response.status())));
        }
        let ct = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if ct.to_lowercase().starts_with("text/html") {
            return Err(DlError::Html);
        }
        let content_length = response.content_length().unwrap_or(0) as i64;
        if content_length > budget {
            return Err(DlError::Message(format!(
                "el archivo pesa {} y el límite es {}",
                fmt_bytes(content_length),
                fmt_bytes(budget)
            )));
        }
        if content_length > self.send_max {
            return Err(DlError::TooBigToSend);
        }

        std::fs::create_dir_all(&self.temp_root)
            .map_err(|err| DlError::Message(err.to_string()))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = self.temp_root.join(format!("dl-{stamp}.part"));
        let mut tmp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|err| DlError::Message(err.to_string()))?;

        let written =
            std::io::copy(&mut response.take(budget as u64 + 1), &mut tmp).map_err(|err| {
                let _ = std::fs::remove_file(&path);
                DlError::Message(err.to_string())
            })? as i64;
        if let Err(err) = tmp.flush_close() {
            let _ = std::fs::remove_file(&path);
            return Err(DlError::Message(err));
        }
        if written > budget {
            let _ = std::fs::remove_file(&path);
            return Err(DlError::Message(format!(
                "el archivo supera el límite de {}",
                fmt_bytes(budget)
            )));
        }

        Ok(DlFile {
            path,
            filename: filename(&ct, &url),
            content_type: ct,
            size: written,
        })
    }
}

impl Default for DlDisk {
    fn default() -> Self {
        Self::new()
    }
}

trait FlushClose {
    fn flush_close(&mut self) -> std::result::Result<(), String>;
}

impl FlushClose for std::fs::File {
    fn flush_close(&mut self) -> std::result::Result<(), String> {
        use std::io::Write;
        self.flush().map_err(|err| err.to_string())?;
        self.sync_all().map_err(|err| err.to_string())
    }
}

/// Tamaño legible (`?`, `512 KB`, `1.5 MB`, `2.0 GB`).
pub fn fmt_bytes(n: i64) -> String {
    if n <= 0 {
        return "?".to_string();
    }
    if n >= 1024 * 1024 * 1024 {
        return format!("{:.1} GB", n as f64 / (1024.0 * 1024.0 * 1024.0));
    }
    if n < 1024 * 1024 {
        return format!("{:.0} KB", n as f64 / 1024.0);
    }
    format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
}

/// Nombre del archivo desde `Content-Disposition` o la URL.
pub fn filename(content_disposition: &str, url: &url::Url) -> String {
    if !content_disposition.is_empty() {
        for part in content_disposition.split(';') {
            let part = part.trim();
            if let Some(value) = part.strip_prefix("filename=") {
                let name = value.trim().trim_matches('"').trim();
                if !name.is_empty() {
                    return name.rsplit('/').next().unwrap_or(name).to_string();
                }
            }
        }
    }
    let base = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or("");
    if !base.is_empty() && base != "." && base != "/" {
        return base.to_string();
    }
    "archivo".to_string()
}

/// JID de reserva para helpers que lo necesiten.
pub fn placeholder_jid() -> Jid {
    Jid::empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testserver::{Response, serve_many};

    #[test]
    fn fmt_bytes_tabla() {
        assert_eq!(fmt_bytes(0), "?");
        assert_eq!(fmt_bytes(-1), "?");
        assert_eq!(fmt_bytes(512 * 1024), "512 KB");
        assert_eq!(fmt_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024 / 2), "1.5 MB");
        assert_eq!(fmt_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
    }

    #[test]
    fn filename_tabla() {
        let url = url::Url::parse("https://sitio.test/ruta/doc.pdf?x=1").unwrap();
        assert_eq!(
            filename("attachment; filename=\"otro.txt\"", &url),
            "otro.txt"
        );
        assert_eq!(filename("", &url), "doc.pdf");
        let raiz = url::Url::parse("https://sitio.test/").unwrap();
        assert_eq!(filename("", &raiz), "archivo");
    }

    #[test]
    fn direct_descarga_archivo() {
        let (server, handle) = serve_many(1, |_| Response {
            status: 200,
            content_type: "application/pdf",
            body: b"hola mundo".to_vec(),
        });
        let dir = tempfile::tempdir().unwrap();
        let disk = DlDisk::with_root(dir.path());
        let file = disk.direct(&server).unwrap();
        handle.join().unwrap();

        assert_eq!(file.size, 10);
        assert_eq!(file.content_type, "application/pdf");
        assert_eq!(std::fs::read(&file.path).unwrap(), b"hola mundo");
        assert!(file.filename.starts_with("dl-") || !file.filename.is_empty());
        let _ = std::fs::remove_file(&file.path);
    }

    #[test]
    fn direct_html_es_error_especifico() {
        let (server, _handle) = serve_many(1, |_| Response {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: b"<html></html>".to_vec(),
        });
        let dir = tempfile::tempdir().unwrap();
        let disk = DlDisk::with_root(dir.path());
        let err = disk.direct(&server).unwrap_err();
        assert!(matches!(err, DlError::Html), "err={err:?}");
    }

    #[test]
    fn budget_positivo_y_menor_que_tope() {
        let dir = tempfile::tempdir().unwrap();
        let disk = DlDisk::with_root(dir.path());
        let budget = disk.budget().unwrap();
        assert!(budget > 0);
        assert!(budget <= disk.hard_cap);
    }
}
