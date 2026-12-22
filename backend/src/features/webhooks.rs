use std::collections::HashMap;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::features::{
    ingest::{self, LeadActionRecord, LeadRecord},
    rbac::{AuthCtx, Role},
};

type HmacSha256 = Hmac<Sha256>;

pub const PLATFORMS: &[&str] = &[
    "generic",
    "wordpress",
    "meta",
    "hubspot",
    "zoho",
    "salesforce",
    "google_ads",
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/integrations", get(list_integrations).post(create_integration))
        .route(
            "/integrations/{integration_id}",
            patch(update_integration).delete(delete_integration),
        )
        .route(
            "/integrations/{integration_id}/rotate-secret",
            post(rotate_secret),
        )
        .route(
            "/webhooks/{platform}/{integration_id}",
            get(verify_webhook).post(receive_webhook),
        )
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NormalizedLead {
    pub email: String,
    pub phone: String,
    pub name: String,
    pub company: String,
    pub status: String,
    pub external_id: String,
    pub tags: Vec<String>,
    pub payload: Value,
}

fn generate_webhook_secret() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    format!("whsec_{}", hex::encode(bytes))
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn hmac_sha256_bytes(secret: &str, data: &[u8]) -> Vec<u8> {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn validate_platform(platform: &str) -> AppResult<String> {
    let p = platform.trim().to_ascii_lowercase();
    if PLATFORMS.contains(&p.as_str()) {
        Ok(p)
    } else {
        Err(AppError::BadRequest(format!(
            "unsupported platform '{platform}'; expected one of: {}",
            PLATFORMS.join(", ")
        )))
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    header_str(headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
}

/// Verifies webhook authenticity according to each platform's signing scheme.
pub fn verify_platform_auth(
    platform: &str,
    secret: &str,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    raw_body: &[u8],
    parsed_body: Option<&Value>,
) -> bool {
    match platform {
        "generic" => {
            if let Some(tok) = header_str(headers, "x-webhook-secret")
                .or_else(|| bearer_token(headers))
            {
                return ct_eq(tok, secret);
            }
            false
        }
        "wordpress" => {
            if let Some(tok) = header_str(headers, "x-webhook-secret")
                .or_else(|| header_str(headers, "x-wp-token"))
                .or_else(|| bearer_token(headers))
                .or_else(|| query.get("token").map(String::as_str))
            {
                return ct_eq(tok, secret);
            }
            false
        }
        "meta" => {
            let Some(sig) = header_str(headers, "x-hub-signature-256") else {
                return false;
            };
            let Some(hex_sig) = sig.strip_prefix("sha256=") else {
                return false;
            };
            let expected = hex::encode(hmac_sha256_bytes(secret, raw_body));
            ct_eq(&hex_sig.to_ascii_lowercase(), &expected)
        }
        "hubspot" => {
            if let Some(sig_v3) = header_str(headers, "x-hubspot-signature-v3") {
                let ts = header_str(headers, "x-hubspot-request-timestamp").unwrap_or("");
                let uri = header_str(headers, "x-forwarded-uri").unwrap_or("");
                let mut msg = Vec::new();
                msg.extend_from_slice(b"POST");
                msg.extend_from_slice(uri.as_bytes());
                msg.extend_from_slice(raw_body);
                msg.extend_from_slice(ts.as_bytes());
                let expected = STANDARD.encode(hmac_sha256_bytes(secret, &msg));
                if ct_eq(sig_v3, &expected) {
                    return true;
                }
            }
            if let Some(sig_v1) = header_str(headers, "x-hubspot-signature") {
                let mut msg = Vec::with_capacity(secret.len() + raw_body.len());
                msg.extend_from_slice(secret.as_bytes());
                msg.extend_from_slice(raw_body);
                let expected = hex::encode(Sha256::digest(&msg));
                return ct_eq(&sig_v1.to_ascii_lowercase(), &expected);
            }
            false
        }
        "zoho" => {
            if let Some(tok) = header_str(headers, "x-zoho-token")
                .or_else(|| header_str(headers, "x-hook-secret"))
                .or_else(|| bearer_token(headers))
            {
                return ct_eq(tok, secret);
            }
            false
        }
        "salesforce" => {
            if let Some(tok) = header_str(headers, "x-salesforce-token")
                .or_else(|| header_str(headers, "x-webhook-secret"))
                .or_else(|| bearer_token(headers))
            {
                return ct_eq(tok, secret);
            }
            false
        }
        "google_ads" => {
            if let Some(key) = parsed_body
                .and_then(|v| v.get("google_key"))
                .and_then(Value::as_str)
            {
                return ct_eq(key, secret);
            }
            false
        }
        _ => false,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn pick_str(obj: &Map<String, Value>, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            let s = val_str(Some(v));
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

fn apply_field_map(lead: &mut NormalizedLead, raw: &Value, field_map: &Value) {
    let Some(map_obj) = field_map.as_object() else {
        return;
    };
    let Some(src_obj) = raw.as_object() else {
        return;
    };
    for (target, source_key_val) in map_obj {
        let Some(source_key) = source_key_val.as_str() else {
            continue;
        };
        let v = val_str(src_obj.get(source_key));
        if v.is_empty() {
            continue;
        }
        match target.as_str() {
            "email" => lead.email = v.to_ascii_lowercase(),
            "phone" => lead.phone = v,
            "name" => lead.name = v,
            "company" => lead.company = v,
            "status" => lead.status = v.to_ascii_lowercase(),
            "external_id" => lead.external_id = v,
            _ => {}
        }
    }
}

fn normalize_generic_obj(obj: &Map<String, Value>, raw: &Value) -> NormalizedLead {
    let first = pick_str(obj, &["first_name", "firstName", "firstname", "First_Name", "FirstName"]);
    let last = pick_str(obj, &["last_name", "lastName", "lastname", "Last_Name", "LastName"]);
    let mut name = pick_str(obj, &["name", "full_name", "fullName", "FULL_NAME"]);
    if name.is_empty() {
        name = format!("{first} {last}").trim().to_owned();
    }
    let tags = obj
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(ToOwned::to_owned).collect())
        .unwrap_or_default();

    NormalizedLead {
        email: pick_str(obj, &["email", "Email", "email_address"]).to_ascii_lowercase(),
        phone: pick_str(obj, &["phone", "Phone", "phone_number", "mobile"]),
        name,
        company: pick_str(obj, &["company", "Company", "organization", "company_name"]),
        status: {
            let s = pick_str(obj, &["status"]);
            if s.is_empty() { "new".into() } else { s.to_ascii_lowercase() }
        },
        external_id: pick_str(obj, &["external_id", "id", "Id", "lead_id"]),
        tags,
        payload: raw.clone(),
    }
}

/// Normalizes incoming webhook payloads for all 7 platforms into one shared struct.
pub fn normalize_payload(
    platform: &str,
    body: &Value,
    field_map: &Value,
) -> Vec<NormalizedLead> {
    let mut out = Vec::new();

    match platform {
        "generic" => match body {
            Value::Array(arr) => {
                for item in arr {
                    if let Some(obj) = item.as_object() {
                        let mut lead = normalize_generic_obj(obj, item);
                        apply_field_map(&mut lead, item, field_map);
                        out.push(lead);
                    }
                }
            }
            Value::Object(obj) => {
                let mut lead = normalize_generic_obj(obj, body);
                apply_field_map(&mut lead, body, field_map);
                out.push(lead);
            }
            _ => {}
        },
        "wordpress" => {
            if let Some(obj) = body.as_object() {
                // Elementor / WPForms / Gravity / CF7 often nest fields under `fields` or `data`.
                let inner = obj
                    .get("fields")
                    .or_else(|| obj.get("data"))
                    .and_then(Value::as_object)
                    .unwrap_or(obj);

                let mut flat = Map::new();
                for (k, v) in inner {
                    if let Some(nested) = v.as_object()
                        && let Some(nv) = nested.get("value")
                    {
                        flat.insert(k.clone(), nv.clone());
                    } else {
                        flat.insert(k.clone(), v.clone());
                    }
                }
                let flat_val = Value::Object(flat.clone());
                let mut lead = normalize_generic_obj(&flat, body);
                apply_field_map(&mut lead, &flat_val, field_map);
                out.push(lead);
            }
        }
        "meta" => {
            if let Some(entries) = body.get("entry").and_then(Value::as_array) {
                for entry in entries {
                    let Some(changes) = entry.get("changes").and_then(Value::as_array) else {
                        continue;
                    };
                    for ch in changes {
                        let Some(val) = ch.get("value") else {
                            continue;
                        };
                        let mut lead = NormalizedLead {
                            status: "new".into(),
                            external_id: val_str(val.get("leadgen_id")),
                            payload: val.clone(),
                            ..Default::default()
                        };
                        if let Some(fields) = val.get("field_data").and_then(Value::as_array) {
                            for f in fields {
                                let fname = val_str(f.get("name")).to_ascii_lowercase();
                                let fval = f
                                    .get("values")
                                    .and_then(Value::as_array)
                                    .and_then(|a| a.first())
                                    .map(|x| val_str(Some(x)))
                                    .unwrap_or_default();
                                match fname.as_str() {
                                    "email" => lead.email = fval.to_ascii_lowercase(),
                                    "phone_number" | "phone" => lead.phone = fval,
                                    "full_name" | "name" => lead.name = fval,
                                    "company_name" | "company" => lead.company = fval,
                                    _ => {}
                                }
                            }
                        }
                        apply_field_map(&mut lead, val, field_map);
                        out.push(lead);
                    }
                }
            }
        }
        "hubspot" => {
            let events: Vec<&Value> = match body {
                Value::Array(arr) => arr.iter().collect(),
                Value::Object(_) => vec![body],
                _ => vec![],
            };
            for ev in events {
                let Some(obj) = ev.as_object() else { continue };
                let props = obj
                    .get("properties")
                    .and_then(Value::as_object)
                    .unwrap_or(obj);
                let mut lead = normalize_generic_obj(props, ev);
                if lead.external_id.is_empty() {
                    lead.external_id = pick_str(obj, &["objectId", "vid", "id"]);
                }
                apply_field_map(&mut lead, ev, field_map);
                out.push(lead);
            }
        }
        "zoho" => {
            if let Some(obj) = body.as_object() {
                let rec = obj
                    .get("data")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_object)
                    .unwrap_or(obj);
                let mut lead = normalize_generic_obj(rec, body);
                if lead.external_id.is_empty() {
                    lead.external_id = pick_str(rec, &["id", "Lead_ID"]);
                }
                apply_field_map(&mut lead, &Value::Object(rec.clone()), field_map);
                out.push(lead);
            }
        }
        "salesforce" => {
            if let Some(obj) = body.as_object() {
                let mut lead = normalize_generic_obj(obj, body);
                if lead.external_id.is_empty() {
                    lead.external_id = pick_str(obj, &["Id", "LeadId", "id"]);
                }
                apply_field_map(&mut lead, body, field_map);
                out.push(lead);
            }
        }
        "google_ads" => {
            if let Some(obj) = body.as_object() {
                let mut lead = NormalizedLead {
                    status: "new".into(),
                    external_id: pick_str(obj, &["lead_id"]),
                    payload: body.clone(),
                    ..Default::default()
                };
                if let Some(cols) = obj.get("user_column_data").and_then(Value::as_array) {
                    for col in cols {
                        let cid = val_str(col.get("column_id")).to_ascii_uppercase();
                        let sval = val_str(col.get("string_value"));
                        match cid.as_str() {
                            "EMAIL" => lead.email = sval.to_ascii_lowercase(),
                            "PHONE_NUMBER" => lead.phone = sval,
                            "FULL_NAME" => lead.name = sval,
                            "FIRST_NAME" => {
                                if lead.name.is_empty() {
                                    lead.name = sval;
                                }
                            }
                            "COMPANY_NAME" => lead.company = sval,
                            _ => {}
                        }
                    }
                }
                apply_field_map(&mut lead, body, field_map);
                out.push(lead);
            }
        }
        _ => {}
    }

    out
}

async fn verify_webhook(
    State(state): State<AppState>,
    Path((platform, integration_id)): Path<(String, Uuid)>,
    Query(query): Query<HashMap<String, String>>,
) -> AppResult<String> {
    let platform = validate_platform(&platform)?;
    let row = sqlx::query(
        "SELECT secret_enc_or_hash, enabled FROM integrations WHERE id = $1 AND platform = $2",
    )
    .bind(integration_id)
    .bind(&platform)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::NotFound("integration not found".into()))?;

    let enabled: bool = row.get("enabled");
    if !enabled {
        return Err(AppError::Forbidden("integration is disabled".into()));
    }
    let secret: String = row.get("secret_enc_or_hash");

    // Meta verification handshake: hub.mode=subscribe&hub.verify_token=...&hub.challenge=...
    if platform == "meta" {
        let mode = query.get("hub.mode").map(String::as_str).unwrap_or("");
        let token = query
            .get("hub.verify_token")
            .map(String::as_str)
            .unwrap_or("");
        let challenge = query
            .get("hub.challenge")
            .map(String::as_str)
            .unwrap_or("");
        if mode == "subscribe" && ct_eq(token, &secret) {
            return Ok(challenge.to_owned());
        }
        return Err(AppError::Forbidden("invalid Meta verify token".into()));
    }

    Ok("ok".into())
}

async fn receive_webhook(
    State(state): State<AppState>,
    Path((platform, integration_id)): Path<(String, Uuid)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> AppResult<(StatusCode, Json<Value>)> {
    let platform = validate_platform(&platform)?;
    let row = sqlx::query(
        r#"
        SELECT account_id, secret_enc_or_hash, field_map, enabled
        FROM integrations
        WHERE id = $1 AND platform = $2
        "#,
    )
    .bind(integration_id)
    .bind(&platform)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::NotFound("integration not found".into()))?;

    let enabled: bool = row.get("enabled");
    if !enabled {
        return Err(AppError::Forbidden("integration is disabled".into()));
    }

    let account_id: Uuid = row.get("account_id");
    let secret: String = row.get("secret_enc_or_hash");
    let field_map: Value = row.get("field_map");

    let parsed: Value = serde_json::from_slice(&raw_body)
        .map_err(|e| AppError::BadRequest(format!("invalid JSON webhook body: {e}")))?;

    if !verify_platform_auth(&platform, &secret, &headers, &query, &raw_body, Some(&parsed)) {
        return Err(AppError::Unauthorized("invalid webhook signature or token".into()));
    }

    let normalized = normalize_payload(&platform, &parsed, &field_map);
    if normalized.is_empty() {
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": 0, "lead_ids": [] })),
        ));
    }

    let now = Utc::now();
    let mut batch = Vec::with_capacity(normalized.len());
    let mut lead_ids = Vec::with_capacity(normalized.len());

    for n in normalized {
        let lead_id = Uuid::now_v7();
        let lead = LeadRecord {
            account_id,
            lead_id,
            created_at: now,
            updated_at: now,
            version: ingest::next_monotonic_nanos(),
            is_deleted: 0,
            source: platform.clone(),
            status: if n.status.is_empty() { "new".into() } else { n.status },
            assigned_to: None,
            email: n.email,
            phone: n.phone,
            name: n.name,
            company: n.company,
            tags: n.tags,
            payload: n.payload.to_string(),
            external_id: n.external_id,
        };
        let action = LeadActionRecord {
            account_id,
            lead_id,
            seq: ingest::next_monotonic_nanos(),
            created_at: now,
            actor_user_id: None,
            actor_type: "webhook".into(),
            action: "created".into(),
            source: platform.clone(),
            diff: json!({
                "status": lead.status,
                "email": lead.email,
                "external_id": lead.external_id,
            })
            .to_string(),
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

#[derive(Serialize)]
struct IntegrationDto {
    id: Uuid,
    platform: String,
    name: String,
    enabled: bool,
    webhook_url: String,
    field_map: Value,
    created_at: DateTime<Utc>,
}

fn webhook_url(base: &str, platform: &str, id: Uuid) -> String {
    format!("{base}/api/v1/webhooks/{platform}/{id}")
}

async fn list_integrations(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<Vec<IntegrationDto>>> {
    auth.require_min_role(Role::Admin)?;
    let rows = sqlx::query(
        r#"
        SELECT id, platform, name, enabled, field_map, created_at
        FROM integrations
        WHERE account_id = $1
        ORDER BY created_at DESC
        "#,
    )
    .bind(auth.account_id)
    .fetch_all(&state.pg)
    .await?;

    let items = rows
        .into_iter()
        .map(|r| {
            let id: Uuid = r.get("id");
            let platform: String = r.get("platform");
            IntegrationDto {
                id,
                webhook_url: webhook_url(&state.config.public_base_url, &platform, id),
                platform,
                name: r.get("name"),
                enabled: r.get("enabled"),
                field_map: r.get("field_map"),
                created_at: r.get("created_at"),
            }
        })
        .collect();
    Ok(Json(items))
}

#[derive(Deserialize)]
struct CreateIntegrationReq {
    platform: String,
    name: String,
    secret: Option<String>,
    field_map: Option<Value>,
}

#[derive(Serialize)]
struct CreateIntegrationResp {
    secret: String,
    integration: IntegrationDto,
}

async fn create_integration(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<CreateIntegrationReq>,
) -> AppResult<(StatusCode, Json<CreateIntegrationResp>)> {
    auth.require_min_role(Role::Admin)?;
    let platform = validate_platform(&req.platform)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("integration name is required".into()));
    }
    let secret = req
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(generate_webhook_secret);
    let field_map = req.field_map.unwrap_or_else(|| json!({}));

    let row = sqlx::query(
        r#"
        INSERT INTO integrations (account_id, platform, name, secret_enc_or_hash, field_map)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, platform, name, enabled, field_map, created_at
        "#,
    )
    .bind(auth.account_id)
    .bind(&platform)
    .bind(name)
    .bind(&secret)
    .bind(&field_map)
    .fetch_one(&state.pg)
    .await?;

    let id: Uuid = row.get("id");
    Ok((
        StatusCode::CREATED,
        Json(CreateIntegrationResp {
            secret,
            integration: IntegrationDto {
                id,
                webhook_url: webhook_url(&state.config.public_base_url, &platform, id),
                platform,
                name: row.get("name"),
                enabled: row.get("enabled"),
                field_map: row.get("field_map"),
                created_at: row.get("created_at"),
            },
        }),
    ))
}

#[derive(Deserialize)]
struct UpdateIntegrationReq {
    name: Option<String>,
    enabled: Option<bool>,
    field_map: Option<Value>,
    secret: Option<String>,
}

async fn update_integration(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(integration_id): Path<Uuid>,
    Json(req): Json<UpdateIntegrationReq>,
) -> AppResult<Json<IntegrationDto>> {
    auth.require_min_role(Role::Admin)?;
    let row = sqlx::query(
        r#"
        UPDATE integrations
        SET name = COALESCE($1, name),
            enabled = COALESCE($2, enabled),
            field_map = COALESCE($3, field_map),
            secret_enc_or_hash = COALESCE($4, secret_enc_or_hash)
        WHERE id = $5 AND account_id = $6
        RETURNING id, platform, name, enabled, field_map, created_at
        "#,
    )
    .bind(req.name.as_deref().map(str::trim))
    .bind(req.enabled)
    .bind(req.field_map)
    .bind(req.secret.as_deref().map(str::trim).filter(|s| !s.is_empty()))
    .bind(integration_id)
    .bind(auth.account_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::NotFound("integration not found".into()))?;

    let id: Uuid = row.get("id");
    let platform: String = row.get("platform");
    Ok(Json(IntegrationDto {
        id,
        webhook_url: webhook_url(&state.config.public_base_url, &platform, id),
        platform,
        name: row.get("name"),
        enabled: row.get("enabled"),
        field_map: row.get("field_map"),
        created_at: row.get("created_at"),
    }))
}

async fn rotate_secret(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(integration_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    auth.require_min_role(Role::Admin)?;
    let new_secret = generate_webhook_secret();
    let res = sqlx::query(
        "UPDATE integrations SET secret_enc_or_hash = $1 WHERE id = $2 AND account_id = $3",
    )
    .bind(&new_secret)
    .bind(integration_id)
    .bind(auth.account_id)
    .execute(&state.pg)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("integration not found".into()));
    }
    Ok(Json(json!({ "id": integration_id, "secret": new_secret })))
}

async fn delete_integration(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(integration_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    auth.require_min_role(Role::Admin)?;
    let res = sqlx::query("DELETE FROM integrations WHERE id = $1 AND account_id = $2")
        .bind(integration_id)
        .bind(auth.account_id)
        .execute(&state.pg)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("integration not found".into()));
    }
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn generic_auth_and_batch_normalize() {
        let mut headers = HeaderMap::new();
        headers.insert("x-webhook-secret", HeaderValue::from_static("s3cr3t"));
        assert!(verify_platform_auth("generic", "s3cr3t", &headers, &HashMap::new(), b"[]", None));
        assert!(!verify_platform_auth("generic", "wrong", &headers, &HashMap::new(), b"[]", None));

        let payload = json!([
            { "name": "Alice Doe", "email": "Alice@Acme.com", "phone": "+1555111", "company": "Acme" },
            { "first_name": "Bob", "last_name": "Lee", "email": "bob@beta.io" }
        ]);
        let leads = normalize_payload("generic", &payload, &json!({}));
        assert_eq!(leads.len(), 2);
        assert_eq!(leads[0].email, "alice@acme.com");
        assert_eq!(leads[1].name, "Bob Lee");
    }

    #[test]
    fn wordpress_auth_and_nested_normalize() {
        let mut q = HashMap::new();
        q.insert("token".into(), "wp-tok".into());
        assert!(verify_platform_auth("wordpress", "wp-tok", &HeaderMap::new(), &q, b"{}", None));

        let payload = json!({
            "fields": {
                "email": { "value": "wp@site.com" },
                "name": { "value": "WP User" },
                "phone": { "value": "999" }
            }
        });
        let leads = normalize_payload("wordpress", &payload, &json!({}));
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].email, "wp@site.com");
        assert_eq!(leads[0].name, "WP User");
    }

    #[test]
    fn meta_hmac_and_leadgen_normalize() {
        let body = br#"{"entry":[{"changes":[{"value":{"leadgen_id":"lg_123","field_data":[{"name":"email","values":["meta@fb.com"]},{"name":"full_name","values":["Meta Lead"]}]}}]}]}"#;
        let sig = format!("sha256={}", hex::encode(hmac_sha256_bytes("meta-sec", body)));
        let mut headers = HeaderMap::new();
        headers.insert("x-hub-signature-256", HeaderValue::from_str(&sig).unwrap());
        assert!(verify_platform_auth("meta", "meta-sec", &headers, &HashMap::new(), body, None));
        assert!(!verify_platform_auth("meta", "bad", &headers, &HashMap::new(), body, None));

        let parsed: Value = serde_json::from_slice(body).unwrap();
        let leads = normalize_payload("meta", &parsed, &json!({}));
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].external_id, "lg_123");
        assert_eq!(leads[0].email, "meta@fb.com");
        assert_eq!(leads[0].name, "Meta Lead");
    }

    #[test]
    fn hubspot_v1_sig_and_normalize() {
        let body = br#"[{"objectId":42,"properties":{"email":"hs@crm.com","firstname":"H","lastname":"Spot"}}]"#;
        let mut msg = b"hs-sec".to_vec();
        msg.extend_from_slice(body);
        let sig = hex::encode(Sha256::digest(&msg));
        let mut headers = HeaderMap::new();
        headers.insert("x-hubspot-signature", HeaderValue::from_str(&sig).unwrap());
        assert!(verify_platform_auth("hubspot", "hs-sec", &headers, &HashMap::new(), body, None));

        let parsed: Value = serde_json::from_slice(body).unwrap();
        let leads = normalize_payload("hubspot", &parsed, &json!({}));
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].external_id, "42");
        assert_eq!(leads[0].email, "hs@crm.com");
        assert_eq!(leads[0].name, "H Spot");
    }

    #[test]
    fn zoho_auth_and_normalize() {
        let mut headers = HeaderMap::new();
        headers.insert("x-zoho-token", HeaderValue::from_static("z-tok"));
        assert!(verify_platform_auth("zoho", "z-tok", &headers, &HashMap::new(), b"{}", None));

        let payload = json!({
            "First_Name": "Zoho",
            "Last_Name": "Lead",
            "Email": "Z@Zoho.com",
            "Phone": "12345",
            "Company": "ZCorp",
            "id": "z_9"
        });
        let leads = normalize_payload("zoho", &payload, &json!({}));
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].name, "Zoho Lead");
        assert_eq!(leads[0].email, "z@zoho.com");
        assert_eq!(leads[0].external_id, "z_9");
    }

    #[test]
    fn salesforce_auth_and_normalize() {
        let mut headers = HeaderMap::new();
        headers.insert("x-salesforce-token", HeaderValue::from_static("sf-tok"));
        assert!(verify_platform_auth("salesforce", "sf-tok", &headers, &HashMap::new(), b"{}", None));

        let payload = json!({
            "Id": "00Q123",
            "FirstName": "Sam",
            "LastName": "Force",
            "Email": "sam@sf.com",
            "Phone": "777",
            "Company": "SF Inc"
        });
        let leads = normalize_payload("salesforce", &payload, &json!({}));
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].external_id, "00Q123");
        assert_eq!(leads[0].name, "Sam Force");
        assert_eq!(leads[0].company, "SF Inc");
    }

    #[test]
    fn google_ads_key_and_normalize() {
        let payload = json!({
            "google_key": "g-key-123",
            "lead_id": "gad_77",
            "user_column_data": [
                { "column_id": "FULL_NAME", "string_value": "Grace Ads" },
                { "column_id": "EMAIL", "string_value": "GRACE@Ads.com" },
                { "column_id": "PHONE_NUMBER", "string_value": "+1444" },
                { "column_id": "COMPANY_NAME", "string_value": "GCo" }
            ]
        });
        assert!(verify_platform_auth("google_ads", "g-key-123", &HeaderMap::new(), &HashMap::new(), b"{}", Some(&payload)));
        assert!(!verify_platform_auth("google_ads", "wrong", &HeaderMap::new(), &HashMap::new(), b"{}", Some(&payload)));

        let leads = normalize_payload("google_ads", &payload, &json!({}));
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].external_id, "gad_77");
        assert_eq!(leads[0].email, "grace@ads.com");
        assert_eq!(leads[0].company, "GCo");
    }
}
