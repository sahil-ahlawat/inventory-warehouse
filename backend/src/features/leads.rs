use std::collections::HashSet;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::features::{
    accounts,
    ingest::{self, ChLeadActionRow, ChLeadRow, LeadActionRecord, LeadRecord},
    rbac::{AuthCtx, Role},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/leads", get(list_leads).post(create_lead))
        .route("/leads/bulk", post(bulk_create_leads))
        .route("/leads/export", get(export_leads_csv))
        .route(
            "/leads/{lead_id}",
            get(get_lead).patch(update_lead).delete(delete_lead),
        )
        .route("/leads/{lead_id}/actions", get(list_lead_actions))
}

#[derive(Deserialize)]
struct ListLeadsQuery {
    status: Option<String>,
    source: Option<String>,
    search: Option<String>,
    assigned_to: Option<Uuid>,
    cursor: Option<String>,
    limit: Option<u32>,
}

#[derive(Serialize)]
struct ListLeadsResp {
    items: Vec<LeadRecord>,
    next_cursor: Option<String>,
}

fn encode_cursor(ts: DateTime<Utc>, id: Uuid) -> String {
    let raw = format!("{}:{id}", ts.timestamp_millis());
    URL_SAFE_NO_PAD.encode(raw)
}

fn decode_cursor(cursor: &str) -> AppResult<(i64, Uuid)> {
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor.trim())
        .map_err(|_| AppError::BadRequest("invalid cursor".into()))?;
    let s = String::from_utf8(bytes).map_err(|_| AppError::BadRequest("invalid cursor".into()))?;
    let (ts_str, id_str) = s
        .split_once(':')
        .ok_or_else(|| AppError::BadRequest("invalid cursor".into()))?;
    let ts_ms = ts_str
        .parse::<i64>()
        .map_err(|_| AppError::BadRequest("invalid cursor timestamp".into()))?;
    let id = Uuid::parse_str(id_str)
        .map_err(|_| AppError::BadRequest("invalid cursor id".into()))?;
    Ok((ts_ms, id))
}

fn escape_ch_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

async fn list_leads(
    State(state): State<AppState>,
    auth: AuthCtx,
    Query(q): Query<ListLeadsQuery>,
) -> AppResult<Json<ListLeadsResp>> {
    auth.require_scope("leads:read")?;
    let limit = q.limit.unwrap_or(30).clamp(1, 100);
    let fetch_limit = limit + 1;

    let mut clauses = vec![
        format!("account_id = '{}'", auth.account_id),
        "is_deleted = 0".to_owned(),
    ];

    if auth.restricted_to_assigned()
        && let Some(uid) = auth.user_id
    {
        clauses.push(format!("(assigned_to = '{uid}' OR assigned_to IS NULL)"));
    } else if let Some(assigned) = q.assigned_to {
        clauses.push(format!("assigned_to = '{assigned}'"));
    }

    if let Some(status) = q.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push(format!("status = '{}'", escape_ch_str(status)));
    }

    if let Some(source) = q.source.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push(format!("source = '{}'", escape_ch_str(source)));
    }

    if let Some(search) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pat = escape_ch_str(&search.to_ascii_lowercase());
        clauses.push(format!(
            "(positionCaseInsensitive(email, '{pat}') > 0 OR positionCaseInsensitive(name, '{pat}') > 0 OR positionCaseInsensitive(company, '{pat}') > 0 OR positionCaseInsensitive(phone, '{pat}') > 0)"
        ));
    }

    if let Some(cursor) = q.cursor.as_deref().filter(|s| !s.trim().is_empty()) {
        let (ts_ms, cid) = decode_cursor(cursor)?;
        clauses.push(format!(
            "(created_at, lead_id) < (fromUnixTimestamp64Milli({ts_ms}, 'UTC'), '{cid}')"
        ));
    }

    let sql = format!(
        "SELECT ?fields FROM leads FINAL WHERE {} ORDER BY created_at DESC, lead_id DESC LIMIT {} SETTINGS do_not_merge_across_partitions_select_final = 1",
        clauses.join(" AND "),
        fetch_limit
    );

    let rows: Vec<ChLeadRow> = state.ch.query(&sql).fetch_all().await?;
    let has_more = rows.len() as u32 > limit;
    let mut items: Vec<LeadRecord> = rows
        .into_iter()
        .take(limit as usize)
        .map(LeadRecord::from)
        .collect();

    // Overlay any fresh hot snapshots so recently edited rows show updated fields immediately.
    let mut r = state.redis.clone();
    for item in &mut items {
        let hot_key = ingest::lead_hot_key(auth.account_id, item.lead_id);
        if let Ok(Some(json_str)) = redis::cmd("GET")
            .arg(&hot_key)
            .query_async::<Option<String>>(&mut r)
            .await
            && let Ok(hot) = serde_json::from_str::<LeadRecord>(&json_str)
            && hot.version > item.version
        {
            *item = hot;
        }
    }
    items.retain(|l| l.is_deleted == 0);

    let next_cursor = if has_more {
        items.last().map(|l| encode_cursor(l.created_at, l.lead_id))
    } else {
        None
    };

    Ok(Json(ListLeadsResp { items, next_cursor }))
}

