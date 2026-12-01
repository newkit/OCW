-- The account page's web sessions (spec 9.2 H6): a sign-in on the website
-- (/id/account) keeps a random 256-bit id in the cookie
-- `__Host-ocw_session`; only its SHA-256 is stored here. A session ends
-- when unused for `tokens.web_idle_s` (last_seen), at `expires_at` (its
-- sign-in plus `tokens.web_max_s`), on sign-out, "sign out everywhere", a
-- new password and with the account. `auth_time` is the last sign-in
-- (deleting the account wants one at most 15 minutes old); `label` the
-- browser's short name ("Firefox on Linux") – no address, no place.
-- The signed-in apps of the sessions list are the refresh-token families
-- (refresh_tokens: family_created, the newest created_at, client_id), so
-- they need no new column.

CREATE TABLE web_sessions (
    hash       TEXT PRIMARY KEY,
    account    TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    created_at BIGINT NOT NULL,
    last_seen  BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    auth_time  BIGINT NOT NULL,
    label      TEXT NOT NULL
);
CREATE INDEX web_sessions_account ON web_sessions (account);
CREATE INDEX web_sessions_last_seen ON web_sessions (last_seen);
