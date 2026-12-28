CREATE TABLE thread_external_backends (
    thread_id TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    backend_kind TEXT NOT NULL,
    remote_session_id TEXT,
    remote_response_id TEXT,
    remote_choice_id TEXT,
    account_id TEXT,
    pending_preload_json TEXT,
    backend_metadata_json TEXT,
    updated_at INTEGER NOT NULL
);

CREATE INDEX idx_thread_external_backends_kind
    ON thread_external_backends(backend_kind);
