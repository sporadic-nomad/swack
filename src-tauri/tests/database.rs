mod support {
    pub mod database;
}

use chrono::{DateTime, SecondsFormat, TimeZone, Timelike, Utc};
use sqlx::{query, query_scalar, SqliteConnection, SqlitePool};

use support::database::open_test_database;

#[tokio::test]
async fn fresh_temporary_database_bootstraps_the_current_schema_once() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");

    assert_eq!(
        query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_jobs'",
        )
        .fetch_one(&test_database.pool)
        .await
        .expect("the current schema should be queryable"),
        1,
        "a fresh database should receive the delivery schema"
    );
    let agent_user_columns: Vec<String> =
        query_scalar("SELECT name FROM pragma_table_info('agent_users') ORDER BY cid")
            .fetch_all(&test_database.pool)
            .await
            .expect("agent user columns should be readable");
    assert!(
        agent_user_columns
            .iter()
            .any(|column| column == "is_deleted"),
        "the agent-user deactivation marker should be available after bootstrap"
    );
    let table_names: Vec<String> =
        query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&test_database.pool)
            .await
            .expect("the complete current table set should be readable");
    assert_eq!(
        table_names,
        vec![
            "agent_jobs",
            "agent_sessions",
            "agent_users",
            "channel_agent_members",
            "channel_events",
            "channels",
            "direct_messages",
        ],
        "a first run installs the complete current schema without migration bookkeeping"
    );
    query("CREATE TABLE test_sentinel (value TEXT NOT NULL)")
        .execute(&test_database.pool)
        .await
        .expect("an existing current database should accept test data");
    query("INSERT INTO test_sentinel (value) VALUES ('preserve me')")
        .execute(&test_database.pool)
        .await
        .expect("sentinel data should insert");

    test_database.pool.close().await;
    let reopened_pool = swack_lib::database::open_test_database(&test_database.database_path)
        .await
        .expect("opening an existing temporary database should succeed");
    assert_eq!(
        query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_jobs'",
        )
        .fetch_one(&reopened_pool)
        .await
        .expect("the existing schema should remain queryable"),
        1,
        "reopening must not replace or re-bootstrap the schema"
    );
    assert_eq!(
        query_scalar::<_, String>("SELECT value FROM test_sentinel")
            .fetch_one(&reopened_pool)
            .await
            .expect("reopening must retain existing database data"),
        "preserve me",
        "the existing-current-database path must not replay the source schema"
    );
    reopened_pool.close().await;
}

#[tokio::test]
async fn current_schema_exposes_the_required_delivery_indexes() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    for (index_name, required_sql) in [
        (
            "agent_users_active_by_created_at",
            "ON agent_users (is_deleted, created_at ASC, id ASC)",
        ),
        (
            "channel_events_by_channel_seq_desc",
            "ON channel_events (channel_id, seq DESC)",
        ),
        (
            "agent_jobs_one_executing_per_session",
            "WHERE status IN ('starting', 'running')",
        ),
        (
            "agent_jobs_one_queued_per_session",
            "WHERE status = 'queued'",
        ),
        (
            "agent_jobs_eligible_fifo",
            "ON agent_jobs (eligible_at ASC, created_at ASC, id ASC)",
        ),
        (
            "agent_jobs_session_eligible_fifo",
            "ON agent_jobs (agent_session_id, eligible_at ASC, created_at ASC, id ASC)",
        ),
    ] {
        let index_sql: String =
            query_scalar("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?")
                .bind(index_name)
                .fetch_one(pool)
                .await
                .expect("the named current-schema index should exist");
        assert!(
            index_sql.contains(required_sql),
            "{index_name} must retain its current-schema definition; found: {index_sql}"
        );
    }
}

#[tokio::test]
async fn agent_role_summary_fixture_requires_a_public_immutable_summary() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("a fixture agent with its public role should insert");
    assert!(
        query("UPDATE agent_users SET role_summary = ? WHERE id = ?")
            .bind("A different role")
            .bind(AGENT_USER_ID)
            .execute(pool)
            .await
            .is_err(),
        "role summaries are immutable after the agent profile is created"
    );
    assert!(
        query(
            "INSERT INTO agent_users \
             (id, display_name, provider, model, instructions, role_summary, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(SECOND_AGENT_USER_ID)
        .bind("Reviewer")
        .bind("codex")
        .bind("gpt-5.6-terra")
        .bind("Review the change.")
        .bind("   ")
        .bind(standard_timestamp())
        .execute(pool)
        .await
        .is_err(),
        "role summaries must be nonblank"
    );
    assert!(
        query(
            "INSERT INTO agent_users \
             (id, display_name, provider, model, instructions, role_summary, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(THIRD_AGENT_USER_ID)
        .bind("Reviewer")
        .bind("codex")
        .bind("gpt-5.6-terra")
        .bind("Review the change.")
        .bind("x".repeat(161))
        .bind(standard_timestamp())
        .execute(pool)
        .await
        .is_err(),
        "role summaries must fit the protocol byte limit"
    );
}

#[tokio::test]
async fn identity_and_channel_schema_enforces_identity_and_channel_constraints() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;
    let provider = serde_json::to_string(&swack_lib::domain::Provider::Codex)
        .expect("Codex provider should serialize")
        .trim_matches('"')
        .to_owned();

    assert_eq!(provider, "codex");

    insert_agent_user(pool, AGENT_USER_ID, &provider)
        .await
        .expect("the Codex provider wire value should satisfy the schema");
    insert_channel(pool, CHANNEL_ONE_ID, "/projects/swack")
        .await
        .expect("a syntactically normalized absolute directory should satisfy the storage guard");

    assert!(
        insert_agent_user(pool, SECOND_AGENT_USER_ID, "claude_code")
            .await
            .is_err(),
        "only the Codex provider wire value is allowed"
    );
    assert!(
        query(
            "INSERT INTO channels (id, name, working_directory, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?)"
        )
        .bind(CHANNEL_TWO_ID)
        .bind("   ")
        .bind("relative/path")
        .bind(standard_timestamp())
        .bind(standard_timestamp())
        .execute(pool)
        .await
        .is_err(),
        "channel names must be nonempty and working directories must satisfy the syntactic storage guard"
    );
    assert!(
        insert_channel(pool, CHANNEL_TWO_ID, "/projects/swack/../other")
            .await
            .is_err(),
        "the storage guard should reject obvious syntactically unnormalized directories"
    );
}

