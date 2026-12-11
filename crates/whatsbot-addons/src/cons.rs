//! `.cons`: deuda de un cliente de Netcom Plus por cédula o RIF.
//!
//! Usa el Portal de Pagos (`mi.netcomplus.com.ve`). La identidad se puede
//! consultar sin sesión; la deuda exacta requiere una sesión del portal
//! (`NETCOM_PDP_TOKEN` o `NETCOM_PDP_USER`/`NETCOM_PDP_PASSWORD`).
//!
//! - Sesión administrativa: busca el cliente por documento y suma el saldo de
//!   sus facturas pendientes (`/admin/get-partners` → `/admin/invoices`).
//! - Sesión de cliente: solo su propia deuda (`/invoices/pending`); se rechaza
//!   cualquier documento que no sea el de la sesión.

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::{Value, json};
use whatsbot_core::{Addon, Context, Result};

/// URL del Portal de Pagos de Netcom Plus.
pub const PDP_URL: &str = "https://mi.netcomplus.com.ve";
const TIMEOUT: Duration = Duration::from_secs(15);
const USO: &str = "📋 *Consulta de deuda Netcom Plus*\n\n\
Uso: `.cons <C|R> <prefijo> <documento>`\n\
• `.cons C V 12345678` (cédula)\n\
• `.cons R J 123456789` (RIF)\n\n\
C = cédula (V/E) · R = RIF (J/G)";

/// Tipo de documento pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tipo {
    /// Cédula de identidad (V/E).
    Cedula,
    /// RIF (J/G).
    Rif,
}

/// Documento validado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Documento {
    /// Tipo pedido.
    pub tipo: Tipo,
    /// Prefijo (`V`, `E`, `J`, `G`).
    pub prefijo: char,
    /// Número sin separadores.
    pub numero: String,
}

impl Documento {
    /// Formato que usa el portal: `V12345678`.
    pub fn normalizado(&self) -> String {
        format!("{}{}", self.prefijo, self.numero)
    }

    /// Formato legible: `V-12345678`.
    pub fn etiqueta(&self) -> String {
        format!("{}-{}", self.prefijo, self.numero)
    }
}

fn tipo_de_prefijo(prefijo: char) -> Option<Tipo> {
    match prefijo {
        'V' | 'E' => Some(Tipo::Cedula),
        'J' | 'G' => Some(Tipo::Rif),
        _ => None,
    }
}

/// Parsea `C V 12345678`, `R J 123456789`, `C 12345678`, `V-12.345.678`, etc.
pub fn parsear_documento(args: &[String]) -> std::result::Result<Documento, String> {
    let mut tokens: Vec<String> = args
        .join(" ")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let primero = tokens
        .first()
        .map(|t| t.to_ascii_uppercase())
        .ok_or_else(|| "Falta el tipo: C (cédula) o R (RIF).".to_string())?;

    let tipo_pedido = match primero.as_str() {
        "C" | "CEDULA" | "CÉDULA" | "CI" => {
            tokens.remove(0);
            Some(Tipo::Cedula)
        }
        "R" | "RIF" => {
            tokens.remove(0);
            Some(Tipo::Rif)
        }
        _ => None,
    };

    let resto = tokens.join(" ");
    let resto = resto.trim();
    if resto.is_empty() {
        return Err("Falta el documento (cédula o RIF).".into());
    }

    // Prefijo opcional al inicio (`V`, `E`, `J`, `G`), con o sin separadores.
    let mut chars = resto.chars();
    let inicial = chars.next().unwrap().to_ascii_uppercase();
    let (prefijo, cuerpo) = if tipo_de_prefijo(inicial).is_some() {
        (inicial, chars.as_str())
    } else {
        match tipo_pedido {
            Some(Tipo::Cedula) => ('V', resto),
            Some(Tipo::Rif) => ('J', resto),
            None => {
                return Err("Empieza con C (cédula) o R (RIF), o con el prefijo V/E/J/G.".into());
            }
        }
    };

    if let Some(t) = tipo_pedido
        && tipo_de_prefijo(prefijo) != Some(t)
    {
        return Err(match t {
            Tipo::Cedula => "Prefijo inválido para cédula: usa V o E.".into(),
            Tipo::Rif => "Prefijo inválido para RIF: usa J o G.".into(),
        });
    }

    let mut numero = String::with_capacity(cuerpo.len());
    for c in cuerpo.chars() {
        match c {
            '0'..='9' => numero.push(c),
            '.' | '-' | ' ' | '\u{a0}' => {}
            _ => return Err("El documento debe ser numérico.".into()),
        }
    }
    if numero.is_empty() {
        return Err("Falta el número del documento.".into());
    }

    match prefijo {
        'V' | 'E' if !(6..=8).contains(&numero.len()) => {
            return Err("Cédula inválida: 6 a 8 dígitos.".into());
        }
        'J' | 'G' if numero.len() != 9 => {
            return Err("RIF inválido: 9 dígitos.".into());
        }
        _ => {}
    }

    Ok(Documento {
        tipo: tipo_pedido.unwrap_or_else(|| tipo_de_prefijo(prefijo).unwrap()),
        prefijo,
        numero,
    })
}

