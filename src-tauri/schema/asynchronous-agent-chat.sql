-- Complete current schema for a new asynchronous-agent-chat database.
-- This source file is executed once, only after Swack creates a missing
-- database file. Existing files are assumed current and are not altered.
--
-- UUID values use the lowercase canonical 8-4-4-4-12 representation. Timestamps
-- use SQLx's UTC SQLite representation: seconds plus an optional nonzero
-- 3/6/9-digit fractional part, followed by +00:00. The strftime comparison
-- rejects SQLite's otherwise permissive calendar-date normalization.

CREATE TABLE agent_users (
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
    display_name TEXT NOT NULL CHECK (typeof(display_name) = 'text' AND length(trim(display_name)) > 0),
    provider TEXT NOT NULL CHECK (provider = 'codex'),
    model TEXT NOT NULL CHECK (typeof(model) = 'text' AND length(trim(model)) > 0),
    instructions TEXT NOT NULL CHECK (typeof(instructions) = 'text' AND length(trim(instructions)) > 0),
    -- Rust trims and enforces the protocol byte limit before writing. Keep this
    -- boundary check too so raw SQLite callers cannot publish an unusable role.
    role_summary TEXT NOT NULL CHECK (
        typeof(role_summary) = 'text'
        AND length(trim(role_summary)) > 0
        AND length(CAST(role_summary AS BLOB)) <= 160
    ),
    is_deleted INTEGER NOT NULL DEFAULT 0 CHECK (is_deleted IN (0, 1)),
    created_at TEXT NOT NULL CHECK (
        typeof(created_at) = 'text'
        AND substr(created_at, -6) = '+00:00'
        AND (
            length(created_at) = 25
            OR (length(created_at) = 29 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 3) <> '000')
            OR (length(created_at) = 32 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 6) <> '000000')
            OR (length(created_at) = 35 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 9) <> '000000000')
        )
        AND (
            strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 19)) = substr(created_at, 1, 19)
            OR (
                substr(created_at, 18, 2) = '60'
                AND strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 17) || '59') = substr(created_at, 1, 17) || '59'
            )
        )
    )
);

-- Agent profiles are immutable in this prototype. Deactivation is a separate
-- flag, so it remains possible to retain historical author references.
CREATE TRIGGER agent_users_role_summary_is_immutable
BEFORE UPDATE OF role_summary ON agent_users
WHEN NEW.role_summary IS NOT OLD.role_summary
BEGIN
    SELECT RAISE(ABORT, 'agent role summaries are immutable');
END;

CREATE INDEX agent_users_active_by_created_at
    ON agent_users (is_deleted, created_at ASC, id ASC);

