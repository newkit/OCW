-- The rider's portrait (spec 9.2.1 P4): per account a random public id (the
-- files' path /p/<public id>/…, never the account id), *Show my picture* on
-- the public pages (Q6 (c): default off; in rides always shown), the helmet
-- in the picture (Q3 (c): default off), and the portrait rendered by the
-- worker: the look hash and the PNGs of 512, 128 and 64 px (about 150 KB an
-- account, in the backups). Deleted with the account.

CREATE TABLE portraits (
    account     TEXT PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    public_id   TEXT NOT NULL UNIQUE,
    show_public BOOLEAN NOT NULL DEFAULT FALSE,
    helmet      BOOLEAN NOT NULL DEFAULT FALSE,
    look_hash   TEXT,
    png_512     BYTEA,
    png_128     BYTEA,
    png_64      BYTEA,
    rendered_at BIGINT,
    render_ms   BIGINT
);