/// Factura pendiente resumida.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Factura {
    /// Número o nombre.
    pub numero: String,
    /// Vencimiento.
    pub vence: String,
    /// Saldo pendiente.
    pub monto: f64,
    /// Moneda (`USD`, `VES`…).
    pub moneda: String,
    /// Estado del pago.
    pub estado: String,
}

/// Deuda agregada de un cliente.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Deuda {
    /// Nombre del cliente.
    pub nombre: String,
    /// Saldo por moneda.
    pub monedas: BTreeMap<String, f64>,
    /// Facturas pendientes.
    pub facturas: Vec<Factura>,
}

impl Deuda {
    /// `true` si no queda saldo pendiente.
    pub fn al_dia(&self) -> bool {
        self.monedas.values().all(|monto| *monto <= 0.005)
    }

    /// Informe para WhatsApp.
    pub fn texto(&self, doc: &Documento) -> String {
        let mut out = String::from("💵 *Deuda Netcom Plus*\n");
        out.push_str(&format!("🪪 *Documento:* {}\n", doc.etiqueta()));
        if !self.nombre.is_empty() {
            out.push_str(&format!("👤 *Cliente:* {}\n", self.nombre));
        }
        out.push_str("━━━━━━━━━━━━━━━━━\n");
        if self.al_dia() {
            out.push_str("✅ *Al día*: no hay facturas pendientes.");
            return out;
        }

        out.push_str(&format!(
            "📄 *Facturas pendientes:* {}\n\n",
            self.facturas.len()
        ));
        for f in &self.facturas {
            let mut linea = String::from("• ");
            if !f.numero.is_empty() {
                linea.push_str(&f.numero);
                linea.push_str(" · ");
            }
            if !f.vence.is_empty() {
                linea.push_str(&format!("vence {} · ", f.vence));
            }
            linea.push_str(&format!("{:.2} {}", f.monto, f.moneda));
            if !f.estado.is_empty() {
                linea.push_str(&format!(" · {}", f.estado));
            }
            out.push_str(&linea);
            out.push('\n');
        }
        out.push_str("\n━━━━━━━━━━━━━━━━━\n*Total pendiente:*\n");
        for (moneda, monto) in &self.monedas {
            out.push_str(&format!("• {} {:.2}\n", moneda, monto));
        }
        out.trim_end().to_string()
    }
}

/// Resultado de una consulta de deuda.
#[derive(Debug, Clone, PartialEq)]
pub enum Resultado {
    /// No hay cliente con ese documento.
    NoRegistrado,
    /// Deuda del cliente.
    Deuda(Deuda),
}

fn campo<'a>(v: &'a Value, claves: &[&str]) -> Option<&'a Value> {
    claves.iter().find_map(|k| v.get(*k))
}

fn texto_de(v: &Value, claves: &[&str]) -> String {
    campo(v, claves)
        .map(|x| match x {
            Value::String(s) => s.clone(),
            otro => otro.to_string(),
        })
        .unwrap_or_default()
}

