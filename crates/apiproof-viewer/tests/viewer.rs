//! `apiproof serve` and `apiproof build` against fixture projects
//! (docs/SPEC.md §15). Requests are written by hand on a TcpStream, so
//! there's no HTTP client and no network beyond 127.0.0.1.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use apiproof_core::site::build_site;
use apiproof_viewer::{bind, build_static};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "viewer-{label}-{}",
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A copy of the basic fixture, so tests can change its files.
fn copy_basic() -> PathBuf {
    let dir = temp_dir("project");
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    for file in [
        "apiproof.json",
        "collection.json",
        "inventory.json",
        "environments/local.json",
        "environments/local.secrets.json",
    ] {
        std::fs::copy(fixture("basic").join(file), dir.join(file)).unwrap();
    }
    dir
}

/// A parsed response: status, headers (names lower-cased) and body.
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// Sends one request and reads the reply until the server closes.
async fn request(addr: SocketAddr, method: &str, path: &str, host: &str) -> Reply {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    parse_reply(&String::from_utf8(raw).unwrap())
}

async fn get(addr: SocketAddr, path: &str) -> Reply {
    request(addr, "GET", path, &addr.to_string()).await
}

fn parse_reply(text: &str) -> Reply {
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').unwrap();
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

/// Starts a server for `project` on a free port.
async fn start(project: &Path) -> SocketAddr {
    let server = bind(project, 0).await.unwrap();
    let addr = server.local_addr();
    tokio::spawn(server.run());
    addr
}

#[tokio::test]
async fn serves_the_page_assets_and_site_data() {
    let addr = start(&fixture("basic")).await;

    let page = get(addr, "/").await;
    assert_eq!(page.status, 200);
    assert_eq!(
        page.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert!(page.body.contains("<!--site-data-->"));

    for (path, content_type) in [
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/app.css", "text/css; charset=utf-8"),
        ("/index.html", "text/html; charset=utf-8"),
    ] {
        let reply = get(addr, path).await;
        assert_eq!(reply.status, 200, "{path}");
        assert_eq!(reply.header("content-type"), Some(content_type), "{path}");
    }

    let site = get(addr, "/site.json?t=1").await;
    assert_eq!(site.status, 200);
    let data: Value = serde_json::from_str(&site.body).unwrap();
    assert_eq!(data["project"], "Fixture: basic");
    assert_eq!(data["items"].as_array().unwrap().len(), 5);
    assert!(!site.body.contains("correct-horse"));
}

#[tokio::test]
async fn unknown_paths_methods_and_hosts_are_refused() {
    let addr = start(&fixture("basic")).await;
    assert_eq!(get(addr, "/nope").await.status, 404);
    assert_eq!(get(addr, "/../collection.json").await.status, 404);

    let post = request(addr, "POST", "/", &addr.to_string()).await;
    assert_eq!(post.status, 405);
    assert_eq!(post.header("allow"), Some("GET, HEAD"));

    let rebound = request(addr, "GET", "/site.json", "evil.example:8780").await;
    assert_eq!(rebound.status, 421);
    assert!(!rebound.body.contains("Fixture"));

    let head = request(addr, "HEAD", "/app.js", &addr.to_string()).await;
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    assert_ne!(head.header("content-length"), Some("0"));
}

#[tokio::test]
async fn revision_changes_when_the_collection_changes() {
    let project = copy_basic();
    let addr = start(&project).await;
    let before = get(addr, "/revision").await.body;
    assert_eq!(before, get(addr, "/revision").await.body);

    // Some file systems keep modification times to the second; the size
    // changes too, so the revision changes either way.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let path = project.join("collection.json");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("\"Health\"", "\"Health check\"")).unwrap();
    let after = get(addr, "/revision").await.body;
    assert_ne!(before, after);

    let site: Value = serde_json::from_str(&get(addr, "/site.json").await.body).unwrap();
    assert_eq!(site["items"][0]["name"], "Health check");
}

#[tokio::test]
async fn site_json_reports_lint_errors() {
    let project = copy_basic();
    let addr = start(&project).await;
    std::fs::write(project.join("collection.json"), "{ not json").unwrap();
    let reply = get(addr, "/site.json").await;
    assert_eq!(reply.status, 200);
    let body: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(body["errors"][0]["code"], "json.syntax");
}

#[tokio::test]
async fn a_taken_port_is_a_diagnostic() {
    let first = bind(&fixture("basic"), 0).await.unwrap();
    let port = first.local_addr().port();
    let error = bind(&fixture("basic"), port).await.err().unwrap();
    assert_eq!(error.code, "serve.bind_failed");
    assert!(error.hint.unwrap().contains("--port"));
}

#[test]
fn static_build_inlines_the_data_and_is_deterministic() {
    let site = build_site(&copy_basic()).unwrap();
    let out = temp_dir("site");
    let report = build_static(&site.data, &out).unwrap();
    assert_eq!(
        report.files,
        ["index.html", "app.js", "app.css", ".nojekyll"]
    );

    let index = std::fs::read_to_string(out.join("index.html")).unwrap();
    let start_tag = "<script type=\"application/json\" id=\"site-data\">";
    let data_start = index.find(start_tag).unwrap() + start_tag.len();
    let data_end = data_start + index[data_start..].find("</script>").unwrap();
    let inlined = &index[data_start..data_end];
    assert!(!inlined.contains('<'));
    let data: Value = serde_json::from_str(inlined).unwrap();
    assert_eq!(data["project"], "Fixture: basic");
    assert!(!index.contains("<!--site-data-->"));
    assert!(!index.contains("correct-horse"));

    let first: Vec<Vec<u8>> = report
        .files
        .iter()
        .map(|file| std::fs::read(out.join(file)).unwrap())
        .collect();
    build_static(&site.data, &out).unwrap();
    for (file, before) in report.files.iter().zip(&first) {
        assert_eq!(
            &std::fs::read(out.join(file)).unwrap(),
            before,
            "{file} changed"
        );
    }
}

#[test]
fn static_build_refuses_to_overwrite_other_files() {
    let site = build_site(&copy_basic()).unwrap();
    let out = temp_dir("occupied");
    std::fs::write(out.join("index.html"), "<p>my own page</p>").unwrap();
    std::fs::write(out.join("app.css"), "body {}").unwrap();

    let errors = build_static(&site.data, &out).unwrap_err();
    let files: Vec<&str> = errors.iter().map(|error| error.file.as_str()).collect();
    assert_eq!(errors.len(), 2, "{errors:#?}");
    assert!(
        errors
            .iter()
            .all(|error| error.code == "build.would_overwrite")
    );
    assert!(files[0].ends_with("index.html") && files[1].ends_with("app.css"));
    let index = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert_eq!(index, "<p>my own page</p>");
    assert!(!out.join("app.js").exists());

    // An earlier build's output is rebuilt in place.
    let rebuilt = temp_dir("rebuilt");
    build_static(&site.data, &rebuilt).unwrap();
    build_static(&site.data, &rebuilt).unwrap();
}
