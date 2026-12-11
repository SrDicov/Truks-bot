//! `.unzip`: descomprime un `.zip` recibido y envía los archivos de la raíz.
//! Réplica de `addons/unzip.go`.

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;

use whatsbot_core::message::{MediaMessage, ReceivedMessage};
use whatsbot_core::{Addon, Context, CoreError, Jid, Result};

const MAX_BYTES: u64 = 300 * 1024 * 1024;
const MAX_UNCOMPRESSED: u64 = 2 * 1024 * 1024 * 1024;
const PRIVATE_LIMIT: usize = 7;
const MAX_FILES: usize = 40;

/// Envío de documentos inyectable (tests).
type SendDocFn =
    Arc<dyn Fn(&Context, &Jid, &str, &[u8], Option<&ReceivedMessage>) -> Result<()> + Send + Sync>;

/// Addon de descompresión de zips.
pub struct Unzip {
    send: SendDocFn,
}

impl Unzip {
    /// Addon con envío real por el transporte.
    pub fn new() -> Self {
        Self {
            send: Arc::new(|ctx, jid, filename, data, quoted| {
                ctx.send_document_to(jid.clone(), filename, data, quoted)
            }),
        }
    }

    /// Addon con envío inyectado (tests).
    pub fn with_send(
        send: impl Fn(&Context, &Jid, &str, &[u8], Option<&ReceivedMessage>) -> Result<()>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            send: Arc::new(send),
        }
    }
}

impl Default for Unzip {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Extraido {
    nombre: String,
    datos: Vec<u8>,
}

fn es_zip(doc: &MediaMessage) -> bool {
    let nombre = doc.filename.clone().unwrap_or_default().to_lowercase();
    let mime = doc.mimetype.clone().unwrap_or_default().to_lowercase();
    nombre.ends_with(".zip") || mime.contains("zip")
}

fn remitente(chat: &Jid, sender: &Jid) -> Jid {
    let base = if sender.user.is_empty() { chat } else { sender };
    Jid::new(base.user.clone(), whatsbot_core::jid::DEFAULT_USER_SERVER)
}

/// Descomprime en memoria solo los archivos sueltos de la raíz.
fn extraer_raiz(buffer: &[u8]) -> Result<Vec<Extraido>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(buffer))
        .map_err(|err| CoreError::Message(err.to_string()))?;

    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        total += file.size();
        if total > MAX_UNCOMPRESSED {
            return Err(CoreError::Message(
                "el contenido descomprimido excede el límite de seguridad del servidor".into(),
            ));
        }
    }

    let mut salida = Vec::new();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if file.is_dir() {
            continue;
        }
        let nombre = file.name().to_string();
        if nombre.contains('/') || nombre.contains('\\') {
            continue;
        }
        let mut datos = Vec::new();
        file.take(MAX_UNCOMPRESSED)
            .read_to_end(&mut datos)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let nombre = Path::new(&nombre)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or(nombre);
        salida.push(Extraido { nombre, datos });
    }
    salida.sort_by(|a, b| a.nombre.cmp(&b.nombre));
    Ok(salida)
}

fn unzip_error(ctx: &Context, err: &CoreError) -> Result<()> {
    let _ = ctx.react("❌");
    let _ = ctx.reply(&format!("❌ No pude completar la extracción: {err}"));
    Ok(())
}

