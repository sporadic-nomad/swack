-- no-transaction
-- Direct messages can be created for general conversation before a project is
-- selected. Workspace channels still require a canonical directory in Rust.
--
-- SQLite cannot drop the original NOT NULL constraint in place. Rebuild only
-- this parent table with foreign-key enforcement temporarily disabled; child
-- tables keep their references to the `channels` name throughout the swap.
-- The database runner executes this script directly rather than through
-- SQLx's transactional SQLite migrator.
PRAGMA foreign_keys = OFF;
BEGIN IMMEDIATE;

CREATE TABLE channels_rebuilt (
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
    -- A null directory means that this direct message has no selected project.
    -- Non-null values retain the original platform-neutral canonical-path guard.
    working_directory TEXT CHECK (
        working_directory IS NULL OR (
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

INSERT INTO channels_rebuilt (id, name, working_directory, created_at, updated_at)
SELECT id, name, working_directory, created_at, updated_at FROM channels;

DROP TABLE channels;
ALTER TABLE channels_rebuilt RENAME TO channels;

COMMIT;
PRAGMA foreign_keys = ON;