#[tokio::test]
async fn identity_and_channel_ids_require_lowercase_canonical_uuid_text() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    for malformed_id in [
        "-1111111-1111-4111-8111-111111111111",
        "11111111--111-4111-8111-111111111111",
        "11111111-1111-4111-8111-11111111111-",
        "11111111-1111-4111-8111-11111111111g",
        "11111111-1111-4111-8111-11111111111A",
    ] {
        assert!(
            insert_agent_user(pool, malformed_id, "codex")
                .await
                .is_err(),
            "agent user IDs must reject malformed canonical UUID text: {malformed_id}"
        );
        assert!(
            insert_channel(pool, malformed_id, "/projects/swack")
                .await
                .is_err(),
            "channel IDs must reject malformed canonical UUID text: {malformed_id}"
        );
    }
}

#[tokio::test]
async fn direct_message_mapping_requires_one_existing_agent_membership_and_session() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("first agent should insert");
    insert_agent_user(pool, SECOND_AGENT_USER_ID, "codex")
        .await
        .expect("second agent should insert");
    insert_channel(pool, CHANNEL_ONE_ID, "/projects/swack")
        .await
        .expect("channel should insert");
    insert_channel_member(pool, CHANNEL_ONE_ID, AGENT_USER_ID)
        .await
        .expect("direct recipient membership should insert");

    assert!(
        query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
            .bind(CHANNEL_ONE_ID)
            .bind(AGENT_USER_ID)
            .execute(pool)
            .await
            .is_err(),
        "a mapped direct message needs its recipient session"
    );
    insert_agent_session(
        pool,
        AGENT_SESSION_ONE_ID,
        CHANNEL_ONE_ID,
        AGENT_USER_ID,
        "idle",
        0,
        None,
    )
    .await
    .expect("direct recipient session should insert");
    query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
        .bind(CHANNEL_ONE_ID)
        .bind(AGENT_USER_ID)
        .execute(pool)
        .await
        .expect("a mapped direct message needs its recipient membership and session");

    assert!(
        query("DELETE FROM agent_sessions WHERE id = ?")
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "a direct-message mapping must retain its recipient session"
    );

    assert!(
        insert_channel_member(pool, CHANNEL_ONE_ID, SECOND_AGENT_USER_ID)
            .await
            .is_err(),
        "a direct-message channel must reject a second agent membership"
    );
    assert!(
        query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
            .bind(CHANNEL_ONE_ID)
            .bind(SECOND_AGENT_USER_ID)
            .execute(pool)
            .await
            .is_err(),
        "the direct-message mapping must use the sole invited agent"
    );

    insert_channel(pool, CHANNEL_TWO_ID, "/projects/other")
        .await
        .expect("second channel should insert");
    insert_channel_member(pool, CHANNEL_TWO_ID, AGENT_USER_ID)
        .await
        .expect("first ordinary membership should insert");
    insert_channel_member(pool, CHANNEL_TWO_ID, SECOND_AGENT_USER_ID)
        .await
        .expect("second ordinary membership should insert before mapping");
    assert!(
        query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
            .bind(CHANNEL_TWO_ID)
            .bind(SECOND_AGENT_USER_ID)
            .execute(pool)
            .await
            .is_err(),
        "a direct-message mapping must reject a channel that already has two agents"
    );
}

#[tokio::test]
async fn working_directory_storage_guard_accepts_platform_canonical_forms() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    for (index, working_directory) in [
        "/projects/swack",
        r"\\?\C:\Users\alice\projects\swack",
        r"\\?\C:\",
        r"\\?\UNC\server\share\projects\swack",
        r"\\?\UNC\server\share\",
    ]
    .iter()
    .enumerate()
    {
        let id = format!("88888888-8888-4888-8888-{index:012x}");
        insert_channel(pool, &id, working_directory)
            .await
            .expect("a canonical platform path should satisfy the storage guard");
    }

    for (index, working_directory) in [
        "relative/path",
        r"C:\Users\alice\projects\swack",
        r"\\server\share\projects\swack",
        r"\\?\C:relative",
        r"\\?\C:\projects\.\swack",
        r"\\?\C:\projects\..\swack",
        r"\\?\C:\projects\swack\",
        r"\\?\UNC\server",
        r"\\?\UNC\server\share\projects\.\swack",
        r"\\?\UNC\server\share\projects\..\swack",
        r"\\?\UNC\server\share\\projects",
        r"\\?\UNC\server\share\projects\swack\",
    ]
    .iter()
    .enumerate()
    {
        let id = format!("99999999-9999-4999-8999-{index:012x}");
        assert!(
            insert_channel(pool, &id, working_directory).await.is_err(),
            "the storage guard must reject relative or malformed path text: {working_directory}"
        );
    }
}

