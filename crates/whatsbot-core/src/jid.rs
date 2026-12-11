//! Identificadores JID de WhatsApp (`usuario[:dispositivo]@servidor`).

use std::fmt;
use std::str::FromStr;

/// Servidor de los usuarios normales.
pub const DEFAULT_USER_SERVER: &str = "s.whatsapp.net";
/// Servidor de los grupos.
pub const GROUP_SERVER: &str = "g.us";
/// Servidor de los identificadores LID.
pub const LID_SERVER: &str = "lid";

/// Error al interpretar un JID.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JidError {
    /// Falta la `@` que separa usuario y servidor.
    #[error("JID sin @: {0}")]
    MissingAt(String),
    /// Usuario o servidor vacíos.
    #[error("JID inválido: {0}")]
    Invalid(String),
    /// El dispositivo no es un entero de 16 bits.
    #[error("dispositivo inválido en JID: {0}")]
    InvalidDevice(String),
}

/// Identificador de un usuario, grupo o dispositivo de WhatsApp.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Jid {
    /// Parte del usuario (número o identificador LID).
    pub user: String,
    /// Servidor (`s.whatsapp.net`, `g.us`, `lid`, …).
    pub server: String,
    /// Dispositivo vinculado; `0` significa sin dispositivo (AD).
    pub device: u16,
}

impl Jid {
    /// Construye un JID sin dispositivo.
    pub fn new(user: impl Into<String>, server: impl Into<String>) -> Self {
        Self {
            user: user.into(),
            server: server.into(),
            device: 0,
        }
    }

    /// JID vacío (sin usuario ni servidor).
    pub fn empty() -> Self {
        Self::default()
    }

    /// `true` si no tiene usuario.
    pub fn is_empty(&self) -> bool {
        self.user.is_empty()
    }

    /// Copia sin dispositivo (`ToNonAD`).
    pub fn to_non_ad(&self) -> Self {
        Self {
            device: 0,
            ..self.clone()
        }
    }

    /// Interpreta `usuario[:dispositivo]@servidor`.
    pub fn parse(raw: &str) -> Result<Self, JidError> {
        let (user_part, server) = raw
            .split_once('@')
            .ok_or_else(|| JidError::MissingAt(raw.to_string()))?;
        if user_part.is_empty() || server.is_empty() {
            return Err(JidError::Invalid(raw.to_string()));
        }
        let (user, device) = match user_part.split_once(':') {
            Some((user, device)) => (
                user,
                device
                    .parse::<u16>()
                    .map_err(|_| JidError::InvalidDevice(raw.to_string()))?,
            ),
            None => (user_part, 0),
        };
        if user.is_empty() {
            return Err(JidError::Invalid(raw.to_string()));
        }
        Ok(Self {
            user: user.to_string(),
            server: server.to_string(),
            device,
        })
    }
}

impl fmt::Display for Jid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return Ok(());
        }
        write!(f, "{}", self.user)?;
        if self.device != 0 {
            write!(f, ":{}", self.device)?;
        }
        write!(f, "@{}", self.server)
    }
}

impl FromStr for Jid {
    type Err = JidError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_y_display_redondean() {
        let jid: Jid = "58412345678:12@s.whatsapp.net".parse().unwrap();
        assert_eq!(jid.user, "58412345678");
        assert_eq!(jid.server, DEFAULT_USER_SERVER);
        assert_eq!(jid.device, 12);
        assert_eq!(jid.to_string(), "58412345678:12@s.whatsapp.net");
        assert_eq!(jid.to_non_ad().to_string(), "58412345678@s.whatsapp.net");
    }

    #[test]
    fn grupo_y_lid() {
        let grupo: Jid = "120363000000000000@g.us".parse().unwrap();
        assert_eq!(grupo.server, GROUP_SERVER);
        let lid: Jid = "13172681498808@lid".parse().unwrap();
        assert_eq!(lid.server, LID_SERVER);
    }

    #[test]
    fn vacio_y_errores() {
        assert_eq!(Jid::empty().to_string(), "");
        assert!("sin-arroba".parse::<Jid>().is_err());
        assert!("@s.whatsapp.net".parse::<Jid>().is_err());
        assert!("a@".parse::<Jid>().is_err());
        assert!("a:x@s.whatsapp.net".parse::<Jid>().is_err());
    }
}
