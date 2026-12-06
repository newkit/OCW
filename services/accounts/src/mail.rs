//! The accounts service sends mail (spec 9.2 H4): every mail is written to
//! the outbox ([`crate::email_store::EmailStore`], a PostgreSQL table on the
//! server) in the request that causes it, and the mailer hands it to the
//! machine's own Postfix on `127.0.0.1:25` (plain SMTP, no login: only the
//! machine itself reaches it; Postfix relays or signs). A refused or failed
//! delivery is retried with a growing back-off (1 minute doubling up to an
//! hour) for 24 hours, a permanent refusal (5xx) gives up at once; a sent
//! mail is deleted. Addresses are never logged in full ([`mask`]).

use std::path::PathBuf;
use std::time::Duration;

use lettre::message::{Mailbox, MultiPart};
use lettre::{Message, SmtpTransport, Transport};

use crate::config::{MailConfig, MailTransport};
use crate::email_store::{EmailStore, NewMail};

/// `a***@e***.org`: enough to tell mails apart in a log, never the address.
pub fn mask(address: &str) -> String {
    let Some((local, domain)) = address.trim().rsplit_once('@') else {
        return "***".into();
    };
    let first = |s: &str| s.chars().next().map(String::from).unwrap_or_default();
    let (host, tld) = domain.rsplit_once('.').unwrap_or((domain, ""));
    let tld = if tld.is_empty() {
        String::new()
    } else {
        format!(".{tld}")
    };
    format!("{}***@{}***{tld}", first(local), first(host))
}

/// `host:port` of the SMTP server, if it is one.
pub fn smtp_addr(s: &str) -> Option<(String, u16)> {
    let (host, port) = s.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty() && port > 0).then(|| (host.to_owned(), port))
}

/// Why a mail was not delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendError {
    /// Refused for good (5xx): not retried.
    pub permanent: bool,
    pub message: String,
}

/// Hands one mail on.
pub trait Sender: Send + Sync {
    fn send(&self, from: &Mailbox, mail: &NewMail) -> Result<(), SendError>;
}

pub(crate) fn message(from: &Mailbox, mail: &NewMail) -> Result<Message, SendError> {
    let bad = |e: String| SendError {
        permanent: true,
        message: e,
    };
    let to: Mailbox = mail
        .to
        .parse()
        .map_err(|e: lettre::address::AddressError| bad(e.to_string()))?;
    Message::builder()
        .from(from.clone())
        .to(to)
        .subject(mail.subject.clone())
        .multipart(MultiPart::alternative_plain_html(
            mail.text.clone(),
            mail.html.clone(),
        ))
        .map_err(|e| bad(e.to_string()))
}

/// Plain SMTP to the local Postfix (no TLS, no login: loopback only).
pub struct SmtpSender {
    transport: SmtpTransport,
}

impl SmtpSender {
    pub fn new(addr: &str) -> Result<Self, String> {
        let (host, port) = smtp_addr(addr).ok_or_else(|| format!("mail.smtp {addr}: host:port"))?;
        let transport = SmtpTransport::builder_dangerous(host)
            .port(port)
            .timeout(Some(Duration::from_secs(20)))
            .build();
        Ok(Self { transport })
    }
}

impl Sender for SmtpSender {
    fn send(&self, from: &Mailbox, mail: &NewMail) -> Result<(), SendError> {
        let m = message(from, mail)?;
        self.transport.send(&m).map(|_| ()).map_err(|e| SendError {
            permanent: e.is_permanent(),
            message: e.to_string().replace(&mail.to, &mask(&mail.to)),
        })
    }
}

/// Development: each mail as a file (`NNNN.eml`), nothing sent.
pub struct DirSender {
    dir: PathBuf,
    n: std::sync::atomic::AtomicU64,
}

impl DirSender {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            n: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl Sender for DirSender {
    fn send(&self, from: &Mailbox, mail: &NewMail) -> Result<(), SendError> {
        let m = message(from, mail)?;
        let n = self.n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = self.dir.join(format!(
            "{}-{n:04}.eml",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis())
        ));
        crate::store::write_private(&path, &m.formatted()).map_err(|e| SendError {
            permanent: false,
            message: e.to_string(),
        })
    }
}

/// The configured sender.
pub fn sender(cfg: &MailConfig) -> Result<Box<dyn Sender>, String> {
    Ok(match cfg.transport {
        MailTransport::Smtp => Box::new(SmtpSender::new(&cfg.smtp)?),
        MailTransport::Dir => Box::new(DirSender::new(cfg.dir.clone().ok_or("mail.dir")?)),
    })
}

