use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use clickhouse::Row;
use redis::streams::StreamReadReply;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};

static LAST_TS_NANOS: AtomicU64 = AtomicU64::new(0);

/// Returns a strictly monotonic UTC timestamp in nanoseconds for ReplacingMergeTree
/// `version` and append-only `lead_actions.seq`.
pub fn next_monotonic_nanos() -> u64 {
    let now = Utc::now().timestamp_nanos_opt().unwrap_or(0).max(0) as u64;
    loop {
        let prev = LAST_TS_NANOS.load(Ordering::Relaxed);
        let next = now.max(prev.saturating_add(1));
        if LAST_TS_NANOS
            .compare_exchange_weak(prev, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return next;
        }
    }
}

/// Human-readable JSON representation stored in Redis Streams and hot snapshots.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeadRecord {
    pub account_id: Uuid,
    pub lead_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: u64,
    pub is_deleted: u8,
    pub source: String,
    pub status: String,
    pub assigned_to: Option<Uuid>,
    pub email: String,
    pub phone: String,
    pub name: String,
    pub company: String,
    pub tags: Vec<String>,
    pub payload: String,
    pub external_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeadActionRecord {
    pub account_id: Uuid,
    pub lead_id: Uuid,
    pub seq: u64,
    pub created_at: DateTime<Utc>,
    pub actor_user_id: Option<Uuid>,
    pub actor_type: String,
    pub action: String,
    pub source: String,
    pub diff: String,
}

/// ClickHouse RowBinary representation for `leads`.
#[derive(Debug, Clone, Row, Serialize, Deserialize)]
pub struct ChLeadRow {
    #[serde(with = "clickhouse::serde::uuid")]
    pub account_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub lead_id: Uuid,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub updated_at: DateTime<Utc>,
    pub version: u64,
    pub is_deleted: u8,
    pub source: String,
    pub status: String,
    #[serde(with = "clickhouse::serde::uuid::option")]
    pub assigned_to: Option<Uuid>,
    pub email: String,
    pub phone: String,
    pub name: String,
    pub company: String,
    pub tags: Vec<String>,
    pub payload: String,
    pub external_id: String,
}

impl From<LeadRecord> for ChLeadRow {
    fn from(r: LeadRecord) -> Self {
        Self {
            account_id: r.account_id,
            lead_id: r.lead_id,
            created_at: r.created_at,
            updated_at: r.updated_at,
            version: r.version,
            is_deleted: r.is_deleted,
            source: r.source,
            status: r.status,
            assigned_to: r.assigned_to,
            email: r.email,
            phone: r.phone,
            name: r.name,
            company: r.company,
            tags: r.tags,
            payload: r.payload,
            external_id: r.external_id,
        }
    }
}

impl From<ChLeadRow> for LeadRecord {
    fn from(r: ChLeadRow) -> Self {
        Self {
            account_id: r.account_id,
            lead_id: r.lead_id,
            created_at: r.created_at,
            updated_at: r.updated_at,
            version: r.version,
            is_deleted: r.is_deleted,
            source: r.source,
            status: r.status,
            assigned_to: r.assigned_to,
            email: r.email,
            phone: r.phone,
            name: r.name,
            company: r.company,
            tags: r.tags,
            payload: r.payload,
            external_id: r.external_id,
        }
    }
}

/// ClickHouse RowBinary representation for `lead_actions`.
#[derive(Debug, Clone, Row, Serialize, Deserialize)]
pub struct ChLeadActionRow {
    #[serde(with = "clickhouse::serde::uuid")]
    pub account_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub lead_id: Uuid,
    pub seq: u64,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "clickhouse::serde::uuid::option")]
    pub actor_user_id: Option<Uuid>,
    pub actor_type: String,
    pub action: String,
    pub source: String,
    pub diff: String,
}

impl From<LeadActionRecord> for ChLeadActionRow {
    fn from(r: LeadActionRecord) -> Self {
        Self {
            account_id: r.account_id,
            lead_id: r.lead_id,
            seq: r.seq,
            created_at: r.created_at,
            actor_user_id: r.actor_user_id,
            actor_type: r.actor_type,
            action: r.action,
            source: r.source,
            diff: r.diff,
        }
    }
}