impl Addon for Unzip {
    fn commands(&self) -> Vec<String> {
        vec!["unzip".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let mut doc = ctx
            .message
            .as_ref()
            .and_then(|m| m.message.document.clone());
        let mut from_quoted = false;
        if doc.is_none() {
            doc = ctx.quoted_message().and_then(|m| m.document.clone());
            from_quoted = doc.is_some();
        }
        let Some(doc) = doc else {
            ctx.react("❓")?;
            return ctx.reply(
                "❌ Envía el comando .unzip como *caption de un .zip* o responde a un mensaje con un .zip citado.",
            );
        };
        if !es_zip(&doc) {
            ctx.react("❌")?;
            return ctx.reply("❌ Solo acepto archivadores .zip.");
        }
        let declarado = doc.file_length.unwrap_or(0);
        if declarado > MAX_BYTES {
            ctx.react("🚫")?;
            return ctx.reply(&format!(
                "🚫 El archivo pesa {:.1} MB. El límite es 300 MB.",
                declarado as f64 / (1024.0 * 1024.0)
            ));
        }

        ctx.react("⏳")?;

        let buffer = if from_quoted {
            ctx.download_quoted()
        } else {
            let msg = ctx
                .message
                .as_ref()
                .map(|m| m.message.clone())
                .unwrap_or_default();
            ctx.download(&msg)
        };
        let buffer = match buffer {
            Ok(buffer) => buffer,
            Err(err) => return unzip_error(ctx, &err),
        };
        if buffer.len() as u64 > MAX_BYTES {
            return unzip_error(
                ctx,
                &CoreError::Message(format!(
                    "el archivo pesa {:.1} MB. El límite es 300 MB",
                    buffer.len() as f64 / (1024.0 * 1024.0)
                )),
            );
        }

        let archivos = match extraer_raiz(&buffer) {
            Ok(archivos) => archivos,
            Err(err) => return unzip_error(ctx, &err),
        };
        if archivos.is_empty() {
            return unzip_error(
                ctx,
                &CoreError::Message(
                    "no hay archivos sueltos en la raíz del .zip (solo carpetas)".into(),
                ),
            );
        }

        let overflow = archivos.len().saturating_sub(MAX_FILES);
        let a_enviar = &archivos[..archivos.len().min(MAX_FILES)];
        let privado = a_enviar.len() > PRIVATE_LIMIT;
        let target = if privado {
            remitente(&ctx.chat_jid(), &ctx.sender_jid())
        } else {
            ctx.chat_jid()
        };

        for archivo in a_enviar {
            let cita = if privado {
                None
            } else {
                ctx.message.as_deref()
            };
            if let Err(err) = (self.send)(ctx, &target, &archivo.nombre, &archivo.datos, cita) {
                return unzip_error(ctx, &err);
            }
        }

        if privado {
            let nombre = doc
                .filename
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "el .zip".to_string());
            let mut sb = format!(
                "📦 *{} archivos* descomprimidos de {nombre}.",
                a_enviar.len()
            );
            if overflow > 0 {
                sb.push_str(&format!(
                    "\n⚠️ {overflow} archivo(s) adicional(es) quedaron fuera del tope de {MAX_FILES}."
                ));
            }
            sb.push_str("\n📨 Enviados a tu chat privado por ser más de 7 archivos.");
            ctx.reply(&sb)?;
        }
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Mutex;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{Message, MessageInfo};

    fn zip_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default();
            for (nombre, contenido) in entries {
                writer.start_file(*nombre, options).unwrap();
                writer.write_all(contenido.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn doc(nombre: &str, mime: &str) -> MediaMessage {
        MediaMessage {
            filename: Some(nombre.into()),
            mimetype: Some(mime.into()),
            ..Default::default()
        }
    }

    #[test]
    fn unzip_commands() {
        assert_eq!(Unzip::new().commands(), vec!["unzip".to_string()]);
    }

    #[test]
    fn unzip_es_zip() {
        assert!(es_zip(&doc("datos.ZIP", "")));
        assert!(es_zip(&doc("", "application/zip")));
        assert!(!es_zip(&doc("datos.rar", "")));
    }

    #[test]
    fn unzip_extraer_raiz() {
        let buffer = zip_bytes(&[
            ("b.txt", "contenido b"),
            ("a.txt", "contenido a"),
            ("carpeta/x.md", "anidado"),
        ]);
        let archivos = extraer_raiz(&buffer).unwrap();
        assert_eq!(archivos.len(), 2);
        assert_eq!(archivos[0].nombre, "a.txt");
        assert_eq!(archivos[0].datos, b"contenido a");
        assert_eq!(archivos[1].nombre, "b.txt");
    }

    #[test]
    fn unzip_extraer_raiz_invalido() {
        assert!(extraer_raiz(b"no es un zip").is_err());
    }

    #[test]
    fn unzip_sin_documento() {
        let c = Arc::new(Capture::default());
        Unzip::new().handle(&c.ctx("unzip", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("caption de un .zip"));
    }

    #[test]
    fn unzip_no_es_zip() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("unzip", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                document: Some(doc("datos.rar", "application/x-rar")),
                ..Default::default()
            },
        }));
        Unzip::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["❌".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Solo acepto archivadores .zip"));
    }

    #[test]
    fn unzip_remitente() {
        let chat = Jid::new("1205", whatsbot_core::jid::GROUP_SERVER);
        let sender = Jid::new("584141234567", whatsbot_core::jid::DEFAULT_USER_SERVER);
        let got = remitente(&chat, &sender);
        assert_eq!(got.user, "584141234567");
        assert_eq!(got.server, whatsbot_core::jid::DEFAULT_USER_SERVER);

        let got = remitente(&chat, &Jid::empty());
        assert_eq!(got.user, "1205");
    }

    #[test]
    fn unzip_mas_de_siete_va_a_privado() {
        let entradas: Vec<(&str, &str)> = vec![
            ("1.txt", "1"),
            ("2.txt", "2"),
            ("3.txt", "3"),
            ("4.txt", "4"),
            ("5.txt", "5"),
            ("6.txt", "6"),
            ("7.txt", "7"),
            ("8.txt", "8"),
        ];
        let buffer = zip_bytes(&entradas);
        let destinos = Arc::new(Mutex::new(Vec::<String>::new()));

        let unzip = Unzip::with_send({
            let destinos = destinos.clone();
            move |_ctx, jid, _filename, _data, _quoted| {
                destinos.lock().unwrap().push(jid.to_string());
                Ok(())
            }
        });

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("unzip", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::parse("1205@g.us").unwrap(),
                sender: Jid::parse("58412345678@s.whatsapp.net").unwrap(),
                ..Default::default()
            },
            message: Message {
                document: Some(doc("paquete.zip", "application/zip")),
                ..Default::default()
            },
        }));
        ctx.download_hook = Some(Arc::new(move |_| Ok(buffer.clone())));

        unzip.handle(&ctx).unwrap();
        let destinos = destinos.lock().unwrap();
        assert_eq!(destinos.len(), 8);
        assert!(
            destinos.iter().all(|d| d == "58412345678@s.whatsapp.net"),
            "{destinos:?}"
        );
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
        assert!(c.texts()[0].contains("Enviados a tu chat privado"));
    }
}
