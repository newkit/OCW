//! The PostgreSQL store itself (spec 14 Phase 4, 4O W5a): the account
//! rules of the `Store` trait as the memory store keeps them, and the
//! database's own guards – the balance never below zero, the ledger
//! append-only, a ride credited once. Needs `OCW_TEST_DATABASE_URL`
//! (`make test-accounts`); skipped without it unless
//! `OCW_REQUIRE_POSTGRES=1`.

use ocw_accounts::pg::PgStore;
use ocw_accounts::store::{Account, Identity, RefreshRecord, SealedSecret, Store, StoreError};
use ocw_auth::Provider;

fn store() -> Option<PgStore> {
    match std::env::var("OCW_TEST_DATABASE_URL") {
        Ok(u) if !u.is_empty() => Some(PgStore::connect(&u, 4).unwrap()),
        _ => {
            assert!(
                std::env::var("OCW_REQUIRE_POSTGRES").as_deref() != Ok("1"),
                "OCW_REQUIRE_POSTGRES=1 but no OCW_TEST_DATABASE_URL"
            );
            eprintln!("skipped: no OCW_TEST_DATABASE_URL (make test-accounts)");
            None
        }
    }
}

/// Ids unique per test run (the database is shared by the tests).
fn id(s: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{s}-{}-{t}", std::process::id())
}

fn ident(p: Provider, sub: &str) -> Identity {
    Identity {
        provider: p,
        subject: sub.into(),
        name: format!("Hana Hill {p}"),
        email: Some("hana@example.org".into()),
        linked_at: 1,
        upload: p == Provider::Strava,
    }
}

fn account(id: &str, i: Identity) -> Account {
    Account {
        id: id.into(),
        display_name: "Hana Hill".into(),
        created_at: 1,
        identities: vec![i],
    }
}

fn sql(s: &PgStore, q: &'static str, account: &str) -> Result<u64, String> {
    let pool = s.pool();
    let account = account.to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        sqlx::query(q)
            .bind(&account)
            .execute(&pool)
            .await
            .map(|r| r.rows_affected())
            .map_err(|e| e.to_string())
    })
}

#[test]
fn linking_rules_as_the_memory_store() {
    let Some(s) = store() else { return };
    let (a, b, c) = (id("a"), id("b"), id("c"));
    let (g1, g9, s1, s2) = (id("g1"), id("g9"), id("s1"), id("s2"));
    s.create_account(account(&a, ident(Provider::Google, &g1)))
        .unwrap();
    s.create_account(account(&b, ident(Provider::Strava, &s1)))
        .unwrap();
    assert_eq!(s.find_identity(Provider::Google, &g1), Some(a.clone()));
    assert_eq!(
        s.unlink(&a, Provider::Google),
        Err(StoreError::LastIdentity(Provider::Google))
    );
    assert_eq!(
        s.link(&a, ident(Provider::Strava, &s1)),
        Err(StoreError::LinkedElsewhere(Provider::Strava))
    );
    s.link(&a, ident(Provider::Strava, &s2)).unwrap();
    let acc = s.account(&a).unwrap();
    assert_eq!(acc.identities.len(), 2);
    assert_eq!(acc.identities[0].provider, Provider::Google);
    assert_eq!(acc.identities[0].email.as_deref(), Some("hana@example.org"));
    s.unlink(&a, Provider::Google).unwrap();
    assert_eq!(s.find_identity(Provider::Google, &g1), None);
    assert_eq!(
        s.unlink(&a, Provider::Google),
        Err(StoreError::NotLinked(Provider::Google))
    );
    s.link(&a, ident(Provider::Google, &g1)).unwrap();
    s.link(&a, ident(Provider::Google, &g9)).unwrap();
    assert_eq!(s.find_identity(Provider::Google, &g1), None);
    assert_eq!(s.find_identity(Provider::Google, &g9), Some(a.clone()));
    assert!(
        s.create_account(account(&c, ident(Provider::Google, &g9)))
            .is_err()
    );
    assert_eq!(s.account(&c), None);
    assert_eq!(
        s.link(&id("nobody"), ident(Provider::Google, &id("g"))),
        Err(StoreError::NoAccount)
    );
}

