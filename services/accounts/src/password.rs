//! Passwords of the e-mail accounts (spec 9.2 H5, Q3 (a); NIST SP
//! 800-63B 5.1.1.2): **Argon2id** (PHC string with its parameters; m = 64
//! MiB, t = 3, p = 1 by default; at most 4 hashings at once so a flood
//! cannot eat the memory; re-hashed at the next sign-in when the
//! parameters change), **12 – 128 characters** after Unicode NFKC, any
//! characters, no composition rules, refused when on the bundled list of
//! leaked passwords (`data/leaked-passwords.txt`, compared lower-cased) or
//! equal to the e-mail address or the rider name.

use std::collections::HashSet;
use std::sync::{Condvar, Mutex, OnceLock};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};

use crate::config::PasswordConfig;

/// Fewest characters (after NFKC).
pub const MIN_CHARS: usize = 12;
/// Most characters (after NFKC).
pub const MAX_CHARS: usize = 128;

/// The bundled list (SecLists, MIT; see the file's header).
const LEAKED: &str = include_str!("../data/leaked-passwords.txt");

fn leaked() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        LEAKED
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with("# "))
            .collect()
    })
}

/// The password as it is hashed: Unicode NFKC (the same password typed on
/// another keyboard or system matches).
pub fn normalize(password: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfkc()
        .normalize(password)
        .into_owned()
}

/// Why a new password is refused (shown next to the field).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Weak {
    TooShort,
    TooLong,
    Leaked,
    SameAsAddress,
    SameAsName,
}

impl std::fmt::Display for Weak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooShort => "Use at least 12 characters – a few words in a row are easy to remember.",
            Self::TooLong => "Use at most 128 characters.",
            Self::Leaked => {
                "This password is on a list of leaked passwords that attackers try first: choose another."
            }
            Self::SameAsAddress => "The password must not be your e-mail address.",
            Self::SameAsName => "The password must not be your rider name.",
        })
    }
}

/// Checks a new password against the rules.
pub fn check(password: &str, email: &str, rider_name: &str) -> Result<(), Weak> {
    let p = normalize(password);
    let n = p.chars().count();
    if n < MIN_CHARS {
        return Err(Weak::TooShort);
    }
    if n > MAX_CHARS {
        return Err(Weak::TooLong);
    }
    let lower = p.to_lowercase();
    if leaked().contains(lower.as_str()) {
        return Err(Weak::Leaked);
    }
    if !email.is_empty() && lower == normalize(email.trim()).to_lowercase() {
        return Err(Weak::SameAsAddress);
    }
    if !rider_name.is_empty() && lower == normalize(rider_name.trim()).to_lowercase() {
        return Err(Weak::SameAsName);
    }
    Ok(())
}

/// A counting semaphore: at most `n` hashings at once.
struct Gate {
    busy: Mutex<usize>,
    freed: Condvar,
    max: usize,
}

impl Gate {
    fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        let mut busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        while *busy >= self.max {
            busy = self.freed.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy += 1;
        drop(busy);
        let r = f();
        *self.busy.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.freed.notify_one();
        r
    }
}

/// The result of checking a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verified {
    No,
    Yes,
    /// Right, and here is a new hash with the current parameters.
    YesRehashed(String),
}

/// Hashes and checks passwords with the configured Argon2id parameters.
pub struct Hasher {
    params: Params,
    gate: Gate,
    /// A hash of a random password: checked when the address is unknown,
    /// so that answer takes as long as a wrong password.
    dummy: OnceLock<String>,
}

impl Hasher {
    pub fn new(cfg: &PasswordConfig) -> Result<Self, String> {
        let params = Params::new(cfg.memory_kib, cfg.iterations, cfg.parallelism, None)
            .map_err(|e| format!("password: {e}"))?;
        Ok(Self {
            params,
            gate: Gate {
                busy: Mutex::new(0),
                freed: Condvar::new(),
                max: cfg.max_parallel.max(1),
            },
            dummy: OnceLock::new(),
        })
    }

