-- Two ways in that are not the identity provider: a browser that another
-- browser signs in, and a read-only URL a visiting model recites.
--
-- Neither table carries anything a request could replay from a database dump:
-- the device secret, the device code and the agent phrase are all stored as a
-- SHA-256 hash, and the phrase itself is re-derived from its seed and the
-- session key rather than kept. The code and the phrase are short on purpose
-- — a human types one, a model repeats the other — so they are capabilities
-- with an expiry, not passwords.

CREATE TABLE device_logins (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    -- The browser's cookie value and the code on the screen, both hashed:
    -- a row is only useful to the request that already holds one of them.
    secret_hash BYTEA NOT NULL UNIQUE,
    code_hash   BYTEA NOT NULL UNIQUE,
    status      TEXT NOT NULL DEFAULT 'pending'
                CHECK (status IN ('pending', 'approved', 'consumed')),
    -- What the asking browser says it is, so the approver can tell a phone
    -- from a laptop. Never trusted for anything but display.
    user_agent  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL,
    approved_at TIMESTAMPTZ,
    approved_by UUID REFERENCES users (id) ON DELETE CASCADE,
    consumed_at TIMESTAMPTZ,
    -- An approved login names the person it signs in and nothing else can.
    CHECK (status = 'pending' OR approved_by IS NOT NULL),
    CHECK (status <> 'approved' OR approved_at IS NOT NULL)
);

-- The sweep deletes by expiry; the status poll looks up by secret hash and
-- the approval by code hash, both through the unique indexes above.
CREATE INDEX device_logins_expires_idx ON device_logins (expires_at);

-- Per-action, per-minute counters. In Postgres rather than in memory so a
-- rolling deploy does not hand an attacker a fresh budget; the primary key is
-- the whole lookup.
CREATE TABLE login_rate_limits (
    action       TEXT NOT NULL,
    key          TEXT NOT NULL,
    window_start TIMESTAMPTZ NOT NULL,
    count        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (action, key, window_start)
);

CREATE INDEX login_rate_limits_window_idx ON login_rate_limits (window_start);

-- A read-only capability for one person's agent pages. The phrase is the key;
-- only its hash is here, and the seed it is derived from is useless without
-- the service's session key (see the server's `phrase` module).
CREATE TABLE agent_phrases (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id     UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    phrase_hash BYTEA NOT NULL UNIQUE,
    -- The random half of the derivation. Recomputing the phrase from
    -- user_id + seed needs the key the service holds at runtime.
    seed        BYTEA NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL,
    revoked_at  TIMESTAMPTZ
);

-- A person's current phrase, and the sweep of expired ones.
CREATE INDEX agent_phrases_user_idx ON agent_phrases (user_id, created_at DESC);
CREATE INDEX agent_phrases_expires_idx ON agent_phrases (expires_at);