impl From<ChLeadActionRow> for LeadActionRecord {
    fn from(r: ChLeadActionRow) -> Self {
        Self {
            account_id: r.account_id,
            lead_id: r.lead_id,
            seq: r.seq,
            created_at: r.created_at,
            actor_user_id: r.actor_user_id,
            actor_type: r.actor_type,
            action: r.action,
            source: r.source,
            diff: r.diff,
        }
    }
}

pub fn lead_hot_key(account_id: Uuid, lead_id: Uuid) -> String {
    format!("lead_hot:{account_id}:{lead_id}")
}

pub fn lead_actions_hot_key(account_id: Uuid, lead_id: Uuid) -> String {
    format!("lead_actions_hot:{account_id}:{lead_id}")
}

/// Pushes a lead and its audit action onto Redis Streams and updates short-TTL
/// read-your-own-writes snapshots so edits appear instantly before the ~1s flush.
pub async fn enqueue_lead_and_action(
    state: &AppState,
    lead: &LeadRecord,
    action: &LeadActionRecord,
    hot_action_limit: usize,
) -> AppResult<()> {
    let lead_json = serde_json::to_string(lead).map_err(AppError::internal)?;
    let action_json = serde_json::to_string(action).map_err(AppError::internal)?;
    let hot_key = lead_hot_key(lead.account_id, lead.lead_id);
    let actions_key = lead_actions_hot_key(lead.account_id, lead.lead_id);
    let trim_end = hot_action_limit.saturating_sub(1) as isize;

    let mut r = state.redis.clone();
    let _: () = redis::pipe()
        .atomic()
        .cmd("XADD")
        .arg(&state.config.stream_leads)
        .arg("MAXLEN")
        .arg("~")
        .arg(state.config.stream_maxlen)
        .arg("*")
        .arg("data")
        .arg(&lead_json)
        .cmd("XADD")
        .arg(&state.config.stream_actions)
        .arg("MAXLEN")
        .arg("~")
        .arg(state.config.stream_maxlen)
        .arg("*")
        .arg("data")
        .arg(&action_json)
        .cmd("SET")
        .arg(&hot_key)
        .arg(&lead_json)
        .arg("EX")
        .arg(60)
        .cmd("LPUSH")
        .arg(&actions_key)
        .arg(&action_json)
        .cmd("LTRIM")
        .arg(&actions_key)
        .arg(0)
        .arg(trim_end.max(0))
        .cmd("EXPIRE")
        .arg(&actions_key)
        .arg(60)
        .query_async(&mut r)
        .await?;

    Ok(())
}

/// High-throughput batch enqueue (used by webhooks & bulk endpoint).
pub async fn enqueue_batch(
    state: &AppState,
    items: &[(LeadRecord, LeadActionRecord)],
) -> AppResult<()> {
    if items.is_empty() {
        return Ok(());
    }

    let mut pipe = redis::pipe();
    for (lead, action) in items {
        let lead_json = serde_json::to_string(lead).map_err(AppError::internal)?;
        let action_json = serde_json::to_string(action).map_err(AppError::internal)?;
        pipe.cmd("XADD")
            .arg(&state.config.stream_leads)
            .arg("MAXLEN")
            .arg("~")
            .arg(state.config.stream_maxlen)
            .arg("*")
            .arg("data")
            .arg(lead_json)
            .cmd("XADD")
            .arg(&state.config.stream_actions)
            .arg("MAXLEN")
            .arg("~")
            .arg(state.config.stream_maxlen)
            .arg("*")
            .arg("data")
            .arg(action_json);
    }

    let mut r = state.redis.clone();
    let _: () = pipe.query_async(&mut r).await?;
    Ok(())
}

async fn ensure_group(conn: &mut redis::aio::ConnectionManager, stream: &str, group: &str) {
    let res: redis::RedisResult<String> = redis::cmd("XGROUP")
        .arg("CREATE")
        .arg(stream)
        .arg(group)
        .arg("0-0")
        .arg("MKSTREAM")
        .query_async(conn)
        .await;
    if let Err(err) = res {
        let msg = err.to_string();
        if !msg.contains("BUSYGROUP") {
            tracing::warn!(%stream, %group, error = %msg, "failed creating consumer group");
        }
    }
}