fn numero_de(v: &Value, claves: &[&str]) -> Option<f64> {
    campo(v, claves).and_then(|x| {
        x.as_f64()
            .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn lista(data: &Value) -> Vec<&Value> {
    if let Some(a) = data.as_array() {
        return a.iter().collect();
    }
    if let Some(o) = data.as_object() {
        for k in ["data", "items", "invoices", "partners", "results", "rows"] {
            if let Some(a) = o.get(k).and_then(Value::as_array) {
                return a.iter().collect();
            }
        }
    }
    Vec::new()
}

fn moneda_de(v: &Value) -> String {
    if let Some(a) = v.as_array() {
        return a
            .iter()
            .rev()
            .find_map(Value::as_str)
            .unwrap_or("USD")
            .to_ascii_uppercase();
    }
    v.as_str()
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "USD".into())
}

fn odoo_id(p: &Value) -> Option<i64> {
    campo(p, &["odooId", "odoo_id", "odooPartnerId"])
        .or_else(|| p.pointer("/odooData/id"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
}

fn documento_de(p: &Value) -> Option<String> {
    if let Some(d) = campo(p, &["document", "vat", "rif"]).and_then(Value::as_str)
        && !d.trim().is_empty()
    {
        return Some(d.trim().to_ascii_uppercase().replace(['-', '.', ' '], ""));
    }
    let prefijo = campo(p, &["documentType", "document_type"])
        .and_then(Value::as_str)?
        .to_ascii_uppercase();
    let numero = campo(p, &["documentNumber", "document_number"]).map(|v| match v {
        Value::String(s) => s.clone(),
        otro => otro.to_string(),
    })?;
    Some(format!("{prefijo}{numero}"))
}

fn nombre_de(p: &Value) -> String {
    texto_de(
        p,
        &[
            "displayName",
            "display_name",
            "name",
            "nombre",
            "partnerName",
            "razonSocial",
        ],
    )
}

fn factura_de(v: &Value) -> Option<Factura> {
    let monto = numero_de(
        v,
        &[
            "amountResidual",
            "amount_residual",
            "residual",
            "saldo",
            "balance",
        ],
    )?;
    let moneda = campo(v, &["currencyId", "currency", "moneda"])
        .map(moneda_de)
        .unwrap_or_else(|| "USD".into());
    Some(Factura {
        numero: texto_de(
            v,
            &[
                "invoiceNumber",
                "invoice_number",
                "number",
                "name",
                "numero",
            ],
        ),
        vence: texto_de(
            v,
            &[
                "invoiceDateDue",
                "invoice_date_due",
                "dueDate",
                "date_due",
                "vencimiento",
            ],
        ),
        monto,
        moneda,
        estado: texto_de(v, &["paymentState", "payment_state", "state", "estado"]),
    })
}

fn deuda_de(nombre: String, facturas: Vec<Factura>) -> Deuda {
    let mut monedas: BTreeMap<String, f64> = BTreeMap::new();
    for f in &facturas {
        *monedas.entry(f.moneda.clone()).or_insert(0.0) += f.monto;
    }
    Deuda {
        nombre,
        monedas,
        facturas,
    }
}

/// Cliente del Portal de Pagos.
pub struct NetcomPdp {
    base: String,
    http: Client,
    token: Option<String>,
    usuario: Option<String>,
    clave: Option<String>,
}

impl NetcomPdp {
    /// Cliente con la configuración del entorno.
    pub fn new() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self {
            base: env("NETCOM_PDP_URL").unwrap_or_else(|| PDP_URL.to_string()),
            http: Client::builder()
                .timeout(TIMEOUT)
                .build()
                .expect("cliente HTTP válido"),
            token: env("NETCOM_PDP_TOKEN"),
            usuario: env("NETCOM_PDP_USER"),
            clave: env("NETCOM_PDP_PASSWORD"),
        }
    }

    /// Cliente con valores inyectados (tests).
    pub fn with(
        base: impl Into<String>,
        http: Client,
        token: Option<String>,
        usuario: Option<String>,
        clave: Option<String>,
    ) -> Self {
        Self {
            base: base.into(),
            http,
            token,
            usuario,
            clave,
        }
    }

    /// `true` si hay token o credenciales configuradas.
    pub fn tiene_sesion(&self) -> bool {
        self.token.is_some() || (self.usuario.is_some() && self.clave.is_some())
    }

    fn url(&self, ruta: &str) -> String {
        format!("{}{}", self.base.trim_end_matches('/'), ruta)
    }

    fn sobre(resp: reqwest::blocking::Response) -> std::result::Result<Value, String> {
        let status = resp.status().as_u16();
        let cuerpo: Value = resp
            .bytes()
            .ok()
            .and_then(|b| serde_json::from_slice(b.as_ref()).ok())
            .unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(cuerpo);
        }
        let error = texto_de(&cuerpo, &["error", "message"]);
        Err(if error.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {error}")
        })
    }

    fn get(&self, ruta: &str, token: &str) -> std::result::Result<Value, String> {
        Self::sobre(
            self.http
                .get(self.url(ruta))
                .bearer_auth(token)
                .send()
                .map_err(|e| format!("error de red: {e}"))?,
        )
    }

    fn post(
        &self,
        ruta: &str,
        token: Option<&str>,
        cuerpo: &Value,
    ) -> std::result::Result<Value, String> {
        let mut req = self
            .http
            .post(self.url(ruta))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(cuerpo).unwrap_or_default());
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        Self::sobre(req.send().map_err(|e| format!("error de red: {e}"))?)
    }

    /// Consulta pública: nombre del cliente registrado, si existe.
    pub fn identidad(&self, doc: &Documento) -> std::result::Result<Option<String>, String> {
        let resp = self
            .http
            .post(self.url("/api/auth/register/check-partner-in-odoo"))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(json!({ "document": doc.normalizado() }).to_string())
            .send()
            .map_err(|e| format!("error de red: {e}"))?;
        let status = resp.status().as_u16();
        let cuerpo: Value = resp
            .bytes()
            .ok()
            .and_then(|b| serde_json::from_slice(b.as_ref()).ok())
            .unwrap_or(Value::Null);
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            let error = texto_de(&cuerpo, &["error", "message"]);
            return Err(if error.is_empty() {
                format!("HTTP {status}")
            } else {
                error
            });
        }
        let data = cuerpo.get("data").cloned().unwrap_or(Value::Null);
        if cuerpo.get("success").and_then(Value::as_bool) == Some(false) || data.is_null() {
            return Ok(None);
        }
        Ok(Some(nombre_de(&data)))
    }

    fn token(&self) -> std::result::Result<String, String> {
        if let Some(t) = &self.token {
            return Ok(t.clone());
        }
        let (usuario, clave) = match (&self.usuario, &self.clave) {
            (Some(u), Some(c)) => (u, c),
            _ => return Err("sin sesión configurada".into()),
        };
        let cuerpo = match self.post(
            "/api/auth/login",
            None,
            &json!({ "identifier": usuario, "password": clave }),
        ) {
            Ok(c) => c,
            // Los administradores entran por su propia ruta.
            Err(e) if e.starts_with("HTTP 401") || e.starts_with("HTTP 404") => self.post(
                "/api/auth/admin/login",
                None,
                &json!({ "username": usuario, "password": clave }),
            )?,
            Err(e) => return Err(e),
        };
        let data = cuerpo.get("data").cloned().unwrap_or(Value::Null);
        let token = data.as_str().map(str::to_string).or_else(|| {
            let t = texto_de(&data, &["token", "accessToken", "access_token"]);
            (!t.is_empty()).then_some(t)
        });
        token.ok_or_else(|| {
            "No pude iniciar sesión en el portal (¿MFA activo o credenciales inválidas?)."
                .to_string()
        })
    }

    /// Deuda exacta del documento.
    pub fn deuda(&self, doc: &Documento) -> std::result::Result<Resultado, String> {
        let token = self.token()?;
        match self.deuda_admin(&token, doc) {
            Ok(r) => Ok(r),
            // Sin permisos administrativos: solo la deuda de la propia sesión.
            Err(e)
                if e.starts_with("HTTP 401")
                    || e.starts_with("HTTP 403")
                    || e.starts_with("HTTP 404") =>
            {
                self.deuda_cliente(&token, doc)
            }
            Err(e) => Err(e),
        }
    }

    fn deuda_admin(&self, token: &str, doc: &Documento) -> std::result::Result<Resultado, String> {
        let ruta = format!(
            "/api/admin/get-partners?page=1&limit=10&search={}",
            doc.normalizado()
        );
        let cuerpo = self.get(&ruta, token)?;
        let data = cuerpo.get("data").cloned().unwrap_or(Value::Null);
        let candidatos = lista(&data);
        if candidatos.is_empty() {
            return Ok(Resultado::NoRegistrado);
        }
        let wanted = doc.normalizado();
        let Some(partner) = candidatos
            .into_iter()
            .find(|p| documento_de(p).as_deref() == Some(wanted.as_str()))
            .cloned()
        else {
            return Err(format!(
                "El portal devolvió clientes para {wanted} pero ninguno coincide exactamente con el documento."
            ));
        };
        let nombre = nombre_de(&partner);
        let Some(id) = odoo_id(&partner) else {
            return Err("El cliente no tiene identificador de Odoo.".into());
        };
        let ruta =
            format!("/api/admin/invoices?page=1&limit=100&partner_odoo_id={id}&has_residual=true");
        let cuerpo = self.get(&ruta, token)?;
        let data = cuerpo.get("data").cloned().unwrap_or(Value::Null);
        let facturas: Vec<Factura> = lista(&data).into_iter().filter_map(factura_de).collect();
        Ok(Resultado::Deuda(deuda_de(nombre, facturas)))
    }

    fn deuda_cliente(
        &self,
        token: &str,
        doc: &Documento,
    ) -> std::result::Result<Resultado, String> {
        let cuerpo = self.get("/api/partners/get-partner", token)?;
        let partner = cuerpo.get("data").cloned().unwrap_or(Value::Null);
        let propio = documento_de(&partner);
        if propio.as_deref() != Some(doc.normalizado().as_str()) {
            return Err(format!(
                "La sesión configurada solo puede ver la deuda de su propio documento ({}); \
                 para consultar otros usa una cuenta administrativa.",
                propio.unwrap_or_else(|| "desconocido".into())
            ));
        }
        let nombre = nombre_de(&partner);
        let cuerpo = self.get("/api/invoices/pending", token)?;
        let data = cuerpo.get("data").cloned().unwrap_or(Value::Null);
        let facturas: Vec<Factura> = lista(&data).into_iter().filter_map(factura_de).collect();
        Ok(Resultado::Deuda(deuda_de(nombre, facturas)))
    }
}

