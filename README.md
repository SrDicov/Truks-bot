<div align="center">

# 🤖 Truks-bot

**Tu WhatsApp personal, con superpoderes — en Rust y sin peso muerto.**

Self-bot de WhatsApp multi-dispositivo escrito en **Rust**, con ~114 comandos:
moderación, stickers, IA, descargas, OCR, transcripción y utilidades de grupo.
Nace como reescritura completa en Rust del bot en Go
[WhatsBotOnMySelf](https://github.com/k4wai1/WhatsBotOnMySelf) de k4wai1.

![Rust](https://img.shields.io/badge/Rust-1.85%2B-orange?logo=rust)
![Licencia GPL-3.0](https://img.shields.io/badge/Licencia-GPL--3.0-blue)
![Tests](https://img.shields.io/badge/tests-942%20tests-brightgreen)

*~15 MB de RSS en vivo frente a ~224 MB del original en Go: cabe en un VPS de 93 MB de RAM.* 💙

</div>

---

> ⚠️ **Aviso importante (léelo, por favor)**
> Esto es un **self-bot**: se conecta con **tu cuenta personal de WhatsApp**, no con la API de negocios.
> Puede **violar los Términos del Servicio de WhatsApp**. Úsalo bajo tu propio riesgo y en tu propia cuenta.

---

## 🚀 Inicio rápido

TL;DR: **clonar → compilar → ejecutar → escanear el QR**.

```bash
git clone https://github.com/SrDicov/Truks-bot.git
cd Truks-bot
cp .env.example .env   # rellena OWNER_NUMBERS y tus claves
cargo build --release --bin truks-bot
./target/release/truks-bot   # modo consola; añade WA_WEB=1 para WhatsApp real
```

Requisitos: Rust 1.85+ y, para algunos comandos, `ffmpeg`, ImageMagick
(`convert`), `poppler-utils` (`pdftotext`), `tesseract-ocr`, `yt-dlp` y
`fastfetch`. Sin ellos, esos comandos responden error sin tumbar el bot.

Variables de entorno: ver [`.env.example`](.env.example). Nunca subas tu
`.env` ni tu sesión de WhatsApp: el repositorio ya los ignora.

## 🧩 Arquitectura

Workspace de 4 crates, sin `unsafe` en el código propio:

| Crate | Qué hace |
|---|---|
| `whatsbot-core` | Router, contexto, contratos de addons y tipos base |
| `whatsbot-addons` | Los ~114 comandos (sticker, dl, ia, cordial, factn, cons…) |
| `whatsbot-transport-wa` | Transporte WhatsApp sobre `wa-rs` (vendor, MIT) |
| `whatsbot-bot` | Binario `truks-bot`: consola interactiva o WhatsApp real |

## 📦 Despliegue

- **VPS Alpine (musl, 93 MB de RAM):** ver [`deploy/vps/`](deploy/vps/README.md),
  con servicio OpenRC, auto-reinicio y binario estático (SQLite bundled).
- **Binario musl release:** `cargo build --release --bin truks-bot --target x86_64-unknown-linux-musl` (~30 MB con LTO + strip).

## ✅ Verificación

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace   # 942 tests en local
```

## 📜 Licencia y créditos

- **Truks-bot**: [GPL-3.0](LICENSE), © Dicov — <https://github.com/SrDicov>.
- **Base original en Go:** [WhatsBotOnMySelf](https://github.com/k4wai1/WhatsBotOnMySelf), de k4wai1.
- **Transporte WhatsApp:** `vendor/wa-rs*` (MIT, João Lucas de Oliveira Lopes).
- **Fuente:** Hack Nerd Font (SIL Open Font License 1.1, Source Foundry).

Ver [`AUTHORS`](AUTHORS).
