//! Adds a scheme to a URL typed without one (runner.go, withScheme): http for
//! localhost, 127.0.0.1, ::1 and *.local hosts, https for every other host.

pub fn with_scheme(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains("://") {
        return raw.to_string();
    }
    let mut host = raw;
    if let Some(i) = host.find(['/', '?', '#']) {
        host = &host[..i];
    }
    if let Some(i) = host.rfind('@') {
        host = &host[i + 1..];
    }
    if let Some(h) = split_host_port(host) {
        host = h;
    }
    let host: String = host
        .trim_matches(|c| c == '[' || c == ']')
        .chars()
        .flat_map(char::to_lowercase)
        .collect();
    let local =
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") || host.ends_with(".local");
    if local {
        format!("http://{raw}")
    } else {
        format!("https://{raw}")
    }
}

/// net.SplitHostPort's host, or None where Go reports an error. Only the host is needed here.
fn split_host_port(hp: &str) -> Option<&str> {
    let i = hp.rfind(':')?;
    let (host, j, k) = if hp.starts_with('[') {
        let end = hp.find(']')?;
        if end + 1 != i {
            return None;
        }
        (&hp[1..end], 1, end + 1)
    } else {
        let host = &hp[..i];
        if host.contains(':') {
            return None;
        }
        (host, 0, 0)
    };
    if hp[j..].contains('[') || hp[k..].contains(']') {
        return None;
    }
    Some(host)
}
