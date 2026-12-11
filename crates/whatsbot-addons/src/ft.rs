//! `.ft`: convierte un sticker citado a PNG o GIF con ImageMagick y lo envía
//! como documento. Réplica de `addons/ft.go`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use whatsbot_core::{Addon, Context, CoreError, Result, paths};

type CacheDirFn = Arc<dyn Fn() -> PathBuf + Send + Sync>;
type DownloadFn = Arc<dyn Fn(&Context) -> Result<Vec<u8>> + Send + Sync>;
type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;
type ConvertFn = Arc<dyn Fn(&[String]) -> Result<()> + Send + Sync>;

/// Limpia temporales al salir (equivalente al `defer` de Go).
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Addon de conversión de stickers.
pub struct Ft {
    cache_dir: CacheDirFn,
    download: DownloadFn,
    now: NowFn,
    convert: ConvertFn,
}

impl Ft {
    /// Addon con ImageMagick y rutas reales.
    pub fn new() -> Self {
        Self {
            cache_dir: Arc::new(|| paths::data_path(&["cache"])),
            download: Arc::new(|ctx| ctx.download_quoted()),
            now: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0)
            }),
            convert: Arc::new(|args| {
                let output =
                    crate::sa::run_timeout("convert", args, std::time::Duration::from_secs(60))
                        .map_err(|err| CoreError::Message(format!("convert: {err}")))?;
                if !output.status.success() {
                    return Err(CoreError::Message(format!(
                        "convert: {}: {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr)
                    )));
                }
                Ok(())
            }),
        }
    }

    /// Addon con dependencias inyectadas (tests).
    pub fn with(
        cache_dir: impl Fn() -> PathBuf + Send + Sync + 'static,
        download: impl Fn(&Context) -> Result<Vec<u8>> + Send + Sync + 'static,
        now: impl Fn() -> i64 + Send + Sync + 'static,
        convert: impl Fn(&[String]) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            cache_dir: Arc::new(cache_dir),
            download: Arc::new(download),
            now: Arc::new(now),
            convert: Arc::new(convert),
        }
    }

    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        eprintln!("Error en addon .ft: {err}");
        ctx.react("❌")
    }
}

impl Default for Ft {
    fn default() -> Self {
        Self::new()
    }
}

fn frames_de(dir: &std::path::Path) -> Vec<String> {
    let mut frames: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("frame_") && n.ends_with(".png"))
                        .unwrap_or(false)
                })
                .map(|path| path.to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    frames.sort();
    frames
}

impl Addon for Ft {
    fn commands(&self) -> Vec<String> {
        vec!["ft".into()]
    }

