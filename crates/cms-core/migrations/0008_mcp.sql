-- E13: MCP personal access tokens. A token is `wrpat_` + 256 random bits; only
-- its SHA-256 is stored (high entropy, so a slow hash adds nothing; S5). The
-- plaintext is shown once at creation.
CREATE TABLE mcp_tokens (
  id            uuid PRIMARY KEY,
  user_id       uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name          text NOT NULL,
  token_hash    text NOT NULL UNIQUE,     -- SHA-256 (hex) of the whole token
  hint          text NOT NULL,            -- last 4 characters, to tell tokens apart
  -- The most the token can do: never above the user's role at creation, and
  -- capped by the user's current role on every request.
  role          text NOT NULL CHECK (role IN ('admin', 'editor', 'author')),
  scopes        text[] NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  expires_at    timestamptz NOT NULL,
  last_used_at  timestamptz,
  revoked_at    timestamptz
);
CREATE INDEX mcp_tokens_user_id_idx ON mcp_tokens (user_id);

-- MCP calls are audit rows (`action = 'mcp.call'`); the admin lists them.
CREATE INDEX audit_log_action_at_idx ON audit_log (action, at DESC);
