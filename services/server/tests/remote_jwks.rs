//! `--auth-issuer` with `--auth-jwks-url` (spec 9.2 H3): the game server
//! checks the tokens of the public issuer with keys it reads from another
//! address – on the deploy server its own accounts service on the loopback
//! interface, because the public name points elsewhere there. A tiny JWKS
//! server on 127.0.0.1 stands in for it; the public issuer is never
//! contacted (no network beyond the loopback).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ocw_auth::jwt::{AccessClaims, Jwk, Jwks, TYP_ACCESS, key_id, sign};
use ocw_server::remote_auth::KeySource;

/// The public issuer the tokens name (a made-up host: never reached).
const ISS: &str = "https://ride.example.org:44433/id";

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[7; 32])
}

fn token(iss: &str) -> String {
    let c = AccessClaims {
        iss: iss.into(),
        sub: "acc_ida".into(),
        aud: ocw_auth::DEFAULT_AUDIENCE.into(),
        exp: now() + 600,
        iat: now() - 1,
        jti: "j1".into(),
        client_id: ocw_auth::CLIENT_DESKTOP.into(),
        scope: "openid".into(),
        name: "Ida Uphill".into(),
        auth_time: now(),
        providers: vec!["google".into()],
    };
    let k = key();
    sign(&c, &k, &key_id(&k.verifying_key()), TYP_ACCESS)
}

/// Serves the JWKS at `/jwks` (404 for anything else, e.g. a discovery
/// document); returns its base URL and the number of JWKS requests.
fn jwks_server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let k = key().verifying_key();
    let body = serde_json::to_string(&Jwks {
        keys: vec![Jwk::ed25519(&key_id(&k), &k)],
    })
    .unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut line = String::new();
            let mut r = BufReader::new(s.try_clone().unwrap());
            if r.read_line(&mut line).is_err() {
                continue;
            }
            // Drain the headers.
            loop {
                let mut l = String::new();
                if r.read_line(&mut l).unwrap_or(0) <= 2 {
                    break;
                }
            }
            let (status, text) = if line.starts_with("GET /jwks ") {
                h.fetch_add(1, Ordering::SeqCst);
                ("200 OK", body.as_str())
            } else {
                ("404 Not Found", "{}")
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (base, hits)
}

#[test]
fn keys_from_the_local_jwks_check_the_public_issuers_tokens() {
    let (base, hits) = jwks_server();
    let source = KeySource::new(&format!("{ISS}/"), Some(&format!("{base}/jwks")));
    assert_eq!(source.issuer, ISS, "the trailing / is dropped");
    let verifier = source.start(ocw_auth::DEFAULT_AUDIENCE);
    assert!(hits.load(Ordering::SeqCst) >= 1, "fetched at the start");
    assert_eq!(verifier.issuer(), ISS);
    // A signed-in rider rides under the account's name.
    let claims = verifier
        .verify(&token(ISS), now())
        .expect("the public issuer's token");
    assert_eq!(claims.name, "Ida Uphill");
    // The same key under another issuer (the local address) is refused:
    // the check stays on the public issuer string.
    assert!(verifier.verify(&token(&base), now()).is_err());
}

#[test]
fn without_the_jwks_url_the_issuers_discovery_is_needed() {
    // The local server has no discovery document: through the issuer
    // alone no keys come (the deploy server's situation without the
    // option, where the public name does not answer).
    let (base, hits) = jwks_server();
    let local_issuer = KeySource::new(&base, None);
    assert!(local_issuer.fetch().is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    // An empty --auth-jwks-url counts as none.
    assert_eq!(KeySource::new(ISS, Some("  ")).jwks_url, None);
    // With it, the keys come straight from the JWKS.
    let keys = KeySource::new(ISS, Some(&format!("{base}/jwks")))
        .fetch()
        .unwrap();
    assert_eq!(keys.keys.len(), 1);
}