#[test]
fn tokens_secrets_and_deletion() {
    let Some(s) = store() else { return };
    let a = id("acc");
    s.create_account(account(&a, ident(Provider::Strava, &id("st"))))
        .unwrap();
    let rec = RefreshRecord {
        hash: id("h"),
        family: id("f"),
        account: a.clone(),
        client_id: "ocw-desktop".into(),
        scope: "openid".into(),
        auth_time: 5,
        family_created: 5,
        created_at: 10,
        used: false,
        revoked: false,
    };
    s.put_refresh(rec.clone()).unwrap();
    assert_eq!(s.refresh(&rec.hash), Some(rec.clone()));
    // Rotation: the first use sees it unused, the second used.
    let first = s.use_refresh(&rec.hash).unwrap().unwrap();
    assert!(!first.used);
    assert!(s.use_refresh(&rec.hash).unwrap().unwrap().used);
    assert_eq!(s.use_refresh("no-such-hash").unwrap(), None);
    s.revoke_family(&rec.family).unwrap();
    assert!(s.refresh(&rec.hash).unwrap().revoked);
    s.put_secret(
        &a,
        Provider::Strava,
        SealedSecret {
            nonce: "n".into(),
            ciphertext: "c".into(),
        },
    )
    .unwrap();
    assert!(s.secret(&a, Provider::Strava).is_some());
    s.purge_refresh(11).unwrap();
    assert_eq!(s.refresh(&rec.hash), None);
    s.delete_account(&a).unwrap();
    assert_eq!(s.account(&a), None);
    assert!(s.secret(&a, Provider::Strava).is_none());
    assert_eq!(s.delete_account(&a), Err(StoreError::NoAccount));
}

#[test]
fn the_database_guards_the_hearts() {
    let Some(s) = store() else { return };
    let a = id("guard");
    s.create_account(account(&a, ident(Provider::Google, &id("gg"))))
        .unwrap();
    // The balance never below zero, even written by hand.
    let e = sql(&s, "UPDATE accounts SET hearts = -1 WHERE id = $1", &a).unwrap_err();
    assert!(e.contains("hearts_never_negative"), "{e}");
    // The ledger is append-only.
    sql(
        &s,
        "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 5, 'ride', 'r1', 0)",
        &a,
    )
    .unwrap();
    let e = sql(
        &s,
        "UPDATE hearts_ledger SET delta = 500 WHERE account = $1",
        &a,
    )
    .unwrap_err();
    assert!(e.contains("append-only"), "{e}");
    // A ride once; a start once; only known reasons.
    assert!(
        sql(
            &s,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 5, 'ride', 'r1', 0)",
            &a,
        )
        .is_err()
    );
    sql(
        &s,
        "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 5000, 'start', '', 0)",
        &a,
    )
    .unwrap();
    assert!(
        sql(
            &s,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 5000, 'start', '', 0)",
            &a,
        )
        .is_err()
    );
    assert!(
        sql(
            &s,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 1, 'gift', '', 0)",
            &a,
        )
        .is_err()
    );
    // Deleting the account takes its ledger along.
    s.delete_account(&a).unwrap();
    assert_eq!(
        sql(&s, "DELETE FROM hearts_ledger WHERE account = $1", &a).unwrap(),
        0
    );
}