#[tokio::test]
async fn persisted_timestamp_fields_accept_direct_sqlx_datetime_utc_binds() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;
    let timestamp_values = chrono_sqlx_timestamp_values();

    assert_eq!(
        timestamp_values
            .iter()
            .map(sqlx_timestamp_text)
            .collect::<Vec<_>>(),
        vec![
            "2026-07-19T00:00:00+00:00",
            "2026-07-19T00:00:00.120+00:00",
            "2026-07-19T00:00:00.123450+00:00",
            "2026-07-19T00:00:00.123456780+00:00",
        ],
        "the schema must follow SQLx's typed DateTime<Utc> SQLite encoding"
    );

    for (index, timestamp) in timestamp_values.iter().enumerate() {
        let id = format!("77777777-7777-4777-8777-{index:012x}");
        insert_agent_user_with_timestamp(pool, &id, "codex", timestamp.clone())
            .await
            .expect("a direct typed DateTime<Utc> bind should satisfy the schema");
    }

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("agent user should insert for the membership timestamp check");

    insert_channel_with_timestamps(
        pool,
        CHANNEL_ONE_ID,
        "/projects/swack",
        timestamp_values[1].clone(),
        timestamp_values[2].clone(),
    )
    .await
    .expect("typed channel timestamps should satisfy the schema");
    insert_channel_member_with_timestamp(
        pool,
        CHANNEL_ONE_ID,
        AGENT_USER_ID,
        timestamp_values[3].clone(),
    )
    .await
    .expect("a typed membership timestamp should satisfy the schema");

    let stored_timestamp: String = query_scalar("SELECT created_at FROM agent_users WHERE id = ?")
        .bind("77777777-7777-4777-8777-000000000000")
        .fetch_one(pool)
        .await
        .expect("typed timestamp should be readable as text");
    assert_eq!(stored_timestamp, "2026-07-19T00:00:00+00:00");

    insert_agent_user(pool, SECOND_AGENT_USER_ID, "codex")
        .await
        .expect("second agent user should insert for new table timestamp checks");
    insert_channel_member(pool, CHANNEL_ONE_ID, SECOND_AGENT_USER_ID)
        .await
        .expect("second membership should insert for a new session");
    for (index, timestamp) in timestamp_values.iter().enumerate() {
        let id = format!("abababab-abab-4aba-8aba-{index:012x}");
        insert_channel_event_with_timestamp(
            pool,
            &id,
            CHANNEL_ONE_ID,
            i64::try_from(index + 1).expect("small test sequence should fit i64"),
            "local_user",
            None,
            r#"{"type":"message","text":"timestamp","addressed_agent_user_ids":[]}"#,
            timestamp.clone(),
        )
        .await
        .expect("typed event timestamps should satisfy the canonical storage contract");
    }
    insert_agent_session_with_timestamps(
        pool,
        AGENT_SESSION_ONE_ID,
        CHANNEL_ONE_ID,
        SECOND_AGENT_USER_ID,
        "idle",
        0,
        None,
        timestamp_values[0].clone(),
        timestamp_values[1].clone(),
    )
    .await
    .expect("typed session timestamps should satisfy the canonical storage contract");
    insert_agent_job_with_timestamps(
        pool,
        AGENT_JOB_ONE_ID,
        AGENT_SESSION_ONE_ID,
        1,
        "completed",
        0,
        None,
        Some(timestamp_values[2].clone()),
        Some(timestamp_values[3].clone()),
        timestamp_values[1].clone(),
    )
    .await
    .expect("typed job lifecycle timestamps should satisfy the canonical storage contract");
}

#[tokio::test]
async fn persisted_timestamp_fields_accept_chrono_leap_days_and_leap_seconds() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;
    let leap_day = Utc.with_ymd_and_hms(2024, 2, 29, 12, 34, 56).unwrap();
    let leap_second_base = Utc.with_ymd_and_hms(2016, 12, 31, 23, 59, 59).unwrap();
    let whole_leap_second = leap_second_base.with_nanosecond(1_000_000_000).unwrap();
    let fractional_leap_second = leap_second_base.with_nanosecond(1_123_456_000).unwrap();

    assert_eq!(
        sqlx_timestamp_text(&whole_leap_second),
        "2016-12-31T23:59:60+00:00"
    );
    assert_eq!(
        sqlx_timestamp_text(&fractional_leap_second),
        "2016-12-31T23:59:60.123456+00:00"
    );

    insert_agent_user_with_timestamp(pool, AGENT_USER_ID, "codex", leap_day)
        .await
        .expect("a valid Gregorian leap day should insert");
    insert_channel_with_timestamps(
        pool,
        CHANNEL_ONE_ID,
        "/projects/swack",
        whole_leap_second,
        fractional_leap_second.clone(),
    )
    .await
    .expect("Chrono-produced leap-second timestamps should insert");
    insert_channel_member_with_timestamp(
        pool,
        CHANNEL_ONE_ID,
        AGENT_USER_ID,
        fractional_leap_second,
    )
    .await
    .expect("a fractional Chrono leap second should insert for memberships");
}