impl Default for NetcomPdp {
    fn default() -> Self {
        Self::new()
    }
}

/// Addon `.cons`.
pub struct Cons {
    pdp: NetcomPdp,
}

impl Cons {
    /// Addon con la configuración del entorno.
    pub fn new() -> Self {
        Self {
            pdp: NetcomPdp::new(),
        }
    }

    /// Addon con cliente inyectado (tests).
    pub fn with(pdp: NetcomPdp) -> Self {
        Self { pdp }
    }
}

impl Default for Cons {
    fn default() -> Self {
        Self::new()
    }
}

fn es_dueno(ctx: &Context) -> bool {
    if crate::shared::sender_is_self(ctx) {
        return true;
    }
    let owners = crate::shared::owner_numbers();
    crate::shared::sender_jids(ctx)
        .iter()
        .any(|jid| owners.contains(&jid.user))
}

impl Addon for Cons {
    fn commands(&self) -> Vec<String> {
        vec!["cons".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !es_dueno(ctx) {
            return ctx.react("🚫");
        }
        let doc = match parsear_documento(&ctx.args) {
            Ok(d) => d,
            Err(msg) => return ctx.reply(&format!("⚠️ {msg}\n\n{USO}")),
        };
        ctx.react("🔍")?;

        if !self.pdp.tiene_sesion() {
            return match self.pdp.identidad(&doc) {
                Ok(Some(nombre)) => {
                    let _ = ctx.react("✅");
                    ctx.reply(&format!(
                        "👤 *Cliente Netcom Plus:* {nombre}\n🪪 *Documento:* {}\n\n\
                         💵 Para la deuda exacta configura una cuenta del portal en *.env*:\n\
                         `NETCOM_PDP_TOKEN=...` o `NETCOM_PDP_USER=...` + `NETCOM_PDP_PASSWORD=...`",
                        doc.etiqueta()
                    ))
                }
                Ok(None) => {
                    let _ = ctx.react("❌");
                    ctx.reply(&format!(
                        "❌ No hay cliente registrado con {}.",
                        doc.etiqueta()
                    ))
                }
                Err(e) => {
                    let _ = ctx.react("❌");
                    ctx.reply(&format!("⚠️ No pude consultar el portal: {e}"))
                }
            };
        }

        match self.pdp.deuda(&doc) {
            Ok(Resultado::Deuda(deuda)) => {
                let _ = ctx.react("✅");
                ctx.reply(&deuda.texto(&doc))
            }
            Ok(Resultado::NoRegistrado) => {
                let _ = ctx.react("❌");
                ctx.reply(&format!(
                    "❌ No hay cliente registrado con {}.",
                    doc.etiqueta()
                ))
            }
            Err(e) => {
                let _ = ctx.react("❌");
                ctx.reply(&format!("⚠️ No pude consultar la deuda: {e}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn args(partes: &[&str]) -> Vec<String> {
        partes.iter().map(|s| s.to_string()).collect()
    }

    fn ctx_dueno(c: &Arc<Capture>, cmd: &str, partes: &[&str]) -> Context {
        let mut ctx = c.ctx(cmd, partes);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                is_from_me: true,
                ..Default::default()
            },
            message: whatsbot_core::Message::default(),
        }));
        ctx
    }

    fn sobre(data: Value) -> Response {
        Response::ok(
            "application/json",
            json!({ "success": true, "data": data })
                .to_string()
                .into_bytes(),
        )
    }

    #[test]
    fn comandos() {
        assert_eq!(Cons::new().commands(), vec!["cons".to_string()]);
    }

    #[test]
    fn parsea_documentos() {
        for (entrada, prefijo, numero) in [
            (&["C", "V", "12345678"][..], 'V', "12345678"),
            (&["c", "12345678"][..], 'V', "12345678"),
            (&["C", "E", "123456"][..], 'E', "123456"),
            (&["R", "J", "123456789"][..], 'J', "123456789"),
            (&["r", "123456789"][..], 'J', "123456789"),
            (&["R", "G", "123456789"][..], 'G', "123456789"),
            (&["V-12.345.678"][..], 'V', "12345678"),
            (&["C", "V-12.345.678"][..], 'V', "12345678"),
        ] {
            let doc = parsear_documento(&args(entrada)).unwrap();
            assert_eq!(
                (doc.prefijo, doc.numero.as_str()),
                (prefijo, numero),
                "{entrada:?}"
            );
        }
        for mala in [
            &[][..],
            &["C"][..],
            &["C", "V", "abc"][..],
            &["C", "V", "123"][..],
            &["C", "V", "123456789"][..],
            &["C", "J", "123456789"][..],
            &["R", "V", "12345678"][..],
            &["R", "J", "12345678"][..],
            &["X", "12345678"][..],
        ] {
            assert!(parsear_documento(&args(mala)).is_err(), "{mala:?}");
        }
    }

    #[test]
    fn sin_sesion_consulta_identidad() {
        let (url, handle) = serve_many(1, |peticion| {
            assert!(peticion.starts_with("POST /api/auth/register/check-partner-in-odoo"));
            assert!(peticion.contains("V12345678"), "{peticion}");
            sobre(json!({ "displayName": "Ana Pérez", "document": "V12345678" }))
        });
        let c = Arc::new(Capture::default());
        Cons::with(NetcomPdp::with(url, cliente(), None, None, None))
            .handle(&ctx_dueno(&c, "cons", &["C", "V", "12345678"]))
            .unwrap();
        handle.join().unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("Ana Pérez"), "{textos:?}");
        assert!(textos[0].contains("NETCOM_PDP_TOKEN"), "{textos:?}");
        assert_eq!(c.reactions(), vec!["🔍".to_string(), "✅".to_string()]);
    }

