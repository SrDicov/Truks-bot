//! Prueba de integración del binario en modo consola.

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn cli_responde_dado() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_truks-bot"))
        .env("BOT_ROOT", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b",dado 20\n,moneda\n,ping\n,id\n,prefix\n,top\n,ttt\n,g help\n,gato\n,love\n,qr hola\n,rem list\n,unread\n,f\n,sysinfo\n",
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("🎲"), "stdout={stdout}");
    assert!(stdout.contains("🪙"), "stdout={stdout}");
    // Ningún comando del conjunto debe hacer pánico.
    assert!(!stdout.contains("panicked"), "stdout={stdout}");
}

#[test]
fn cli_avisa_de_config_y_cache_invalidos() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/config.json"), b"no json").unwrap();
    std::fs::write(dir.path().join("baileys_store_cache.json"), b"no json").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_truks-bot"))
        .env("BOT_ROOT", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"").unwrap();
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr={stderr}");
    assert!(stderr.contains("config.json inválido"), "stderr={stderr}");
    assert!(
        stderr.contains("no se pudo leer el caché"),
        "stderr={stderr}"
    );
}