#[derive(Debug, Deserialize)]
pub struct CreateLeadReq {
    pub email: Option<String>,
    pub phone: Option<String>,
    pub name: Option<String>,
    pub company: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub assigned_to: Option<Uuid>,
    pub tags: Option<Vec<String>>,
    pub payload: Option<Value>,
    pub external_id: Option<String>,
}

async fn create_lead(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<CreateLeadReq>,
) -> AppResult<(StatusCode, Json<LeadRecord>)> {
    auth.require_min_role(Role::Agent)?;
    auth.require_scope("leads:write")?;

    let meta = accounts::get_account_meta(&state, auth.account_id).await?;
    let now = Utc::now();
    let version = ingest::next_monotonic_nanos();
    let lead = LeadRecord {
        account_id: auth.account_id,
        lead_id: Uuid::now_v7(),
        created_at: now,
        updated_at: now,
        version,
        is_deleted: 0,
        source: req
            .source
            .unwrap_or_else(|| "manual".into())
            .trim()
            .to_ascii_lowercase(),
        status: req
            .status
            .unwrap_or_else(|| "new".into())
            .trim()
            .to_ascii_lowercase(),
        assigned_to: req.assigned_to.or_else(|| {
            if auth.role == Role::Agent {
                auth.user_id
            } else {
                None
            }
        }),
        email: req.email.unwrap_or_default().trim().to_ascii_lowercase(),
        phone: req.phone.unwrap_or_default().trim().to_owned(),
        name: req.name.unwrap_or_default().trim().to_owned(),
        company: req.company.unwrap_or_default().trim().to_owned(),
        tags: req.tags.unwrap_or_default(),
        payload: req
            .payload
            .map(|v| v.to_string())
            .unwrap_or_else(|| "{}".into()),
        external_id: req.external_id.unwrap_or_default().trim().to_owned(),
    };

    let action = LeadActionRecord {
        account_id: auth.account_id,
        lead_id: lead.lead_id,
        seq: ingest::next_monotonic_nanos(),
        created_at: now,
        actor_user_id: auth.user_id,
        actor_type: auth.actor_type().to_owned(),
        action: "created".into(),
        source: lead.source.clone(),
        diff: json!({
            "status": lead.status,
            "email": lead.email,
            "name": lead.name,
        })
        .to_string(),
    };

    ingest::enqueue_lead_and_action(&state, &lead, &action, meta.action_log_limit as usize).await?;
    Ok((StatusCode::ACCEPTED, Json(lead)))
}

