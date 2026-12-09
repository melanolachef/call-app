//! Loopback Google OAuth handoff for the native CPX Call desktop client.
//!
//! Opens `{server_url}/auth/google?app_port={port}` in the user's default
//! browser while listening on `127.0.0.1:{port}` for the server's redirect to
//! `/cpx-auth?token=<session_token>`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::{Duration, Instant};

const AUTH_TIMEOUT: Duration = Duration::from_secs(180);

/// Starts the localhost OAuth callback listener and launches the system browser.
/// Delivers the received session token to `on_done` on a background thread.
pub fn start_google_login(
    server_url: &str,
    on_done: impl FnOnce(Result<String, String>) + Send + 'static,
) -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("não deu para abrir porta local de login: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("porta local inválida: {e}"))?
        .port();
    let _ = listener.set_nonblocking(true);

    let url = format!(
        "{}/auth/google?app_port={port}",
        server_url.trim_end_matches('/')
    );
    open_in_browser(&url)?;

    std::thread::Builder::new()
        .name("cpx-oauth-cb".to_owned())
        .spawn(move || {
            let res = wait_for_callback(listener, AUTH_TIMEOUT);
            on_done(res);
        })
        .map_err(|e| format!("thread de login: {e}"))?;

    Ok(port)
}

/// Opens an `http://` or `https://` URL in the user's default system browser.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("URL inválida para abrir no navegador".to_owned());
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("não deu para abrir o navegador (xdg-open): {e}"))
    }
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("não deu para abrir o navegador: {e}"))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = trimmed;
        Err("abertura automática de navegador não suportada neste sistema".to_owned())
    }
}

fn wait_for_callback(listener: TcpListener, timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut req_line = String::new();
                {
                    let mut reader = BufReader::new(&stream);
                    let _ = reader.read_line(&mut req_line);
                }
                if let Some(token) = extract_token_from_request_line(&req_line) {
                    let html = "<!doctype html><html lang='pt-BR'><meta charset='utf-8'>\
<title>CPX Call</title>\
<body style='margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0B0B0C;color:#EDEDEF;font:15px/1.5 system-ui,sans-serif'>\
<div style='background:#161618;border:1px solid #2A2A2D;border-radius:8px;padding:28px 32px;max-width:420px;text-align:center'>\
<h2 style='margin:0 0 8px;font-size:20px'>Login concluído!</h2>\
<p style='margin:0;color:#9A9AA0'>Sua conta Google foi conectada ao CPX Call nativo. Pode fechar esta aba e voltar para o app.</p>\
</div></body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        html.len(),
                        html
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    return Ok(token);
                }
                let resp =
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => return Err(format!("erro no callback local: {e}")),
        }
    }
    Err("tempo esgotado aguardando o login com Google".to_owned())
}

fn extract_token_from_request_line(line: &str) -> Option<String> {
    let target = line.split_whitespace().nth(1)?;
    let (path, query) = target.split_once('?')?;
    if path != "/cpx-auth" {
        return None;
    }
    let token = query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == "token")
        .map(|(_, v)| v)?;
    let ok = (16..=256).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| token.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_valid_session_token_from_callback_request() {
        let tok = "a".repeat(64);
        let line = format!("GET /cpx-auth?token={tok} HTTP/1.1\r\n");
        assert_eq!(extract_token_from_request_line(&line), Some(tok));
        assert_eq!(
            extract_token_from_request_line("GET /other?token=aaaaaaaaaaaaaaaa HTTP/1.1"),
            None
        );
        assert_eq!(
            extract_token_from_request_line("GET /cpx-auth?token=short HTTP/1.1"),
            None
        );
    }
}
