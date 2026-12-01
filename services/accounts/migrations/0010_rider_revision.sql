-- Rider revisions (spec 9.2.1 P3): a counter raised with every save of the
-- account's rider, sent as the ETag of GET /account/rider; a PUT with
-- If-Match of an older revision is refused (412 stale) and the app merges
-- field by field. Riders saved before start at revision 1.

ALTER TABLE riders ADD COLUMN IF NOT EXISTS revision BIGINT NOT NULL DEFAULT 1;
