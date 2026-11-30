-- The links mailed by the accounts service (spec 9.2 H5): confirm an
-- address (a sign-up: 24 hours; adding a password to an account), reset a
-- password (1 hour). Only the token's SHA-256 is kept; single use. A
-- pending sign-up is a row here (account NULL, the rider name and the
-- password's hash in `data`), not an account: it is forgotten after 48
-- hours.

CREATE TABLE email_tokens (
    hash       TEXT PRIMARY KEY,
    purpose    TEXT NOT NULL CHECK (purpose IN ('confirm', 'reset', 'link')),
    account    TEXT REFERENCES accounts (id) ON DELETE CASCADE,
    email      TEXT NOT NULL,
    email_key  TEXT NOT NULL,
    data       JSONB NOT NULL DEFAULT '{}',
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    used       BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE INDEX email_tokens_created ON email_tokens (created_at);
CREATE INDEX email_tokens_account ON email_tokens (account);
