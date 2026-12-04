//! A tiny HTTP/1.1 test API for apiproof's integration tests.
//!
//! Hand-written on `tokio::net::TcpListener` so tests never touch the network
//! and the dependency tree stays small. One request per connection
//! (`Connection: close`), `Content-Length` bodies only.
//!
//! Routes (all JSON unless noted):
//!
//! | Route | Behavior |
//! | --- | --- |
//! | `GET /health` | `200 {"status":"ok"}` |
//! | `POST /auth/login` | JSON or urlencoded `username`/`password`; `200 {"token","token_type"}` or `401` |
//! | `GET /me` | Needs `Authorization: Bearer <token>`; `200` or `401` |
//! | `GET /users` | `200 {"items":[...],"total":n}`; optional `?limit=n` |
//! | `POST /users` | Needs auth. `201` + `Location`, or `400` validation error |
//! | `GET /users/{id}` | `200` or `404` |
//! | `PATCH /users/{id}` | Needs auth. Merges `name`/`email`; `200`, `400` or `404` |
//! | `DELETE /users/{id}` | Needs auth. `204` (empty body) or `404` |
//! | `GET /slow?ms=n` | Sleeps `n` ms (capped at 10 s), then `200 {"slept_ms":n}` |
//! | `GET /redirect` | `302` to `/health` |
//! | `ANY /echo` | `200` with the method, path, query, headers and body reflected back |
//!
//! Every [`spawn`]ed server has its own in-memory state.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// Username accepted by `POST /auth/login`.
pub const USERNAME: &str = "ada";
/// Password accepted by `POST /auth/login`. Matches the fixture secrets files.
pub const PASSWORD: &str = "correct-horse";
/// Bearer token returned by a successful login.
pub const TOKEN: &str = "fixture-token-5f2b9c";

const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const MAX_SLEEP_MS: u64 = 10_000;

/// A running fixture server. Stops accepting connections when dropped.
pub struct FixtureServer {
    addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
}

impl FixtureServer {
    /// The address the server listens on (always `127.0.0.1`).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://127.0.0.1:<port>`, handy as a `base_url` variable.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

/// Held while a port is being bound by [`spawn`], and for the whole life of
/// a [`RefusedPort`], so a server in a parallel test can't be given the
/// port a `RefusedPort` freed.
static PORT_LOCK: Mutex<()> = Mutex::new(());

/// Takes [`PORT_LOCK`]. A test that panicked while holding it doesn't
/// matter here, so a poisoned lock is used as is.
fn lock_ports() -> MutexGuard<'static, ()> {
    PORT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A `127.0.0.1` port with nothing on it, so connecting fails with
/// "connection refused" on every OS. While this value lives, [`spawn`]
/// waits, so no fixture server in this test process can take the port.
/// Don't call [`spawn`] while holding one: it would wait forever.
pub struct RefusedPort {
    addr: SocketAddr,
    // Held only to keep spawn() from binding until this is dropped.
    _guard: MutexGuard<'static, ()>,
}

impl RefusedPort {
    /// `http://127.0.0.1:<port>`, for a `base_url` that nothing answers.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

/// Finds a free port and closes it again; see [`RefusedPort`]. The port is
/// really closed rather than bound without listening: macOS silently drops
/// connections to a bound socket that isn't listening, instead of refusing
/// them. Needs no tokio runtime.
pub fn refused_port() -> std::io::Result<RefusedPort> {
    let guard = lock_ports();
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    drop(listener);
    Ok(RefusedPort {
        addr,
        _guard: guard,
    })
}

/// Starts a server on an ephemeral port of `127.0.0.1`, inside the current
/// tokio runtime. Waits while a [`RefusedPort`] is alive.
pub async fn spawn() -> std::io::Result<FixtureServer> {
    let (listener, addr) = {
        let _guard = lock_ports();
        let listener = bind_ephemeral()?;
        let addr = listener.local_addr()?;
        (listener, addr)
    };
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        tokio::select! {
            _ = serve(listener) => {}
            _ = rx => {}
        }
    });
    Ok(FixtureServer {
        addr,
        shutdown: Some(tx),
    })
}

/// Binds `127.0.0.1:0` synchronously, so the port lock is never held across
/// an `.await`.
fn bind_ephemeral() -> std::io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// Serves connections from `listener` until the task is dropped.
pub async fn serve(listener: TcpListener) {
    let state = Arc::new(Mutex::new(State::default()));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = handle_connection(stream, state).await;
        });
    }
}

