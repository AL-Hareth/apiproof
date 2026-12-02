//! Exercises every fixture-server route over a raw TCP connection.

use std::net::SocketAddr;

use apiproof_fixture_server::{PASSWORD, TOKEN, USERNAME, spawn};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("JSON body")
    }
}

async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Reply {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).await.expect("write");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read");
    let text = String::from_utf8(raw).expect("utf-8 response");
    let (head, body) = text.split_once("\r\n\r\n").expect("response head");
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .map(|l| {
            let (k, v) = l.split_once(':').unwrap();
            (k.trim().to_string(), v.trim().to_string())
        })
        .collect();
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

fn bearer() -> String {
    format!("Bearer {TOKEN}")
}

#[tokio::test]
async fn health() {
    let s = spawn().await.unwrap();
    let r = send(s.addr(), "GET", "/health", &[], "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("application/json"));
    assert_eq!(r.json(), json!({ "status": "ok" }));
    assert!(r.body.ends_with("}\n"));
}

#[tokio::test]
async fn login_json_and_urlencoded() {
    let s = spawn().await.unwrap();
    let body = json!({ "username": USERNAME, "password": PASSWORD }).to_string();
    let r = send(s.addr(), "POST", "/auth/login", &[JSON], &body).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["token"], TOKEN);

    let form = format!("username={USERNAME}&password={PASSWORD}");
    let r = send(
        s.addr(),
        "POST",
        "/auth/login",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        &form,
    )
    .await;
    assert_eq!(r.status, 200);

    let bad = json!({ "username": USERNAME, "password": "nope" }).to_string();
    let r = send(s.addr(), "POST", "/auth/login", &[JSON], &bad).await;
    assert_eq!(r.status, 401);
    assert_eq!(r.json()["error"], "invalid_credentials");
}

#[tokio::test]
async fn me_requires_bearer() {
    let s = spawn().await.unwrap();
    let r = send(s.addr(), "GET", "/me", &[], "").await;
    assert_eq!(r.status, 401);
    assert_eq!(r.header("www-authenticate"), Some("Bearer"));

    let auth = bearer();
    let r = send(s.addr(), "GET", "/me", &[("Authorization", &auth)], "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["username"], USERNAME);
}

#[tokio::test]
async fn user_lifecycle() {
    let s = spawn().await.unwrap();
    let auth = bearer();
    let authed = [JSON, ("Authorization", auth.as_str())];

    let new_user = json!({ "name": "Ada", "email": "ada@example.com" }).to_string();
    let r = send(s.addr(), "POST", "/users", &[JSON], &new_user).await;
    assert_eq!(r.status, 401, "create needs auth");

    let r = send(s.addr(), "POST", "/users", &authed, &new_user).await;
    assert_eq!(r.status, 201);
    let user = r.json();
    let id = user["id"].as_str().unwrap().to_string();
    assert_eq!(r.header("location"), Some(format!("/users/{id}").as_str()));
    assert_eq!(user["email"], "ada@example.com");
    assert_eq!(user["role"], "member");
    assert!(user["created_at"].is_u64());

    let r = send(s.addr(), "GET", &format!("/users/{id}"), &[], "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["name"], "Ada");

    let r = send(s.addr(), "GET", "/users?limit=1", &[], "").await;
    assert_eq!(r.json()["total"], 1);
    assert_eq!(r.json()["items"].as_array().unwrap().len(), 1);

    let patch = json!({ "name": "Ada L." }).to_string();
    let r = send(s.addr(), "PATCH", &format!("/users/{id}"), &authed, &patch).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["name"], "Ada L.");
    assert_eq!(r.json()["email"], "ada@example.com");

    let r = send(s.addr(), "DELETE", &format!("/users/{id}"), &authed, "").await;
    assert_eq!(r.status, 204);
    assert!(r.body.is_empty());
    assert_eq!(r.header("content-length"), Some("0"));

    let r = send(s.addr(), "GET", &format!("/users/{id}"), &[], "").await;
    assert_eq!(r.status, 404);
    let r = send(s.addr(), "DELETE", &format!("/users/{id}"), &authed, "").await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn create_user_validation() {
    let s = spawn().await.unwrap();
    let auth = bearer();
    let authed = [JSON, ("Authorization", auth.as_str())];
    let r = send(
        s.addr(),
        "POST",
        "/users",
        &authed,
        r#"{"name":"","email":"nope"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    let body = r.json();
    assert_eq!(body["error"], "validation");
    assert!(body["fields"]["name"].is_string());
    assert!(body["fields"]["email"].is_string());

    let r = send(s.addr(), "POST", "/users", &authed, "not json").await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn servers_have_separate_state() {
    let a = spawn().await.unwrap();
    let b = spawn().await.unwrap();
    let auth = bearer();
    let authed = [JSON, ("Authorization", auth.as_str())];
    let body = json!({ "name": "Ada", "email": "ada@example.com" }).to_string();
    send(a.addr(), "POST", "/users", &authed, &body).await;
    let r = send(b.addr(), "GET", "/users", &[], "").await;
    assert_eq!(r.json()["total"], 0);
}

#[tokio::test]
async fn echo_reflects_request() {
    let s = spawn().await.unwrap();
    let r = send(
        s.addr(),
        "PUT",
        "/echo?q=a+b&n=1",
        &[JSON, ("X-Trace", "abc")],
        r#"{"k":[1,2]}"#,
    )
    .await;
    assert_eq!(r.status, 200);
    let body = r.json();
    assert_eq!(body["method"], "PUT");
    assert_eq!(body["path"], "/echo");
    assert_eq!(body["query"], json!({ "n": "1", "q": "a b" }));
    assert_eq!(body["headers"]["x-trace"], "abc");
    assert_eq!(body["body"], r#"{"k":[1,2]}"#);
    assert_eq!(body["json"], json!({ "k": [1, 2] }));
}

#[tokio::test]
async fn slow_redirect_and_errors() {
    let s = spawn().await.unwrap();
    let start = std::time::Instant::now();
    let r = send(s.addr(), "GET", "/slow?ms=50", &[], "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["slept_ms"], 50);
    assert!(start.elapsed().as_millis() >= 50);

    let r = send(s.addr(), "GET", "/redirect", &[], "").await;
    assert_eq!(r.status, 302);
    assert_eq!(r.header("location"), Some("/health"));

    assert_eq!(send(s.addr(), "GET", "/nope", &[], "").await.status, 404);
    assert_eq!(send(s.addr(), "POST", "/health", &[], "").await.status, 405);
    let r = send(
        s.addr(),
        "POST",
        "/echo",
        &[("Transfer-Encoding", "chunked")],
        "",
    )
    .await;
    assert_eq!(r.status, 411);
}

#[tokio::test]
async fn base_url_uses_loopback() {
    let s = spawn().await.unwrap();
    assert!(s.base_url().starts_with("http://127.0.0.1:"));
}
