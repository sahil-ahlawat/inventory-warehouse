use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clickhouse::Client as ChClient;
use redis::aio::ConnectionManager;
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::config::Config;
use crate::features::email::EmailService;

const PG_MIGRATION_001: &str = include_str!("../migrations/postgres/001_init.sql");
const CH_MIGRATION_001: &str = include_str!("../migrations/clickhouse/001_init.sql");
const MIGRATION_LOCK_KEY: i64 = 7_823_941_002;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub pg: PgPool,
    pub ch: ChClient,
    pub redis: ConnectionManager,
    pub redis_client: redis::Client,
    pub email: EmailService,
    pub http: reqwest::Client,
}

pub async fn build_state(config: Config) -> Result<AppState> {
    let pg = PgPoolOptions::new()
        .max_connections(config.pg_max_connections)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&config.database_url)
        .await
        .context("failed to connect to PostgreSQL")?;

    let mut ch = ChClient::default()
        .with_url(&config.clickhouse_url)
        .with_database(&config.clickhouse_db)
        .with_user(&config.clickhouse_user);
    if !config.clickhouse_password.is_empty() {
        ch = ch.with_password(&config.clickhouse_password);
    }

    let redis_client =
        redis::Client::open(config.redis_url.as_str()).context("invalid REDIS_URL")?;
    let redis = ConnectionManager::new(redis_client.clone())
        .await
        .context("failed to connect to Redis")?;

    let email = EmailService::new(&config)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .context("failed to build HTTP client")?;

    Ok(AppState {
        config: Arc::new(config),
        pg,
        ch,
        redis,
        redis_client,
        email,
        http,
    })
}

pub async fn run_migrations(state: &AppState) -> Result<()> {
    // Use PostgreSQL advisory lock so concurrent K8s pod startups never race.
    let mut conn = state.pg.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut *conn)
        .await?;

    let pg_res = sqlx::raw_sql(PG_MIGRATION_001).execute(&mut *conn).await;

    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut *conn)
        .await;
    pg_res.context("failed to run PostgreSQL migration")?;

    // Ensure ClickHouse database exists and apply table DDL statements.
    let ch_admin = state.ch.clone().with_database("default");
    let create_db = format!(
        "CREATE DATABASE IF NOT EXISTS `{}`",
        state.config.clickhouse_db.replace('`', "")
    );
    ch_admin
        .query(&create_db)
        .execute()
        .await
        .context("failed to ensure ClickHouse database")?;

    for stmt in split_sql_statements(CH_MIGRATION_001) {
        state
            .ch
            .query(stmt)
            .execute()
            .await
            .with_context(|| format!("failed to execute ClickHouse DDL: {stmt}"))?;
    }

    tracing::info!("database migrations applied successfully");
    Ok(())
}

pub async fn health_check(state: &AppState) -> Result<()> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pg)
        .await
        .context("postgres ping failed")?;

    state
        .ch
        .query("SELECT 1")
        .execute()
        .await
        .context("clickhouse ping failed")?;

    let mut r = state.redis.clone();
    let pong: String = redis::cmd("PING")
        .query_async(&mut r)
        .await
        .context("redis ping failed")?;
    if pong != "PONG" {
        anyhow::bail!("unexpected redis PING response: {pong}");
    }
    Ok(())
}

fn split_sql_statements(sql: &str) -> Vec<&str> {
    sql.split(';')
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.lines()
                    .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with("--"))
        })
        .collect()
}
