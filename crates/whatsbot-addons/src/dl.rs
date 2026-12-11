//! `.dl`: descargador único. Detecta el dominio y elige motor: X/Twitter
//! nativo, yt-dlp para vídeo o HTTP directo para archivos.
//! Réplica de `addons/dl.go`.

use whatsbot_core::{Addon, Context, Result};

use crate::dl_disk::{DlDisk, DlError, fmt_bytes};
use crate::twitter::{Twitter, status_id};
use crate::ytdl::Ytdl;

const MEDIA_HOSTS: [&str; 15] = [
    "youtube.com",
    "youtu.be",
    "tiktok.com",
    "instagram.com",
    "facebook.com",
    "fb.watch",
    "vimeo.com",
    "soundcloud.com",
    "twitch.tv",
    "dailymotion.com",
    "spotify.com",
    "music.apple.com",
    "pinterest.",
    "snapchat.com",
    "reddit.com",
];

/// Addon descargador.
pub struct Dl {
    disk: DlDisk,
    twitter: Twitter,
    ytdl: Ytdl,
}

impl Dl {
    /// Addon con motores y disco reales.
    pub fn new() -> Self {
        Self {
            disk: DlDisk::new(),
            twitter: Twitter::new(),
            ytdl: Ytdl::new(),
        }
    }

    /// Addon con disco inyectado (tests).
    /// Addon con clientes inyectados (tests).
    pub fn with_clients(disk: DlDisk, twitter: Twitter, ytdl: Ytdl) -> Self {
        Self {
            disk,
            twitter,
            ytdl,
        }
    }

    pub fn with_disk(disk: DlDisk) -> Self {
        Self {
            disk,
            twitter: Twitter::new(),
            ytdl: Ytdl::new(),
        }
    }
}

impl Default for Dl {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` si el texto es una URL HTTP(S).
pub fn is_url(s: &str) -> bool {
    let s = s.trim().to_lowercase();
    s.starts_with("http://") || s.starts_with("https://")
}

/// Texto en bruto: argumentos o, si no hay, el texto del mensaje.
pub fn raw_text(ctx: &Context) -> String {
    let raw = ctx.args.join(" ").trim().to_string();
    if raw.is_empty() {
        ctx.raw_text.trim().to_string()
    } else {
        raw
    }
}

/// `true` si el texto parece un enlace de sitio multimedia conocido.
pub fn known_media(raw: &str) -> bool {
    let lower = raw.to_lowercase();
    MEDIA_HOSTS.iter().any(|host| lower.contains(host))
}

/// Aproxima `http.DetectContentType` por magic bytes.
pub fn sniff_content_type(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG")
        || data.starts_with(b"\xff\xd8\xff")
        || data.starts_with(b"GIF8")
    {
        return "image/*";
    }
    if data.starts_with(b"RIFF") && data.len() > 12 && &data[8..12] == b"WEBP" {
        return "image/webp";
    }
    if data.starts_with(b"%PDF") {
        return "application/pdf";
    }
    if data.starts_with(b"PK\x03\x04") {
        return "application/zip";
    }
    if data.starts_with(b"OggS") {
        return "audio/ogg";
    }
    if data.starts_with(b"ID3") || data.starts_with(b"\xff\xfb") {
        return "audio/mpeg";
    }
    if data.len() > 12 && &data[4..8] == b"ftyp" {
        return "video/mp4";
    }
    if data.starts_with(b"\x1a\x45\xdf\xa3") {
        return "video/webm";
    }
    "application/octet-stream"
}

/// Texto de ayuda contextual.
pub fn help_text(ctx: &Context) -> String {
    let mut prefix = format!("{}{}", ctx.prefix, ctx.command).trim().to_string();
    if prefix.is_empty() {
        prefix = ".dl".to_string();
    }
    format!(
        "📥 *Descargador*\n\n\
         Pega cualquier enlace y elijo el motor:\n\
         • YouTube/TikTok/redes → menú de formatos\n\
         • X/Twitter → descarga nativa\n\
         • Archivo directo → descarga HTTP\n\n\
         Ejemplos:\n\
         • `{prefix} https://youtu.be/...`\n\
         • `{prefix} https://x.com/.../status/...`\n\
         • `{prefix} https://sitio.com/archivo.pdf`"
    )
}