#[tokio::test]
async fn persisted_timestamp_fields_reject_malformed_or_noncanonical_values() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user_with_timestamp_text(pool, AGENT_USER_ID, "codex", TIMESTAMP_TEXT)
        .await
        .expect("a valid text-bound agent-user timestamp should insert");
    insert_channel_with_timestamp_text(
        pool,
        CHANNEL_ONE_ID,
        "/projects/swack",
        TIMESTAMP_TEXT,
        TIMESTAMP_TEXT,
    )
    .await
    .expect("valid text-bound channel timestamps should insert");
    insert_channel_member_with_timestamp_text(pool, CHANNEL_ONE_ID, AGENT_USER_ID, TIMESTAMP_TEXT)
        .await
        .expect("a valid text-bound membership timestamp should insert");

    for (index, malformed_timestamp) in [
        "2026-7-19T00:00:00+00:00",
        "2026-07-19 00:00:00+00:00",
        "2026-07-19T00:00:00Z",
        "2026-07-19T00:00:00-00:00",
        "2026-07-19T00:00:00+01:00",
        "2026-02-29T00:00:00+00:00",
        "2024-02-30T00:00:00+00:00",
        "2026-04-31T00:00:00+00:00",
        "2026-13-01T00:00:00+00:00",
        "2026-01-01T24:00:00+00:00",
        "2026-01-01T00:60:00+00:00",
        "2026-01-01T00:00:61+00:00",
        "2026-07-19T00:00:00.1234+00:00",
        "+10000-01-01T00:00:00+00:00",
    ]
    .iter()
    .enumerate()
    {
        let malformed_agent_user_id = timestamp_rejection_id(1, index);
        let malformed_channel_id = timestamp_rejection_id(2, index);
        let membership_agent_user_id = timestamp_rejection_id(3, index);
        let membership_channel_id = timestamp_rejection_id(4, index);

        insert_agent_user(pool, &membership_agent_user_id, "codex")
            .await
            .expect("agent user should insert for the membership timestamp check");
        insert_channel(pool, &membership_channel_id, "/projects/swack")
            .await
            .expect("channel should insert for the membership timestamp check");

        assert_timestamp_check_violation(
            insert_agent_user_with_timestamp_text(
                pool,
                &malformed_agent_user_id,
                "codex",
                malformed_timestamp,
            )
            .await,
            malformed_timestamp,
            "agent_users.created_at",
        );
        assert_timestamp_check_violation(
            insert_channel_with_timestamp_text(
                pool,
                &malformed_channel_id,
                "/projects/other",
                malformed_timestamp,
                TIMESTAMP_TEXT,
            )
            .await,
            malformed_timestamp,
            "channels.created_at",
        );
        assert_timestamp_check_violation(
            insert_channel_with_timestamp_text(
                pool,
                &malformed_channel_id,
                "/projects/other",
                TIMESTAMP_TEXT,
                malformed_timestamp,
            )
            .await,
            malformed_timestamp,
            "channels.updated_at",
        );
        assert_timestamp_check_violation(
            insert_channel_member_with_timestamp_text(
                pool,
                &membership_channel_id,
                &membership_agent_user_id,
                malformed_timestamp,
            )
            .await,
            malformed_timestamp,
            "channel_agent_members.joined_at",
        );
    }
}

#[tokio::test]
async fn channel_memberships_enforce_foreign_keys_and_unique_invitations() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("agent user should insert");
    insert_channel(pool, CHANNEL_ONE_ID, "/projects/swack")
        .await
        .expect("first channel should insert");
    insert_channel(pool, CHANNEL_TWO_ID, "/projects/other")
        .await
        .expect("second channel should insert");

    assert!(
        insert_channel_member(pool, MISSING_CHANNEL_ID, AGENT_USER_ID)
            .await
            .is_err(),
        "a membership cannot reference a missing channel"
    );
    assert!(
        insert_channel_member(pool, CHANNEL_ONE_ID, MISSING_AGENT_USER_ID)
            .await
            .is_err(),
        "a membership cannot reference a missing agent user"
    );

    insert_channel_member(pool, CHANNEL_ONE_ID, AGENT_USER_ID)
        .await
        .expect("first invitation should insert");
    assert!(
        insert_channel_member(pool, CHANNEL_ONE_ID, AGENT_USER_ID)
            .await
            .is_err(),
        "the same agent cannot be invited to a channel twice"
    );
    insert_channel_member(pool, CHANNEL_TWO_ID, AGENT_USER_ID)
        .await
        .expect("one agent can be invited to a second channel");

    let membership_count: i64 =
        query_scalar("SELECT COUNT(*) FROM channel_agent_members WHERE agent_user_id = ?")
            .bind(AGENT_USER_ID)
            .fetch_one(pool)
            .await
            .expect("membership count should be readable");
    assert_eq!(membership_count, 2);
}