    #[test]
    fn sin_sesion_no_registrado() {
        let (url, _h) = serve_many(1, |_| Response {
            status: 404,
            content_type: "application/json",
            body: r#"{"success":false,"data":null,"error":"No se encontró el cliente en Odoo"}"#
                .as_bytes()
                .to_vec(),
        });
        let c = Arc::new(Capture::default());
        Cons::with(NetcomPdp::with(url, cliente(), None, None, None))
            .handle(&ctx_dueno(&c, "cons", &["C", "12345678"]))
            .unwrap();
        assert!(c.texts()[0].contains("No hay cliente registrado"));
    }

    #[test]
    fn no_dueno_no_consulta() {
        let c = Arc::new(Capture::default());
        let pdp = NetcomPdp::with("http://127.0.0.1:1", cliente(), None, None, None);
        Cons::with(pdp)
            .handle(&c.ctx("cons", &["C", "V", "12345678"]))
            .unwrap();
        assert_eq!(c.reactions(), vec!["🚫".to_string()]);
        assert!(c.texts().is_empty());
    }

    #[test]
    fn deuda_admin_suma_facturas() {
        let (url, handle) = serve_many(2, |peticion| {
            if peticion.contains("/api/admin/get-partners") {
                assert!(peticion.contains("search=V12345678"), "{peticion}");
                sobre(json!({
                    "data": [{
                        "id": 7, "odooId": 42, "displayName": "Ana Pérez",
                        "documentType": "V", "documentNumber": "12345678"
                    }]
                }))
            } else {
                assert!(
                    peticion.contains("/api/admin/invoices?page=1&limit=100&partner_odoo_id=42"),
                    "{peticion}"
                );
                sobre(json!({
                    "data": [
                        { "id": 1, "number": "FAC/001", "amountResidual": 10.5,
                          "currencyId": ["$", "USD"], "invoiceDateDue": "2026-12-01",
                          "paymentState": "not_paid" },
                        { "id": 2, "number": "FAC/002", "amountResidual": 20.0,
                          "currencyId": ["$", "USD"], "invoiceDateDue": "2027-01-01" },
                        { "id": 3, "number": "FAC/003", "amountResidual": 1500.0,
                          "currencyId": ["Bs", "VES"] }
                    ]
                }))
            }
        });
        let pdp = NetcomPdp::with(url, cliente(), Some("jwt-admin".into()), None, None);
        let deuda = match pdp.deuda(&parsear_documento(&args(&["C", "V", "12345678"])).unwrap()) {
            Ok(Resultado::Deuda(d)) => d,
            otro => panic!("{otro:?}"),
        };
        handle.join().unwrap();
        assert_eq!(deuda.nombre, "Ana Pérez");
        assert_eq!(deuda.monedas.get("USD"), Some(&30.5));
        assert_eq!(deuda.monedas.get("VES"), Some(&1500.0));
        assert_eq!(deuda.facturas.len(), 3);
        assert!(!deuda.al_dia());
        let texto = deuda.texto(&parsear_documento(&args(&["C", "V", "12345678"])).unwrap());
        assert!(texto.contains("USD 30.50"), "{texto}");
        assert!(texto.contains("VES 1500.00"), "{texto}");
    }

