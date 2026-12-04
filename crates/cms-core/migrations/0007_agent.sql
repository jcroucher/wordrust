-- The AI agent (M0.5 group G, E12): change requests grow the agent's state
-- machine, the plan and the review data; agent runs hold the conversation;
-- every transition is an event; every model call is metered. Expand-only.

-- E12-03. `status` stays free text (the state machine lives in
-- cms_core::agent, which rejects illegal transitions): open (manual) | intake |
-- planned | plan_approved | implementing | checks | ready | approved | merged |
-- released | monitored | failed | interrupted | discarded | rolled_back.
ALTER TABLE change_requests
  ADD COLUMN source            text NOT NULL DEFAULT 'manual',  -- manual | chat | mcp
  ADD COLUMN request           text,          -- what the user asked for
  ADD COLUMN plan              jsonb,         -- plan_submit input, plus the builder's estimate
  ADD COLUMN summary           text,          -- cr_submit summary (the merge message)
  ADD COLUMN review            jsonb,         -- changed files, checks summary, preview
  ADD COLUMN failure           text,          -- why it failed / stopped
  ADD COLUMN interrupted_from  text,          -- the state to resume into (E09d-04)
  ADD COLUMN agent             text,          -- e.g. wordrust-builder/0.1.0
  ADD COLUMN model             text,          -- provider/model id
  ADD COLUMN merged_sha        text,
  ADD COLUMN release_id        uuid;
CREATE INDEX change_requests_status ON change_requests (status, updated_at DESC);

-- One conversation per change request. `messages` is append-only (Anthropic
-- thinking blocks are only valid echoed back unchanged); the builder persists
-- after every model turn and every tool call, so a restart resumes from the
-- last step (E09d-04).
CREATE TABLE agent_runs (
  id                 uuid PRIMARY KEY,
  change_request_id  text NOT NULL UNIQUE REFERENCES change_requests(id) ON DELETE CASCADE,
  provider           text NOT NULL,
  model              text NOT NULL,
  state              text NOT NULL DEFAULT 'idle'
                     CHECK (state IN ('idle', 'running', 'waiting', 'done', 'failed')),
  system             text NOT NULL,             -- the system prompt with its context, fixed per run
  context            jsonb NOT NULL DEFAULT '[]', -- what the context contained: [{name, tokens}]
  messages           jsonb NOT NULL DEFAULT '[]',
  partial            jsonb NOT NULL DEFAULT '[]', -- tool results of the last turn so far
  pending            jsonb,                     -- the human answer the run waits for
  iterations         integer NOT NULL DEFAULT 0, -- build_run / checks_run / gate runs
  turns              integer NOT NULL DEFAULT 0, -- model calls
  questions          integer NOT NULL DEFAULT 0, -- user_ask questions asked
  error              text,
  created_at         timestamptz NOT NULL DEFAULT now(),
  updated_at         timestamptz NOT NULL DEFAULT now()
);

-- The change request's timeline: transitions, chat messages, tool calls.
CREATE TABLE change_request_events (
  id                 bigserial PRIMARY KEY,
  change_request_id  text NOT NULL REFERENCES change_requests(id) ON DELETE CASCADE,
  actor              uuid REFERENCES users(id) ON DELETE SET NULL,  -- NULL: the agent or the system
  kind               text NOT NULL,              -- transition | message | tool | note
  from_status        text,
  to_status          text,
  data               jsonb NOT NULL DEFAULT '{}',
  created_at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX change_request_events_cr ON change_request_events (change_request_id, id);

-- E12-01: one row per model call.
CREATE TABLE ai_usage (
  id                 uuid PRIMARY KEY,
  change_request_id  text REFERENCES change_requests(id) ON DELETE SET NULL,
  agent_run_id       uuid REFERENCES agent_runs(id) ON DELETE SET NULL,
  provider           text NOT NULL,
  model              text NOT NULL,
  role               text NOT NULL,               -- planner | coder | chat | reader
  input_tokens       bigint NOT NULL DEFAULT 0,
  output_tokens      bigint NOT NULL DEFAULT 0,
  cache_read_tokens  bigint NOT NULL DEFAULT 0,
  cache_write_tokens bigint NOT NULL DEFAULT 0,
  cost_micros        bigint,                      -- NULL: no price for the model
  created_at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ai_usage_cr ON ai_usage (change_request_id);
