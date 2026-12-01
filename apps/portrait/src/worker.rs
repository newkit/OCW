//! The worker's side of the hand-over with the accounts service (spec
//! 9.2.1 P4): `GET /internal/portrait/next` with the worker's token (204:
//! nothing to do, 200: a [`PortraitJob`]), `PUT /internal/portrait/{job}`
//! with the [`PortraitUpload`] – on the loopback interface only. The
//! answers and the back-off are pure ([`next_of`], [`Backoff`]); the HTTP
//! runs on its own thread ([`run`]) and hands jobs to the Bevy app through
//! channels.

use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use base64::Engine;
use ocw_account_api::portrait::{PortraitJob, PortraitUpload};

/// What the service answered to "the next job".
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    Job(PortraitJob),
    /// Nothing to render.
    Idle,
    /// The service refused the worker (the token): it waits long.
    Refused(String),
    /// The service is away or failed: back off.
    Away(String),
}

/// The answer of `GET /internal/portrait/next`.
pub fn next_of(status: u16, body: &str) -> Next {
    match status {
        200 => match serde_json::from_str::<PortraitJob>(body) {
            Ok(j) if ocw_account_api::portrait::is_hash(&j.hash) && !j.job.is_empty() => {
                Next::Job(j)
            }
            Ok(_) => Next::Away("a job without a hash or an id".into()),
            Err(e) => Next::Away(format!("a job that is not one: {e}")),
        },
        204 => Next::Idle,
        401 | 403 => Next::Refused(format!(
            "HTTP {status}: is the worker's token the service's?"
        )),
        s => Next::Away(format!("HTTP {s}")),
    }
}

/// The waits between asks: the poll interval while all is well, doubling
/// after each failure up to [`Backoff::MAX`]; a refusal waits the most.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backoff {
    pub poll: Duration,
    failures: u32,
}

impl Backoff {
    pub const MAX: Duration = Duration::from_secs(60);

    pub fn new(poll: Duration) -> Self {
        Self { poll, failures: 0 }
    }

    /// How long to wait after `next` (a job: ask again at once).
    pub fn after(&mut self, next: &Next) -> Duration {
        match next {
            Next::Job(_) => {
                self.failures = 0;
                Duration::ZERO
            }
            Next::Idle => {
                self.failures = 0;
                self.poll
            }
            Next::Refused(_) => {
                self.failures = self.failures.saturating_add(1);
                Self::MAX
            }
            Next::Away(_) => {
                self.failures = self.failures.saturating_add(1);
                let f = 2u32.saturating_pow(self.failures.min(16));
                (self.poll.saturating_mul(f)).min(Self::MAX)
            }
        }
    }
}

/// A rendered job: the three PNGs.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub job: PortraitJob,
    pub pngs: [Vec<u8>; 3],
    pub render_ms: u64,
}

/// The upload of a rendered job.
pub fn upload_of(r: &Rendered) -> PortraitUpload {
    let b = |v: &[u8]| base64::engine::general_purpose::STANDARD.encode(v);
    PortraitUpload {
        hash: r.job.hash.clone(),
        png_512: b(&r.pngs[0]),
        png_128: b(&r.pngs[1]),
        png_64: b(&r.pngs[2]),
        render_ms: r.render_ms,
    }
}

/// The job's path (its id escaped as one path segment).
pub fn job_url(accounts: &str, job: &str) -> String {
    let id: String = job
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    format!("{}/internal/portrait/{id}", accounts.trim_end_matches('/'))
}

