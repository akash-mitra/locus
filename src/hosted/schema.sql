CREATE TABLE IF NOT EXISTS locus_tenants (
    id TEXT PRIMARY KEY,
    subject_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(subject_hash) = 32),
    vault BYTEA CHECK (octet_length(vault) BETWEEN 1 AND 8388608)
);

CREATE TABLE IF NOT EXISTS locus_sessions (
    digest BYTEA PRIMARY KEY CHECK (octet_length(digest) = 32),
    tenant_id TEXT NOT NULL REFERENCES locus_tenants(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS locus_sessions_expiry ON locus_sessions(expires_at);

-- Existing sessions stay valid and acquire profile details on the next sign-in.
ALTER TABLE locus_sessions ADD COLUMN IF NOT EXISTS display_name TEXT;
ALTER TABLE locus_sessions ADD COLUMN IF NOT EXISTS picture TEXT;

CREATE TABLE IF NOT EXISTS locus_agents (
    digest BYTEA PRIMARY KEY CHECK (octet_length(digest) = 32),
    tenant_id TEXT NOT NULL REFERENCES locus_tenants(id) ON DELETE CASCADE
);
