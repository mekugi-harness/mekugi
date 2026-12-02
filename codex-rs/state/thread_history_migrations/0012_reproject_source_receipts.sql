-- Turn admission only needs to look up the child's prepared preload, not scan its transcript.
CREATE INDEX idx_thread_items_preload ON thread_items(thread_id)
WHERE item_type = 'functionCallOutput'
    AND json_extract(item_json, '$.namespace') = 'context'
    AND json_extract(item_json, '$.name') = 'preload';

-- Derive source receipts from retained host output and delivered mail on next read.
DELETE FROM thread_history_projection_state WHERE thread_id IN (
    SELECT DISTINCT thread_id FROM thread_items
    WHERE item_type = 'agentMail' OR
        (item_type = 'functionCallOutput' AND json_extract(item_json, '$.namespace') = 'context')
);