fn fail(ctx: &Context, err: &DlError) -> Result<()> {
    let _ = ctx.react("❌");
    ctx.send_text(&format!("❌ No pude descargar ese enlace: {err}"))
}

impl Addon for Dl {
    fn commands(&self) -> Vec<String> {
        vec![
            "dl".into(),
            "yt".into(),
            "ytdl".into(),
            "ytdlp".into(),
            "youtube".into(),
            // x/tw/twitter los atiende el addon `twitter`.
        ]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let raw = raw_text(ctx);
        if raw.is_empty() {
            ctx.react("❓")?;
            return ctx.send_text(&help_text(ctx));
        }

        // X/Twitter: manejador nativo.
        if !status_id(&raw).0.is_empty() {
            return self.twitter.handle(ctx);
        }
        // Texto sin URL = búsqueda; sitios de vídeo conocidos = yt-dlp.
        if !is_url(&raw) || known_media(&raw) {
            return self.ytdl.handle(ctx);
        }

        // Cualquier otra URL: intento HTTP directo.
        ctx.react("⏳")?;
        let file = match self.disk.direct(&raw) {
            Ok(file) => file,
            Err(DlError::Html) => return self.ytdl.handle(ctx),
            Err(DlError::TooBigToSend) => {
                let _ = ctx.react("✅");
                return ctx.send_text(&format!(
                    "📦 El archivo es demasiado grande para enviarlo desde el VPS. Descárgalo directo:\n{raw}"
                ));
            }
            Err(err) => return fail(ctx, &err),
        };

        if file.size > self.disk.send_max {
            let _ = std::fs::remove_file(&file.path);
            let _ = ctx.react("✅");
            return ctx.send_text(&format!(
                "📦 El archivo pesa {} y no cabe en memoria para enviarlo. Descárgalo directo:\n{raw}",
                fmt_bytes(file.size)
            ));
        }
        let data = match std::fs::read(&file.path) {
            Ok(data) => data,
            Err(_) => {
                let _ = std::fs::remove_file(&file.path);
                let _ = ctx.react("❌");
                return ctx.send_text("❌ No pude leer el archivo descargado.");
            }
        };
        let _ = std::fs::remove_file(&file.path);

        let content_type = if file.content_type.is_empty() {
            sniff_content_type(&data)
        } else {
            file.content_type.as_str()
        };

        let enviado = if content_type.starts_with("image/") {
            ctx.send_image(&data, "")
        } else if content_type.starts_with("video/") {
            ctx.send_video(&data, &format!("📥 {}", file.filename), false)
        } else if content_type.starts_with("audio/") {
            ctx.send_audio(&data, content_type, false, 0)
        } else {
            ctx.send_document_to(ctx.chat_jid(), &file.filename, &data, None)
        };
        if let Err(err) = enviado {
            let _ = ctx.react("❌");
            return ctx.send_text(&format!("❌ Error enviando el archivo: {err}"));
        }
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};

    #[test]
    fn dl_commands() {
        let got = Dl::new().commands();
        for want in ["dl", "yt", "youtube"] {
            assert!(got.iter().any(|c| c == want), "falta {want:?} en {got:?}");
        }
    }

    #[test]
    fn dl_deteccion() {
        assert!(is_url("https://ejemplo.test/a.pdf"));
        assert!(!is_url("hola"));
        assert!(known_media("https://youtu.be/abc"));
        assert!(known_media("https://www.tiktok.com/x"));
        assert!(!known_media("https://ejemplo.test/a.pdf"));
    }

