-- Immutable V1 Codex agent configurations.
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
    display_name TEXT NOT NULL CHECK (length(trim(display_name)) > 0),
    provider TEXT NOT NULL CHECK (provider = 'codex'),
    model TEXT NOT NULL CHECK (length(trim(model)) > 0),
    instructions TEXT NOT NULL CHECK (length(trim(instructions)) > 0),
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

-- Durable V1 conversations and their syntactically normalized Codex working directories.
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
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    -- This platform-neutral syntax-only storage guard accepts normalized POSIX
    -- absolute paths and the verbatim Windows paths produced by
    -- std::fs::canonicalize: \\?\C:\... and \\?\UNC\server\share\....
    -- It cannot prove that the directory exists, has been canonicalized by the
    -- filesystem, or does not traverse a symlink.
    -- SQLite does not use backslash string escapes, so char(92) makes each
    -- Windows separator literal explicit. GLOB validates only one drive letter.
    working_directory TEXT NOT NULL CHECK (
        (
            substr(working_directory, 1, 1) = '/'
            AND instr(working_directory, '//') = 0
            AND instr(working_directory, '/./') = 0
            AND instr(working_directory, '/../') = 0
            AND substr(working_directory, -2) <> '/.'
            AND substr(working_directory, -3) <> '/..'
            AND (
                working_directory = '/'
                OR substr(working_directory, -1) <> '/'
            )
        )
        OR (
            substr(working_directory, 1, 4) = (
                char(92) || char(92) || '?' || char(92)
            )
            AND substr(working_directory, 5, 1) GLOB '[A-Za-z]'
            AND substr(working_directory, 6, 2) = (':' || char(92))
            AND (
                length(working_directory) = 7
                OR (
                    length(working_directory) > 7
                    AND substr(working_directory, 8, 1) <> char(92)
                    AND instr(substr(working_directory, 8), '/') = 0
                    AND instr(
                        substr(working_directory, 8),
                        char(92) || char(92)
                    ) = 0
                    AND instr(
                        char(92) || substr(working_directory, 8) || char(92),
                        char(92) || '.' || char(92)
                    ) = 0
                    AND instr(
                        char(92) || substr(working_directory, 8) || char(92),
                        char(92) || '..' || char(92)
                    ) = 0
                    AND substr(working_directory, -1) <> char(92)
                )
            )
        )
        OR (
            substr(working_directory, 1, 8) = (
                char(92) || char(92) || '?' || char(92) || 'UNC' || char(92)
            )
            AND instr(substr(working_directory, 9), char(92)) > 1
            AND length(
                substr(
                    substr(working_directory, 9),
                    instr(substr(working_directory, 9), char(92)) + 1
                )
            ) > 0
            AND instr(substr(working_directory, 9), '/') = 0
            AND instr(
                substr(working_directory, 9),
                char(92) || char(92)
            ) = 0
            AND instr(
                char(92) || substr(working_directory, 9) || char(92),
                char(92) || '.' || char(92)
            ) = 0
            AND instr(
                char(92) || substr(working_directory, 9) || char(92),
                char(92) || '..' || char(92)
            ) = 0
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
    )
);

-- Immutable agent invitations. The composite primary key permits one session per agent/channel pair.
CREATE TABLE channel_agent_members (
    channel_id TEXT NOT NULL REFERENCES channels(id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    agent_user_id TEXT NOT NULL REFERENCES agent_users(id) ON UPDATE RESTRICT ON DELETE RESTRICT,
    joined_at TEXT NOT NULL CHECK (
        substr(joined_at, 1, 4) GLOB '[0-9][0-9][0-9][0-9]'
        AND substr(joined_at, 5, 1) = '-'
        AND substr(joined_at, 6, 2) GLOB '[0-9][0-9]'
        AND substr(joined_at, 8, 1) = '-'
        AND substr(joined_at, 9, 2) GLOB '[0-9][0-9]'
        AND substr(joined_at, 11, 1) = 'T'
        AND substr(joined_at, 12, 2) GLOB '[0-9][0-9]'
        AND substr(joined_at, 14, 1) = ':'
        AND substr(joined_at, 15, 2) GLOB '[0-9][0-9]'
        AND substr(joined_at, 17, 1) = ':'
        AND substr(joined_at, 18, 2) GLOB '[0-9][0-9]'
        AND substr(joined_at, -6) = '+00:00'
        AND (
            length(joined_at) = 25
            OR length(joined_at) = 29
                AND substr(joined_at, 20, 1) = '.'
                AND substr(joined_at, 21, 3) GLOB '[0-9][0-9][0-9]'
                AND substr(joined_at, 21, 3) <> '000'
            OR length(joined_at) = 32
                AND substr(joined_at, 20, 1) = '.'
                AND substr(joined_at, 21, 6) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(joined_at, 24, 3) <> '000'
            OR length(joined_at) = 35
                AND substr(joined_at, 20, 1) = '.'
                AND substr(joined_at, 21, 9) GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
                AND substr(joined_at, 27, 3) <> '000'
        )
        AND CAST(substr(joined_at, 6, 2) AS INTEGER) BETWEEN 1 AND 12
        AND CAST(substr(joined_at, 9, 2) AS INTEGER) BETWEEN 1 AND CASE
            WHEN CAST(substr(joined_at, 6, 2) AS INTEGER) IN (1, 3, 5, 7, 8, 10, 12) THEN 31
            WHEN CAST(substr(joined_at, 6, 2) AS INTEGER) IN (4, 6, 9, 11) THEN 30
            WHEN CAST(substr(joined_at, 1, 4) AS INTEGER) % 4 = 0
                AND (
                    CAST(substr(joined_at, 1, 4) AS INTEGER) % 100 <> 0
                    OR CAST(substr(joined_at, 1, 4) AS INTEGER) % 400 = 0
                ) THEN 29
            ELSE 28
        END
        AND CAST(substr(joined_at, 12, 2) AS INTEGER) BETWEEN 0 AND 23
        AND CAST(substr(joined_at, 15, 2) AS INTEGER) BETWEEN 0 AND 59
        AND CAST(substr(joined_at, 18, 2) AS INTEGER) BETWEEN 0 AND 60
    ),
    PRIMARY KEY (channel_id, agent_user_id)
);
