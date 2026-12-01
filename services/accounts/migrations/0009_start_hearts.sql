-- Start hearts 1,000 (spec 14 Phase 4, 4E / 4O; the user, 2026-12-01: "give
-- him 1000 hearts as a start"): a new account's `start` entry is 1,000 ♥
-- (the apps' ocw_account_api::START_HEARTS; before: 5,000 ♥). The accounts
-- made before whose balance is below 1,000 ♥ get a one-time top-up to
-- 1,000 ♥: a `grant` with the reference 'start-top-up-1000'
-- (ocw_account_api::TOP_UP_REFERENCE), at most one per account (the unique
-- index), the cached balance raised in the same statement. Accounts with
-- 1,000 ♥ or more keep their balance; accounts whose workshop was never
-- opened get the new start when it is. Written so that running it again
-- changes nothing.

CREATE UNIQUE INDEX IF NOT EXISTS hearts_ledger_top_up_once ON hearts_ledger (account)
    WHERE reason = 'grant' AND reference = 'start-top-up-1000';

WITH topped AS (
    INSERT INTO hearts_ledger (account, delta, reason, reference, at)
    SELECT a.id, 1000 - a.hearts, 'grant', 'start-top-up-1000',
           EXTRACT(EPOCH FROM now())::BIGINT
    FROM accounts a
    WHERE a.workshop_started
      AND a.hearts < 1000
      AND NOT EXISTS (
          SELECT 1 FROM hearts_ledger l
          WHERE l.account = a.id AND l.reason = 'grant'
            AND l.reference = 'start-top-up-1000')
    RETURNING account, delta
)
UPDATE accounts SET hearts = accounts.hearts + topped.delta
FROM topped WHERE accounts.id = topped.account;