#[tokio::test]
async fn channel_events_enforce_transcript_ordering_authorship_and_json_storage() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("agent user should insert");
    insert_agent_user(pool, SECOND_AGENT_USER_ID, "codex")
        .await
        .expect("second agent user should insert");
    insert_channel(pool, CHANNEL_ONE_ID, "/projects/swack")
        .await
        .expect("first channel should insert");
    insert_channel(pool, CHANNEL_TWO_ID, "/projects/other")
        .await
        .expect("second channel should insert");
    insert_channel_member(pool, CHANNEL_ONE_ID, AGENT_USER_ID)
        .await
        .expect("agent should be invited to the first channel");

    insert_channel_event(
        pool,
        CHANNEL_EVENT_ONE_ID,
        CHANNEL_ONE_ID,
        1,
        "local_user",
        None,
        r#"{"type":"message","text":"Hello","addressed_agent_user_ids":[]}"#,
    )
    .await
    .expect("the first local-user event should insert");
    insert_channel_event(
        pool,
        CHANNEL_EVENT_TWO_ID,
        CHANNEL_ONE_ID,
        2,
        "agent_user",
        Some(AGENT_USER_ID),
        r#"{"type":"message","text":"Hi","addressed_agent_user_ids":[]}"#,
    )
    .await
    .expect("an invited agent can author an event in its channel");
    insert_channel_event(
        pool,
        CHANNEL_EVENT_THREE_ID,
        CHANNEL_TWO_ID,
        1,
        "system",
        None,
        r#"{"type":"turn_finished","unrecognized":"Rust validates this later"}"#,
    )
    .await
    .expect("the same sequence can start a different channel");

    assert!(
        insert_channel_event(
            pool,
            CHANNEL_EVENT_FOUR_ID,
            CHANNEL_ONE_ID,
            1,
            "local_user",
            None,
            r#"{"type":"message","text":"duplicate","addressed_agent_user_ids":[]}"#,
        )
        .await
        .is_err(),
        "a channel sequence cannot be reused"
    );
    assert!(
        insert_channel_event(
            pool,
            CHANNEL_EVENT_FOUR_ID,
            CHANNEL_ONE_ID,
            3,
            "local_user",
            None,
            "not json",
        )
        .await
        .is_err(),
        "event bodies must be valid JSON text"
    );
    assert!(
        insert_channel_event(
            pool,
            CHANNEL_EVENT_FOUR_ID,
            CHANNEL_ONE_ID,
            3,
            "local_user",
            Some(AGENT_USER_ID),
            r#"{"type":"message","text":"bad author","addressed_agent_user_ids":[]}"#,
        )
        .await
        .is_err(),
        "local-user events cannot name an agent author"
    );
    assert!(
        insert_channel_event(
            pool,
            CHANNEL_EVENT_FOUR_ID,
            CHANNEL_ONE_ID,
            3,
            "agent_user",
            None,
            r#"{"type":"message","text":"bad author","addressed_agent_user_ids":[]}"#,
        )
        .await
        .is_err(),
        "agent-user events must name their author"
    );
    assert!(
        insert_channel_event(
            pool,
            CHANNEL_EVENT_FOUR_ID,
            CHANNEL_ONE_ID,
            3,
            "agent_user",
            Some(SECOND_AGENT_USER_ID),
            r#"{"type":"message","text":"bad member","addressed_agent_user_ids":[]}"#,
        )
        .await
        .is_err(),
        "agent-authored events require channel membership"
    );
    assert!(
        insert_channel_event(
            pool,
            "not-a-canonical-uuid",
            CHANNEL_ONE_ID,
            3,
            "local_user",
            None,
            r#"{"type":"message","text":"bad id","addressed_agent_user_ids":[]}"#,
        )
        .await
        .is_err(),
        "event IDs must use canonical UUID text"
    );
    assert!(
        insert_channel_event(
            pool,
            CHANNEL_EVENT_FOUR_ID,
            CHANNEL_ONE_ID,
            0,
            "local_user",
            None,
            r#"{"type":"message","text":"zero sequence","addressed_agent_user_ids":[]}"#,
        )
        .await
        .is_err(),
        "event sequences must start at one"
    );
}

#[tokio::test]
async fn agent_sessions_require_an_invited_agent_pair_and_valid_current_cursors() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("agent user should insert");
    insert_agent_user(pool, SECOND_AGENT_USER_ID, "codex")
        .await
        .expect("second agent user should insert");
    insert_channel(pool, CHANNEL_ONE_ID, "/projects/swack")
        .await
        .expect("first channel should insert");
    insert_channel(pool, CHANNEL_TWO_ID, "/projects/other")
        .await
        .expect("second channel should insert");
    insert_channel_member(pool, CHANNEL_ONE_ID, AGENT_USER_ID)
        .await
        .expect("first membership should insert");
    insert_channel_member(pool, CHANNEL_ONE_ID, SECOND_AGENT_USER_ID)
        .await
        .expect("second membership should insert");

    assert!(
        insert_agent_session(
            pool,
            AGENT_SESSION_ONE_ID,
            CHANNEL_TWO_ID,
            AGENT_USER_ID,
            "idle",
            0,
            None,
        )
        .await
        .is_err(),
        "a session cannot reference a channel-agent pair without a membership"
    );

    insert_agent_session(
        pool,
        AGENT_SESSION_ONE_ID,
        CHANNEL_ONE_ID,
        AGENT_USER_ID,
        "idle",
        0,
        None,
    )
    .await
    .expect("a session can reference an invited agent pair");
    assert!(
        insert_agent_session(
            pool,
            AGENT_SESSION_TWO_ID,
            CHANNEL_ONE_ID,
            AGENT_USER_ID,
            "idle",
            0,
            None,
        )
        .await
        .is_err(),
        "only one session exists for each channel-agent pair"
    );

    for status in [
        "idle",
        "queued",
        "starting",
        "running",
        "failed",
        "needs_rebuild",
    ] {
        query("UPDATE agent_sessions SET status = ? WHERE id = ?")
            .bind(status)
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .expect("every documented session status should be accepted");
    }
    assert!(
        query("UPDATE agent_sessions SET status = 'stopped' WHERE id = ?")
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "undocumented session statuses must be rejected"
    );
    assert!(
        query("UPDATE agent_sessions SET last_delivered_message_seq = -1 WHERE id = ?")
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "the delivery cursor cannot be negative"
    );
    assert!(
        query(
            "UPDATE agent_sessions \
             SET last_delivered_message_seq = last_processed_activity_seq + 1 \
             WHERE id = ?",
        )
        .bind(AGENT_SESSION_ONE_ID)
        .execute(pool)
        .await
        .is_err(),
        "a session cannot claim more delivered message activity than processed activity"
    );
    assert!(
        query("UPDATE agent_sessions SET last_completed_turn_seq = 0 WHERE id = ?")
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "a completed turn sequence must be positive when present"
    );
    assert!(
        query("UPDATE agent_sessions SET provider_session_id = '   ' WHERE id = ?")
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "a provider session ID is either absent or nonblank"
    );
    assert!(
        query("UPDATE agent_sessions SET updated_at = '2026-07-19T00:00:00Z' WHERE id = ?")
            .bind(AGENT_SESSION_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "session timestamps follow the existing SQLx UTC storage contract"
    );

    insert_agent_session(
        pool,
        AGENT_SESSION_TWO_ID,
        CHANNEL_ONE_ID,
        SECOND_AGENT_USER_ID,
        "idle",
        0,
        None,
    )
    .await
    .expect("a second invited agent receives its own session");
}