    fn argon(&self) -> Argon2<'static> {
        Argon2::new(Algorithm::Argon2id, Version::V0x13, self.params.clone())
    }

    /// The PHC string of `password` (NFKC) with a fresh salt.
    pub fn hash(&self, password: &str) -> String {
        let salt = SaltString::encode_b64(&crate::random_bytes::<16>()).expect("16 bytes of salt");
        let p = normalize(password);
        self.gate.run(|| {
            self.argon()
                .hash_password(p.as_bytes(), &salt)
                .expect("Argon2id with valid parameters")
                .to_string()
        })
    }

    /// Checks `password` against `phc` (the parameters of the hash).
    pub fn verify(&self, password: &str, phc: &str) -> Verified {
        let Ok(parsed) = PasswordHash::new(phc) else {
            return Verified::No;
        };
        let p = normalize(password);
        let ok = self
            .gate
            .run(|| self.argon().verify_password(p.as_bytes(), &parsed).is_ok());
        if !ok {
            return Verified::No;
        }
        let current = Params::try_from(&parsed).is_ok_and(|h| {
            h.m_cost() == self.params.m_cost()
                && h.t_cost() == self.params.t_cost()
                && h.p_cost() == self.params.p_cost()
        }) && parsed.algorithm.as_str() == "argon2id";
        if current {
            Verified::Yes
        } else {
            Verified::YesRehashed(self.hash(password))
        }
    }

    /// Spends the time of a check without an account (unknown address,
    /// a sign-in during the delay).
    pub fn waste(&self, password: &str) {
        let dummy = self.dummy.get_or_init(|| self.hash(&crate::random_token()));
        let _ = self.verify(password, dummy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quick() -> PasswordConfig {
        PasswordConfig {
            memory_kib: 64,
            iterations: 1,
            parallelism: 1,
            max_parallel: 2,
        }
    }

    #[test]
    fn the_rules() {
        assert_eq!(check("short one", "", ""), Err(Weak::TooShort));
        assert_eq!(check(&"x".repeat(129), "", ""), Err(Weak::TooLong));
        assert!(
            check(&"é".repeat(128), "", "").is_ok(),
            "characters, not bytes"
        );
        // On the bundled list, in any case.
        assert_eq!(check("Password1234", "", ""), Err(Weak::Leaked));
        assert_eq!(check("QWERTYUIOPASDFGHJKL", "", ""), Err(Weak::Leaked));
        assert_eq!(
            check("ada.rider@example.org", "Ada.Rider@example.org", ""),
            Err(Weak::SameAsAddress)
        );
        assert_eq!(
            check("Ida Uphill Climbs", "x@example.org", "ida uphill climbs"),
            Err(Weak::SameAsName)
        );
        // No composition rules: lower-case words are fine.
        assert!(check("violet tandem lighthouse", "a@example.org", "Ada").is_ok());
        // NFKC: full-width letters count as their plain form.
        assert_eq!(normalize("ＡＢＣ"), "ABC");
        assert!(leaked().len() > 10_000, "{}", leaked().len());
        assert!(!leaked().iter().any(|p| p.chars().count() < MIN_CHARS));
    }

    #[test]
    fn hashing_verifying_and_rehashing() {
        let h = Hasher::new(&quick()).unwrap();
        let phc = h.hash("violet tandem lighthouse");
        assert!(phc.starts_with("$argon2id$v=19$m=64,t=1,p=1$"), "{phc}");
        assert_eq!(h.verify("violet tandem lighthouse", &phc), Verified::Yes);
        assert_eq!(h.verify("violet tandem lighthous", &phc), Verified::No);
        assert_eq!(h.verify("x", "not a phc string"), Verified::No);
        // NFKC on both sides.
        let phc2 = h.hash("ｖｉｏｌｅｔ tandem lighthouse");
        assert_eq!(h.verify("violet tandem lighthouse", &phc2), Verified::Yes);
        // Stronger parameters: the old hash still works and is replaced.
        let mut cfg = quick();
        cfg.iterations = 2;
        let h2 = Hasher::new(&cfg).unwrap();
        match h2.verify("violet tandem lighthouse", &phc) {
            Verified::YesRehashed(new) => {
                assert!(new.contains("t=2"), "{new}");
                assert_eq!(h2.verify("violet tandem lighthouse", &new), Verified::Yes);
            }
            other => panic!("{other:?}"),
        }
        h.waste("anything");
    }

    #[test]
    fn the_default_parameters_are_the_specs() {
        let d = PasswordConfig::default();
        assert_eq!(
            (d.memory_kib, d.iterations, d.parallelism, d.max_parallel),
            (65_536, 3, 1, 4)
        );
    }

    #[test]
    fn at_most_n_hashings_at_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let h = Arc::new(Hasher::new(&quick()).unwrap());
        let now = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..6)
            .map(|_| {
                let (h, now, peak) = (h.clone(), now.clone(), peak.clone());
                std::thread::spawn(move || {
                    h.gate.run(|| {
                        let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(n, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        now.fetch_sub(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= 2);
    }
}