/// The e-mail accounts' storage on PostgreSQL (spec 9.2 H4 / H5) as the
/// memory store keeps it: passwords with their failures, the language,
/// single-use expiring links (one use wins), the outbox claimed once and
/// deleted when sent, everything gone with the account.
#[test]
fn email_accounts_and_the_outbox() {
    use ocw_accounts::email_store::{EmailStore, EmailToken, NewMail, Purpose};
    let Some(s) = store() else { return };
    let a = id("mail");
    let key = format!("{a}@example.org");
    s.create_account(account(&a, ident(Provider::Password, &key)))
        .unwrap();
    s.set_password(&a, "$argon2id$v=19$m=64,t=1,p=1$c2FsdHNhbHQ$aGFzaA", 10)
        .unwrap();
    s.password_failed(&a, 2, 99).unwrap();
    let p = s.password(&a).unwrap().unwrap();
    assert_eq!((p.failed, p.next_try_at, p.changed_at), (2, 99, 10));
    s.password_ok(&a).unwrap();
    assert_eq!(s.password(&a).unwrap().unwrap().failed, 0);
    s.set_locale(&a, "de").unwrap();
    assert_eq!(s.locale(&a).unwrap().as_deref(), Some("de"));
    let token = |hash: &str, purpose, account: Option<&str>| EmailToken {
        hash: hash.into(),
        purpose,
        account: account.map(str::to_owned),
        email: key.clone(),
        email_key: key.clone(),
        data: serde_json::json!({"name": "Hana Hill"}),
        created_at: 100,
        expires_at: 200,
    };
    let (h1, h2) = (id("h1"), id("h2"));
    s.put_token(token(&h1, Purpose::Reset, Some(&a))).unwrap();
    s.put_token(token(&h2, Purpose::Confirm, None)).unwrap();
    assert!(s.peek_token(&h1, Purpose::Confirm, 150).unwrap().is_none());
    assert!(s.peek_token(&h1, Purpose::Reset, 150).unwrap().is_some());
    assert!(
        s.take_token(&h2, Purpose::Confirm, 250).unwrap().is_none(),
        "expired"
    );
    // Two uses at once: one wins.
    let s = std::sync::Arc::new(s);
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let (s, h) = (s.clone(), h1.clone());
            std::thread::spawn(move || s.take_token(&h, Purpose::Reset, 150).unwrap().is_some())
        })
        .collect();
    let wins = threads
        .into_iter()
        .filter_map(|t| t.join().unwrap().then_some(()))
        .count();
    assert_eq!(wins, 1, "one use only");
    assert!(
        s.take_token(&h1, Purpose::Reset, 151).unwrap().is_none(),
        "used"
    );
    let got = s.peek_token(&h2, Purpose::Confirm, 150).unwrap().unwrap();
    assert_eq!(got.data["name"], "Hana Hill");
    s.drop_tokens(&a, Purpose::Reset).unwrap();
    // The outbox.
    let to = format!("{}@example.org", id("out"));
    let before = s.outbox_len().unwrap();
    s.enqueue(
        NewMail {
            to: to.clone(),
            subject: "Hi".into(),
            text: "t".into(),
            html: "<p>h</p>".into(),
        },
        1_000,
    )
    .unwrap();
    assert_eq!(s.outbox_len().unwrap(), before + 1);
    let mine = |v: Vec<ocw_accounts::email_store::OutboxMail>| {
        v.into_iter()
            .filter(|m| m.mail.to == to)
            .collect::<Vec<_>>()
    };
    let due = mine(s.claim_due(1_000, 300, 1000).unwrap());
    assert_eq!(due.len(), 1);
    assert!(
        mine(s.claim_due(1_001, 300, 1000).unwrap()).is_empty(),
        "leased"
    );
    s.mail_failed(due[0].id, 1, 1_060, "451 later").unwrap();
    let again = mine(s.claim_due(1_060, 300, 1000).unwrap());
    assert_eq!(again[0].attempts, 1);
    s.mail_sent(again[0].id).unwrap();
    assert!(mine(s.claim_due(9_999, 300, 1000).unwrap()).is_empty());
    // Deleting the account takes its password and links along.
    s.delete_account(&a).unwrap();
    assert!(s.password(&a).unwrap().is_none());
    assert!(
        s.peek_token(&h2, Purpose::Confirm, 150).unwrap().is_some(),
        "a sign-up has no account"
    );
    assert!(s.purge_tokens(101).unwrap() >= 1);
    assert!(
        s.peek_token(&h2, Purpose::Confirm, 150).unwrap().is_none(),
        "forgotten"
    );
}

/// The account page's storage on PostgreSQL (spec 9.2 H6, migration
/// 0008): web sessions by hash (touched, re-authenticated, ended alone,
/// all but one, purged when idle or past their end, gone with the
/// account) and the signed-in apps (refresh-token families).
#[test]
fn web_sessions_and_signed_in_apps() {
    use ocw_accounts::web::{SessionStore, WebSession};
    let Some(s) = store() else { return };
    let a = id("acc");
    s.create_account(account(&a, ident(Provider::Google, &id("g"))))
        .unwrap();
    let w = |h: &str, last: i64, end: i64| WebSession {
        hash: h.into(),
        account: a.clone(),
        created_at: 1,
        last_seen: last,
        expires_at: end,
        auth_time: 1,
        label: "Firefox on Linux".into(),
    };
    let (h1, h2, h3) = (id("w1"), id("w2"), id("w3"));
    s.put_session(&w(&h1, 10, 1000)).unwrap();
    s.put_session(&w(&h2, 10, 1000)).unwrap();
    s.put_session(&w(&h3, 10, 50)).unwrap();
    assert_eq!(s.sessions(&a).unwrap().len(), 3);
    s.touch_session(&h1, 40).unwrap();
    s.touch_session(&h1, 30).unwrap();
    s.set_session_auth(&h1, 39).unwrap();
    let one = s.session(&h1).unwrap().unwrap();
    assert_eq!(
        (one.last_seen, one.auth_time),
        (40, 39),
        "never back in time"
    );
    // At 60: h3 past its end; idle limit 20: h2 (seen at 10) goes too.
    assert!(s.purge_sessions(60, 20).unwrap() >= 2);
    assert!(s.session(&h2).unwrap().is_none() && s.session(&h3).unwrap().is_none());
    s.put_session(&w(&h2, 50, 1000)).unwrap();
    assert_eq!(s.end_sessions(&a, Some(&h1)).unwrap(), 1);
    assert_eq!(s.sessions(&a).unwrap().len(), 1);
    s.end_session(&h1).unwrap();
    assert!(s.sessions(&a).unwrap().is_empty());
    // The signed-in apps: one family per sign-in, its newest token.
    let fam = id("fam");
    for (n, at) in [(1, 100), (2, 200)] {
        s.put_refresh(RefreshRecord {
            hash: id(&format!("rt{n}")),
            family: fam.clone(),
            account: a.clone(),
            client_id: "ocw-desktop".into(),
            scope: "openid".into(),
            auth_time: 90,
            family_created: 90,
            created_at: at,
            used: n == 1,
            revoked: false,
        })
        .unwrap();
    }
    let f = s.families(&a);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].signed_in, f[0].last_used), (90, 200));
    assert_eq!(f[0].client_id, "ocw-desktop");
    s.revoke_family(&fam).unwrap();
    assert!(s.families(&a).is_empty());
    s.put_session(&w(&h1, 10, 1000)).unwrap();
    s.delete_account(&a).unwrap();
    assert!(s.session(&h1).unwrap().is_none(), "gone with the account");
}

