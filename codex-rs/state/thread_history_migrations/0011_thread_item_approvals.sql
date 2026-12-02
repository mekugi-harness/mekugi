-- Explicit decisions are independent of item completion: either can arrive first.
CREATE TABLE thread_item_approvals (
    thread_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    rollout_ordinal INTEGER NOT NULL,
    approval_json TEXT NOT NULL,
    PRIMARY KEY (thread_id, turn_id, item_id, rollout_ordinal)
);