    fn ctx_dl(c: &Arc<crate::testutil::Capture>, url: &str) -> Context {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};
        let mut ctx = c.ctx("dl", &[url]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn dl_envia_por_tipo_de_contenido() {
        let dir = tempfile::tempdir().unwrap();
        let casos: [(&'static str, &'static str); 4] = [
            ("image/jpeg", "img"),
            ("video/mp4", "vid"),
            ("audio/mpeg", "aud"),
            ("application/pdf", "doc"),
        ];
        for (content_type, tipo) in casos {
            let (server, _h) = serve_many(1, move |_| Response {
                status: 200,
                content_type,
                body: b"datos".to_vec(),
            });
            let addon = Dl::with_disk(DlDisk::with_root(dir.path()));
            let c = Arc::new(crate::testutil::Capture::default());
            addon.handle(&ctx_dl(&c, &server)).unwrap();
            let messages = c.messages();
            assert_eq!(messages.len(), 1, "{tipo}: {messages:?}");
            let m = &messages[0];
            match tipo {
                "img" => assert!(m.image.is_some(), "img"),
                "vid" => assert!(m.video.is_some(), "vid"),
                "aud" => assert!(m.audio.is_some(), "aud"),
                _ => assert!(m.document.is_some(), "doc"),
            }
        }
    }

    #[test]
    fn dl_archivo_grande_y_error() {
        let dir = tempfile::tempdir().unwrap();
        let (server, _h) = serve_many(1, |_| Response {
            status: 200,
            content_type: "application/pdf",
            body: vec![0u8; 100],
        });
        let mut disk = DlDisk::with_root(dir.path());
        disk.send_max = 10;
        let addon = Dl::with_disk(disk);
        let c = Arc::new(crate::testutil::Capture::default());
        addon.handle(&ctx_dl(&c, &server)).unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("demasiado grande"), "{textos:?}");

        let (error, _h) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        let addon = Dl::with_disk(DlDisk::with_root(dir.path()));
        let c = Arc::new(crate::testutil::Capture::default());
        addon.handle(&ctx_dl(&c, &error)).unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("No pude descargar"), "{textos:?}");
    }

    #[test]
    fn dl_direct_descarga() {
        let (server, handle) = serve_many(1, |_| Response {
            status: 200,
            content_type: "application/pdf",
            body: b"hola mundo".to_vec(),
        });
        let dir = tempfile::tempdir().unwrap();
        let disk = DlDisk::with_root(dir.path());
        let file = disk.direct(&format!("{server}/archivo")).unwrap();
        handle.join().unwrap();
        assert_eq!(file.size, 10);
        assert_eq!(std::fs::read(&file.path).unwrap(), b"hola mundo");
        let _ = std::fs::remove_file(&file.path);
    }

    #[test]
    fn dl_direct_html() {
        let (server, _handle) = serve_many(1, |_| Response {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: b"<html></html>".to_vec(),
        });
        let dir = tempfile::tempdir().unwrap();
        let disk = DlDisk::with_root(dir.path());
        assert!(matches!(disk.direct(&server), Err(DlError::Html)));
    }

    #[test]
    fn dl_direct_limite() {
        let (server, _handle) = serve_many(1, |_| Response {
            status: 200,
            content_type: "application/octet-stream",
            body: vec![0u8; 100],
        });
        let dir = tempfile::tempdir().unwrap();
        let mut disk = DlDisk::with_root(dir.path());
        disk.hard_cap = 10;
        let err = disk.direct(&server).unwrap_err();
        assert!(err.to_string().contains("límite"), "err={err}");
    }

    #[test]
    fn dl_budget() {
        let dir = tempfile::tempdir().unwrap();
        let disk = DlDisk::with_root(dir.path());
        let budget = disk.budget().unwrap();
        assert!(budget > 0 && budget <= disk.hard_cap);
    }

    #[test]
    fn dl_direct_limite_envio() {
        let (server, _handle) = serve_many(1, |_| Response {
            status: 200,
            content_type: "application/octet-stream",
            body: vec![0u8; 100],
        });
        let dir = tempfile::tempdir().unwrap();
        let mut disk = DlDisk::with_root(dir.path());
        disk.send_max = 10;
        assert!(matches!(disk.direct(&server), Err(DlError::TooBigToSend)));
    }

    #[test]
    fn dl_sniff_content_type() {
        assert_eq!(sniff_content_type(b"\x89PNG\r\n"), "image/*");
        assert_eq!(sniff_content_type(b"%PDF-1.7"), "application/pdf");
        assert_eq!(sniff_content_type(b"OggS...."), "audio/ogg");
        assert_eq!(sniff_content_type(b"hola"), "application/octet-stream");
        let _ = Arc::new(());
    }
}