    #[test]
    fn deuda_cliente_solo_la_propia() {
        let (url, handle) = serve_many(3, |peticion| {
            if peticion.contains("/api/admin/get-partners") {
                Response {
                    status: 403,
                    content_type: "application/json",
                    body: br#"{"success":false,"error":"No autorizado"}"#.to_vec(),
                }
            } else if peticion.contains("/api/partners/get-partner") {
                sobre(json!({
                    "displayName": "Ana Pérez", "documentType": "V",
                    "documentNumber": "12345678"
                }))
            } else {
                assert!(peticion.contains("/api/invoices/pending"), "{peticion}");
                sobre(json!([
                    { "id": 1, "number": "FAC/001", "amountResidual": 12.0,
                      "currencyId": ["$", "USD"] }
                ]))
            }
        });
        let pdp = NetcomPdp::with(url, cliente(), Some("jwt-cliente".into()), None, None);
        let doc = parsear_documento(&args(&["C", "V", "12345678"])).unwrap();
        match pdp.deuda(&doc) {
            Ok(Resultado::Deuda(d)) => assert_eq!(d.monedas.get("USD"), Some(&12.0)),
            otro => panic!("{otro:?}"),
        }
        handle.join().unwrap();
    }

    #[test]
    fn deuda_cliente_ajena_se_rechaza() {
        let (url, handle) = serve_many(2, |peticion| {
            if peticion.contains("/api/admin/get-partners") {
                Response {
                    status: 401,
                    content_type: "application/json",
                    body: br#"{"success":false,"error":"Token requerido"}"#.to_vec(),
                }
            } else {
                assert!(peticion.contains("/api/partners/get-partner"), "{peticion}");
                sobre(json!({
                    "displayName": "Otra Persona", "documentType": "V",
                    "documentNumber": "99999999"
                }))
            }
        });
        let pdp = NetcomPdp::with(url, cliente(), Some("jwt-cliente".into()), None, None);
        let doc = parsear_documento(&args(&["C", "V", "12345678"])).unwrap();
        let error = pdp.deuda(&doc).unwrap_err();
        handle.join().unwrap();
        assert!(
            error.contains("solo puede ver la deuda de su propio documento"),
            "{error}"
        );
    }

