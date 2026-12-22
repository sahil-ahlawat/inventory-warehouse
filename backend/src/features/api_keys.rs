use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{delete, get},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::features::rbac::{AuthCtx, Role};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api-keys", get(list_api_keys).post(create_api_key))
        .route("/api-keys/{key_id}", delete(revoke_api_key))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedApiKey {
    pub id: Uuid,
    pub account_id: Uuid,
    pub scopes: Vec<String>,
}

pub fn hash_api_key(raw: &str) -> String {
    hex::encode(Sha256::digest(raw.as_bytes()))
}

fn generate_raw_key() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("lp_live_{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub async fn verify_api_key(state: &AppState, raw_key: &str) -> AppResult<CachedApiKey> {
    let hash = hash_api_key(raw_key);
    let cache_key = format!("apikey:{hash}");
    let mut r = state.redis.clone();

    if let Ok(Some(cached)) = redis::cmd("GET")
        .arg(&cache_key)
        .query_async::<Option<String>>(&mut r)
        .await
    {
        if cached == "REVOKED" {
            return Err(AppError::Unauthorized("invalid API key".into()));
        }
        if let Ok(rec) = serde_json::from_str::<CachedApiKey>(&cached) {
            return Ok(rec);
        }
    }

    let row = sqlx::query(
        r#"
        SELECT id, account_id, scopes, revoked_at
        FROM api_keys
        WHERE key_hash = $1
        "#,
    )
    .bind(&hash)
    .fetch_optional(&state.pg)
    .await?;

    let Some(row) = row else {
        let _: Result<(), _> = redis::cmd("SET")
            .arg(&cache_key)
            .arg("REVOKED")
            .arg("EX")
            .arg(60)
            .query_async(&mut r)
            .await;
        return Err(AppError::Unauthorized("invalid API key".into()));
    };

    if row.get::<Option<DateTime<Utc>>, _>("revoked_at").is_some() {
        let _: Result<(), _> = redis::cmd("SET")
            .arg(&cache_key)
            .arg("REVOKED")
            .arg("EX")
            .arg(300)
            .query_async(&mut r)
            .await;
        return Err(AppError::Unauthorized("API key has been revoked".into()));
    }

    let rec = CachedApiKey {
        id: row.get("id"),
        account_id: row.get("account_id"),
        scopes: row.get("scopes"),
    };

    if let Ok(json) = serde_json::to_string(&rec) {
        let _: Result<(), _> = redis::cmd("SET")
            .arg(&cache_key)
            .arg(json)
            .arg("EX")
            .arg(300)
            .query_async(&mut r)
            .await;
    }

    // Best-effort last_used_at touch (non-blocking)
    let pg = state.pg.clone();
    let key_id = rec.id;
    tokio::spawn(async move {
        let _ = sqlx::query("UPDATE api_keys SET last_used_at = now() WHERE id = $1")
            .bind(key_id)
            .execute(&pg)
            .await;
    });

    Ok(rec)
}

#[derive(Serialize)]
struct ApiKeyDto {
    id: Uuid,
    name: String,
    key_prefix: String,
    scopes: Vec<String>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

async fn list_api_keys(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<Vec<ApiKeyDto>>> {
    auth.require_min_role(Role::Admin)?;
    let rows = sqlx::query(
        r#"
        SELECT id, name, key_prefix, scopes, last_used_at, revoked_at, created_at
        FROM api_keys
        WHERE account_id = $1
        ORDER BY created_at DESC
        "#,
    )
    .bind(auth.account_id)
    .fetch_all(&state.pg)
    .await?;

    let items = rows
        .into_iter()
        .map(|r| ApiKeyDto {
            id: r.get("id"),
            name: r.get("name"),
            key_prefix: r.get("key_prefix"),
            scopes: r.get("scopes"),
            last_used_at: r.get("last_used_at"),
            revoked_at: r.get("revoked_at"),
            created_at: r.get("created_at"),
        })
        .collect();
    Ok(Json(items))
}

#[derive(Deserialize)]
struct CreateApiKeyReq {
    name: String,
    scopes: Option<Vec<String>>,
}

#[derive(Serialize)]
struct CreateApiKeyResp {
    key: String,
    api_key: ApiKeyDto,
}

async fn create_api_key(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<CreateApiKeyReq>,
) -> AppResult<Json<CreateApiKeyResp>> {
    auth.require_min_role(Role::Admin)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("API key name is required".into()));
    }

    let scopes = req
        .scopes
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| vec!["leads:read".into(), "leads:write".into()]);

    let raw_key = generate_raw_key();
    let key_hash = hash_api_key(&raw_key);
    let key_prefix = raw_key.chars().take(16).collect::<String>();

    let row = sqlx::query(
        r#"
        INSERT INTO api_keys (account_id, name, key_prefix, key_hash, scopes)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, name, key_prefix, scopes, last_used_at, revoked_at, created_at
        "#,
    )
    .bind(auth.account_id)
    .bind(name)
    .bind(&key_prefix)
    .bind(&key_hash)
    .bind(&scopes)
    .fetch_one(&state.pg)
    .await?;

    Ok(Json(CreateApiKeyResp {
        key: raw_key,
        api_key: ApiKeyDto {
            id: row.get("id"),
            name: row.get("name"),
            key_prefix: row.get("key_prefix"),
            scopes: row.get("scopes"),
            last_used_at: row.get("last_used_at"),
            revoked_at: row.get("revoked_at"),
            created_at: row.get("created_at"),
        },
    }))
}

async fn revoke_api_key(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(key_id): Path<Uuid>,
) -> AppResult<Json<serde_json::Value>> {
    auth.require_min_role(Role::Admin)?;
    let hash: Option<String> = sqlx::query_scalar(
        r#"
        UPDATE api_keys SET revoked_at = now()
        WHERE id = $1 AND account_id = $2 AND revoked_at IS NULL
        RETURNING key_hash
        "#,
    )
    .bind(key_id)
    .bind(auth.account_id)
    .fetch_optional(&state.pg)
    .await?;

    let Some(hash) = hash else {
        return Err(AppError::NotFound("API key not found or already revoked".into()));
    };

    let mut r = state.redis.clone();
    let _: Result<(), _> = redis::cmd("DEL")
        .arg(format!("apikey:{hash}"))
        .query_async(&mut r)
        .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}
