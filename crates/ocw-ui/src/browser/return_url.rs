//! `return=` of the browser apps' deep links (spec 14 Phase 4 4Q, 9.2.1
//! P6): the address the page goes back to (the account page), accepted
//! only on this page's own origin or the accounts server's – shared by the
//! browser app (`ocw-web`) and the workshop app (`ocw-workshop`).

/// `scheme://host[:port]` of an `https://` URL (or `http://` on the
/// loopback address, development), lower-case, default ports left out;
/// `None` for anything else (another scheme, user info, white space,
/// backslashes, no host).
pub fn origin_of(url: &str) -> Option<String> {
    // A link of an older app names the old port 44433 of our hosts.
    let url = &ocw_worldstore::catalogue::drop_legacy_port(url);
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next()?),
        None => authority.split(':').next().unwrap_or_default().to_owned(),
    };
    let port = authority[host.len()..].strip_prefix(':');
    if port.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let default = match scheme.as_str() {
        "https" => "443",
        "http" if matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") => "80",
        _ => return None,
    };
    Some(match port {
        Some(p) if p != default => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// `return=` as the page may use it: an address on this page's own
/// origin or on the accounts server's (`issuer`); anything else is
/// refused (an open redirect otherwise).
pub fn resolve_return(
    raw: &str,
    page_origin: &str,
    issuer: Option<&str>,
) -> Result<String, String> {
    let raw = raw.trim();
    let Some(origin) = origin_of(raw) else {
        return Err(format!("return={raw}: refused – not an https:// address"));
    };
    let allowed: Vec<String> = std::iter::once(page_origin)
        .chain(issuer)
        .filter_map(origin_of)
        .collect();
    if allowed.contains(&origin) {
        Ok(raw.to_owned())
    } else {
        Err(format!(
            "return={raw}: refused – only this page's site or the account server's ({})",
            allowed.join(", ")
        ))
    }
}

/// Percent-decodes a query value (`+` is left alone); invalid escapes stay
/// as they are.
pub fn percent_decode(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(Ok(h)) = v.get(i + 1..i + 3).map(|x| u8::from_str_radix(x, 16))
        {
            out.push(h);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "https://ocw.newk.it/id";
    const PAGE: &str = "https://newkit.github.io";

    #[test]
    fn origins() {
        assert_eq!(
            origin_of("https://ocw.newk.it/id/account").as_deref(),
            Some("https://ocw.newk.it")
        );
        assert_eq!(
            origin_of("HTTPS://Ocw.Newk.It:443/x").as_deref(),
            Some("https://ocw.newk.it")
        );
        assert_eq!(
            origin_of("http://127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(origin_of("http://[::1]/a").as_deref(), Some("http://[::1]"));
        for bad in [
            "http://evil.example/",
            "javascript:alert(1)",
            "//ocw.newk.it/id/account",
            "/id/account",
            "https://ocw.newk.it@evil.example/",
            "https://user@ocw.newk.it/",
            "https:///path",
            "https://ocw.newk.it:x/",
            "https://ocw.newk.it\\@evil.example/",
            "https://ocw.newk.it /",
            "data:text/html,hi",
        ] {
            assert_eq!(origin_of(bad), None, "{bad}");
        }
    }

    /// `return=` only to this page's site or the account server's.
    #[test]
    fn return_only_to_our_sites() {
        let acc = "https://ocw.newk.it/id/account";
        assert_eq!(resolve_return(acc, PAGE, Some(ISSUER)).as_deref(), Ok(acc));
        assert!(resolve_return("https://newkit.github.io/OCW/?x=1", PAGE, Some(ISSUER)).is_ok());
        // The account server's host on another port is another origin;
        // the old port 44433 of an older link is the same one.
        assert!(resolve_return("https://ocw.newk.it:8443/id/account", PAGE, Some(ISSUER)).is_err());
        assert!(resolve_return("https://ocw.newk.it:44433/id/account", PAGE, Some(ISSUER)).is_ok());
        for bad in [
            "https://evil.example/id/account",
            "https://ocw.newk.it.evil.example/",
            "https://ocw.newk.it@evil.example/",
            "javascript:alert(1)",
            "//evil.example/",
            "http://ocw.newk.it/id/account",
        ] {
            let e = resolve_return(bad, PAGE, Some(ISSUER)).unwrap_err();
            assert!(e.contains("refused"), "{bad}: {e}");
        }
        // Without an accounts server only the page's own site.
        assert!(resolve_return(acc, PAGE, None).is_err());
        // Development: the loopback page and backend.
        assert!(
            resolve_return(
                "http://127.0.0.1:9000/account",
                "http://127.0.0.1:8000",
                Some("http://127.0.0.1:9000")
            )
            .is_ok()
        );
    }

    #[test]
    fn decoding() {
        assert_eq!(
            percent_decode("https%3A%2F%2Focw.newk.it%2Fid%2Faccount%3Fa%3D1%26b%3D2"),
            "https://ocw.newk.it/id/account?a=1&b=2"
        );
        assert_eq!(percent_decode("a%zzb%2"), "a%zzb%2");
    }
}
