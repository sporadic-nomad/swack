mod support {
    pub mod database;
}

use chrono::{DateTime, SecondsFormat, TimeZone, Timelike, Utc};
use sqlx::{query, query_scalar, SqliteConnection, SqlitePool};

use support::database::open_test_database;

#[tokio::test]
async fn fresh_temporary_database_runs_embedded_migrations_idempotently() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");

    assert_eq!(
        applied_migration_versions(&test_database.pool).await,
        vec![1, 2],
        "a fresh database should receive every embedded migration"
    );

    swack_lib::database::run_migrations(&test_database.pool)
        .await
        .expect("running embedded migrations a second time should succeed");
    assert_eq!(
        applied_migration_versions(&test_database.pool).await,
        vec![1, 2],
        "rerunning migrations should not record migrations twice"
    );

    test_database.pool.close().await;
    let reopened_pool = swack_lib::database::open_test_database(&test_database.database_path)
        .await
        .expect("opening an already migrated temporary database should succeed");
    assert_eq!(
        applied_migration_versions(&reopened_pool).await,
        vec![1, 2],
        "reopening a migrated database should not reapply migrations"
    );
    reopened_pool.close().await;
}

#[tokio::test]
async fn identity_and_channel_schema_enforces_v1_constraints() {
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
        "only the V1 Codex provider wire value is allowed"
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
            "2026-07-19T00:00:00.123+00:00",
            "2026-07-19T00:00:00.123456+00:00",
            "2026-07-19T00:00:00.123456789+00:00",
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
        "2026-07-19T00:00:00.000+00:00",
        "2026-07-19T00:00:00.123000+00:00",
        "2026-07-19T00:00:00.123456000+00:00",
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

async fn applied_migration_versions(pool: &SqlitePool) -> Vec<i64> {
    query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(pool)
        .await
        .expect("applied migration versions should be readable")
}

const AGENT_USER_ID: &str = "11111111-1111-4111-8111-111111111111";
const SECOND_AGENT_USER_ID: &str = "22222222-2222-4222-8222-222222222222";
const CHANNEL_ONE_ID: &str = "33333333-3333-4333-8333-333333333333";
const CHANNEL_TWO_ID: &str = "44444444-4444-4444-8444-444444444444";
const MISSING_CHANNEL_ID: &str = "55555555-5555-4555-8555-555555555555";
const MISSING_AGENT_USER_ID: &str = "66666666-6666-4666-8666-666666666666";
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
        "INSERT INTO agent_users (id, display_name, provider, model, instructions, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind("Architect")
    .bind(provider)
    .bind("gpt-5-codex")
    .bind("Review the channel context carefully.")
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
        "INSERT INTO agent_users (id, display_name, provider, model, instructions, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind("Architect")
    .bind(provider)
    .bind("gpt-5-codex")
    .bind("Review the channel context carefully.")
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

fn chrono_sqlx_timestamp_values() -> [DateTime<Utc>; 4] {
    let seconds = Utc.with_ymd_and_hms(2026, 7, 19, 0, 0, 0).unwrap();
    let milliseconds = seconds.with_nanosecond(123_000_000).unwrap();
    let microseconds = seconds.with_nanosecond(123_456_000).unwrap();
    let nanoseconds = seconds.with_nanosecond(123_456_789).unwrap();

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
    let error = result.expect_err("malformed timestamp insertion should fail");
    assert!(
        error
            .as_database_error()
            .is_some_and(|database_error| database_error.is_check_violation()),
        "{field} must reject {malformed_timestamp} with a CHECK violation, received: {error}"
    );
}
