-- V1's canonical append-only channel transcript. `body_json` is only checked
-- for well-formed JSON here; Rust validates the closed payload schema before
-- every write because SQLite cannot enforce those application-specific shapes.
CREATE TABLE channel_events (
    id TEXT PRIMARY KEY NOT NULL CHECK (
        length(id) = 36
        AND substr(id, 9, 1) = '-'
        AND substr(id, 14, 1) = '-'
        AND substr(id, 19, 1) = '-'
        AND substr(id, 24, 1) = '-'
        AND length(replace(id, '-', '')) = 32
        AND id = lower(id)
        AND id NOT GLOB '*[^0-9a-f-]*'
    ),
    channel_id TEXT NOT NULL REFERENCES channels(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(channel_id) = 36
        AND substr(channel_id, 9, 1) = '-'
        AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-'
        AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32
        AND channel_id = lower(channel_id)
        AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    seq INTEGER NOT NULL CHECK (
        typeof(seq) = 'integer'
        AND seq BETWEEN 1 AND 9223372036854775807
    ),
    author_type TEXT NOT NULL CHECK (author_type IN ('local_user', 'agent_user', 'system')),
    author_agent_user_id TEXT CHECK (
        author_agent_user_id IS NULL
        OR (
            length(author_agent_user_id) = 36
            AND substr(author_agent_user_id, 9, 1) = '-'
            AND substr(author_agent_user_id, 14, 1) = '-'
            AND substr(author_agent_user_id, 19, 1) = '-'
            AND substr(author_agent_user_id, 24, 1) = '-'
            AND length(replace(author_agent_user_id, '-', '')) = 32
            AND author_agent_user_id = lower(author_agent_user_id)
            AND author_agent_user_id NOT GLOB '*[^0-9a-f-]*'
        )
    ),
    body_json TEXT NOT NULL CHECK (typeof(body_json) = 'text' AND json_valid(body_json)),
    created_at TEXT NOT NULL CHECK (
        substr(created_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
        AND substr(created_at, 5, 1) = '-'
        AND substr(created_at, 6, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 8, 1) = '-'
        AND substr(created_at, 9, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 11, 1) = 'T'
        AND substr(created_at, 12, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 14, 1) = ':'
        AND substr(created_at, 15, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 17, 1) = ':'
        AND substr(created_at, 18, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, -6) = '+00:00'
        AND (
            length(created_at) = 25
            OR length(created_at) = 29
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                AND substr(created_at, 21, 3) <> '000'
            OR length(created_at) = 32
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(created_at, 24, 3) <> '000'
            OR length(created_at) = 35
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(created_at, 27, 3) <> '000'
        )
        AND CAST(substr(created_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
        AND CAST(substr(created_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
            WHEN CAST(substr(created_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
            WHEN CAST(substr(created_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
            WHEN CAST(substr(created_at, 1, 4) AS INTEGER) % 4 = 0
                AND (
                    CAST(substr(created_at, 1, 4) AS INTEGER) % 100 <> 0
                    OR CAST(substr(created_at, 1, 4) AS INTEGER) % 400 = 0
                ) THEN 29
            ELSE 28
        END
        AND CAST(substr(created_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
        AND CAST(substr(created_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
        AND CAST(substr(created_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
    ),
    CHECK (
        (author_type = 'agent_user' AND author_agent_user_id IS NOT NULL)
        OR (author_type IN ('local_user', 'system') AND author_agent_user_id IS NULL)
    ),
    FOREIGN KEY (channel_id, author_agent_user_id)
        REFERENCES channel_agent_members(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    UNIQUE (channel_id, seq)
);

-- This explicit descending index serves the default latest-first transcript
-- page while the unique constraint supports ascending context delivery.
CREATE INDEX channel_events_by_channel_seq_desc
    ON channel_events (channel_id, seq DESC);

-- One durable provider context for every invited agent/channel pair. The
-- membership composite foreign key prevents writes for a non-member pair.
CREATE TABLE agent_sessions (
    id TEXT PRIMARY KEY NOT NULL CHECK (
        length(id) = 36
        AND substr(id, 9, 1) = '-'
        AND substr(id, 14, 1) = '-'
        AND substr(id, 19, 1) = '-'
        AND substr(id, 24, 1) = '-'
        AND length(replace(id, '-', '')) = 32
        AND id = lower(id)
        AND id NOT GLOB '*[^0-9a-f-]*'
    ),
    channel_id TEXT NOT NULL CHECK (
        length(channel_id) = 36
        AND substr(channel_id, 9, 1) = '-'
        AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-'
        AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32
        AND channel_id = lower(channel_id)
        AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_user_id TEXT NOT NULL CHECK (
        length(agent_user_id) = 36
        AND substr(agent_user_id, 9, 1) = '-'
        AND substr(agent_user_id, 14, 1) = '-'
        AND substr(agent_user_id, 19, 1) = '-'
        AND substr(agent_user_id, 24, 1) = '-'
        AND length(replace(agent_user_id, '-', '')) = 32
        AND agent_user_id = lower(agent_user_id)
        AND agent_user_id NOT GLOB '*[^0-9a-f-]*'
    ),
    provider_session_id TEXT CHECK (
        provider_session_id IS NULL OR length(trim(provider_session_id)) > 0
    ),
    status TEXT NOT NULL CHECK (
        status IN ('idle', 'queued', 'starting', 'running', 'failed', 'needs_rebuild')
    ),
    last_delivered_seq INTEGER NOT NULL CHECK (
        typeof(last_delivered_seq) = 'integer'
        AND last_delivered_seq BETWEEN 0 AND 9223372036854775807
    ),
    last_completed_turn_seq INTEGER CHECK (
        last_completed_turn_seq IS NULL
        OR (
            typeof(last_completed_turn_seq) = 'integer'
            AND last_completed_turn_seq BETWEEN 1 AND 9223372036854775807
        )
    ),
    created_at TEXT NOT NULL CHECK (
        substr(created_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
        AND substr(created_at, 5, 1) = '-'
        AND substr(created_at, 6, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 8, 1) = '-'
        AND substr(created_at, 9, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 11, 1) = 'T'
        AND substr(created_at, 12, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 14, 1) = ':'
        AND substr(created_at, 15, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 17, 1) = ':'
        AND substr(created_at, 18, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, -6) = '+00:00'
        AND (
            length(created_at) = 25
            OR length(created_at) = 29
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                AND substr(created_at, 21, 3) <> '000'
            OR length(created_at) = 32
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(created_at, 24, 3) <> '000'
            OR length(created_at) = 35
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(created_at, 27, 3) <> '000'
        )
        AND CAST(substr(created_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
        AND CAST(substr(created_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
            WHEN CAST(substr(created_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
            WHEN CAST(substr(created_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
            WHEN CAST(substr(created_at, 1, 4) AS INTEGER) % 4 = 0
                AND (
                    CAST(substr(created_at, 1, 4) AS INTEGER) % 100 <> 0
                    OR CAST(substr(created_at, 1, 4) AS INTEGER) % 400 = 0
                ) THEN 29
            ELSE 28
        END
        AND CAST(substr(created_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
        AND CAST(substr(created_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
        AND CAST(substr(created_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
    ),
    updated_at TEXT NOT NULL CHECK (
        substr(updated_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
        AND substr(updated_at, 5, 1) = '-'
        AND substr(updated_at, 6, 2) GLOB '[0-9][0-9]'
        AND substr(updated_at, 8, 1) = '-'
        AND substr(updated_at, 9, 2) GLOB '[0-9][0-9]'
        AND substr(updated_at, 11, 1) = 'T'
        AND substr(updated_at, 12, 2) GLOB '[0-9][0-9]'
        AND substr(updated_at, 14, 1) = ':'
        AND substr(updated_at, 15, 2) GLOB '[0-9][0-9]'
        AND substr(updated_at, 17, 1) = ':'
        AND substr(updated_at, 18, 2) GLOB '[0-9][0-9]'
        AND substr(updated_at, -6) = '+00:00'
        AND (
            length(updated_at) = 25
            OR length(updated_at) = 29
                AND substr(updated_at, 20, 1) = '.'
                AND substr(updated_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                AND substr(updated_at, 21, 3) <> '000'
            OR length(updated_at) = 32
                AND substr(updated_at, 20, 1) = '.'
                AND substr(updated_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(updated_at, 24, 3) <> '000'
            OR length(updated_at) = 35
                AND substr(updated_at, 20, 1) = '.'
                AND substr(updated_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(updated_at, 27, 3) <> '000'
        )
        AND CAST(substr(updated_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
        AND CAST(substr(updated_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
            WHEN CAST(substr(updated_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
            WHEN CAST(substr(updated_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
            WHEN CAST(substr(updated_at, 1, 4) AS INTEGER) % 4 = 0
                AND (
                    CAST(substr(updated_at, 1, 4) AS INTEGER) % 100 <> 0
                    OR CAST(substr(updated_at, 1, 4) AS INTEGER) % 400 = 0
                ) THEN 29
            ELSE 28
        END
        AND CAST(substr(updated_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
        AND CAST(substr(updated_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
        AND CAST(substr(updated_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
    ),
    UNIQUE (channel_id, agent_user_id),
    FOREIGN KEY (channel_id, agent_user_id)
        REFERENCES channel_agent_members(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

-- Durable requests for one session. State transitions and timestamp values are
-- written explicitly by the application; this table does not hide them behind
-- defaults.
CREATE TABLE agent_jobs (
    id TEXT PRIMARY KEY NOT NULL CHECK (
        length(id) = 36
        AND substr(id, 9, 1) = '-'
        AND substr(id, 14, 1) = '-'
        AND substr(id, 19, 1) = '-'
        AND substr(id, 24, 1) = '-'
        AND length(replace(id, '-', '')) = 32
        AND id = lower(id)
        AND id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_session_id TEXT NOT NULL REFERENCES agent_sessions(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(agent_session_id) = 36
        AND substr(agent_session_id, 9, 1) = '-'
        AND substr(agent_session_id, 14, 1) = '-'
        AND substr(agent_session_id, 19, 1) = '-'
        AND substr(agent_session_id, 24, 1) = '-'
        AND length(replace(agent_session_id, '-', '')) = 32
        AND agent_session_id = lower(agent_session_id)
        AND agent_session_id NOT GLOB '*[^0-9a-f-]*'
    ),
    trigger_event_seq INTEGER NOT NULL CHECK (
        typeof(trigger_event_seq) = 'integer'
        AND trigger_event_seq BETWEEN 1 AND 9223372036854775807
    ),
    status TEXT NOT NULL CHECK (
        status IN ('queued', 'starting', 'running', 'completed', 'interrupted', 'failed')
    ),
    attempt_count INTEGER NOT NULL CHECK (
        typeof(attempt_count) = 'integer'
        AND attempt_count BETWEEN 0 AND 4294967295
    ),
    failure_json TEXT CHECK (
        failure_json IS NULL OR (typeof(failure_json) = 'text' AND json_valid(failure_json))
    ),
    started_at TEXT CHECK (
        started_at IS NULL OR (
            substr(started_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
            AND substr(started_at, 5, 1) = '-'
            AND substr(started_at, 6, 2) GLOB '[0-9][0-9]'
            AND substr(started_at, 8, 1) = '-'
            AND substr(started_at, 9, 2) GLOB '[0-9][0-9]'
            AND substr(started_at, 11, 1) = 'T'
            AND substr(started_at, 12, 2) GLOB '[0-9][0-9]'
            AND substr(started_at, 14, 1) = ':'
            AND substr(started_at, 15, 2) GLOB '[0-9][0-9]'
            AND substr(started_at, 17, 1) = ':'
            AND substr(started_at, 18, 2) GLOB '[0-9][0-9]'
            AND substr(started_at, -6) = '+00:00'
            AND (
                length(started_at) = 25
                OR length(started_at) = 29
                    AND substr(started_at, 20, 1) = '.'
                    AND substr(started_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                    AND substr(started_at, 21, 3) <> '000'
                OR length(started_at) = 32
                    AND substr(started_at, 20, 1) = '.'
                    AND substr(started_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                    AND substr(started_at, 24, 3) <> '000'
                OR length(started_at) = 35
                    AND substr(started_at, 20, 1) = '.'
                    AND substr(started_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                    AND substr(started_at, 27, 3) <> '000'
            )
            AND CAST(substr(started_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
            AND CAST(substr(started_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
                WHEN CAST(substr(started_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
                WHEN CAST(substr(started_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
                WHEN CAST(substr(started_at, 1, 4) AS INTEGER) % 4 = 0
                    AND (
                        CAST(substr(started_at, 1, 4) AS INTEGER) % 100 <> 0
                        OR CAST(substr(started_at, 1, 4) AS INTEGER) % 400 = 0
                    ) THEN 29
                ELSE 28
            END
            AND CAST(substr(started_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
            AND CAST(substr(started_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
            AND CAST(substr(started_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
        )
    ),
    finished_at TEXT CHECK (
        finished_at IS NULL OR (
            substr(finished_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
            AND substr(finished_at, 5, 1) = '-'
            AND substr(finished_at, 6, 2) GLOB '[0-9][0-9]'
            AND substr(finished_at, 8, 1) = '-'
            AND substr(finished_at, 9, 2) GLOB '[0-9][0-9]'
            AND substr(finished_at, 11, 1) = 'T'
            AND substr(finished_at, 12, 2) GLOB '[0-9][0-9]'
            AND substr(finished_at, 14, 1) = ':'
            AND substr(finished_at, 15, 2) GLOB '[0-9][0-9]'
            AND substr(finished_at, 17, 1) = ':'
            AND substr(finished_at, 18, 2) GLOB '[0-9][0-9]'
            AND substr(finished_at, -6) = '+00:00'
            AND (
                length(finished_at) = 25
                OR length(finished_at) = 29
                    AND substr(finished_at, 20, 1) = '.'
                    AND substr(finished_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                    AND substr(finished_at, 21, 3) <> '000'
                OR length(finished_at) = 32
                    AND substr(finished_at, 20, 1) = '.'
                    AND substr(finished_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                    AND substr(finished_at, 24, 3) <> '000'
                OR length(finished_at) = 35
                    AND substr(finished_at, 20, 1) = '.'
                    AND substr(finished_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                    AND substr(finished_at, 27, 3) <> '000'
            )
            AND CAST(substr(finished_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
            AND CAST(substr(finished_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
                WHEN CAST(substr(finished_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
                WHEN CAST(substr(finished_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
                WHEN CAST(substr(finished_at, 1, 4) AS INTEGER) % 4 = 0
                    AND (
                        CAST(substr(finished_at, 1, 4) AS INTEGER) % 100 <> 0
                        OR CAST(substr(finished_at, 1, 4) AS INTEGER) % 400 = 0
                    ) THEN 29
                ELSE 28
            END
            AND CAST(substr(finished_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
            AND CAST(substr(finished_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
            AND CAST(substr(finished_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
        )
    ),
    created_at TEXT NOT NULL CHECK (
        substr(created_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
        AND substr(created_at, 5, 1) = '-'
        AND substr(created_at, 6, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 8, 1) = '-'
        AND substr(created_at, 9, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 11, 1) = 'T'
        AND substr(created_at, 12, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 14, 1) = ':'
        AND substr(created_at, 15, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, 17, 1) = ':'
        AND substr(created_at, 18, 2) GLOB '[0-9][0-9]'
        AND substr(created_at, -6) = '+00:00'
        AND (
            length(created_at) = 25
            OR length(created_at) = 29
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                AND substr(created_at, 21, 3) <> '000'
            OR length(created_at) = 32
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(created_at, 24, 3) <> '000'
            OR length(created_at) = 35
                AND substr(created_at, 20, 1) = '.'
                AND substr(created_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(created_at, 27, 3) <> '000'
        )
        AND CAST(substr(created_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
        AND CAST(substr(created_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
            WHEN CAST(substr(created_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
            WHEN CAST(substr(created_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
            WHEN CAST(substr(created_at, 1, 4) AS INTEGER) % 4 = 0
                AND (
                    CAST(substr(created_at, 1, 4) AS INTEGER) % 100 <> 0
                    OR CAST(substr(created_at, 1, 4) AS INTEGER) % 400 = 0
                ) THEN 29
            ELSE 28
        END
        AND CAST(substr(created_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
        AND CAST(substr(created_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
        AND CAST(substr(created_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
    )
);

-- Queued jobs deliberately remain unlimited. Only a session's starting or
-- running job occupies the durable execution slot.
CREATE UNIQUE INDEX agent_jobs_one_executing_per_session
    ON agent_jobs (agent_session_id)
    WHERE status IN ('starting', 'running');
