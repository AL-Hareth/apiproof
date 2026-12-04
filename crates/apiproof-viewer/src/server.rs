//! `apiproof serve` (docs/SPEC.md §15.1): a hand-written HTTP/1.1 server on
//! `tokio::net::TcpListener`, bound to `127.0.0.1` only.
//!
//! It serves the embedded UI, `site.json` (rebuilt from the project on every
//! request) and `revision` (polled by the page to reload on change). Every
//! response closes the connection, which keeps the server simple.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use apiproof_core::diagnostic::{Diagnostic, codes, spec};
use apiproof_core::json::to_canonical_string;
use apiproof_core::site::{build_site, site_revision};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::assets::{self, Asset};

/// Largest request head read; anything longer is answered with 431.
const MAX_HEAD_BYTES: usize = 8 * 1024;

/// How long a client gets to send its request head; then it gets 408.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// A bound server, ready to [`run`](Server::run).
pub struct Server {
    listener: TcpListener,
    project_dir: PathBuf,
}

/// Binds `127.0.0.1:<port>` (`0` picks a free port) for a project.
pub async fn bind(project_dir: &Path, port: u16) -> Result<Server, Box<Diagnostic>> {
    match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(listener) => Ok(Server {
            listener,
            project_dir: project_dir.to_path_buf(),
        }),
        Err(error) => Err(Box::new(bind_error(port, &error))),
    }
}

impl Server {
    /// The address the server listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.listener
            .local_addr()
            .expect("a bound listener has an address")
    }

    /// Answers connections until the task is dropped.
    pub async fn run(self) {
        loop {
            let stream = match self.listener.accept().await {
                Ok((stream, _)) => stream,
                Err(_) => continue,
            };
            let project_dir = self.project_dir.clone();
            tokio::spawn(async move {
                let _ = handle_connection(stream, &project_dir).await;
            });
        }
    }
}

/// The parts of a request the server looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Request {
    method: String,
    /// The path without the query string.
    path: String,
    host: Option<String>,
}

/// A response before it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    /// Extra headers, such as `Allow`.
    headers: Vec<(&'static str, &'static str)>,
}

/// Reads one request, writes one response, and closes the connection.
async fn handle_connection(mut stream: TcpStream, project_dir: &Path) -> std::io::Result<()> {
    let head = match receive_head(&mut stream, HEAD_TIMEOUT).await? {
        Ok(head) => head,
        Err(refusal) => return write_response(&mut stream, &refusal, false).await,
    };
    let response = match parse_request(&head) {
        Some(request) => respond(&request, project_dir),
        None => text_response(400, "bad request"),
    };
    let is_head = head.starts_with("HEAD ");
    write_response(&mut stream, &response, is_head).await
}

/// The request head, or the response refusing it: 408 when it doesn't
/// arrive within `timeout`, 431 when it is too long.
async fn receive_head(
    stream: &mut TcpStream,
    timeout: Duration,
) -> std::io::Result<Result<String, Response>> {
    let read = tokio::time::timeout(timeout, read_head(stream)).await;
    match read {
        Err(_) => Ok(Err(text_response(408, "request head not received in time"))),
        Ok(result) => match result? {
            Some(head) => Ok(Ok(head)),
            None => Ok(Err(text_response(431, "request head too large"))),
        },
    }
}

/// Reads up to the blank line ending the request head. `None` if the head
/// is longer than [`MAX_HEAD_BYTES`].
async fn read_head(stream: &mut TcpStream) -> std::io::Result<Option<String>> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        if head.len() > MAX_HEAD_BYTES {
            return Ok(None);
        }
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    Ok(Some(String::from_utf8_lossy(&head).into_owned()))
}

/// The method, path and `Host` header of a request head.
fn parse_request(head: &str) -> Option<Request> {
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_string();
    let target = request_line.next()?;
    let path = target.split('?').next().unwrap_or(target).to_string();
    let mut host = None;
    for line in lines {
        let (name, value) = match line.split_once(':') {
            Some(header) => header,
            None => continue,
        };
        if name.trim().eq_ignore_ascii_case("host") {
            host = Some(value.trim().to_string());
        }
    }
    Some(Request { method, path, host })
}

