CREATE TABLE IF NOT EXISTS locus_tenants (
    id TEXT PRIMARY KEY,
    subject_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(subject_hash) = 32),
    vault BYTEA CHECK (octet_length(vault) BETWEEN 1 AND 8388608)
);

CREATE TABLE IF NOT EXISTS locus_sessions (
    digest BYTEA PRIMARY KEY CHECK (octet_length(digest) = 32),
    tenant_id TEXT NOT NULL REFERENCES locus_tenants(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL,
    display_name TEXT,
    picture TEXT
);

CREATE INDEX IF NOT EXISTS locus_sessions_expiry ON locus_sessions(expires_at);

-- The startup advisory lock serializes migrations. Avoid taking an exclusive
-- session-table lock on every replica restart while requests hold tenant rows.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_attribute
        WHERE attrelid = 'locus_sessions'::regclass AND attname = 'display_name' AND NOT attisdropped
    ) THEN
        ALTER TABLE locus_sessions ADD COLUMN display_name TEXT;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_attribute
        WHERE attrelid = 'locus_sessions'::regclass AND attname = 'picture' AND NOT attisdropped
    ) THEN
        ALTER TABLE locus_sessions ADD COLUMN picture TEXT;
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS locus_agents (
    digest BYTEA PRIMARY KEY CHECK (octet_length(digest) = 32),
    tenant_id TEXT NOT NULL REFERENCES locus_tenants(id) ON DELETE CASCADE
);