    #[test]
    fn login_por_usuario_y_clave() {
        let (url, handle) = serve_many(2, |peticion| {
            if peticion.starts_with("POST /api/auth/login") {
                assert!(peticion.contains("identifier"), "{peticion}");
                Response::ok(
                    "application/json",
                    br#"{"success":true,"data":"jwt-login"}"#.to_vec(),
                )
            } else if peticion.contains("/api/admin/get-partners") {
                assert!(peticion.contains("Bearer jwt-login"), "{peticion}");
                sobre(json!({ "data": [] }))
            } else {
                panic!("petición inesperada: {peticion}")
            }
        });
        let pdp = NetcomPdp::with(
            url,
            cliente(),
            None,
            Some("usuario".into()),
            Some("clave".into()),
        );
        let doc = parsear_documento(&args(&["C", "V", "12345678"])).unwrap();
        assert_eq!(pdp.deuda(&doc).unwrap(), Resultado::NoRegistrado);
        handle.join().unwrap();
    }

    #[test]
    fn login_admin_como_fallback() {
        let (url, handle) = serve_many(2, |peticion| {
            if peticion.starts_with("POST /api/auth/login") {
                Response {
                    status: 401,
                    content_type: "application/json",
                    body: br#"{"success":false,"error":"Credenciales invalidas"}"#.to_vec(),
                }
            } else {
                assert!(
                    peticion.starts_with("POST /api/auth/admin/login"),
                    "{peticion}"
                );
                Response::ok(
                    "application/json",
                    br#"{"success":true,"data":{"token":"jwt-admin"}}"#.to_vec(),
                )
            }
        });
        let pdp = NetcomPdp::with(
            url,
            cliente(),
            None,
            Some("admin".into()),
            Some("clave".into()),
        );
        assert_eq!(pdp.token().unwrap(), "jwt-admin");
        handle.join().unwrap();
    }

    #[test]
    fn al_dia_sin_facturas() {
        let deuda = Deuda::default();
        assert!(deuda.al_dia());
        let texto = deuda.texto(&parsear_documento(&args(&["R", "J", "123456789"])).unwrap());
        assert!(texto.contains("Al día"), "{texto}");
        assert!(texto.contains("J-123456789"), "{texto}");
    }
}
