//! Minimal HTTP/1.1 + HTTPS (rustls) JSON client for the CPX Call REST APIs.
//!
//! Zero external HTTP client dependency: speaks HTTP/1.1 directly over TCP or
//! `rustls` (already locked in `desktop/Cargo.lock`), supporting both local
//! `http://localhost:3001` and production `https://cpx-call.fly.dev`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::ServerName;
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::protocol::{FriendWhere, IceServer};

const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// Client for `/api/*` endpoints on a CPX Call server.
#[derive(Clone)]
pub struct ApiClient {
    base_url: String,
    device_key: String,
    tls: Arc<ClientConfig>,
}

impl ApiClient {
    pub fn new(base_url: &str, device_key: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            device_key: device_key.to_owned(),
            tls: build_tls_config(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// `GET /api/ice` — STUN/TURN configuration.
    pub fn fetch_ice(&self) -> Result<Vec<IceServer>, String> {
        #[derive(serde::Deserialize)]
        struct Resp {
            #[serde(rename = "iceServers")]
            ice_servers: Vec<IceServer>,
        }
        let resp: Resp = self.get_json("/api/ice")?;
        Ok(resp.ice_servers)
    }

    /// `GET /api/rooms?ids=a,b` — active participant counts per room.
    pub fn fetch_room_counts(&self, ids: &[String]) -> Result<BTreeMap<String, u32>, String> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let query = ids.join(",");
        self.get_json(&format!("/api/rooms?ids={query}"))
    }

    /// `GET /api/friends?codes=A,B` — where each friend code is online right now.
    pub fn fetch_friends(
        &self,
        codes: &[String],
    ) -> Result<BTreeMap<String, Option<FriendWhere>>, String> {
        if codes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let query = codes.join(",");
        self.get_json(&format!("/api/friends?codes={query}"))
    }

    /// `GET /api/grupos` — groups this device belongs to (when accounts/groups are enabled).
    pub fn list_groups(&self) -> Result<Value, String> {
        self.get_json("/api/grupos")
    }

    /// `GET /api/grupos/{id}/agora` — live voice occupancy and online members.
    pub fn group_now(&self, group_id: &str) -> Result<Value, String> {
        self.get_json(&format!("/api/grupos/{group_id}/agora"))
    }

    /// `GET /api/grupos/{id}/mensagens` — recent text messages of a group channel.
    pub fn group_messages(&self, group_id: &str, channel: Option<&str>) -> Result<Value, String> {
        let path = match channel {
            Some(ch) if !ch.is_empty() => format!("/api/grupos/{group_id}/mensagens?canal={ch}"),
            _ => format!("/api/grupos/{group_id}/mensagens"),
        };
        self.get_json(&path)
    }

    /// `POST /api/grupos/{id}/mensagens` — posts a text message in a group channel.
    pub fn send_group_message(
        &self,
        group_id: &str,
        channel: Option<&str>,
        text: &str,
    ) -> Result<Value, String> {
        let mut body = serde_json::json!({ "texto": text });
        if let Some(ch) = channel.filter(|s| !s.is_empty()) {
            body["canal"] = Value::String(ch.to_owned());
        }
        self.post_json(&format!("/api/grupos/{group_id}/mensagens"), &body)
    }

    pub fn get_json<T: DeserializeOwned>(&self, path_and_query: &str) -> Result<T, String> {
        let (status, body) = self.request("GET", path_and_query, None)?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))
    }

    pub fn post_json<T: DeserializeOwned>(
        &self,
        path_and_query: &str,
        payload: &Value,
    ) -> Result<T, String> {
        let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        let (status, body) = self.request("POST", path_and_query, Some(&bytes))?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))
    }

    fn request(
        &self,
        method: &str,
        path_and_query: &str,
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>), String> {
        let full = format!("{}{}", self.base_url, path_and_query);
        let url = Url::parse(&full).map_err(|e| format!("URL inválida: {e}"))?;
        let host = url
            .host_str()
            .ok_or_else(|| "URL sem host".to_owned())?
            .to_owned();
        let port = url
            .port_or_known_default()
            .ok_or_else(|| "porta desconhecida".to_owned())?;
        let host_header = match url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        let origin = format!("{}://{}", url.scheme(), host_header);
        let target = match url.query() {
            Some(q) => format!("{}?{}", url.path(), q),
            None => url.path().to_owned(),
        };

        let mut req = format!(
            "{method} {target} HTTP/1.1\r\nHost: {host_header}\r\nOrigin: {origin}\r\nAccept: application/json\r\nConnection: close\r\n"
        );
        if !self.device_key.is_empty() {
            req.push_str(&format!("X-Cpx-Aparelho: {}\r\n", self.device_key));
        }
        if let Some(b) = body {
            req.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                b.len()
            ));
        }
        req.push_str("\r\n");

        let tcp = TcpStream::connect((host.as_str(), port))
            .map_err(|e| format!("não deu para conectar em {host}:{port}: {e}"))?;
        let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
        let _ = tcp.set_write_timeout(Some(IO_TIMEOUT));

        if url.scheme() == "https" {
            let server_name =
                ServerName::try_from(host).map_err(|e| format!("nome TLS inválido: {e}"))?;
            let conn = ClientConnection::new(self.tls.clone(), server_name)
                .map_err(|e| format!("erro TLS: {e}"))?;
            let mut stream = StreamOwned::new(conn, tcp);
            write_and_read(&mut stream, req.as_bytes(), body)
        } else {
            let mut stream = tcp;
            write_and_read(&mut stream, req.as_bytes(), body)
        }
    }
}