#[derive(Default)]
struct State {
    next_id: u64,
    users: Vec<Value>,
}

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    /// Header names lower-cased, in arrival order.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn authorized(&self) -> bool {
        self.header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| t == TOKEN)
    }

    /// The body as a JSON object: parsed JSON, or urlencoded fields as strings.
    fn fields(&self) -> Option<Map<String, Value>> {
        let ctype = self.header("content-type").unwrap_or("");
        if ctype.starts_with("application/x-www-form-urlencoded") {
            let text = std::str::from_utf8(&self.body).ok()?;
            Some(
                parse_pairs(text)
                    .into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect(),
            )
        } else {
            match serde_json::from_slice(&self.body).ok()? {
                Value::Object(map) => Some(map),
                _ => None,
            }
        }
    }
}

struct Response {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Option<Value>,
}

impl Response {
    fn json(status: u16, body: Value) -> Self {
        Response {
            status,
            headers: Vec::new(),
            body: Some(body),
        }
    }

    fn error(status: u16, code: &str) -> Self {
        Response::json(status, json!({ "error": code }))
    }

    fn with_header(mut self, name: &'static str, value: String) -> Self {
        self.headers.push((name, value));
        self
    }
}

async fn handle_connection(mut stream: TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let response = match read_request(&mut stream).await {
        Ok(Some(req)) => route(req, &state).await,
        Ok(None) => return Ok(()),
        Err(status) => Response::error(status, "bad_request"),
    };
    write_response(&mut stream, response).await?;
    stream.shutdown().await
}

/// Reads one request. `Ok(None)` means the peer closed without sending one;
/// `Err(status)` means a malformed request.
async fn read_request(stream: &mut TcpStream) -> Result<Option<Request>, u16> {
    let mut buf = Vec::with_capacity(1024);
    let head_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HEAD {
            return Err(431);
        }
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.map_err(|_| 400u16)?;
        if n == 0 {
            return if buf.is_empty() { Ok(None) } else { Err(400) };
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| 400u16)?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().ok_or(400u16)?.split(' ');
    let method = request_line.next().ok_or(400u16)?.to_string();
    let target = request_line.next().ok_or(400u16)?;
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), parse_pairs(q)),
        None => (target.to_string(), Vec::new()),
    };

    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }

    let mut req = Request {
        method,
        path,
        query,
        headers,
        body: Vec::new(),
    };
    if req.header("transfer-encoding").is_some() {
        return Err(411);
    }
    let len: usize = match req.header("content-length") {
        Some(v) => v.parse().map_err(|_| 400u16)?,
        None => 0,
    };
    if len > MAX_BODY {
        return Err(413);
    }

    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.map_err(|_| 400u16)?;
        if n == 0 {
            return Err(400);
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    req.body = body;
    Ok(Some(req))
}

async fn write_response(stream: &mut TcpStream, resp: Response) -> std::io::Result<()> {
    let body = match &resp.body {
        Some(v) => {
            let mut s = serde_json::to_string_pretty(v).expect("JSON values serialize");
            s.push('\n');
            s.into_bytes()
        }
        None => Vec::new(),
    };
    let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status, reason(resp.status));
    if resp.body.is_some() {
        head.push_str("Content-Type: application/json\r\n");
    }
    head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    head.push_str("Connection: close\r\n");
    for (name, value) in &resp.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.flush().await
}

async fn route(req: Request, state: &Mutex<State>) -> Response {
    let segments: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    match (req.method.as_str(), segments.as_slice()) {
        ("GET", ["health"]) => Response::json(200, json!({ "status": "ok" })),
        ("POST", ["auth", "login"]) => login(&req),
        ("GET", ["me"]) => {
            if req.authorized() {
                Response::json(200, json!({ "username": USERNAME }))
            } else {
                unauthorized()
            }
        }
        ("GET", ["users"]) => list_users(&req, state),
        ("POST", ["users"]) => create_user(&req, state),
        ("GET", ["users", id]) => get_user(id, state),
        ("PATCH", ["users", id]) => update_user(&req, id, state),
        ("DELETE", ["users", id]) => delete_user(&req, id, state),
        ("GET", ["slow"]) => {
            let ms = req
                .query_param("ms")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                .min(MAX_SLEEP_MS);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Response::json(200, json!({ "slept_ms": ms }))
        }
        ("GET", ["redirect"]) => Response {
            status: 302,
            headers: vec![("Location", "/health".to_string())],
            body: None,
        },
        (_, ["echo"]) => echo(&req),
        (_, ["health" | "me" | "slow" | "redirect"])
        | (_, ["auth", "login"])
        | (_, ["users"])
        | (_, ["users", _]) => Response::error(405, "method_not_allowed"),
        _ => Response::error(404, "not_found"),
    }
}

fn unauthorized() -> Response {
    Response::error(401, "unauthorized").with_header("WWW-Authenticate", "Bearer".to_string())
}