CREATE TABLE channels (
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
    name TEXT NOT NULL CHECK (typeof(name) = 'text' AND length(trim(name)) > 0),
    -- NULL is reserved for a direct message without a selected project. A
    -- non-null value must satisfy the syntax-only normalized-path contract.
    working_directory TEXT CHECK (
        working_directory IS NULL OR (
            (
                substr(working_directory, 1, 1) = '/'
                AND instr(working_directory, '//') = 0
                AND instr(working_directory, '/./') = 0
                AND instr(working_directory, '/../') = 0
                AND substr(working_directory, -2) <> '/.'
                AND substr(working_directory, -3) <> '/..'
                AND (working_directory = '/' OR substr(working_directory, -1) <> '/')
            )
            OR (
                substr(working_directory, 1, 4) = (char(92) || char(92) || '?' || char(92))
                AND substr(working_directory, 5, 1) GLOB '[A-Za-z]'
                AND substr(working_directory, 6, 2) = (':' || char(92))
                AND (
                    length(working_directory) = 7
                    OR (
                        length(working_directory) > 7
                        AND substr(working_directory, 8, 1) <> char(92)
                        AND instr(substr(working_directory, 8), '/') = 0
                        AND instr(substr(working_directory, 8), char(92) || char(92)) = 0
                        AND instr(char(92) || substr(working_directory, 8) || char(92), char(92) || '.' || char(92)) = 0
                        AND instr(char(92) || substr(working_directory, 8) || char(92), char(92) || '..' || char(92)) = 0
                        AND substr(working_directory, -1) <> char(92)
                    )
                )
            )
            OR (
                substr(working_directory, 1, 8) = (char(92) || char(92) || '?' || char(92) || 'UNC' || char(92))
                AND instr(substr(working_directory, 9), char(92)) > 1
                AND length(substr(substr(working_directory, 9), instr(substr(working_directory, 9), char(92)) + 1)) > 0
                AND instr(substr(working_directory, 9), '/') = 0
                AND instr(substr(working_directory, 9), char(92) || char(92)) = 0
                AND instr(char(92) || substr(working_directory, 9) || char(92), char(92) || '.' || char(92)) = 0
                AND instr(char(92) || substr(working_directory, 9) || char(92), char(92) || '..' || char(92)) = 0
                -- A verbatim UNC share root may end in its single share
                -- separator (\\?\UNC\server\share\). Deeper paths must not
                -- carry a trailing separator.
                AND (
                    substr(working_directory, -1) <> char(92)
                    OR instr(
                        substr(
                            substr(working_directory, 9),
                            instr(substr(working_directory, 9), char(92)) + 1
                        ),
                        char(92)
                    ) = length(
                        substr(
                            substr(working_directory, 9),
                            instr(substr(working_directory, 9), char(92)) + 1
                        )
                    )
                )
            )
        )
    ),
    consecutive_agent_message_count INTEGER NOT NULL DEFAULT 0 CHECK (
        typeof(consecutive_agent_message_count) = 'integer'
        AND consecutive_agent_message_count BETWEEN 0 AND 10
    ),
    participant_directory_version INTEGER NOT NULL DEFAULT 0 CHECK (
        typeof(participant_directory_version) = 'integer'
        AND participant_directory_version BETWEEN 0 AND 9223372036854775807
    ),
    created_at TEXT NOT NULL CHECK (
        typeof(created_at) = 'text' AND substr(created_at, -6) = '+00:00'
        AND (length(created_at) = 25 OR (length(created_at) = 29 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 3) <> '000') OR (length(created_at) = 32 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 6) <> '000000') OR (length(created_at) = 35 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 19)) = substr(created_at, 1, 19) OR (substr(created_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 17) || '59') = substr(created_at, 1, 17) || '59'))
    ),
    updated_at TEXT NOT NULL CHECK (
        typeof(updated_at) = 'text' AND substr(updated_at, -6) = '+00:00'
        AND (length(updated_at) = 25 OR (length(updated_at) = 29 AND substr(updated_at, 20, 1) = '.' AND substr(updated_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(updated_at, 21, 3) <> '000') OR (length(updated_at) = 32 AND substr(updated_at, 20, 1) = '.' AND substr(updated_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(updated_at, 21, 6) <> '000000') OR (length(updated_at) = 35 AND substr(updated_at, 20, 1) = '.' AND substr(updated_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(updated_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(updated_at, 1, 19)) = substr(updated_at, 1, 19) OR (substr(updated_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(updated_at, 1, 17) || '59') = substr(updated_at, 1, 17) || '59'))
    )
);

CREATE TABLE channel_agent_members (
    channel_id TEXT NOT NULL REFERENCES channels(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(channel_id) = 36 AND substr(channel_id, 9, 1) = '-' AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-' AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32 AND channel_id = lower(channel_id)
        AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_user_id TEXT NOT NULL REFERENCES agent_users(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(agent_user_id) = 36 AND substr(agent_user_id, 9, 1) = '-' AND substr(agent_user_id, 14, 1) = '-'
        AND substr(agent_user_id, 19, 1) = '-' AND substr(agent_user_id, 24, 1) = '-'
        AND length(replace(agent_user_id, '-', '')) = 32 AND agent_user_id = lower(agent_user_id)
        AND agent_user_id NOT GLOB '*[^0-9a-f-]*'
    ),
    joined_at TEXT NOT NULL CHECK (
        typeof(joined_at) = 'text' AND substr(joined_at, -6) = '+00:00'
        AND (length(joined_at) = 25 OR (length(joined_at) = 29 AND substr(joined_at, 20, 1) = '.' AND substr(joined_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(joined_at, 21, 3) <> '000') OR (length(joined_at) = 32 AND substr(joined_at, 20, 1) = '.' AND substr(joined_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(joined_at, 21, 6) <> '000000') OR (length(joined_at) = 35 AND substr(joined_at, 20, 1) = '.' AND substr(joined_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(joined_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(joined_at, 1, 19)) = substr(joined_at, 1, 19) OR (substr(joined_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(joined_at, 1, 17) || '59') = substr(joined_at, 1, 17) || '59'))
    ),
    PRIMARY KEY (channel_id, agent_user_id)
);

-- Directory versions are advanced by membership-changing repository
-- transactions. Raw SQL must never move the version backwards.
CREATE TRIGGER channels_directory_version_is_monotonic
BEFORE UPDATE OF participant_directory_version ON channels
WHEN NEW.participant_directory_version < OLD.participant_directory_version
BEGIN
    SELECT RAISE(ABORT, 'participant directory version cannot decrease');
END;

-- `body_json` remains generic JSON at the storage boundary. Rust owns the
-- closed message/member_joined/member_left/lifecycle payload schema so new
-- typed event variants do not require brittle SQL JSON-path validation.
CREATE TABLE channel_events (
    id TEXT PRIMARY KEY NOT NULL CHECK (
        length(id) = 36 AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
        AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
        AND length(replace(id, '-', '')) = 32 AND id = lower(id) AND id NOT GLOB '*[^0-9a-f-]*'
    ),
    channel_id TEXT NOT NULL REFERENCES channels(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(channel_id) = 36 AND substr(channel_id, 9, 1) = '-' AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-' AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32 AND channel_id = lower(channel_id) AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    seq INTEGER NOT NULL CHECK (typeof(seq) = 'integer' AND seq BETWEEN 1 AND 9223372036854775807),
    author_type TEXT NOT NULL CHECK (author_type IN ('local_user', 'agent_user', 'system')),
    author_agent_user_id TEXT CHECK (
        author_agent_user_id IS NULL OR (
            length(author_agent_user_id) = 36 AND substr(author_agent_user_id, 9, 1) = '-'
            AND substr(author_agent_user_id, 14, 1) = '-' AND substr(author_agent_user_id, 19, 1) = '-'
            AND substr(author_agent_user_id, 24, 1) = '-' AND length(replace(author_agent_user_id, '-', '')) = 32
            AND author_agent_user_id = lower(author_agent_user_id) AND author_agent_user_id NOT GLOB '*[^0-9a-f-]*'
        )
    ),
    body_json TEXT NOT NULL CHECK (typeof(body_json) = 'text' AND json_valid(body_json)),
    created_at TEXT NOT NULL CHECK (
        typeof(created_at) = 'text' AND substr(created_at, -6) = '+00:00'
        AND (length(created_at) = 25 OR (length(created_at) = 29 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 3) <> '000') OR (length(created_at) = 32 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 6) <> '000000') OR (length(created_at) = 35 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 19)) = substr(created_at, 1, 19) OR (substr(created_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 17) || '59') = substr(created_at, 1, 17) || '59'))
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

CREATE INDEX channel_events_by_channel_seq_desc
    ON channel_events (channel_id, seq DESC);

CREATE TABLE agent_sessions (
    id TEXT PRIMARY KEY NOT NULL CHECK (
        length(id) = 36 AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
        AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
        AND length(replace(id, '-', '')) = 32 AND id = lower(id) AND id NOT GLOB '*[^0-9a-f-]*'
    ),
    channel_id TEXT NOT NULL CHECK (
        length(channel_id) = 36 AND substr(channel_id, 9, 1) = '-' AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-' AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32 AND channel_id = lower(channel_id) AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_user_id TEXT NOT NULL CHECK (
        length(agent_user_id) = 36 AND substr(agent_user_id, 9, 1) = '-' AND substr(agent_user_id, 14, 1) = '-'
        AND substr(agent_user_id, 19, 1) = '-' AND substr(agent_user_id, 24, 1) = '-'
        AND length(replace(agent_user_id, '-', '')) = 32 AND agent_user_id = lower(agent_user_id) AND agent_user_id NOT GLOB '*[^0-9a-f-]*'
    ),
    provider_session_id TEXT CHECK (provider_session_id IS NULL OR (typeof(provider_session_id) = 'text' AND length(trim(provider_session_id)) > 0)),
    status TEXT NOT NULL CHECK (status IN ('idle', 'queued', 'starting', 'running', 'failed', 'needs_rebuild')),
    last_delivered_message_seq INTEGER NOT NULL CHECK (typeof(last_delivered_message_seq) = 'integer' AND last_delivered_message_seq BETWEEN 0 AND 9223372036854775807),
    last_processed_activity_seq INTEGER NOT NULL CHECK (typeof(last_processed_activity_seq) = 'integer' AND last_processed_activity_seq BETWEEN 0 AND 9223372036854775807),
    last_completed_turn_seq INTEGER CHECK (last_completed_turn_seq IS NULL OR (typeof(last_completed_turn_seq) = 'integer' AND last_completed_turn_seq BETWEEN 1 AND 9223372036854775807)),
    created_at TEXT NOT NULL CHECK (
        typeof(created_at) = 'text' AND substr(created_at, -6) = '+00:00'
        AND (length(created_at) = 25 OR (length(created_at) = 29 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 3) <> '000') OR (length(created_at) = 32 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 6) <> '000000') OR (length(created_at) = 35 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 19)) = substr(created_at, 1, 19) OR (substr(created_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 17) || '59') = substr(created_at, 1, 17) || '59'))
    ),
    updated_at TEXT NOT NULL CHECK (
        typeof(updated_at) = 'text' AND substr(updated_at, -6) = '+00:00'
        AND (length(updated_at) = 25 OR (length(updated_at) = 29 AND substr(updated_at, 20, 1) = '.' AND substr(updated_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(updated_at, 21, 3) <> '000') OR (length(updated_at) = 32 AND substr(updated_at, 20, 1) = '.' AND substr(updated_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(updated_at, 21, 6) <> '000000') OR (length(updated_at) = 35 AND substr(updated_at, 20, 1) = '.' AND substr(updated_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(updated_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(updated_at, 1, 19)) = substr(updated_at, 1, 19) OR (substr(updated_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(updated_at, 1, 17) || '59') = substr(updated_at, 1, 17) || '59'))
    ),
    CHECK (last_delivered_message_seq <= last_processed_activity_seq),
    CHECK (last_completed_turn_seq IS NULL OR last_completed_turn_seq <= last_processed_activity_seq),
    UNIQUE (channel_id, agent_user_id),
    FOREIGN KEY (channel_id, agent_user_id)
        REFERENCES channel_agent_members(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

-- A row is one coalesced delivery, not a request for one target-only turn.
CREATE TABLE agent_jobs (
    id TEXT PRIMARY KEY NOT NULL CHECK (
        length(id) = 36 AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
        AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
        AND length(replace(id, '-', '')) = 32 AND id = lower(id) AND id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_session_id TEXT NOT NULL REFERENCES agent_sessions(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(agent_session_id) = 36 AND substr(agent_session_id, 9, 1) = '-' AND substr(agent_session_id, 14, 1) = '-'
        AND substr(agent_session_id, 19, 1) = '-' AND substr(agent_session_id, 24, 1) = '-'
        AND length(replace(agent_session_id, '-', '')) = 32 AND agent_session_id = lower(agent_session_id) AND agent_session_id NOT GLOB '*[^0-9a-f-]*'
    ),
    delivery_through_seq INTEGER NOT NULL CHECK (typeof(delivery_through_seq) = 'integer' AND delivery_through_seq BETWEEN 1 AND 9223372036854775807),
    delivery_reasons TEXT NOT NULL CHECK (
        typeof(delivery_reasons) = 'text'
        AND json_valid(delivery_reasons)
    ),
    bootstrap_history_through_seq INTEGER CHECK (
        bootstrap_history_through_seq IS NULL OR (
            typeof(bootstrap_history_through_seq) = 'integer'
            AND bootstrap_history_through_seq BETWEEN 1 AND 9223372036854775807
        )
    ),
    eligible_at TEXT NOT NULL CHECK (
        typeof(eligible_at) = 'text' AND substr(eligible_at, -6) = '+00:00'
        AND (length(eligible_at) = 25 OR (length(eligible_at) = 29 AND substr(eligible_at, 20, 1) = '.' AND substr(eligible_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(eligible_at, 21, 3) <> '000') OR (length(eligible_at) = 32 AND substr(eligible_at, 20, 1) = '.' AND substr(eligible_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(eligible_at, 21, 6) <> '000000') OR (length(eligible_at) = 35 AND substr(eligible_at, 20, 1) = '.' AND substr(eligible_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(eligible_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(eligible_at, 1, 19)) = substr(eligible_at, 1, 19) OR (substr(eligible_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(eligible_at, 1, 17) || '59') = substr(eligible_at, 1, 17) || '59'))
    ),
    status TEXT NOT NULL CHECK (status IN ('queued', 'starting', 'running', 'completed', 'interrupted', 'failed')),
    attempt_count INTEGER NOT NULL CHECK (typeof(attempt_count) = 'integer' AND attempt_count BETWEEN 0 AND 4294967295),
    failure_json TEXT CHECK (failure_json IS NULL OR (typeof(failure_json) = 'text' AND json_valid(failure_json))),
    started_at TEXT CHECK (
        started_at IS NULL OR (
            typeof(started_at) = 'text' AND substr(started_at, -6) = '+00:00'
            AND (length(started_at) = 25 OR (length(started_at) = 29 AND substr(started_at, 20, 1) = '.' AND substr(started_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(started_at, 21, 3) <> '000') OR (length(started_at) = 32 AND substr(started_at, 20, 1) = '.' AND substr(started_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(started_at, 21, 6) <> '000000') OR (length(started_at) = 35 AND substr(started_at, 20, 1) = '.' AND substr(started_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(started_at, 21, 9) <> '000000000'))
            AND (strftime('%Y-%m-%dT%H:%M:%S', substr(started_at, 1, 19)) = substr(started_at, 1, 19) OR (substr(started_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(started_at, 1, 17) || '59') = substr(started_at, 1, 17) || '59'))
        )
    ),
    finished_at TEXT CHECK (
        finished_at IS NULL OR (
            typeof(finished_at) = 'text' AND substr(finished_at, -6) = '+00:00'
            AND (length(finished_at) = 25 OR (length(finished_at) = 29 AND substr(finished_at, 20, 1) = '.' AND substr(finished_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(finished_at, 21, 3) <> '000') OR (length(finished_at) = 32 AND substr(finished_at, 20, 1) = '.' AND substr(finished_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(finished_at, 21, 6) <> '000000') OR (length(finished_at) = 35 AND substr(finished_at, 20, 1) = '.' AND substr(finished_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(finished_at, 21, 9) <> '000000000'))
            AND (strftime('%Y-%m-%dT%H:%M:%S', substr(finished_at, 1, 19)) = substr(finished_at, 1, 19) OR (substr(finished_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(finished_at, 1, 17) || '59') = substr(finished_at, 1, 17) || '59'))
        )
    ),
    created_at TEXT NOT NULL CHECK (
        typeof(created_at) = 'text' AND substr(created_at, -6) = '+00:00'
        AND (length(created_at) = 25 OR (length(created_at) = 29 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 3) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 3) <> '000') OR (length(created_at) = 32 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 6) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 6) <> '000000') OR (length(created_at) = 35 AND substr(created_at, 20, 1) = '.' AND substr(created_at, 21, 9) NOT GLOB '*[^0-9]*' AND substr(created_at, 21, 9) <> '000000000'))
        AND (strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 19)) = substr(created_at, 1, 19) OR (substr(created_at, 18, 2) = '60' AND strftime('%Y-%m-%dT%H:%M:%S', substr(created_at, 1, 17) || '59') = substr(created_at, 1, 17) || '59'))
    ),
    -- A non-null bootstrap boundary refers only to history that predates its
    -- joined membership event, so it is strictly below this delivery's
    -- high-water sequence. Empty history is represented by NULL.
    CHECK (bootstrap_history_through_seq IS NULL OR bootstrap_history_through_seq < delivery_through_seq),
    CHECK (
        (status = 'queued' AND started_at IS NULL AND finished_at IS NULL AND failure_json IS NULL)
        OR (status IN ('starting', 'running') AND started_at IS NOT NULL AND finished_at IS NULL AND failure_json IS NULL)
        OR (status = 'completed' AND started_at IS NOT NULL AND finished_at IS NOT NULL AND failure_json IS NULL)
        OR (status IN ('interrupted', 'failed') AND started_at IS NOT NULL AND finished_at IS NOT NULL AND failure_json IS NOT NULL)
    )
);

-- SQLite CHECK constraints cannot inspect json_each(). These triggers make
-- delivery reasons a nonempty set of the three protocol strings rather than
-- merely a JSON array. CASE is deliberately nested to avoid invoking JSON
-- functions on malformed raw-SQL values.
CREATE TRIGGER agent_jobs_delivery_reasons_are_closed_on_insert
BEFORE INSERT ON agent_jobs
WHEN (
    CASE
        WHEN typeof(NEW.delivery_reasons) <> 'text' THEN 0
        WHEN NOT json_valid(NEW.delivery_reasons) THEN 0
        WHEN json_type(NEW.delivery_reasons) <> 'array' THEN 0
        WHEN json_array_length(NEW.delivery_reasons) NOT BETWEEN 1 AND 3 THEN 0
        WHEN EXISTS (
            SELECT 1
            FROM json_each(NEW.delivery_reasons)
            WHERE typeof(value) <> 'text'
                OR value NOT IN ('messages', 'membership_changed', 'joined')
        ) THEN 0
        WHEN json_array_length(NEW.delivery_reasons) <> (
            SELECT COUNT(DISTINCT value) FROM json_each(NEW.delivery_reasons)
        ) THEN 0
        ELSE 1
    END
) = 0
BEGIN
    SELECT RAISE(ABORT, 'delivery reasons must be a nonempty set of known reasons');
END;

CREATE TRIGGER agent_jobs_delivery_reasons_are_closed_on_update
BEFORE UPDATE OF delivery_reasons ON agent_jobs
WHEN (
    CASE
        WHEN typeof(NEW.delivery_reasons) <> 'text' THEN 0
        WHEN NOT json_valid(NEW.delivery_reasons) THEN 0
        WHEN json_type(NEW.delivery_reasons) <> 'array' THEN 0
        WHEN json_array_length(NEW.delivery_reasons) NOT BETWEEN 1 AND 3 THEN 0
        WHEN EXISTS (
            SELECT 1
            FROM json_each(NEW.delivery_reasons)
            WHERE typeof(value) <> 'text'
                OR value NOT IN ('messages', 'membership_changed', 'joined')
        ) THEN 0
        WHEN json_array_length(NEW.delivery_reasons) <> (
            SELECT COUNT(DISTINCT value) FROM json_each(NEW.delivery_reasons)
        ) THEN 0
        ELSE 1
    END
) = 0
BEGIN
    SELECT RAISE(ABORT, 'delivery reasons must be a nonempty set of known reasons');
END;

-- Only a joined delivery carries a bootstrap history boundary. The boundary
-- is nullable because a new member may have no prior canonical message.
CREATE TRIGGER agent_jobs_bootstrap_history_requires_joined_on_insert
BEFORE INSERT ON agent_jobs
WHEN NEW.bootstrap_history_through_seq IS NOT NULL
    AND NOT EXISTS (
        SELECT 1
        FROM json_each(
            CASE
                WHEN typeof(NEW.delivery_reasons) <> 'text' THEN '[]'
                WHEN NOT json_valid(NEW.delivery_reasons) THEN '[]'
                WHEN json_type(NEW.delivery_reasons) <> 'array' THEN '[]'
                ELSE NEW.delivery_reasons
            END
        )
        WHERE typeof(value) = 'text' AND value = 'joined'
    )
BEGIN
    SELECT RAISE(ABORT, 'bootstrap history requires a joined delivery reason');
END;

CREATE TRIGGER agent_jobs_bootstrap_history_requires_joined_on_update
BEFORE UPDATE OF delivery_reasons, delivery_through_seq, bootstrap_history_through_seq ON agent_jobs
WHEN NEW.bootstrap_history_through_seq IS NOT NULL
    AND NOT EXISTS (
        SELECT 1
        FROM json_each(
            CASE
                WHEN typeof(NEW.delivery_reasons) <> 'text' THEN '[]'
                WHEN NOT json_valid(NEW.delivery_reasons) THEN '[]'
                WHEN json_type(NEW.delivery_reasons) <> 'array' THEN '[]'
                ELSE NEW.delivery_reasons
            END
        )
        WHERE typeof(value) = 'text' AND value = 'joined'
    )
BEGIN
    SELECT RAISE(ABORT, 'bootstrap history requires a joined delivery reason');
END;

-- The two partial unique indexes preserve the one-active/one-pending delivery
-- model. A job created during an active provider run is the one queued row.
CREATE UNIQUE INDEX agent_jobs_one_executing_per_session
    ON agent_jobs (agent_session_id)
    WHERE status IN ('starting', 'running');

CREATE UNIQUE INDEX agent_jobs_one_queued_per_session
    ON agent_jobs (agent_session_id)
    WHERE status = 'queued';

-- Claim workers use the global deadline/FIFO order. Per-session readers use
-- the companion index to find an individual session's next deadline cheaply.
CREATE INDEX agent_jobs_eligible_fifo
    ON agent_jobs (eligible_at ASC, created_at ASC, id ASC)
    WHERE status = 'queued';

CREATE INDEX agent_jobs_session_eligible_fifo
    ON agent_jobs (agent_session_id, eligible_at ASC, created_at ASC, id ASC)
    WHERE status = 'queued';

CREATE TABLE direct_messages (
    channel_id TEXT PRIMARY KEY NOT NULL REFERENCES channels(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(channel_id) = 36 AND substr(channel_id, 9, 1) = '-' AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-' AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32 AND channel_id = lower(channel_id) AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_user_id TEXT NOT NULL UNIQUE REFERENCES agent_users(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(agent_user_id) = 36 AND substr(agent_user_id, 9, 1) = '-' AND substr(agent_user_id, 14, 1) = '-'
        AND substr(agent_user_id, 19, 1) = '-' AND substr(agent_user_id, 24, 1) = '-'
        AND length(replace(agent_user_id, '-', '')) = 32 AND agent_user_id = lower(agent_user_id) AND agent_user_id NOT GLOB '*[^0-9a-f-]*'
    ),
    FOREIGN KEY (channel_id, agent_user_id)
        REFERENCES channel_agent_members(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    FOREIGN KEY (channel_id, agent_user_id)
        REFERENCES agent_sessions(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

CREATE TRIGGER direct_messages_require_sole_member
BEFORE INSERT ON direct_messages
WHEN (
    (SELECT COUNT(*) FROM channel_agent_members WHERE channel_id = NEW.channel_id) <> 1
    OR NOT EXISTS (
        SELECT 1 FROM channel_agent_members
        WHERE channel_id = NEW.channel_id AND agent_user_id = NEW.agent_user_id
    )
)
BEGIN
    SELECT RAISE(ABORT, 'A direct message requires one matching agent membership.');
END;

CREATE TRIGGER direct_messages_reject_additional_members
BEFORE INSERT ON channel_agent_members
WHEN EXISTS (SELECT 1 FROM direct_messages WHERE channel_id = NEW.channel_id)
BEGIN
    SELECT RAISE(ABORT, 'A direct message can have only one agent.');
END;
