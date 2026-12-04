-- E13-13: confirmations a destructive MCP call is waiting on (MRTR). The
-- client holds the `requestState` handle; only its SHA-256 (hex) is stored.
-- A row is single use and bound to the caller, the tool and the arguments.

CREATE TABLE mcp_confirmations (
  state_hash   text PRIMARY KEY,
  user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- The PAT, or the OAuth client, the call came from.
  token_id     uuid,
  client_id    text,
  tool         text NOT NULL,
  args_sha256  text NOT NULL,
  expires_at   timestamptz NOT NULL
);
CREATE INDEX mcp_confirmations_expires_idx ON mcp_confirmations (expires_at);
