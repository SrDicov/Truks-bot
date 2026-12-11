//! Servidor HTTP mínimo para tests: atiende una petición y devuelve la respuesta.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

/// Respuesta HTTP cruda que se enviará al cliente.
pub struct Response {
    /// Código de estado.
    pub status: u16,
    /// Tipo de contenido.
    pub content_type: &'static str,
    /// Cuerpo.
    pub body: Vec<u8>,
}

impl Response {
    /// Respuesta 200 con el cuerpo indicado.
    pub fn ok(content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            content_type,
            body: body.into(),
        }
    }
}

/// Levanta un servidor de una sola petición y devuelve su URL y un handle que
/// entrega la petición cruda recibida.
pub fn serve_once(response: Response) -> (String, thread::JoinHandle<String>) {
    let (url, handle) = serve_many(1, move |_| Response {
        status: response.status,
        content_type: response.content_type,
        body: response.body.clone(),
    });
    let handle = thread::spawn(move || handle.join().unwrap().into_iter().next().unwrap());
    (url, handle)
}

/// Levanta un servidor que atiende `count` peticiones; `respond` decide la
/// respuesta a partir de la petición cruda. Devuelve la URL base y un handle
/// con las peticiones recibidas.
pub fn serve_many<F>(count: usize, respond: F) -> (String, thread::JoinHandle<Vec<String>>)
where
    F: Fn(&str) -> Response + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let mut requests = Vec::with_capacity(count);
        for _ in 0..count {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            let response = respond(&request);

            let reason = match response.status {
                200 => "OK",
                500 => "Internal Server Error",
                502 => "Bad Gateway",
                _ => "Error",
            };
            let head = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.status,
                reason,
                response.content_type,
                response.body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&response.body);
            let _ = stream.flush();
            requests.push(request);
        }
        requests
    });
    (format!("http://{addr}"), handle)
}

/// Lee la petición completa (cabeceras + cuerpo según Content-Length).
fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&data[..pos]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    if key.eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            if data.len() >= pos + 4 + content_length {
                break;
            }
        } else if data.len() > 1_000_000 {
            break;
        }
    }
    String::from_utf8_lossy(&data).to_string()
}