#[tokio::test]
async fn agent_jobs_enforce_current_delivery_shapes_and_per_session_slots() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");
    let pool = &test_database.pool;

    insert_agent_user(pool, AGENT_USER_ID, "codex")
        .await
        .expect("agent user should insert");
    insert_agent_user(pool, SECOND_AGENT_USER_ID, "codex")
        .await
        .expect("second agent user should insert");
    insert_channel(pool, CHANNEL_ONE_ID, "/projects/swack")
        .await
        .expect("channel should insert");
    insert_channel_member(pool, CHANNEL_ONE_ID, AGENT_USER_ID)
        .await
        .expect("first membership should insert");
    insert_channel_member(pool, CHANNEL_ONE_ID, SECOND_AGENT_USER_ID)
        .await
        .expect("second membership should insert");
    insert_agent_session(
        pool,
        AGENT_SESSION_ONE_ID,
        CHANNEL_ONE_ID,
        AGENT_USER_ID,
        "idle",
        0,
        None,
    )
    .await
    .expect("first session should insert");
    insert_agent_session(
        pool,
        AGENT_SESSION_TWO_ID,
        CHANNEL_ONE_ID,
        SECOND_AGENT_USER_ID,
        "idle",
        0,
        None,
    )
    .await
    .expect("second session should insert");

    assert!(
        insert_agent_job(
            pool,
            AGENT_JOB_ONE_ID,
            MISSING_AGENT_SESSION_ID,
            1,
            "queued",
            0,
            None,
            None,
            None,
        )
        .await
        .is_err(),
        "a job cannot reference a missing session"
    );

    insert_agent_job(
        pool,
        AGENT_JOB_ONE_ID,
        AGENT_SESSION_ONE_ID,
        1,
        "queued",
        0,
        None,
        None,
        None,
    )
    .await
    .expect("the first pending delivery should insert");
    assert!(
        insert_agent_job(
            pool,
            AGENT_JOB_TWO_ID,
            AGENT_SESSION_ONE_ID,
            2,
            "queued",
            0,
            None,
            None,
            None,
        )
        .await
        .is_err(),
        "the partial unique index allows only one queued delivery per session"
    );

    insert_agent_job(
        pool,
        AGENT_JOB_FOUR_ID,
        AGENT_SESSION_ONE_ID,
        4,
        "starting",
        0,
        None,
        Some(standard_timestamp()),
        None,
    )
    .await
    .expect("the first executing job should occupy the session slot");
    assert!(
        insert_agent_job(
            pool,
            AGENT_JOB_FIVE_ID,
            AGENT_SESSION_ONE_ID,
            5,
            "running",
            0,
            None,
            Some(standard_timestamp()),
            None,
        )
        .await
        .is_err(),
        "a starting job prevents a second starting or running job for its session"
    );
    insert_agent_job(
        pool,
        AGENT_JOB_FIVE_ID,
        AGENT_SESSION_TWO_ID,
        1,
        "running",
        0,
        None,
        Some(standard_timestamp()),
        None,
    )
    .await
    .expect("a different session can execute independently");

    assert!(
        query("UPDATE agent_jobs SET status = 'cancelled' WHERE id = ?")
            .bind(AGENT_JOB_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "undocumented job statuses must be rejected"
    );
    assert!(
        query("UPDATE agent_jobs SET attempt_count = -1 WHERE id = ?")
            .bind(AGENT_JOB_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "attempt counts cannot be negative"
    );
    assert!(
        query("UPDATE agent_jobs SET failure_json = 'not json' WHERE id = ?")
            .bind(AGENT_JOB_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "failure details must be valid JSON text and cannot be present on a queued delivery"
    );
    assert!(
        query("UPDATE agent_jobs SET finished_at = '2026-07-19T00:00:00Z' WHERE id = ?")
            .bind(AGENT_JOB_ONE_ID)
            .execute(pool)
            .await
            .is_err(),
        "job lifecycle timestamps use the existing SQLx UTC storage contract"
    );

    query("UPDATE agent_jobs SET status = 'completed', finished_at = ? WHERE id = ?")
        .bind(standard_timestamp())
        .bind(AGENT_JOB_FOUR_ID)
        .execute(pool)
        .await
        .expect("finishing the active job should release the partial-index slot");
    insert_agent_job(
        pool,
        AGENT_JOB_SIX_ID,
        AGENT_SESSION_ONE_ID,
        6,
        "running",
        0,
        None,
        Some(standard_timestamp()),
        None,
    )
    .await
    .expect("a later job can execute after the previous slot is released");

    assert!(
        query("UPDATE agent_jobs SET delivery_reasons = ? WHERE id = ?")
            .bind(r#"["messages", "messages"]"#)
            .bind(AGENT_JOB_SIX_ID)
            .execute(pool)
            .await
            .is_err(),
        "delivery reasons must be a duplicate-free set of known protocol values"
    );
    assert!(
        query("UPDATE agent_jobs SET bootstrap_history_through_seq = 6 WHERE id = ?")
            .bind(AGENT_JOB_SIX_ID)
            .execute(pool)
            .await
            .is_err(),
        "bootstrap history must be strictly before the delivery high-water and require joined"
    );
}

#[tokio::test]
async fn each_pool_connection_has_required_sqlite_pragmas() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");

    let mut first_connection = test_database
        .pool
        .acquire()
        .await
        .expect("first pool connection should open");
    let mut second_connection = test_database
        .pool
        .acquire()
        .await
        .expect("second pool connection should open");

    assert_connection_pragmas(&mut first_connection)
        .await
        .expect("first pool connection should have required pragmas");
    assert_connection_pragmas(&mut second_connection)
        .await
        .expect("second pool connection should have required pragmas");
}

async fn assert_connection_pragmas(connection: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    let foreign_keys: i64 = query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut *connection)
        .await?;
    let journal_mode: String = query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut *connection)
        .await?;
    let busy_timeout: i64 = query_scalar("PRAGMA busy_timeout")
        .fetch_one(&mut *connection)
        .await?;

    assert_eq!(foreign_keys, 1);
    assert_eq!(journal_mode, "wal");
    assert_eq!(busy_timeout, 5_000);

    Ok(())
}

