-- The accounts service's outgoing mail (spec 9.2 H4): written in the same
-- request as what it reports, sent by the service's mailer to the local
-- Postfix (127.0.0.1:25), retried with a growing back-off for 24 hours and
-- deleted once sent (or given up). Transactional only: no newsletters.

CREATE TABLE mail_outbox (
    id          BIGSERIAL PRIMARY KEY,
    to_addr     TEXT NOT NULL,
    subject     TEXT NOT NULL,
    body_text   TEXT NOT NULL,
    body_html   TEXT NOT NULL,
    created_at  BIGINT NOT NULL,
    attempts    INTEGER NOT NULL DEFAULT 0,
    next_try_at BIGINT NOT NULL,
    last_error  TEXT
);
CREATE INDEX mail_outbox_due ON mail_outbox (next_try_at);
