//! Sending one request with reqwest on tokio.
//!
//! The runner hands over a [`Prepared`] request (variables already
//! resolved); this module sends it and returns a [`Response`], or a
//! [`NetworkError`] sorted into the `http.*` diagnostic codes. Redirects are
//! off unless asked for, TLS is verified unless `--insecure`, and every
//! request has a timeout.

use std::time::{Duration, Instant};

use crate::check::Response;
use crate::diagnostic::codes;

/// Most redirects followed with `--follow-redirects`.
const MAX_REDIRECTS: usize = 10;

/// Client settings for one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpOptions {
    pub timeout: Duration,
    pub follow_redirects: bool,
    pub insecure: bool,
}

/// A request ready to send: URL, method, enabled headers and body bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub method: String,
    pub url: reqwest::Url,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// Why a request couldn't be completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkError {
    /// One of the `http.*` codes.
    pub code: &'static str,
    pub message: String,
}

/// Why a [`Prepared`] request couldn't be turned into an HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    Method(String),
    HeaderName { index: usize, name: String },
    HeaderValue { index: usize, name: String },
}

/// A reqwest client configured for one run.
pub struct Client {
    inner: reqwest::Client,
    timeout: Duration,
}

impl Client {
    /// Builds the client. Fails only if the TLS backend can't start.
    pub fn new(options: &HttpOptions) -> Result<Client, NetworkError> {
        let redirects = if options.follow_redirects {
            reqwest::redirect::Policy::limited(MAX_REDIRECTS)
        } else {
            reqwest::redirect::Policy::none()
        };
        let built = reqwest::Client::builder()
            .redirect(redirects)
            .danger_accept_invalid_certs(options.insecure)
            .timeout(options.timeout)
            .build();
        match built {
            Ok(inner) => Ok(Client {
                inner,
                timeout: options.timeout,
            }),
            Err(error) => Err(classify(&error, options.timeout)),
        }
    }

    /// Checks that a request can be built, before anything is sent.
    pub fn validate(&self, prepared: &Prepared) -> Result<(), BuildError> {
        self.build(prepared).map(|_| ())
    }

    /// Sends a request and reads the whole body. The duration covers
    /// sending through the last body byte.
    pub async fn send(&self, prepared: &Prepared) -> Result<Response, NetworkError> {
        let request = match self.build(prepared) {
            Ok(request) => request,
            Err(error) => return Err(build_network_error(&error)),
        };
        let started = Instant::now();
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => return Err(classify(&error, self.timeout)),
        };
        let status = response.status().as_u16();
        let headers = response_headers(&response);
        let body = match response.bytes().await {
            Ok(body) => body.to_vec(),
            Err(error) => return Err(classify(&error, self.timeout)),
        };
        Ok(Response {
            status,
            headers,
            body,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }

    fn build(&self, prepared: &Prepared) -> Result<reqwest::RequestBuilder, BuildError> {
        let method = match reqwest::Method::from_bytes(prepared.method.as_bytes()) {
            Ok(method) => method,
            Err(_) => return Err(BuildError::Method(prepared.method.clone())),
        };
        let mut request = self.inner.request(method, prepared.url.clone());
        for (index, (name, value)) in prepared.headers.iter().enumerate() {
            let header_name = match reqwest::header::HeaderName::from_bytes(name.as_bytes()) {
                Ok(header_name) => header_name,
                Err(_) => return Err(header_name_error(index, name)),
            };
            let header_value = match reqwest::header::HeaderValue::from_str(value) {
                Ok(header_value) => header_value,
                Err(_) => return Err(header_value_error(index, name)),
            };
            request = request.header(header_name, header_value);
        }
        if let Some(body) = &prepared.body {
            request = request.body(body.clone());
        }
        Ok(request)
    }
}

fn header_name_error(index: usize, name: &str) -> BuildError {
    BuildError::HeaderName {
        index,
        name: name.to_string(),
    }
}

fn header_value_error(index: usize, name: &str) -> BuildError {
    BuildError::HeaderValue {
        index,
        name: name.to_string(),
    }
}

fn build_network_error(error: &BuildError) -> NetworkError {
    NetworkError {
        code: codes::HTTP_OTHER,
        message: format!("couldn't build the request: {error:?}"),
    }
}

/// Response headers in the order received, values as (lossy) text.
fn response_headers(response: &reqwest::Response) -> Vec<(String, String)> {
    response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

/// Sorts a reqwest error into `http.timeout`, `http.tls`, `http.connect` or
/// `http.other`, with the full error chain as the message.
fn classify(error: &reqwest::Error, timeout: Duration) -> NetworkError {
    let chain = error_chain(error);
    let code = if error.is_timeout() {
        codes::HTTP_TIMEOUT
    } else if mentions_tls(&chain) {
        codes::HTTP_TLS
    } else if error.is_connect() {
        codes::HTTP_CONNECT
    } else {
        codes::HTTP_OTHER
    };
    let message = if code == codes::HTTP_TIMEOUT {
        format!("no complete response within {} s", timeout.as_secs_f64())
    } else {
        chain
    };
    NetworkError { code, message }
}

/// The error and all its sources, joined with `: `.
fn error_chain(error: &reqwest::Error) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !parts.contains(&text) {
            parts.push(text);
        }
        source = cause.source();
    }
    parts.join(": ")
}

fn mentions_tls(chain: &str) -> bool {
    let lower = chain.to_ascii_lowercase();
    ["certificate", "tls", "handshake", "invalidcert"]
        .iter()
        .any(|word| lower.contains(word))
}

/// `application/x-www-form-urlencoded` encoding of one key or value:
/// letters, digits and `*-._` stay, space becomes `+`, the rest is `%XX`.
pub fn form_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encoding() {
        assert_eq!(form_encode("ada lovelace"), "ada+lovelace");
        assert_eq!(form_encode("a&b=c/é"), "a%26b%3Dc%2F%C3%A9");
        assert_eq!(form_encode("A-z_0.9*"), "A-z_0.9*");
    }
}
