-- E13-09: the OAuth authorization server's store (`cms_core::oauth::store`).
-- Codes and tokens are keyed by the SHA-256 (hex) of the secret; the secret
-- itself is never written (the record's copy is blanked). Instants are
-- nanoseconds since the Unix epoch, so revocation barriers compare exactly
-- what the crate compares (timestamptz would round to microseconds).

CREATE TABLE oauth_clients (
  client_id   text PRIMARY KEY,
  record      jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE oauth_codes (
  code_hash   text PRIMARY KEY,
  client_id   text NOT NULL,
  subject     text NOT NULL,
  record      jsonb NOT NULL,
  expires_ns  bigint NOT NULL
);
CREATE INDEX oauth_codes_client_idx ON oauth_codes (client_id);

CREATE TABLE oauth_access_tokens (
  token_hash  text PRIMARY KEY,
  client_id   text NOT NULL,
  subject     text,
  family_id   text,
  record      jsonb NOT NULL,
  expires_ns  bigint NOT NULL
);
CREATE INDEX oauth_access_tokens_client_idx ON oauth_access_tokens (client_id);
CREATE INDEX oauth_access_tokens_family_idx ON oauth_access_tokens (family_id);
CREATE INDEX oauth_access_tokens_subject_idx ON oauth_access_tokens (subject);

CREATE TABLE oauth_refresh_tokens (
  token_hash  text PRIMARY KEY,
  client_id   text NOT NULL,
  subject     text,
  family_id   text NOT NULL,
  record      jsonb NOT NULL,
  expires_ns  bigint            -- NULL: the chain has no absolute lifetime
);
CREATE INDEX oauth_refresh_tokens_client_idx ON oauth_refresh_tokens (client_id);
CREATE INDEX oauth_refresh_tokens_family_idx ON oauth_refresh_tokens (family_id);

-- What a revocation removed, so a write already in flight can't bring it back
-- (`oauth_as::RevocationBarrier`). `subject` is '' except for consent barriers.
CREATE TABLE oauth_barriers (
  kind         text NOT NULL CHECK (kind IN ('client', 'family', 'consent')),
  scope        text NOT NULL CHECK (scope <> ''),
  subject      text NOT NULL DEFAULT '',
  recorded_ns  bigint NOT NULL,
  until_ns     bigint NOT NULL,
  PRIMARY KEY (kind, scope, subject),
  CHECK ((kind = 'consent') = (subject <> ''))
);