const AGENT_USER_ID: &str = "11111111-1111-4111-8111-111111111111";
const SECOND_AGENT_USER_ID: &str = "22222222-2222-4222-8222-222222222222";
const THIRD_AGENT_USER_ID: &str = "23232323-2323-4232-8232-232323232323";
const CHANNEL_ONE_ID: &str = "33333333-3333-4333-8333-333333333333";
const CHANNEL_TWO_ID: &str = "44444444-4444-4444-8444-444444444444";
const MISSING_CHANNEL_ID: &str = "55555555-5555-4555-8555-555555555555";
const MISSING_AGENT_USER_ID: &str = "66666666-6666-4666-8666-666666666666";
const CHANNEL_EVENT_ONE_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const CHANNEL_EVENT_TWO_ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const CHANNEL_EVENT_THREE_ID: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const CHANNEL_EVENT_FOUR_ID: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const AGENT_SESSION_ONE_ID: &str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
const AGENT_SESSION_TWO_ID: &str = "ffffffff-ffff-4fff-8fff-ffffffffffff";
const MISSING_AGENT_SESSION_ID: &str = "01234567-89ab-4cde-8fab-0123456789ab";
const AGENT_JOB_ONE_ID: &str = "10101010-1010-4010-8010-101010101010";
const AGENT_JOB_TWO_ID: &str = "20202020-2020-4020-8020-202020202020";
const AGENT_JOB_FOUR_ID: &str = "40404040-4040-4040-8040-404040404040";
const AGENT_JOB_FIVE_ID: &str = "50505050-5050-4050-8050-505050505050";
const AGENT_JOB_SIX_ID: &str = "60606060-6060-4060-8060-606060606060";
const TIMESTAMP_TEXT: &str = "2026-07-19T00:00:00+00:00";

fn standard_timestamp() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 7, 19, 0, 0, 0).unwrap()
}

async fn insert_agent_user(pool: &SqlitePool, id: &str, provider: &str) -> Result<(), sqlx::Error> {
    insert_agent_user_with_timestamp(pool, id, provider, standard_timestamp()).await
}

