-- The photo wall's thumbnails (spec 14 Phase 4, 4P, Q41 (b)): up to 15 a
-- rider, 512 px a side, at most 1 MB a rider together (the service checks
-- it); the photo's summary (caption, time, score – never a rider's name)
-- as JSON. Only the rider sees them (no public URL); in the export;
-- deleted with the account.

CREATE TABLE wall_photos (
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    id      TEXT NOT NULL,
    photo   TEXT NOT NULL,
    jpeg    BYTEA NOT NULL,
    PRIMARY KEY (account, id)
);
