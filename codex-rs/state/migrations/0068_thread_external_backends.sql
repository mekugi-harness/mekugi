-- Remote cursor only. Native history owns reload selections and all content.
CREATE TABLE thread_external_backends (
    thread_id TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL,
    workspace_context INTEGER NOT NULL,
    cursor TEXT CHECK (cursor IS NULL OR json_valid(cursor))
);
