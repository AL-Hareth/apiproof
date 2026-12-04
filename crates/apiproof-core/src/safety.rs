//! Which hosts a run may send to, and which requests need confirmation
//! (docs/SPEC.md §5).
//!
//! Hosts are compared without their port and case-insensitively. An IPv6
//! host may be written with or without brackets (`[::1]` or `::1`).

/// Hosts that count as local: requests to them never need confirmation.
const LOCAL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "::1"];

/// Methods that change data, so they need confirmation on non-local hosts.
const UNSAFE_METHODS: &[&str] = &["DELETE", "PUT", "PATCH"];

/// True if `host` matches one of `patterns`: an exact host, or `*.domain`,
/// which matches any subdomain of `domain` but not `domain` itself.
pub fn host_allowed(host: &str, patterns: &[String]) -> bool {
    let host = normalize(host);
    patterns
        .iter()
        .any(|pattern| pattern_matches(&normalize(pattern), &host))
}

fn pattern_matches(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(domain) => host.len() > domain.len() + 1 && host.ends_with(&format!(".{domain}")),
        None => pattern == host,
    }
}

/// `localhost`, `127.0.0.1` or `[::1]`.
pub fn is_local(host: &str) -> bool {
    LOCAL_HOSTS.contains(&normalize(host).as_str())
}

/// DELETE, PUT and PATCH to a non-local host need confirmation or `--yes`.
pub fn needs_confirmation(method: &str, host: &str) -> bool {
    UNSAFE_METHODS.contains(&method) && !is_local(host)
}

/// Lower-case, without IPv6 brackets or a trailing dot.
fn normalize(host: &str) -> String {
    let host = host.trim().to_ascii_lowercase();
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.strip_suffix(']').unwrap_or(inner).to_string(),
        None => host,
    };
    match host.strip_suffix('.') {
        Some(stripped) => stripped.to_string(),
        None => host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(host: &str, patterns: &[&str]) -> bool {
        let patterns: Vec<String> = patterns.iter().map(|p| p.to_string()).collect();
        host_allowed(host, &patterns)
    }

    #[test]
    fn exact_hosts() {
        assert!(allowed("localhost", &["localhost"]));
        assert!(allowed("LocalHost", &["localhost"]));
        assert!(!allowed("localhost.evil.com", &["localhost"]));
        assert!(!allowed("api.example.com", &[]));
    }

    #[test]
    fn wildcard_matches_subdomains_only() {
        let patterns = ["*.staging.example.com"];
        assert!(allowed("api.staging.example.com", &patterns));
        assert!(allowed("a.b.staging.example.com", &patterns));
        assert!(!allowed("staging.example.com", &patterns));
        assert!(!allowed("evilstaging.example.com", &patterns));
    }

    #[test]
    fn ipv6_with_or_without_brackets() {
        assert!(allowed("[::1]", &["[::1]"]));
        assert!(allowed("::1", &["[::1]"]));
        assert!(allowed("[::1]", &["::1"]));
    }

    #[test]
    fn local_hosts_and_confirmation() {
        assert!(is_local("127.0.0.1"));
        assert!(is_local("[::1]"));
        assert!(!is_local("10.0.0.1"));
        assert!(needs_confirmation("DELETE", "api.example.com"));
        assert!(needs_confirmation("PATCH", "api.example.com"));
        assert!(!needs_confirmation("DELETE", "localhost"));
        assert!(!needs_confirmation("POST", "api.example.com"));
    }
}