async fn insert_agent_user_with_timestamp(
    pool: &SqlitePool,
    id: &str,
    provider: &str,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO agent_users \
         (id, display_name, provider, model, instructions, role_summary, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind("Architect")
    .bind(provider)
    .bind("gpt-5.6-terra")
    .bind("Review the channel context carefully.")
    .bind("Pragmatic implementation partner")
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_agent_user_with_timestamp_text(
    pool: &SqlitePool,
    id: &str,
    provider: &str,
    created_at: &str,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO agent_users \
         (id, display_name, provider, model, instructions, role_summary, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind("Architect")
    .bind(provider)
    .bind("gpt-5.6-terra")
    .bind("Review the channel context carefully.")
    .bind("Pragmatic implementation partner")
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_channel(
    pool: &SqlitePool,
    id: &str,
    working_directory: &str,
) -> Result<(), sqlx::Error> {
    insert_channel_with_timestamps(
        pool,
        id,
        working_directory,
        standard_timestamp(),
        standard_timestamp(),
    )
    .await
}

async fn insert_channel_with_timestamps(
    pool: &SqlitePool,
    id: &str,
    working_directory: &str,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO channels (id, name, working_directory, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind("team-chat")
    .bind(working_directory)
    .bind(created_at)
    .bind(updated_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_channel_with_timestamp_text(
    pool: &SqlitePool,
    id: &str,
    working_directory: &str,
    created_at: &str,
    updated_at: &str,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO channels (id, name, working_directory, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind("team-chat")
    .bind(working_directory)
    .bind(created_at)
    .bind(updated_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_channel_member(
    pool: &SqlitePool,
    channel_id: &str,
    agent_user_id: &str,
) -> Result<(), sqlx::Error> {
    insert_channel_member_with_timestamp(pool, channel_id, agent_user_id, standard_timestamp())
        .await
}

async fn insert_channel_member_with_timestamp(
    pool: &SqlitePool,
    channel_id: &str,
    agent_user_id: &str,
    joined_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO channel_agent_members (channel_id, agent_user_id, joined_at) \
         VALUES (?, ?, ?)",
    )
    .bind(channel_id)
    .bind(agent_user_id)
    .bind(joined_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_channel_member_with_timestamp_text(
    pool: &SqlitePool,
    channel_id: &str,
    agent_user_id: &str,
    joined_at: &str,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO channel_agent_members (channel_id, agent_user_id, joined_at) \
         VALUES (?, ?, ?)",
    )
    .bind(channel_id)
    .bind(agent_user_id)
    .bind(joined_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_channel_event(
    pool: &SqlitePool,
    id: &str,
    channel_id: &str,
    seq: i64,
    author_type: &str,
    author_agent_user_id: Option<&str>,
    body_json: &str,
) -> Result<(), sqlx::Error> {
    insert_channel_event_with_timestamp(
        pool,
        id,
        channel_id,
        seq,
        author_type,
        author_agent_user_id,
        body_json,
        standard_timestamp(),
    )
    .await
}

async fn insert_channel_event_with_timestamp(
    pool: &SqlitePool,
    id: &str,
    channel_id: &str,
    seq: i64,
    author_type: &str,
    author_agent_user_id: Option<&str>,
    body_json: &str,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO channel_events \
         (id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(channel_id)
    .bind(seq)
    .bind(author_type)
    .bind(author_agent_user_id)
    .bind(body_json)
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_agent_session(
    pool: &SqlitePool,
    id: &str,
    channel_id: &str,
    agent_user_id: &str,
    status: &str,
    last_delivered_message_seq: i64,
    last_completed_turn_seq: Option<i64>,
) -> Result<(), sqlx::Error> {
    insert_agent_session_with_timestamps(
        pool,
        id,
        channel_id,
        agent_user_id,
        status,
        last_delivered_message_seq,
        last_completed_turn_seq,
        standard_timestamp(),
        standard_timestamp(),
    )
    .await
}

async fn insert_agent_session_with_timestamps(
    pool: &SqlitePool,
    id: &str,
    channel_id: &str,
    agent_user_id: &str,
    status: &str,
    last_delivered_message_seq: i64,
    last_completed_turn_seq: Option<i64>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO agent_sessions \
         (id, channel_id, agent_user_id, provider_session_id, status, \
          last_delivered_message_seq, last_processed_activity_seq, last_completed_turn_seq, \
          created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(channel_id)
    .bind(agent_user_id)
    .bind(Option::<&str>::None)
    .bind(status)
    .bind(last_delivered_message_seq)
    .bind(last_delivered_message_seq)
    .bind(last_completed_turn_seq)
    .bind(created_at)
    .bind(updated_at)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn insert_agent_job(
    pool: &SqlitePool,
    id: &str,
    agent_session_id: &str,
    delivery_through_seq: i64,
    status: &str,
    attempt_count: i64,
    failure_json: Option<&str>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    insert_agent_job_with_timestamps(
        pool,
        id,
        agent_session_id,
        delivery_through_seq,
        status,
        attempt_count,
        failure_json,
        started_at,
        finished_at,
        standard_timestamp(),
    )
    .await
}

async fn insert_agent_job_with_timestamps(
    pool: &SqlitePool,
    id: &str,
    agent_session_id: &str,
    delivery_through_seq: i64,
    status: &str,
    attempt_count: i64,
    failure_json: Option<&str>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO agent_jobs \
         (id, agent_session_id, delivery_through_seq, delivery_reasons, \
          bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
          started_at, finished_at, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(agent_session_id)
    .bind(delivery_through_seq)
    .bind(r#"["messages"]"#)
    .bind(Option::<i64>::None)
    .bind(created_at)
    .bind(status)
    .bind(attempt_count)
    .bind(failure_json)
    .bind(started_at)
    .bind(finished_at)
    .bind(created_at)
    .execute(pool)
    .await
    .map(|_| ())
}

fn chrono_sqlx_timestamp_values() -> [DateTime<Utc>; 4] {
    let seconds = Utc.with_ymd_and_hms(2026, 7, 19, 0, 0, 0).unwrap();
    let milliseconds = seconds.with_nanosecond(120_000_000).unwrap();
    let microseconds = seconds.with_nanosecond(123_450_000).unwrap();
    let nanoseconds = seconds.with_nanosecond(123_456_780).unwrap();

    [seconds, milliseconds, microseconds, nanoseconds]
}

fn sqlx_timestamp_text(timestamp: &DateTime<Utc>) -> String {
    timestamp.to_rfc3339_opts(SecondsFormat::AutoSi, false)
}

fn timestamp_rejection_id(kind: u8, index: usize) -> String {
    format!("7{kind:07x}-0000-4000-8000-{index:012x}")
}

fn assert_timestamp_check_violation(
    result: Result<(), sqlx::Error>,
    malformed_timestamp: &str,
    field: &str,
) {
    let error = match result {
        Ok(()) => panic!("{field} accepted malformed timestamp {malformed_timestamp}"),
        Err(error) => error,
    };
    assert!(
        error
            .as_database_error()
            .is_some_and(|database_error| database_error.is_check_violation()),
        "{field} must reject {malformed_timestamp} with a CHECK violation, received: {error}"
    );
}