async fn bulk_create_leads(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(items): Json<Vec<CreateLeadReq>>,
) -> AppResult<(StatusCode, Json<Value>)> {
    auth.require_min_role(Role::Agent)?;
    auth.require_scope("leads:write")?;
    if items.is_empty() {
        return Err(AppError::BadRequest("bulk payload cannot be empty".into()));
    }
    if items.len() > 1000 {
        return Err(AppError::BadRequest(
            "maximum 1000 leads per bulk request".into(),
        ));
    }

    let now = Utc::now();
    let mut batch = Vec::with_capacity(items.len());
    let mut lead_ids = Vec::with_capacity(items.len());

    for req in items {
        let lead_id = Uuid::now_v7();
        let lead = LeadRecord {
            account_id: auth.account_id,
            lead_id,
            created_at: now,
            updated_at: now,
            version: ingest::next_monotonic_nanos(),
            is_deleted: 0,
            source: req
                .source
                .unwrap_or_else(|| "api".into())
                .trim()
                .to_ascii_lowercase(),
            status: req
                .status
                .unwrap_or_else(|| "new".into())
                .trim()
                .to_ascii_lowercase(),
            assigned_to: req.assigned_to,
            email: req.email.unwrap_or_default().trim().to_ascii_lowercase(),
            phone: req.phone.unwrap_or_default().trim().to_owned(),
            name: req.name.unwrap_or_default().trim().to_owned(),
            company: req.company.unwrap_or_default().trim().to_owned(),
            tags: req.tags.unwrap_or_default(),
            payload: req
                .payload
                .map(|v| v.to_string())
                .unwrap_or_else(|| "{}".into()),
            external_id: req.external_id.unwrap_or_default().trim().to_owned(),
        };
        let action = LeadActionRecord {
            account_id: auth.account_id,
            lead_id,
            seq: ingest::next_monotonic_nanos(),
            created_at: now,
            actor_user_id: auth.user_id,
            actor_type: auth.actor_type().to_owned(),
            action: "created".into(),
            source: lead.source.clone(),
            diff: json!({ "status": lead.status }).to_string(),
        };
        lead_ids.push(lead_id);
        batch.push((lead, action));
    }

    let accepted = batch.len();
    ingest::enqueue_batch(&state, &batch).await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": accepted, "lead_ids": lead_ids })),
    ))
}

async fn fetch_lead_internal(state: &AppState, account_id: Uuid, lead_id: Uuid) -> AppResult<LeadRecord> {
    let mut r = state.redis.clone();
    let hot_key = ingest::lead_hot_key(account_id, lead_id);
    if let Ok(Some(json_str)) = redis::cmd("GET")
        .arg(&hot_key)
        .query_async::<Option<String>>(&mut r)
        .await
        && let Ok(hot) = serde_json::from_str::<LeadRecord>(&json_str)
    {
        if hot.is_deleted == 1 {
            return Err(AppError::NotFound("lead not found".into()));
        }
        return Ok(hot);
    }

    let sql = format!(
        "SELECT ?fields FROM leads FINAL WHERE account_id = '{account_id}' AND lead_id = '{lead_id}' LIMIT 1 SETTINGS do_not_merge_across_partitions_select_final = 1"
    );
    let row: Option<ChLeadRow> = state.ch.query(&sql).fetch_optional().await?;
    let Some(row) = row else {
        return Err(AppError::NotFound("lead not found".into()));
    };
    let lead = LeadRecord::from(row);
    if lead.is_deleted == 1 {
        return Err(AppError::NotFound("lead not found".into()));
    }
    Ok(lead)
}

async fn get_lead(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(lead_id): Path<Uuid>,
) -> AppResult<Json<LeadRecord>> {
    auth.require_scope("leads:read")?;
    let lead = fetch_lead_internal(&state, auth.account_id, lead_id).await?;
    if auth.restricted_to_assigned()
        && let Some(owner) = lead.assigned_to
        && Some(owner) != auth.user_id
    {
        return Err(AppError::Forbidden("lead is not assigned to you".into()));
    }
    Ok(Json(lead))
}

#[derive(Deserialize)]
struct UpdateLeadReq {
    email: Option<String>,
    phone: Option<String>,
    name: Option<String>,
    company: Option<String>,
    status: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    assigned_to: Option<Option<Uuid>>,
    tags: Option<Vec<String>>,
    payload: Option<Value>,
}

fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn record_diff(diff: &mut Map<String, Value>, field: &str, old: Value, new: Value) {
    if old != new {
        diff.insert(field.into(), json!({ "old": old, "new": new }));
    }
}

async fn update_lead(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(lead_id): Path<Uuid>,
    Json(req): Json<UpdateLeadReq>,
) -> AppResult<(StatusCode, Json<LeadRecord>)> {
    auth.require_min_role(Role::Agent)?;
    auth.require_scope("leads:write")?;

    let mut lead = fetch_lead_internal(&state, auth.account_id, lead_id).await?;
    if auth.restricted_to_assigned()
        && let Some(owner) = lead.assigned_to
        && Some(owner) != auth.user_id
    {
        return Err(AppError::Forbidden("lead is not assigned to you".into()));
    }

    let mut diff = Map::new();
    let mut action_kind = "updated";

    if let Some(email) = req.email {
        let next = email.trim().to_ascii_lowercase();
        record_diff(&mut diff, "email", json!(lead.email), json!(next));
        lead.email = next;
    }
    if let Some(phone) = req.phone {
        let next = phone.trim().to_owned();
        record_diff(&mut diff, "phone", json!(lead.phone), json!(next));
        lead.phone = next;
    }
    if let Some(name) = req.name {
        let next = name.trim().to_owned();
        record_diff(&mut diff, "name", json!(lead.name), json!(next));
        lead.name = next;
    }
    if let Some(company) = req.company {
        let next = company.trim().to_owned();
        record_diff(&mut diff, "company", json!(lead.company), json!(next));
        lead.company = next;
    }
    if let Some(status) = req.status {
        let next = status.trim().to_ascii_lowercase();
        if lead.status != next {
            action_kind = "status_changed";
        }
        record_diff(&mut diff, "status", json!(lead.status), json!(next));
        lead.status = next;
    }
    if let Some(assigned) = req.assigned_to {
        if lead.assigned_to != assigned {
            action_kind = "assigned";
        }
        record_diff(&mut diff, "assigned_to", json!(lead.assigned_to), json!(assigned));
        lead.assigned_to = assigned;
    }
    if let Some(tags) = req.tags {
        record_diff(&mut diff, "tags", json!(lead.tags), json!(tags));
        lead.tags = tags;
    }
    if let Some(payload) = req.payload {
        let next = payload.to_string();
        record_diff(&mut diff, "payload", json!(lead.payload), json!(next));
        lead.payload = next;
    }

    if diff.is_empty() {
        return Ok((StatusCode::OK, Json(lead)));
    }

    // Keep original created_at IMMUTABLE so ReplacingMergeTree replaces in the same partition!
    let now = Utc::now();
    lead.updated_at = now;
    lead.version = ingest::next_monotonic_nanos();

    let action = LeadActionRecord {
        account_id: auth.account_id,
        lead_id: lead.lead_id,
        seq: ingest::next_monotonic_nanos(),
        created_at: now,
        actor_user_id: auth.user_id,
        actor_type: auth.actor_type().to_owned(),
        action: action_kind.into(),
        source: lead.source.clone(),
        diff: Value::Object(diff).to_string(),
    };

    let meta = accounts::get_account_meta(&state, auth.account_id).await?;
    ingest::enqueue_lead_and_action(&state, &lead, &action, meta.action_log_limit as usize).await?;

    Ok((StatusCode::ACCEPTED, Json(lead)))
}

async fn delete_lead(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(lead_id): Path<Uuid>,
) -> AppResult<(StatusCode, Json<Value>)> {
    auth.require_min_role(Role::Manager)?;
    auth.require_scope("leads:write")?;

    let mut lead = fetch_lead_internal(&state, auth.account_id, lead_id).await?;
    let now = Utc::now();
    lead.is_deleted = 1;
    lead.updated_at = now;
    lead.version = ingest::next_monotonic_nanos();

    let action = LeadActionRecord {
        account_id: auth.account_id,
        lead_id,
        seq: ingest::next_monotonic_nanos(),
        created_at: now,
        actor_user_id: auth.user_id,
        actor_type: auth.actor_type().to_owned(),
        action: "deleted".into(),
        source: lead.source.clone(),
        diff: json!({ "is_deleted": { "old": 0, "new": 1 } }).to_string(),
    };

    let meta = accounts::get_account_meta(&state, auth.account_id).await?;
    ingest::enqueue_lead_and_action(&state, &lead, &action, meta.action_log_limit as usize).await?;

    Ok((StatusCode::ACCEPTED, Json(json!({ "ok": true, "lead_id": lead_id }))))
}

