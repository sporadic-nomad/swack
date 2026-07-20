-- Deleted agent configurations remain in SQLite so their immutable channel
-- history and session references remain valid, but are excluded from active use.
ALTER TABLE agent_users
    ADD COLUMN is_deleted INTEGER NOT NULL DEFAULT 0 CHECK (is_deleted IN (0, 1));

CREATE INDEX agent_users_active_by_created_at
    ON agent_users (is_deleted, created_at ASC, id ASC);