/// The HTTP loop (its own thread): asks for a job, hands it to the app,
/// waits for its pixels, uploads them. Ends when the app is gone.
pub fn run(
    accounts: String,
    token: String,
    poll: Duration,
    jobs: Sender<PortraitJob>,
    done: Receiver<Rendered>,
) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let auth = format!("Bearer {token}");
    let mut backoff = Backoff::new(poll);
    let mut said_away = false;
    loop {
        let next = match agent
            .get(format!(
                "{}/internal/portrait/next",
                accounts.trim_end_matches('/')
            ))
            .header("authorization", &auth)
            .call()
        {
            Ok(mut r) => {
                let status = r.status().as_u16();
                let body = r.body_mut().read_to_string().unwrap_or_default();
                next_of(status, &body)
            }
            Err(e) => Next::Away(e.to_string()),
        };
        let wait = backoff.after(&next);
        match next {
            Next::Job(job) => {
                said_away = false;
                let id = job.job.clone();
                let started = Instant::now();
                if jobs.send(job).is_err() {
                    return;
                }
                let Ok(r) = done.recv() else { return };
                let body = serde_json::to_string(&upload_of(&r)).unwrap_or_default();
                let answer = agent
                    .put(job_url(&accounts, &id))
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .send(&body);
                match answer {
                    Ok(a) if a.status().is_success() => println!(
                        "portrait {id} ({}): rendered in {} ms, {} / {} / {} bytes, {} ms in all",
                        r.job.hash,
                        r.render_ms,
                        r.pngs[0].len(),
                        r.pngs[1].len(),
                        r.pngs[2].len(),
                        started.elapsed().as_millis()
                    ),
                    Ok(a) => eprintln!(
                        "portrait {id}: the service refused it (HTTP {})",
                        a.status()
                    ),
                    Err(e) => eprintln!("portrait {id}: not handed over: {e}"),
                }
            }
            Next::Idle => said_away = false,
            Next::Refused(why) | Next::Away(why) => {
                if !said_away {
                    eprintln!(
                        "accounts service: {why}; trying again in {} s",
                        wait.as_secs()
                    );
                    said_away = true;
                }
            }
        }
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> PortraitJob {
        PortraitJob {
            job: "p1".into(),
            hash: "0123456789abcdef".into(),
            rider: serde_json::json!({"name": "Ada Rider"}),
            kit: vec!["helmet-off".into()],
        }
    }

    #[test]
    fn answers() {
        let j = job();
        assert_eq!(
            next_of(200, &serde_json::to_string(&j).unwrap()),
            Next::Job(j.clone())
        );
        assert_eq!(next_of(204, ""), Next::Idle);
        assert!(matches!(next_of(401, ""), Next::Refused(_)));
        assert!(matches!(next_of(403, "x"), Next::Refused(_)));
        assert!(matches!(next_of(502, ""), Next::Away(_)));
        assert!(matches!(next_of(200, "{"), Next::Away(_)));
        let mut bad = j;
        bad.hash = "../x".into();
        assert!(matches!(
            next_of(200, &serde_json::to_string(&bad).unwrap()),
            Next::Away(_)
        ));
    }

    #[test]
    fn backoff_doubles_and_resets() {
        let mut b = Backoff::new(Duration::from_secs(2));
        assert_eq!(b.after(&Next::Idle), Duration::from_secs(2));
        let away = Next::Away("x".into());
        assert_eq!(b.after(&away), Duration::from_secs(4));
        assert_eq!(b.after(&away), Duration::from_secs(8));
        for _ in 0..40 {
            b.after(&away);
        }
        assert_eq!(b.after(&away), Backoff::MAX);
        assert_eq!(b.after(&Next::Job(job())), Duration::ZERO);
        assert_eq!(b.after(&away), Duration::from_secs(4), "reset by a job");
        assert_eq!(b.after(&Next::Refused("t".into())), Backoff::MAX);
        assert_eq!(b.after(&Next::Idle), Duration::from_secs(2));
    }

    #[test]
    fn uploads_and_urls() {
        let r = Rendered {
            job: job(),
            pngs: [vec![1, 2, 3], vec![4], vec![]],
            render_ms: 7,
        };
        let u = upload_of(&r);
        assert_eq!(
            (u.png_512.as_str(), u.png_128.as_str(), u.png_64.as_str()),
            ("AQID", "BA==", "")
        );
        assert_eq!((u.hash.as_str(), u.render_ms), ("0123456789abcdef", 7));
        assert_eq!(
            job_url("http://127.0.0.1:8480/", "a b/c"),
            "http://127.0.0.1:8480/internal/portrait/a%20b%2Fc"
        );
    }
}