    fn is_heavy(&self) -> bool {
        true
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let Some(quoted) = ctx.quoted_message() else {
            return ctx.react("❓");
        };
        if quoted.sticker.is_none() {
            return ctx.react("❓");
        }

        let cache_dir = (self.cache_dir)();
        if let Err(err) = std::fs::create_dir_all(&cache_dir) {
            return Self::fail(ctx, &CoreError::from(err));
        }

        ctx.react("⏳")?;

        let timestamp = (self.now)();
        let input_path = cache_dir.join(format!("input_{timestamp}.webp"));
        let mut cleanup = Cleanup(vec![input_path.clone()]);

        let buffer = match (self.download)(ctx) {
            Ok(buffer) if !buffer.is_empty() => buffer,
            Ok(_) => {
                return Self::fail(ctx, &CoreError::Message("sticker vacío".into()));
            }
            Err(err) => return Self::fail(ctx, &err),
        };
        if let Err(err) = std::fs::write(&input_path, &buffer) {
            return Self::fail(ctx, &CoreError::from(err));
        }

        let is_animated = buffer.windows(4).any(|window| window == b"ANIM");
        let output_ext = if is_animated { "gif" } else { "png" };
        let output_path = cache_dir.join(format!("output_{timestamp}.{output_ext}"));
        cleanup.0.push(output_path.clone());

        if is_animated {
            let temp_dir = cache_dir.join(format!("temp_{timestamp}"));
            if let Err(err) = std::fs::create_dir_all(&temp_dir) {
                return Self::fail(ctx, &CoreError::from(err));
            }
            cleanup.0.push(temp_dir.clone());

            let frame_pattern = temp_dir.join("frame_%04d.png");
            let args: Vec<String> = vec![
                input_path.to_string_lossy().to_string(),
                "-coalesce".into(),
                frame_pattern.to_string_lossy().to_string(),
            ];
            if let Err(err) = (self.convert)(&args) {
                return Self::fail(ctx, &err);
            }
            let frames = frames_de(&temp_dir);
            if frames.is_empty() {
                return Self::fail(ctx, &CoreError::Message("no se generaron frames".into()));
            }
            let mut args: Vec<String> = vec![
                "-dispose".into(),
                "background".into(),
                "-delay".into(),
                "8".into(),
                "-loop".into(),
                "0".into(),
            ];
            args.extend(frames);
            args.push("-layers".into());
            args.push("optimize".into());
            args.push(output_path.to_string_lossy().to_string());
            if let Err(err) = (self.convert)(&args) {
                return Self::fail(ctx, &err);
            }
        } else {
            let args: Vec<String> = vec![
                format!("{}[0]", input_path.to_string_lossy()),
                "-background".into(),
                "none".into(),
                output_path.to_string_lossy().to_string(),
            ];
            if let Err(err) = (self.convert)(&args) {
                return Self::fail(ctx, &err);
            }
        }

        let final_buffer = match std::fs::read(&output_path) {
            Ok(data) => data,
            Err(err) => return Self::fail(ctx, &CoreError::from(err)),
        };

        let filename = format!("file_{timestamp}.{output_ext}");
        if let Err(err) = ctx.send_document_to(ctx.chat_jid(), &filename, &final_buffer, None) {
            return Self::fail(ctx, &err);
        }
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{
        ContextInfo, ExtendedTextMessage, MediaMessage, Message, MessageInfo, ReceivedMessage,
    };

    fn ctx(c: &Arc<Capture>, with_sticker: bool) -> Context {
        let mut ctx = c.ctx("ft", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("ft".into()),
                    context_info: if with_sticker {
                        Some(ContextInfo {
                            quoted_message: Some(Box::new(Message {
                                sticker: Some(MediaMessage {
                                    mimetype: Some("image/webp".into()),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            })),
                            ..Default::default()
                        })
                    } else {
                        None
                    },
                }),
                ..Default::default()
            },
        }));
        ctx
    }

    #[test]
    fn ft_commands() {
        assert_eq!(Ft::new().commands(), vec!["ft".to_string()]);
    }

    #[test]
    fn ft_sin_sticker() {
        let c = Arc::new(Capture::default());
        Ft::new().handle(&ctx(&c, false)).unwrap();
        assert_eq!(c.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn ft_convierte_y_envia() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().to_path_buf();
        let convert_cache = cache.clone();
        let ft = Ft::with(
            move || cache.clone(),
            |_| Ok(b"RIFFxxxxWEBP".to_vec()),
            || 1_700_000_000_000,
            move |args| {
                let out = args.last().expect("salida");
                std::fs::write(out, b"\x89PNG final")
                    .map_err(|err| CoreError::Message(err.to_string()))
            },
        );
        let _ = convert_cache;

        let c = Arc::new(Capture::default());
        ft.handle(&ctx(&c, true)).unwrap();

        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let doc = messages[0].document.as_ref().expect("documento");
        assert_eq!(doc.filename.as_deref(), Some("file_1700000000000.png"));
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);

        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert!(entries.is_empty(), "quedaron temporales: {entries:?}");
    }

    #[test]
    fn ft_animado_genera_gif() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().to_path_buf();
        let convert = move |args: &[String]| {
            if args.iter().any(|a| a == "-coalesce") {
                let pattern = args.last().unwrap();
                for i in 1..=2 {
                    let path = pattern.replace("%04d", &format!("{i:04}"));
                    std::fs::write(path, format!("frame{i}")).unwrap();
                }
                return Ok(());
            }
            std::fs::write(args.last().unwrap(), b"gif-final").map_err(CoreError::from)
        };
        let ft = Ft::with(
            move || cache.clone(),
            |_| Ok(b"RIFFxxANIMxxWEBP".to_vec()),
            || 0,
            convert,
        );
        let c = Arc::new(Capture::default());
        ft.handle(&ctx(&c, true)).unwrap();

        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        let doc = messages[0].document.as_ref().expect("documento gif");
        assert_eq!(doc.filename.as_deref(), Some("file_0.gif"));
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn ft_falla_convert() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().to_path_buf();
        let ft = Ft::with(
            move || cache.clone(),
            |_| Ok(b"RIFFxxxxWEBP".to_vec()),
            || 42,
            |_| Err(CoreError::Message("convert roto".into())),
        );
        let c = Arc::new(Capture::default());
        ft.handle(&ctx(&c, true)).unwrap();
        let reactions = c.reactions();
        assert_eq!(reactions.last().map(String::as_str), Some("❌"));
        assert!(
            !dir.path().join("input_42.webp").exists(),
            "el input debía limpiarse"
        );
    }
}