fn login(req: &Request) -> Response {
    let fields = req.fields().unwrap_or_default();
    let ok = fields.get("username").and_then(Value::as_str) == Some(USERNAME)
        && fields.get("password").and_then(Value::as_str) == Some(PASSWORD);
    if ok {
        Response::json(200, json!({ "token": TOKEN, "token_type": "Bearer" }))
    } else {
        Response::error(401, "invalid_credentials")
    }
}

fn list_users(req: &Request, state: &Mutex<State>) -> Response {
    let state = state.lock().expect("state lock");
    let limit = req
        .query_param("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX);
    let items: Vec<Value> = state.users.iter().take(limit).cloned().collect();
    Response::json(200, json!({ "items": items, "total": state.users.len() }))
}

/// Checks `name` and `email` in `fields`. With `partial`, missing fields are
/// allowed (PATCH). Returns the per-field errors, if any.
fn validate(fields: &Map<String, Value>, partial: bool) -> Option<Value> {
    let mut errors = Map::new();
    match fields.get("name") {
        None if partial => {}
        Some(Value::String(s)) if !s.trim().is_empty() => {}
        _ => {
            errors.insert("name".into(), json!("must be a non-empty string"));
        }
    }
    match fields.get("email") {
        None if partial => {}
        Some(Value::String(s)) if s.contains('@') => {}
        _ => {
            errors.insert("email".into(), json!("must be an email address"));
        }
    }
    (!errors.is_empty()).then(|| json!({ "error": "validation", "fields": errors }))
}

fn create_user(req: &Request, state: &Mutex<State>) -> Response {
    if !req.authorized() {
        return unauthorized();
    }
    let Some(fields) = req.fields() else {
        return Response::json(
            400,
            json!({ "error": "validation", "fields": { "body": "must be a JSON object" } }),
        );
    };
    if let Some(err) = validate(&fields, false) {
        return Response::json(400, err);
    }
    let mut state = state.lock().expect("state lock");
    state.next_id += 1;
    let id = format!("usr_{}", state.next_id);
    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let user = json!({
        "id": id,
        "name": fields["name"],
        "email": fields["email"],
        "role": "member",
        "tags": ["new"],
        "created_at": created_at,
    });
    state.users.push(user.clone());
    Response::json(201, user).with_header("Location", format!("/users/{id}"))
}

fn get_user(id: &str, state: &Mutex<State>) -> Response {
    let state = state.lock().expect("state lock");
    match state.users.iter().find(|u| u["id"] == id) {
        Some(user) => Response::json(200, user.clone()),
        None => Response::error(404, "not_found"),
    }
}

fn update_user(req: &Request, id: &str, state: &Mutex<State>) -> Response {
    if !req.authorized() {
        return unauthorized();
    }
    let Some(fields) = req.fields() else {
        return Response::json(
            400,
            json!({ "error": "validation", "fields": { "body": "must be a JSON object" } }),
        );
    };
    if let Some(err) = validate(&fields, true) {
        return Response::json(400, err);
    }
    let mut state = state.lock().expect("state lock");
    let Some(user) = state.users.iter_mut().find(|u| u["id"] == id) else {
        return Response::error(404, "not_found");
    };
    for key in ["name", "email"] {
        if let Some(v) = fields.get(key) {
            user[key] = v.clone();
        }
    }
    Response::json(200, user.clone())
}

fn delete_user(req: &Request, id: &str, state: &Mutex<State>) -> Response {
    if !req.authorized() {
        return unauthorized();
    }
    let mut state = state.lock().expect("state lock");
    let before = state.users.len();
    state.users.retain(|u| u["id"] != id);
    if state.users.len() == before {
        return Response::error(404, "not_found");
    }
    Response {
        status: 204,
        headers: Vec::new(),
        body: None,
    }
}

fn echo(req: &Request) -> Response {
    let query: BTreeMap<&str, &str> = req
        .query
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut headers = Map::new();
    for (k, v) in &req.headers {
        headers.insert(k.clone(), Value::String(v.clone()));
    }
    let text = String::from_utf8_lossy(&req.body).into_owned();
    let mut body = json!({
        "method": req.method,
        "path": req.path,
        "query": query,
        "headers": headers,
        "body": text,
    });
    if let Some(fields) = req.fields() {
        body["json"] = Value::Object(fields);
    }
    Response::json(200, body)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Parses `a=1&b=two+words` with percent-decoding.
fn parse_pairs(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_and_plus() {
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%41"), "A");
    }

    #[test]
    fn parses_pairs() {
        assert_eq!(
            parse_pairs("a=1&b=two+words&flag"),
            vec![
                ("a".into(), "1".into()),
                ("b".into(), "two words".into()),
                ("flag".into(), String::new()),
            ]
        );
    }
}
