CREATE TABLE IF NOT EXISTS schema_metadata (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL
);
INSERT INTO schema_metadata (id, version)
VALUES (1, 8) ON CONFLICT (id) DO NOTHING;

CREATE TABLE IF NOT EXISTS threads (
    account_id TEXT NOT NULL,
    id TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    fragment_count BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, id)
);

CREATE TABLE IF NOT EXISTS fragments (
    account_id TEXT NOT NULL,
    id TEXT NOT NULL,
    content TEXT NOT NULL,
    content_type TEXT DEFAULT '',
    input_type TEXT NOT NULL DEFAULT 'text',
    title TEXT DEFAULT '',
    tags JSONB NOT NULL DEFAULT '[]',
    entities JSONB NOT NULL DEFAULT '[]',
    enrichment_status TEXT DEFAULT 'pending',
    enrichment_error TEXT DEFAULT '',
    thread_id TEXT,
    sentiment TEXT DEFAULT '',
    has_todo BOOLEAN NOT NULL DEFAULT FALSE,
    has_time_info BOOLEAN NOT NULL DEFAULT FALSE,
    confidence DOUBLE PRECISION DEFAULT 0.0,
    spine_analysis_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    audio_url TEXT DEFAULT '',
    image_url TEXT DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (account_id, id),
    FOREIGN KEY (account_id, thread_id)
        REFERENCES threads(account_id, id) ON DELETE RESTRICT
);

-- Existing v5/v6 records start at version 1. Pending rows are immediately eligible.
ALTER TABLE fragments
    ADD COLUMN IF NOT EXISTS revision BIGINT NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS content_version BIGINT NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS enrichment_attempts INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS enrichment_token TEXT,
    ADD COLUMN IF NOT EXISTS enrichment_until TIMESTAMPTZ NOT NULL DEFAULT '-infinity';
-- Order snapshots for every writer, including thread merges and background AI.
-- Acquiring or renewing an internal job lease alone is not a visible change.
CREATE OR REPLACE FUNCTION bump_fragment_revision() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    private_fields text[] := ARRAY['enrichment_attempts','enrichment_until','enrichment_token'];
BEGIN
    IF (to_jsonb(NEW) - private_fields) IS DISTINCT FROM (to_jsonb(OLD) - private_fields) THEN
        NEW.revision := OLD.revision + 1;
    END IF;
    RETURN NEW;
END;
$$;
CREATE OR REPLACE TRIGGER fragment_revision BEFORE UPDATE ON fragments
    FOR EACH ROW EXECUTE FUNCTION bump_fragment_revision();

CREATE INDEX IF NOT EXISTS idx_fragments_pending
    ON fragments(enrichment_until, created_at) WHERE enrichment_status='pending';

CREATE TABLE IF NOT EXISTS summaries (
    account_id TEXT NOT NULL,
    id TEXT NOT NULL,
    type TEXT NOT NULL,
    date_range_start TEXT NOT NULL,
    date_range_end TEXT NOT NULL,
    content TEXT DEFAULT '',
    source_hash TEXT DEFAULT '',
    fragment_count BIGINT NOT NULL DEFAULT 0,
    updated_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (account_id, id),
    UNIQUE (account_id, type, date_range_start)
);

ALTER TABLE summaries
    ADD COLUMN IF NOT EXISTS trigger_reason TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS spine_ids JSONB NOT NULL DEFAULT '[]',
    ADD COLUMN IF NOT EXISTS title TEXT NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS memory_checkpoints (
    account_id TEXT NOT NULL PRIMARY KEY,
    last_fragment_at TIMESTAMPTZ NOT NULL DEFAULT '-infinity',
    last_checked_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_reflection_at TIMESTAMPTZ NOT NULL DEFAULT '-infinity'
);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    account_id TEXT NOT NULL,
    key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (account_id, key)
);

CREATE INDEX IF NOT EXISTS idx_fragments_account_created
    ON fragments(account_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_fragments_account_thread
    ON fragments(account_id, thread_id, created_at);
CREATE INDEX IF NOT EXISTS idx_threads_account_updated
    ON threads(account_id, updated_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_summaries_account_type_date
    ON summaries(account_id, type, date_range_start DESC);
CREATE INDEX IF NOT EXISTS idx_idempotency_account_created
    ON idempotency_keys(account_id, created_at DESC);

CREATE TABLE IF NOT EXISTS spine_workspaces (
    account_id TEXT NOT NULL PRIMARY KEY,
    revision BIGINT NOT NULL,
    state JSON NOT NULL
);
CREATE TABLE IF NOT EXISTS spine_messages (
    account_id TEXT NOT NULL,
    id TEXT NOT NULL,
    spine_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
    content TEXT NOT NULL,
    evidence JSONB NOT NULL DEFAULT '[]',
    analysis_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (account_id, id)
);
CREATE INDEX IF NOT EXISTS idx_spine_messages_account_spine
    ON spine_messages(account_id, spine_id, created_at);
CREATE INDEX IF NOT EXISTS idx_summaries_account_created ON summaries(account_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS fragment_media (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    fragment_id TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('image', 'audio')),
    object_key TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL,
    sha256 TEXT NOT NULL,
    width INTEGER,
    height INTEGER,
    duration_ms INTEGER,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    FOREIGN KEY (account_id, fragment_id)
        REFERENCES fragments(account_id, id) ON DELETE SET NULL
);
CREATE INDEX IF NOT EXISTS idx_fragment_media_fragment
    ON fragment_media(account_id, fragment_id, sort_order);

CREATE TABLE IF NOT EXISTS asr_utterances (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    fragment_id TEXT,
    audio_object_key TEXT NOT NULL DEFAULT '',
    audio_codec TEXT NOT NULL,
    sample_rate INTEGER NOT NULL DEFAULT 16000,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    audio_bytes INTEGER NOT NULL DEFAULT 0,
    entry_mode TEXT NOT NULL CHECK (entry_mode IN ('streaming', 'batch')),
    streaming_model TEXT NOT NULL DEFAULT '',
    streaming_text TEXT,
    batch_model TEXT NOT NULL DEFAULT '',
    batch_text TEXT,
    segments JSONB NOT NULL DEFAULT '[]',
    metrics JSONB NOT NULL DEFAULT '{}',
    initial_text TEXT NOT NULL DEFAULT '',
    final_text TEXT,
    post_save_text TEXT,
    was_edited BOOLEAN,
    cer DOUBLE PRECISION,
    outcome TEXT NOT NULL DEFAULT 'pending' CHECK (outcome IN ('pending', 'submitted', 'discarded')),
    multi_clip BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    submitted_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_asr_utterances_account_time
    ON asr_utterances(account_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_asr_utterances_fragment
    ON asr_utterances(account_id, fragment_id);

CREATE TABLE IF NOT EXISTS media_cleanup (
    object_key TEXT PRIMARY KEY,
    uploading BOOLEAN NOT NULL DEFAULT FALSE,
    retry_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_media_cleanup_retry ON media_cleanup(retry_at);

-- Keep deleted sources out of every active read, search, and AI worker.
CREATE TABLE IF NOT EXISTS afterthoughts (
    account_id TEXT NOT NULL,
    token TEXT NOT NULL,
    fragment_id TEXT NOT NULL,
    source JSONB NOT NULL,
    attachments JSONB NOT NULL,
    deleted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY(account_id, token),
    UNIQUE(account_id, fragment_id)
);
CREATE INDEX IF NOT EXISTS afterthoughts_expiry ON afterthoughts(deleted_at);
