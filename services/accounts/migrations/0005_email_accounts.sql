-- E-mail accounts (spec 9.2 H5): the account's language for its mails and
-- its password. The address itself is a sign-in identity like Google's
-- (`identities`: provider 'password', subject = the address lower-cased,
-- email = as typed), so it is unique and linked / unlinked by the same
-- rules. Only the Argon2id PHC string is kept, never the password.

ALTER TABLE accounts ADD COLUMN locale TEXT;

CREATE TABLE password_credentials (
    account     TEXT PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    phc         TEXT NOT NULL,
    changed_at  BIGINT NOT NULL,
    -- Failed sign-ins since the last good one, and the growing delay
    -- (1 s doubling, at most 15 minutes; never a hard lock).
    failed      INTEGER NOT NULL DEFAULT 0,
    next_try_at BIGINT NOT NULL DEFAULT 0
);