/// Seconds before the next try after `attempts` failures: 1 minute,
/// doubling, at most an hour.
pub fn backoff(attempts: u32) -> i64 {
    (60_i64 << attempts.saturating_sub(1).min(6)).min(3600)
}

/// What one round of the mailer did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Delivery {
    pub sent: usize,
    pub retried: usize,
    pub dropped: usize,
}

/// One round: every due mail of the outbox to `sender`.
pub fn deliver(
    store: &dyn EmailStore,
    sender: &dyn Sender,
    from: &Mailbox,
    retry_s: i64,
    now: i64,
) -> Delivery {
    let mut done = Delivery::default();
    let due = match store.claim_due(now, 300, 50) {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "mail outbox");
            return done;
        }
    };
    for m in due {
        let to = mask(&m.mail.to);
        match sender.send(from, &m.mail) {
            Ok(()) => {
                tracing::info!(to = %to, subject = %m.mail.subject, "mail sent");
                if let Err(e) = store.mail_sent(m.id) {
                    tracing::warn!(error = %e, "mail outbox");
                }
                done.sent += 1;
            }
            Err(e) if e.permanent || now - m.created_at >= retry_s => {
                tracing::warn!(to = %to, error = %e.message, attempts = m.attempts + 1, "mail given up");
                let _ = store.mail_dropped(m.id);
                done.dropped += 1;
            }
            Err(e) => {
                let attempts = m.attempts + 1;
                tracing::warn!(to = %to, error = %e.message, attempts, "mail not delivered: retried");
                let _ = store.mail_failed(m.id, attempts, now + backoff(attempts), &e.message);
                done.retried += 1;
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_masked() {
        assert_eq!(mask("ada.rider@example.org"), "a***@e***.org");
        assert_eq!(mask(" Bea@Mail.Example.de "), "B***@M***.de");
        assert_eq!(mask("nobody"), "***");
        assert_eq!(mask("x@localhost"), "x***@l***");
        assert!(!mask("ada.rider@example.org").contains("rider"));
    }

    #[test]
    fn smtp_addresses() {
        assert_eq!(smtp_addr("127.0.0.1:25"), Some(("127.0.0.1".into(), 25)));
        assert_eq!(smtp_addr("[::1]:2525"), Some(("::1".into(), 2525)));
        assert_eq!(smtp_addr("localhost"), None);
        assert_eq!(smtp_addr("x:0"), None);
    }

    #[test]
    fn backoff_grows_to_an_hour() {
        assert_eq!(
            (1..=8).map(backoff).collect::<Vec<_>>(),
            [60, 120, 240, 480, 960, 1920, 3600, 3600]
        );
    }

    struct Flaky(std::sync::Mutex<Vec<Result<(), SendError>>>);
    impl Sender for Flaky {
        fn send(&self, _: &Mailbox, _: &NewMail) -> Result<(), SendError> {
            self.0.lock().unwrap().remove(0)
        }
    }

    #[test]
    fn retries_then_sends_once_and_gives_up_for_good() {
        use crate::email_store::MemEmail;
        let store = MemEmail::default();
        let from: Mailbox = "OCW <noreply@example.org>".parse().unwrap();
        let mail = |to: &str| NewMail {
            to: to.into(),
            subject: "s".into(),
            text: "t".into(),
            html: "<p>h</p>".into(),
        };
        store.enqueue(mail("ada@example.org"), 0).unwrap();
        let temp = || {
            Err(SendError {
                permanent: false,
                message: "451 try later".into(),
            })
        };
        let s = Flaky(std::sync::Mutex::new(vec![temp(), Ok(())]));
        assert_eq!(deliver(&store, &s, &from, 86_400, 0).retried, 1);
        assert_eq!(
            deliver(&store, &s, &from, 86_400, 30),
            Delivery::default(),
            "backing off"
        );
        assert_eq!(deliver(&store, &s, &from, 86_400, 60).sent, 1);
        assert_eq!(
            deliver(&store, &s, &from, 86_400, 9999),
            Delivery::default(),
            "sent once"
        );
        // A permanent refusal, and a mail that stayed too long.
        store.enqueue(mail("bea@example.org"), 100).unwrap();
        store.enqueue(mail("cy@example.org"), 100).unwrap();
        let s = Flaky(std::sync::Mutex::new(vec![
            Err(SendError {
                permanent: true,
                message: "550 no such user".into(),
            }),
            temp(),
        ]));
        assert_eq!(deliver(&store, &s, &from, 50, 200).dropped, 2);
        assert_eq!(store.outbox_len().unwrap(), 0);
    }
}