fn write_and_read<S: Read + Write>(
    stream: &mut S,
    head: &[u8],
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>), String> {
    stream
        .write_all(head)
        .map_err(|e| format!("erro ao enviar requisição: {e}"))?;
    if let Some(b) = body {
        stream
            .write_all(b)
            .map_err(|e| format!("erro ao enviar corpo: {e}"))?;
    }
    stream.flush().map_err(|e| format!("flush: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| format!("erro lendo resposta HTTP: {e}"))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("status HTTP inválido: {status_line:?}"))?;

    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("erro lendo cabeçalhos: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().ok();
            }
        }
    }

    let out = if chunked {
        read_chunked(&mut reader)?
    } else if let Some(len) = content_length {
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .map_err(|e| format!("erro lendo corpo: {e}"))?;
        buf
    } else {
        let mut buf = Vec::new();
        reader
            .read_to_end(&mut buf)
            .map_err(|e| format!("erro lendo corpo: {e}"))?;
        buf
    };
    Ok((status, out))
}

fn read_chunked<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("erro lendo tamanho de chunk: {e}"))?;
        let size_hex = line.trim().split(';').next().unwrap_or("");
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("tamanho de chunk inválido: {size_hex:?}"))?;
        if size == 0 {
            break;
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader
            .read_exact(&mut out[start..])
            .map_err(|e| format!("erro lendo chunk: {e}"))?;
        let mut crlf = String::new();
        let _ = reader.read_line(&mut crlf);
    }
    Ok(out)
}

/// Shared TLS configuration using the OS native root certificate store.
pub(crate) fn build_tls_config() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        let _ = roots.add(cert);
    }
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
    Arc::new(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn reads_content_length_and_chunked_json_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 1024];
                let _ = sock.read(&mut req_buf);
                if i == 0 {
                    let body = r#"{"iceServers":[{"urls":"stun:stun.l.google.com:19302"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    sock.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\n{\"sala\":2\r\n1\r\n}\r\n0\r\n\r\n";
                    sock.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let api = ApiClient::new(
            &format!("http://{addr}"),
            "00112233445566778899aabbccddeeff",
        );
        let ice = api.fetch_ice().unwrap();
        assert_eq!(ice.len(), 1);
        assert_eq!(ice[0].stun_urls(), vec!["stun:stun.l.google.com:19302"]);

        let counts = api.fetch_room_counts(&["sala".to_owned()]).unwrap();
        assert_eq!(counts.get("sala"), Some(&2));
        server.join().unwrap();
    }
}
