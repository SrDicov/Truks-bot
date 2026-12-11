//! `.list`: lista los grupos de la cuenta. Réplica de `addons/list.go`.

use std::sync::Arc;

use whatsbot_core::transport::GroupInfo;
use whatsbot_core::{Addon, Context, Result};

const MAX_GROUPS_POR_MENSAJE: usize = 50;

type GroupsFn = Arc<dyn Fn(&Context) -> Result<Vec<GroupInfo>> + Send + Sync>;

/// Addon que lista grupos.
pub struct List {
    groups: GroupsFn,
}

impl List {
    /// Addon con el transporte real.
    pub fn new() -> Self {
        Self {
            groups: Arc::new(|ctx| ctx.joined_groups()),
        }
    }

    /// Addon con la obtención de grupos inyectada (tests).
    pub fn with_groups(
        groups: impl Fn(&Context) -> Result<Vec<GroupInfo>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            groups: Arc::new(groups),
        }
    }
}

impl Default for List {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for List {
    fn commands(&self) -> Vec<String> {
        vec!["list".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        ctx.react("⏳")?;
        let groups = match (self.groups)(ctx) {
            Ok(groups) => groups,
            Err(err) => {
                tracing::error!(error = %err, "list: no se pudieron obtener los grupos");
                return ctx.react("❌");
            }
        };
        if groups.is_empty() {
            return ctx.reply("📭 No estás en ningún grupo actualmente.");
        }
        for (pagina, chunk) in groups.chunks(MAX_GROUPS_POR_MENSAJE).enumerate() {
            let offset = pagina * MAX_GROUPS_POR_MENSAJE;
            if let Err(err) = ctx.send_text(&build_page(chunk, pagina + 1, offset)) {
                tracing::error!(error = %err, "list: no se pudo enviar la página");
                return ctx.react("❌");
            }
        }
        Ok(())
    }
}

/// Construye cada bloque de 50 grupos (mismo formato que `list.js`).
pub fn build_page(groups: &[GroupInfo], pagina: usize, offset: usize) -> String {
    let mut out = format!("📋 *Lista de Grupos* ({pagina})\n\n");
    for (idx, group) in groups.iter().enumerate() {
        out.push_str(&format!(
            "{}. *{}*\n   ID: `{}`\n   👥 Participantes: {}\n\n",
            offset + idx + 1,
            group.name,
            group.jid.to_non_ad(),
            group.participants.len()
        ));
    }
    out.push_str("💡 *Tip:* Copia el ID para usar en otros comandos");
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;

    fn grupo(user: &str, nombre: &str, participantes: usize) -> GroupInfo {
        GroupInfo {
            jid: Jid::new(user, whatsbot_core::jid::GROUP_SERVER),
            name: nombre.into(),
            participants: vec![
                whatsbot_core::transport::GroupParticipant {
                    jid: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                    ..Default::default()
                };
                participantes
            ],
        }
    }

    #[test]
    fn list_commands() {
        assert_eq!(List::new().commands(), vec!["list".to_string()]);
    }

    #[test]
    fn list_build_page() {
        let groups = [grupo("1205", "Grupo A", 2), grupo("1206", "Grupo B", 0)];
        let out = build_page(&groups, 1, 0);
        for want in [
            "Lista de Grupos* (1)",
            "1. *Grupo A*",
            "Participantes: 2",
            "2. *Grupo B*",
            "1206@g.us",
        ] {
            assert!(out.contains(want), "listado sin {want:?}:\n{out}");
        }
    }

    #[test]
    fn list_sin_grupos() {
        let list = List::with_groups(|_| Ok(Vec::new()));
        let c = Arc::new(Capture::default());
        list.handle(&c.ctx("list", &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No estás en ningún grupo"));
    }

    #[test]
    fn list_varios_grupos() {
        let list = List::with_groups(|_| Ok(vec![grupo("1", "Uno", 0), grupo("2", "Dos", 0)]));
        let c = Arc::new(Capture::default());
        list.handle(&c.ctx("list", &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Uno"));
        assert!(texts[0].contains("Dos"));
    }

    #[test]
    fn list_pagina_de_50() {
        let groups: Vec<GroupInfo> = (0..51)
            .map(|i| grupo(&i.to_string(), &format!("G{i}"), 0))
            .collect();
        let c = Arc::new(Capture::default());
        List::with_groups(move |_| Ok(groups.clone()))
            .handle(&c.ctx("list", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 2, "51 grupos deben ir en 2 páginas");
        assert!(texts[0].contains("(1)"));
        assert!(texts[1].contains("(2)"));
        assert!(texts[1].contains("51. *G50*"));
    }
}