/// Background worker loop: consumes `stream:leads` and `stream:lead_actions` via
/// Redis consumer groups, batches rows, inserts into ClickHouse, and XACKs only
/// after ClickHouse confirms each batch.
pub async fn run_worker(state: AppState, mut shutdown_rx: watch::Receiver<bool>) {
    let cfg = state.config.clone();
    let mut conn = match redis::aio::ConnectionManager::new(state.redis_client.clone()).await {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(error = %err, "worker failed to open dedicated Redis connection");
            return;
        }
    };

    ensure_group(&mut conn, &cfg.stream_leads, &cfg.stream_group).await;
    ensure_group(&mut conn, &cfg.stream_actions, &cfg.stream_group).await;

    let mut lead_buf: Vec<(String, LeadRecord)> = Vec::with_capacity(cfg.batch_max_rows);
    let mut action_buf: Vec<(String, LeadActionRecord)> = Vec::with_capacity(cfg.batch_max_rows);
    let mut last_flush = Instant::now();
    let flush_every = Duration::from_millis(cfg.batch_flush_ms);
    let mut last_sweep = Instant::now();
    let sweep_every = Duration::from_secs(cfg.retention_sweep_interval_seconds.max(60));

    tracing::info!(
        group = %cfg.stream_group,
        consumer = %cfg.stream_consumer,
        batch_max = cfg.batch_max_rows,
        flush_ms = cfg.batch_flush_ms,
        "ClickHouse stream worker started"
    );

    loop {
        let should_stop = *shutdown_rx.borrow();

        if !should_stop {
            let remaining = cfg.batch_max_rows.saturating_sub(lead_buf.len().max(action_buf.len()));
            let read_count = remaining.clamp(1, 500);

            let reply: redis::RedisResult<Option<StreamReadReply>> = redis::cmd("XREADGROUP")
                .arg("GROUP")
                .arg(&cfg.stream_group)
                .arg(&cfg.stream_consumer)
                .arg("COUNT")
                .arg(read_count)
                .arg("BLOCK")
                .arg(250)
                .arg("STREAMS")
                .arg(&cfg.stream_leads)
                .arg(&cfg.stream_actions)
                .arg(">")
                .arg(">")
                .query_async(&mut conn)
                .await;

            match reply {
                Ok(Some(data)) => {
                    for stream_key in data.keys {
                        let is_leads = stream_key.key == cfg.stream_leads;
                        for entry in stream_key.ids {
                            let Some(raw) = extract_data_field(&entry.map) else {
                                tracing::warn!(stream = %stream_key.key, id = %entry.id, "dead-letter: missing data field");
                                ack_ids(&mut conn, &stream_key.key, &cfg.stream_group, &[entry.id]).await;
                                continue;
                            };

                            if is_leads {
                                match serde_json::from_str::<LeadRecord>(&raw) {
                                    Ok(rec) => lead_buf.push((entry.id, rec)),
                                    Err(err) => {
                                        tracing::error!(stream = %stream_key.key, id = %entry.id, error = %err, "dead-letter: invalid lead JSON");
                                        ack_ids(&mut conn, &stream_key.key, &cfg.stream_group, &[entry.id]).await;
                                    }
                                }
                            } else {
                                match serde_json::from_str::<LeadActionRecord>(&raw) {
                                    Ok(rec) => action_buf.push((entry.id, rec)),
                                    Err(err) => {
                                        tracing::error!(stream = %stream_key.key, id = %entry.id, error = %err, "dead-letter: invalid action JSON");
                                        ack_ids(&mut conn, &stream_key.key, &cfg.stream_group, &[entry.id]).await;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    tracing::error!(error = %err, "XREADGROUP error; backing off briefly");
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }

        let timed_out = last_flush.elapsed() >= flush_every;
        let full = lead_buf.len() >= cfg.batch_max_rows || action_buf.len() >= cfg.batch_max_rows;

        if !lead_buf.is_empty() && (timed_out || full || should_stop)
            && flush_leads(&state, &mut conn, &mut lead_buf).await
        {
            last_flush = Instant::now();
        }

        if !action_buf.is_empty() && (timed_out || full || should_stop)
            && flush_actions(&state, &mut conn, &mut action_buf).await
        {
            last_flush = Instant::now();
        }

        if last_sweep.elapsed() >= sweep_every && !should_stop {
            last_sweep = Instant::now();
            if let Err(err) = sweep_old_actions(&state).await {
                tracing::warn!(error = %err, "retention sweep failed");
            }
        }

        if should_stop {
            tracing::info!(
                remaining_leads = lead_buf.len(),
                remaining_actions = action_buf.len(),
                "worker flushed and exiting"
            );
            break;
        }

        // Check for shutdown signal without busy looping.
        if shutdown_rx.has_changed().unwrap_or(false) && *shutdown_rx.borrow() {
            continue;
        }
    }
}

fn extract_data_field(map: &HashMap<String, redis::Value>) -> Option<String> {
    map.get("data")
        .and_then(|v| redis::from_redis_value::<String>(v.clone()).ok())
}

async fn flush_leads(
    state: &AppState,
    conn: &mut redis::aio::ConnectionManager,
    buf: &mut Vec<(String, LeadRecord)>,
) -> bool {
    let mut inserter = match state.ch.insert::<ChLeadRow>("leads").await {
        Ok(i) => i,
        Err(err) => {
            tracing::error!(error = %err, count = buf.len(), "failed to open ClickHouse leads insert");
            return false;
        }
    };

    for (_, rec) in buf.iter() {
        if let Err(err) = inserter.write(&ChLeadRow::from(rec.clone())).await {
            tracing::error!(error = %err, "failed writing lead row to ClickHouse buffer");
            return false;
        }
    }

    if let Err(err) = inserter.end().await {
        tracing::error!(error = %err, count = buf.len(), "ClickHouse leads batch commit failed; keeping unacked");
        return false;
    }

    let ids: Vec<String> = buf.drain(..).map(|(id, _)| id).collect();
    let count = ids.len();
    ack_ids(conn, &state.config.stream_leads, &state.config.stream_group, &ids).await;
    tracing::debug!(count, "flushed leads batch to ClickHouse");
    true
}

async fn flush_actions(
    state: &AppState,
    conn: &mut redis::aio::ConnectionManager,
    buf: &mut Vec<(String, LeadActionRecord)>,
) -> bool {
    let mut inserter = match state.ch.insert::<ChLeadActionRow>("lead_actions").await {
        Ok(i) => i,
        Err(err) => {
            tracing::error!(error = %err, count = buf.len(), "failed to open ClickHouse lead_actions insert");
            return false;
        }
    };

    for (_, rec) in buf.iter() {
        if let Err(err) = inserter.write(&ChLeadActionRow::from(rec.clone())).await {
            tracing::error!(error = %err, "failed writing lead_action row to ClickHouse buffer");
            return false;
        }
    }

    if let Err(err) = inserter.end().await {
        tracing::error!(error = %err, count = buf.len(), "ClickHouse lead_actions batch commit failed; keeping unacked");
        return false;
    }

    let ids: Vec<String> = buf.drain(..).map(|(id, _)| id).collect();
    let count = ids.len();
    ack_ids(conn, &state.config.stream_actions, &state.config.stream_group, &ids).await;
    tracing::debug!(count, "flushed lead_actions batch to ClickHouse");
    true
}

async fn ack_ids(
    conn: &mut redis::aio::ConnectionManager,
    stream: &str,
    group: &str,
    ids: &[String],
) {
    if ids.is_empty() {
        return;
    }
    let mut cmd = redis::cmd("XACK");
    cmd.arg(stream).arg(group);
    for id in ids {
        cmd.arg(id);
    }
    if let Err(err) = cmd.query_async::<i64>(conn).await {
        tracing::warn!(%stream, %group, error = %err, "XACK failed");
    }
}

/// Bulk background retention cleanup based on each account's plan `action_retention_days`.
/// Never deletes synchronously on the hot write path.
async fn sweep_old_actions(state: &AppState) -> anyhow::Result<()> {
    let rows: Vec<(Uuid, i32)> = sqlx::query_as(
        r#"
        SELECT a.id, p.action_retention_days
        FROM accounts a
        JOIN plans p ON p.id = a.plan_id
        "#,
    )
    .fetch_all(&state.pg)
    .await?;

    for (account_id, retention_days) in rows {
        let days = retention_days.max(1);
        let stmt = format!(
            "ALTER TABLE lead_actions DELETE WHERE account_id = '{account_id}' AND created_at < now() - INTERVAL {days} DAY"
        );
        // Lightweight async mutation run at most once per retention sweep interval.
        let _ = state.ch.query(&stmt).execute().await;
    }
    Ok(())
}
