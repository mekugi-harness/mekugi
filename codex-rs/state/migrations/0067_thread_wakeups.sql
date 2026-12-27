CREATE TABLE thread_wakeups (
    id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    due_ms INTEGER NOT NULL,
    ready_ms INTEGER NOT NULL,
    reason TEXT,
    scope TEXT NOT NULL
);
CREATE INDEX thread_wakeups_ready ON thread_wakeups(ready_ms);
CREATE INDEX thread_wakeups_owner ON thread_wakeups(thread_id);

CREATE TRIGGER cancel_archived_wakeups AFTER UPDATE OF archived ON threads
WHEN NEW.archived = 1
BEGIN
    DELETE FROM thread_wakeups WHERE thread_id = NEW.id;
END;
