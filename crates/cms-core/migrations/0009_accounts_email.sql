-- M1 email and accounts: E09b (delivery, dead-letter, log) and E02-07..09
-- (password reset, registration, users admin). Expand-only: the two CHECK
-- constraints below are dropped and re-added in one statement each, and only
-- ever widen.

-- E09b-03/04: a dead-letter status, attempt counts, a per-message idempotency
-- key and the rendered subject. Rendered bodies are kept only for captured
-- email (the dev/test mailbox); sent email keeps the subject only.
ALTER TABLE emails
  DROP CONSTRAINT emails_status_check,
  ADD CONSTRAINT emails_status_check
      CHECK (status IN ('queued', 'sent', 'captured', 'failed', 'dead')),
  ADD COLUMN idempotency_key text,
  ADD COLUMN attempts        integer NOT NULL DEFAULT 0,
  ADD COLUMN subject         text,
  ADD COLUMN body_text       text,
  ADD COLUMN body_html       text,
  ADD COLUMN updated_at      timestamptz NOT NULL DEFAULT now();
CREATE UNIQUE INDEX emails_idempotency_key ON emails (idempotency_key)
  WHERE idempotency_key IS NOT NULL;

-- E02-05/E02-08: the five WordPress-like roles. Registration creates
-- subscribers; contributor is reserved for E02-05's permission sets.
ALTER TABLE users
  DROP CONSTRAINT users_role_check,
  ADD CONSTRAINT users_role_check
      CHECK (role IN ('admin', 'editor', 'author', 'contributor', 'subscriber')),
  -- active: may log in. unverified: registered, email not confirmed yet.
  -- deactivated: may not log in; sessions and PATs were revoked.
  ADD COLUMN status text NOT NULL DEFAULT 'active'
      CHECK (status IN ('active', 'unverified', 'deactivated')),
  ADD COLUMN email_verified_at timestamptz,
  ADD COLUMN deactivated_at    timestamptz;

-- E02-07/08/09: single-use emailed tokens (password reset, email
-- verification, invitations). Only the SHA-256 of the token is stored.
CREATE TABLE account_tokens (
  token_hash  text PRIMARY KEY,
  user_id     uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  purpose     text NOT NULL CHECK (purpose IN ('reset', 'verify', 'invite')),
  expires_at  timestamptz NOT NULL,
  used_at     timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX account_tokens_user_idx ON account_tokens (user_id, purpose);
