-- The database and rollback journal are both encrypted by SQLCipher.
CREATE TABLE dimensions (
    path TEXT PRIMARY KEY NOT NULL
) STRICT;

-- A path may be reused after deletion. A grant for an individual parameter
-- follows only its opaque identity, never a later occupant of that path.
CREATE TABLE parameters (
    id TEXT PRIMARY KEY NOT NULL,
    dimension TEXT NOT NULL REFERENCES dimensions(path),
    key TEXT NOT NULL,
    created_at TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version > 0),
    UNIQUE (dimension, key)
) STRICT;

CREATE TABLE revisions (
    parameter_id TEXT NOT NULL REFERENCES parameters(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    value TEXT NOT NULL,
    provenance TEXT NOT NULL,
    sensitive INTEGER NOT NULL CHECK(sensitive IN (0, 1)),
    valid_from TEXT,
    valid_until TEXT,
    PRIMARY KEY (parameter_id, version)
) STRICT;

CREATE TABLE agents (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    token_hash BLOB UNIQUE,
    created_at TEXT NOT NULL,
    last_used_at TEXT,
    revoked_at TEXT
) STRICT;

CREATE TABLE grants (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents(id),
    dimension TEXT NOT NULL,
    key TEXT,
    parameter_id TEXT,
    include_sensitive INTEGER NOT NULL CHECK(include_sensitive IN (0, 1)),
    created_at TEXT NOT NULL,
    expires_at TEXT,
    revoked_at TEXT,
    CHECK ((key IS NULL) = (parameter_id IS NULL))
) STRICT;

CREATE INDEX grants_by_agent ON grants(agent_id) WHERE revoked_at IS NULL;

CREATE TABLE audit (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    actor TEXT NOT NULL,
    channel TEXT NOT NULL,
    action TEXT NOT NULL,
    outcome TEXT NOT NULL,
    object_ids TEXT NOT NULL,
    count INTEGER NOT NULL
) STRICT;

PRAGMA user_version = 1;