/// Picks the response for a request.
fn respond(request: &Request, project_dir: &Path) -> Response {
    let host = match request.host.as_deref() {
        Some(host) => host,
        None => return text_response(400, "a Host header is required"),
    };
    if !is_local_host(host) {
        return text_response(421, "apiproof serve only answers requests for localhost");
    }
    if request.method != "GET" && request.method != "HEAD" {
        let mut response = text_response(405, "method not allowed");
        response.headers.push(("Allow", "GET, HEAD"));
        return response;
    }
    match request.path.as_str() {
        "/" => asset_response(assets::INDEX),
        "/site.json" => site_json_response(project_dir),
        "/revision" => text_response(200, &site_revision(project_dir)),
        path => match assets::find(path.trim_start_matches('/')) {
            Some(asset) => asset_response(asset),
            None => text_response(404, "not found"),
        },
    }
}

/// True for a `Host` naming the loopback interface. Pages on other sites
/// that rebind their DNS to 127.0.0.1 send their own host name, so they
/// are turned away.
fn is_local_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

/// The site data, or `{"errors": [...]}` when the project doesn't lint, so
/// the page can show what's wrong and keep polling.
fn site_json_response(project_dir: &Path) -> Response {
    let body = match build_site(project_dir) {
        Ok(site) => serde_json::to_value(&site.data).expect("site data serializes"),
        Err(errors) => json!({ "errors": errors }),
    };
    Response {
        status: 200,
        content_type: "application/json",
        body: to_canonical_string(&body).into_bytes(),
        headers: Vec::new(),
    }
}

fn asset_response(asset: Asset) -> Response {
    Response {
        status: 200,
        content_type: asset.content_type,
        body: asset.body.as_bytes().to_vec(),
        headers: Vec::new(),
    }
}

fn text_response(status: u16, text: &str) -> Response {
    Response {
        status,
        content_type: "text/plain; charset=utf-8",
        body: text.as_bytes().to_vec(),
        headers: Vec::new(),
    }
}

/// Writes the status line, headers and (except for HEAD) the body.
async fn write_response(
    stream: &mut TcpStream,
    response: &Response,
    is_head: bool,
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        response.status,
        reason_phrase(response.status),
        response.content_type,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !is_head {
        stream.write_all(&response.body).await?;
    }
    stream.shutdown().await
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        421 => "Misdirected Request",
        431 => "Request Header Fields Too Large",
        _ => "",
    }
}

fn bind_error(port: u16, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error(
        codes::SERVE_BIND_FAILED,
        format!("can't listen on 127.0.0.1:{port}: {error}"),
    )
    .expected("a free local port")
    .found_str(&port.to_string())
    .hint("pick another port with `--port 8781`, or `--port 0` for any free port")
    .spec(spec::VIEWER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_request_line_and_host() {
        let request = parse_request("GET /site.json?t=1 HTTP/1.1\r\nHost: 127.0.0.1:8780\r\n\r\n");
        assert_eq!(
            request,
            Some(Request {
                method: "GET".into(),
                path: "/site.json".into(),
                host: Some("127.0.0.1:8780".into()),
            })
        );
        assert_eq!(parse_request(""), None);
    }

    #[test]
    fn only_loopback_hosts_are_answered() {
        for host in ["127.0.0.1:8780", "localhost:1", "localhost", "[::1]:8780"] {
            assert!(is_local_host(host), "{host}");
        }
        for host in ["evil.example:8780", "127.0.0.1.evil.example", "[::1]x"] {
            assert!(!is_local_host(host), "{host}");
        }
        let no_host = parse_request("GET / HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(respond(&no_host, Path::new(".")).status, 400);
    }

    #[tokio::test]
    async fn a_silent_client_gets_408() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _client = TcpStream::connect(addr).await.unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        let received = receive_head(&mut stream, Duration::from_millis(20))
            .await
            .unwrap();
        assert_eq!(received.unwrap_err().status, 408);
    }
}