#[derive(Serialize)]
struct LeadActionsResp {
    account_id: Uuid,
    lead_id: Uuid,
    plan_code: String,
    action_log_limit: u32,
    items: Vec<LeadActionRecord>,
}

async fn list_lead_actions(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(lead_id): Path<Uuid>,
) -> AppResult<Json<LeadActionsResp>> {
    auth.require_scope("leads:read")?;
    let meta = accounts::get_account_meta(&state, auth.account_id).await?;
    let limit = meta.action_log_limit.max(1) as usize;

    let mut merged: Vec<LeadActionRecord> = Vec::with_capacity(limit * 2);
    let mut seen_seq = HashSet::new();

    // 1. Hot Redis list (instant read-your-own-writes before ClickHouse flush)
    let mut r = state.redis.clone();
    let hot_key = ingest::lead_actions_hot_key(auth.account_id, lead_id);
    if let Ok(hot_items) = redis::cmd("LRANGE")
        .arg(&hot_key)
        .arg(0)
        .arg((limit as isize) - 1)
        .query_async::<Vec<String>>(&mut r)
        .await
    {
        for raw in hot_items {
            if let Ok(rec) = serde_json::from_str::<LeadActionRecord>(&raw)
                && seen_seq.insert(rec.seq)
            {
                merged.push(rec);
            }
        }
    }

    // 2. ClickHouse append-only MergeTree (read-time LIMIT N!)
    let sql = format!(
        "SELECT ?fields FROM lead_actions WHERE account_id = '{}' AND lead_id = '{lead_id}' ORDER BY seq DESC LIMIT {limit}",
        auth.account_id
    );
    let rows: Vec<ChLeadActionRow> = state.ch.query(&sql).fetch_all().await?;
    for row in rows {
        let rec = LeadActionRecord::from(row);
        if seen_seq.insert(rec.seq) {
            merged.push(rec);
        }
    }

    merged.sort_by_key(|a| std::cmp::Reverse(a.seq));
    merged.truncate(limit);

    Ok(Json(LeadActionsResp {
        account_id: auth.account_id,
        lead_id,
        plan_code: meta.plan_code,
        action_log_limit: meta.action_log_limit,
        items: merged,
    }))
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

async fn export_leads_csv(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<impl IntoResponse> {
    auth.require_min_role(Role::Manager)?;
    auth.require_scope("leads:read")?;

    let sql = format!(
        "SELECT ?fields FROM leads FINAL WHERE account_id = '{}' AND is_deleted = 0 ORDER BY created_at DESC LIMIT 10000 SETTINGS do_not_merge_across_partitions_select_final = 1",
        auth.account_id
    );
    let rows: Vec<ChLeadRow> = state.ch.query(&sql).fetch_all().await?;

    let mut out = String::from("lead_id,created_at,updated_at,source,status,email,phone,name,company,external_id\n");
    for r in rows {
        let l = LeadRecord::from(r);
        let line = [
            l.lead_id.to_string(),
            l.created_at.to_rfc3339(),
            l.updated_at.to_rfc3339(),
            csv_escape(&l.source),
            csv_escape(&l.status),
            csv_escape(&l.email),
            csv_escape(&l.phone),
            csv_escape(&l.name),
            csv_escape(&l.company),
            csv_escape(&l.external_id),
        ]
        .join(",");
        out.push_str(&line);
        out.push('\n');
    }

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"leads-export.csv\"",
            ),
        ],
        out,
    ))
}
