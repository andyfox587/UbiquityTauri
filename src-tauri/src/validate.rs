/// Checks on values that come from outside the app before they are used.
///
/// The inform URL comes from the VivaSpot server and ends up inside a command run
/// on the access point over SSH, so it must be exactly the shape we expect. The
/// setup code is typed (or arrives in a vivaspot:// link) and is sent to the server.

// Same alphabet the servers use: no 0/O, 1/I/L.
const CODE_CHARS: &str = "23456789ABCDEFGHJKMNPQRSTUVWXYZ";

/// Tidy a setup code (trim, upper case, drop spaces, add VS- if left off) and check
/// its shape: VS- then 4 characters (the dashboard's codes) or 6 (the wizard's).
/// Returns the tidy code, or None if it can't be a setup code.
pub fn normalize_setup_code(raw: &str) -> Option<String> {
    let compact: String = raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let body = if let Some(rest) = compact.strip_prefix("VS-") {
        rest.to_string()
    } else if let Some(rest) = compact.strip_prefix("VS") {
        rest.to_string()
    } else {
        compact
    };
    let len = body.chars().count();
    if (len == 4 || len == 6) && body.chars().all(|c| CODE_CHARS.contains(c)) {
        Some(format!("VS-{}", body))
    } else {
        None
    }
}

/// Is this an inform URL we are willing to put in an SSH command?
/// Accepts only `http(s)://<host>[:<port>]/inform`, where the host is letters,
/// digits, dots and hyphens and the port is 1 to 65535.
pub fn is_valid_inform_url(url: &str) -> bool {
    let rest = if let Some(r) = url.strip_prefix("http://") {
        r
    } else if let Some(r) = url.strip_prefix("https://") {
        r
    } else {
        return false;
    };
    let authority = match rest.strip_suffix("/inform") {
        Some(a) => a,
        None => return false,
    };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.len() > 253
        || host.starts_with('-')
        || host.starts_with('.')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return false;
    }
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || !p.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        match p.parse::<u32>() {
            Ok(n) if (1..=65535).contains(&n) => {}
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_of_both_lengths_are_accepted() {
        assert_eq!(normalize_setup_code("VS-7K2M").as_deref(), Some("VS-7K2M"));
        assert_eq!(normalize_setup_code(" vs-7k2m9p ").as_deref(), Some("VS-7K2M9P"));
        assert_eq!(normalize_setup_code("7K2M").as_deref(), Some("VS-7K2M"));
        assert_eq!(normalize_setup_code("VS7K2M9P").as_deref(), Some("VS-7K2M9P"));
    }

    #[test]
    fn bad_codes_are_refused() {
        assert!(normalize_setup_code("").is_none());
        assert!(normalize_setup_code("VS-7K2").is_none());
        assert!(normalize_setup_code("VS-7K2M9").is_none());
        assert!(normalize_setup_code("VS-0OIL").is_none());
        assert!(normalize_setup_code("VS-7K2M&x=1").is_none());
    }

    #[test]
    fn normal_inform_urls_are_accepted() {
        assert!(is_valid_inform_url("http://unifi.vivaspot.com:8080/inform"));
        assert!(is_valid_inform_url("https://unifi.vivaspot.com/inform"));
        assert!(is_valid_inform_url("http://10.0.0.5:8080/inform"));
    }

    #[test]
    fn dangerous_inform_urls_are_refused() {
        assert!(!is_valid_inform_url("http://unifi.vivaspot.com:8080/inform; reboot"));
        assert!(!is_valid_inform_url("http://x$(reboot)/inform"));
        assert!(!is_valid_inform_url("http://x/inform [exec rm]"));
        assert!(!is_valid_inform_url("http://x\"/inform"));
        assert!(!is_valid_inform_url("ftp://unifi.vivaspot.com/inform"));
        assert!(!is_valid_inform_url("http://unifi.vivaspot.com:99999/inform"));
        assert!(!is_valid_inform_url("http://unifi.vivaspot.com:/inform"));
        assert!(!is_valid_inform_url("http:///inform"));
        assert!(!is_valid_inform_url("http://-oProxyCommand/inform"));
        assert!(!is_valid_inform_url("http://unifi.vivaspot.com/inform/extra"));
        assert!(!is_valid_inform_url("http://user@host/inform"));
    }
}