/// One number from a query with the account bound.
fn scalar(s: &PgStore, q: &'static str, account: &str) -> i64 {
    let pool = s.pool();
    let account = account.to_owned();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async move {
            sqlx::query_scalar::<_, i64>(q)
                .bind(&account)
                .fetch_one(&pool)
                .await
                .unwrap()
        })
}

/// The one-time top-up to 1,000 ♥ (migration `0009_start_hearts.sql`; the
/// user, 2026-12-01: "give him 1000 hearts as a start"): an account that
/// started with fewer gets a `grant` up to 1,000 ♥, once – the migration
/// run again changes nothing; an account with more keeps its balance, one
/// whose workshop never started gets the new start later. Run here on this
/// test's accounts only (the database is shared by the tests).
#[test]
fn the_start_top_up_to_1000_runs_once() {
    let Some(s) = store() else { return };
    let prefix = id("topup");
    let (low, rich, fresh) = (
        format!("{prefix}-low"),
        format!("{prefix}-rich"),
        format!("{prefix}-fresh"),
    );
    for a in [&low, &rich, &fresh] {
        s.create_account(account(a, ident(Provider::Google, &id(a))))
            .unwrap();
    }
    // Accounts of before: 5,000 ♥ start, then 4,700 ♥ (300 ♥ left) or
    // 1,000 ♥ (4,000 ♥ left) spent.
    for (a, spend) in [
        (
            &low,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, -4700, 'purchase', 'frame', 0)",
        ),
        (
            &rich,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, -1000, 'purchase', 'frame', 0)",
        ),
    ] {
        sql(
            &s,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 5000, 'start', '', 0)",
            a,
        )
        .unwrap();
        sql(&s, spend, a).unwrap();
        sql(
            &s,
            "UPDATE accounts SET workshop_started = TRUE, hearts = (SELECT SUM(delta) FROM hearts_ledger WHERE account = $1) WHERE id = $1",
            a,
        )
        .unwrap();
    }
    let migration = include_str!("../migrations/0009_start_hearts.sql").replace(
        "WHERE a.workshop_started",
        &format!("WHERE a.id LIKE '{prefix}-%' AND a.workshop_started"),
    );
    assert!(migration.contains(&prefix), "the statement is limited");
    let run = || {
        let pool = s.pool();
        let m = migration.clone();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move { sqlx::raw_sql(&m).execute(&pool).await.unwrap() });
    };
    let hearts = |a: &str| scalar(&s, "SELECT hearts FROM accounts WHERE id = $1", a);
    let sum = |a: &str| {
        scalar(
            &s,
            "SELECT COALESCE(SUM(delta), 0)::BIGINT FROM hearts_ledger WHERE account = $1",
            a,
        )
    };
    let top_ups = |a: &str| {
        scalar(
            &s,
            "SELECT COUNT(*) FROM hearts_ledger WHERE account = $1 AND reason = 'grant' AND reference = 'start-top-up-1000'",
            a,
        )
    };
    assert_eq!(hearts(&low), 300);
    run();
    run();
    assert_eq!(hearts(&low), 1000);
    assert_eq!(sum(&low), 1000, "the ledger and the balance agree");
    assert_eq!(top_ups(&low), 1, "once");
    assert_eq!(hearts(&rich), 4000, "kept");
    assert_eq!(top_ups(&rich), 0);
    assert_eq!(hearts(&fresh), 0, "not started: the start comes later");
    assert_eq!(top_ups(&fresh), 0);
    // The database refuses a second top-up even by hand.
    assert!(
        sql(
            &s,
            "INSERT INTO hearts_ledger (account, delta, reason, reference, at) VALUES ($1, 1, 'grant', 'start-top-up-1000', 0)",
            &low,
        )
        .is_err()
    );
    assert_eq!(ocw_account_api::TOP_UP_REFERENCE, "start-top-up-1000");
    for a in [&low, &rich, &fresh] {
        s.delete_account(a).unwrap();
    }
}
