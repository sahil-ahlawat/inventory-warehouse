use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{EncodingKey, Header, encode};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::features::{
    accounts,
    otp::{self, OtpPurpose},
    rbac::{AccessClaims, AuthCtx, Role},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(register))
        .route("/auth/otp/send", post(send_otp))
        .route("/auth/otp/verify", post(verify_otp))
        .route("/auth/login", post(login))
        .route("/auth/password/reset", post(reset_password))
        .route("/auth/refresh", post(refresh))
        .route("/auth/logout", post(logout))
        .route("/auth/logout-all", post(logout_all))
        .route("/auth/me", get(me))
        .route("/auth/switch-account", post(switch_account))
}

pub fn hash_password(password: &str) -> AppResult<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| AppError::internal(format!("password hashing failed: {e}")))
}

fn verify_password(password: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn generate_refresh_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn slugify(input: &str) -> String {
    let base: String = input
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = base.trim_matches('-');
    let short = if trimmed.is_empty() { "workspace" } else { trimmed };
    let suffix = &Uuid::new_v4().simple().to_string()[..6];
    format!("{short}-{suffix}")
}

fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
        })
        .unwrap_or("")
        .to_owned()
}

#[derive(Serialize)]
pub struct TokenPairResp {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: &'static str,
    pub expires_in: i64,
    pub account_id: Uuid,
    pub role: Role,
    pub is_super_admin: bool,
}

async fn issue_tokens(
    state: &AppState,
    user_id: Uuid,
    account_id: Uuid,
    role: Role,
    is_super_admin: bool,
    device_name: &str,
) -> AppResult<TokenPairResp> {
    let now = Utc::now();
    let jti = Uuid::new_v4();
    let access_exp = now + Duration::seconds(state.config.access_token_ttl_seconds);
    let refresh_exp = now + Duration::seconds(state.config.refresh_token_ttl_seconds);

    let claims = AccessClaims {
        sub: user_id,
        account_id,
        role,
        is_super_admin,
        jti,
        iss: state.config.jwt_issuer.clone(),
        iat: now.timestamp() as usize,
        exp: access_exp.timestamp() as usize,
    };

    let enc_key = EncodingKey::from_secret(state.config.jwt_secret.as_bytes())
        .map_err(|e| AppError::internal(format!("jwt key error: {e}")))?;
    let access_token = encode(&Header::default(), &claims, &enc_key)
        .map_err(|e| AppError::internal(format!("jwt encode failed: {e}")))?;

    let refresh_token = generate_refresh_token();
    let refresh_hash = hash_token(&refresh_token);

    sqlx::query(
        r#"
        INSERT INTO sessions (user_id, account_id, refresh_token_hash, device_name, expires_at)
        VALUES ($1, $2, $3, $4, $5)
        "#,
    )
    .bind(user_id)
    .bind(account_id)
    .bind(refresh_hash)
    .bind(device_name.chars().take(120).collect::<String>())
    .bind(refresh_exp)
    .execute(&state.pg)
    .await?;

    Ok(TokenPairResp {
        access_token,
        refresh_token,
        token_type: "Bearer",
        expires_in: state.config.access_token_ttl_seconds,
        account_id,
        role,
        is_super_admin,
    })
}

async fn load_user_membership(
    state: &AppState,
    user_id: Uuid,
    preferred_account_id: Option<Uuid>,
) -> AppResult<(Uuid, Role)> {
    let row = if let Some(acct_id) = preferred_account_id {
        sqlx::query("SELECT account_id, role FROM memberships WHERE user_id = $1 AND account_id = $2")
            .bind(user_id)
            .bind(acct_id)
            .fetch_optional(&state.pg)
            .await?
    } else {
        sqlx::query(
            "SELECT account_id, role FROM memberships WHERE user_id = $1 ORDER BY created_at ASC LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(&state.pg)
        .await?
    };

    let Some(row) = row else {
        return Err(AppError::Forbidden("user does not belong to requested account".into()));
    };
    let account_id: Uuid = row.get("account_id");
    let role_str: String = row.get("role");
    let role = Role::parse(&role_str).unwrap_or(Role::Viewer);
    Ok((account_id, role))
}

#[derive(Deserialize)]
struct RegisterReq {
    email: String,
    password: String,
    full_name: String,
    account_name: Option<String>,
}

async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterReq>,
) -> AppResult<(StatusCode, Json<serde_json::Value>)> {
    let email = otp::normalize_email(&req.email);
    if email.is_empty() || !email.contains('@') {
        return Err(AppError::BadRequest("invalid email address".into()));
    }
    if req.password.len() < 8 {
        return Err(AppError::BadRequest(
            "password must be at least 8 characters".into(),
        ));
    }
    let full_name = req.full_name.trim();
    if full_name.is_empty() {
        return Err(AppError::BadRequest("full_name is required".into()));
    }

    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email = $1)")
            .bind(&email)
            .fetch_one(&state.pg)
            .await?;
    if exists {
        return Err(AppError::Conflict("an account with this email already exists".into()));
    }

    let pw_hash = hash_password(&req.password)?;
    let mut tx = state.pg.begin().await?;

    let free_plan_id: Uuid = sqlx::query_scalar("SELECT id FROM plans WHERE code = 'free'")
        .fetch_one(&mut *tx)
        .await?;

    let acct_name = req
        .account_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{full_name}'s Workspace"));
    let slug = slugify(&acct_name);

    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (name, slug, plan_id) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(&acct_name)
    .bind(&slug)
    .bind(free_plan_id)
    .fetch_one(&mut *tx)
    .await?;

    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, full_name) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(&email)
    .bind(&pw_hash)
    .bind(full_name)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("INSERT INTO memberships (account_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(account_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    let ip = extract_client_ip(&headers);
    let mut r = state.redis.clone();
    let code = otp::issue_otp(&mut r, &state.config, OtpPurpose::VerifyEmail, &email, &ip).await?;
    state
        .email
        .send_otp(&email, OtpPurpose::VerifyEmail, &code, state.config.otp_ttl_seconds)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "user_id": user_id,
            "account_id": account_id,
            "email": email,
            "verification_required": true,
            "message": "verification OTP sent to email"
        })),
    ))
}

#[derive(Deserialize)]
struct SendOtpReq {
    email: String,
    purpose: OtpPurpose,
}

async fn send_otp(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SendOtpReq>,
) -> AppResult<Json<serde_json::Value>> {
    let email = otp::normalize_email(&req.email);
    let ip = extract_client_ip(&headers);

    let user_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email = $1)")
            .bind(&email)
            .fetch_one(&state.pg)
            .await?;

    // Anti-enumeration: always return 200 for login/reset even if user does not exist,
    // while still checking cooldown/rate limits only when sending.
    if user_exists {
        let mut r = state.redis.clone();
        let code = otp::issue_otp(&mut r, &state.config, req.purpose, &email, &ip).await?;
        state
            .email
            .send_otp(&email, req.purpose, &code, state.config.otp_ttl_seconds)
            .await?;
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": "if the account exists, a verification code has been sent",
        "ttl_seconds": state.config.otp_ttl_seconds,
        "cooldown_seconds": state.config.otp_cooldown_seconds
    })))
}

#[derive(Deserialize)]
struct VerifyOtpReq {
    email: String,
    purpose: OtpPurpose,
    code: String,
    device_name: Option<String>,
}

async fn verify_otp(
    State(state): State<AppState>,
    Json(req): Json<VerifyOtpReq>,
) -> AppResult<Json<TokenPairResp>> {
    if req.purpose == OtpPurpose::ResetPassword {
        return Err(AppError::BadRequest(
            "use POST /api/v1/auth/password/reset to reset password".into(),
        ));
    }
    let email = otp::normalize_email(&req.email);
    let mut r = state.redis.clone();
    otp::verify_otp(&mut r, &state.config, req.purpose, &email, &req.code).await?;

    let row = sqlx::query(
        "SELECT id, is_super_admin, email_verified_at FROM users WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::Unauthorized("account not found".into()))?;

    let user_id: Uuid = row.get("id");
    let is_super_admin: bool = row.get("is_super_admin");
    if row.get::<Option<DateTime<Utc>>, _>("email_verified_at").is_none() {
        sqlx::query("UPDATE users SET email_verified_at = now() WHERE id = $1")
            .bind(user_id)
            .execute(&state.pg)
            .await?;
    }

    let (account_id, role) = load_user_membership(&state, user_id, None).await?;
    let tokens = issue_tokens(
        &state,
        user_id,
        account_id,
        role,
        is_super_admin,
        req.device_name.as_deref().unwrap_or("mobile"),
    )
    .await?;
    Ok(Json(tokens))
}

#[derive(Deserialize)]
struct LoginReq {
    email: String,
    password: String,
    device_name: Option<String>,
}

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginReq>,
) -> AppResult<Json<TokenPairResp>> {
    let email = otp::normalize_email(&req.email);
    let row = sqlx::query(
        "SELECT id, password_hash, is_super_admin, email_verified_at FROM users WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::Unauthorized("invalid email or password".into()))?;

    let hash: String = row.get("password_hash");
    if !verify_password(&req.password, &hash) {
        return Err(AppError::Unauthorized("invalid email or password".into()));
    }

    if row.get::<Option<DateTime<Utc>>, _>("email_verified_at").is_none() {
        return Err(AppError::Forbidden(
            "email not verified; verify with OTP first".into(),
        ));
    }

    let user_id: Uuid = row.get("id");
    let is_super_admin: bool = row.get("is_super_admin");
    let (account_id, role) = load_user_membership(&state, user_id, None).await?;
    let tokens = issue_tokens(
        &state,
        user_id,
        account_id,
        role,
        is_super_admin,
        req.device_name.as_deref().unwrap_or("mobile"),
    )
    .await?;
    Ok(Json(tokens))
}

#[derive(Deserialize)]
struct ResetPasswordReq {
    email: String,
    code: String,
    new_password: String,
}

async fn reset_password(
    State(state): State<AppState>,
    Json(req): Json<ResetPasswordReq>,
) -> AppResult<Json<serde_json::Value>> {
    if req.new_password.len() < 8 {
        return Err(AppError::BadRequest(
            "password must be at least 8 characters".into(),
        ));
    }
    let email = otp::normalize_email(&req.email);
    let mut r = state.redis.clone();
    otp::verify_otp(&mut r, &state.config, OtpPurpose::ResetPassword, &email, &req.code).await?;

    let pw_hash = hash_password(&req.new_password)?;
    let user_id: Uuid = sqlx::query_scalar(
        "UPDATE users SET password_hash = $1, email_verified_at = COALESCE(email_verified_at, now()) WHERE email = $2 RETURNING id",
    )
    .bind(pw_hash)
    .bind(&email)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::Unauthorized("account not found".into()))?;

    // Revoke all existing sessions on password reset.
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
        .bind(user_id)
        .execute(&state.pg)
        .await?;

    Ok(Json(serde_json::json!({ "ok": true, "message": "password updated" })))
}

#[derive(Deserialize)]
struct RefreshReq {
    refresh_token: String,
    device_name: Option<String>,
}

async fn refresh(
    State(state): State<AppState>,
    Json(req): Json<RefreshReq>,
) -> AppResult<Json<TokenPairResp>> {
    let token_hash = hash_token(req.refresh_token.trim());
    let row = sqlx::query(
        r#"
        SELECT s.id, s.user_id, s.account_id, s.expires_at, s.revoked_at, u.is_super_admin
        FROM sessions s
        JOIN users u ON u.id = s.user_id
        WHERE s.refresh_token_hash = $1
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::Unauthorized("invalid refresh token".into()))?;

    let session_id: Uuid = row.get("id");
    let user_id: Uuid = row.get("user_id");
    let account_id: Uuid = row.get("account_id");
    let expires_at: DateTime<Utc> = row.get("expires_at");
    let revoked_at: Option<DateTime<Utc>> = row.get("revoked_at");
    let is_super_admin: bool = row.get("is_super_admin");

    if revoked_at.is_some() {
        // Refresh token reuse detected -> revoke all sessions for this user.
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
            .bind(user_id)
            .execute(&state.pg)
            .await?;
        tracing::warn!(%user_id, "refresh token reuse detected; revoked all sessions");
        return Err(AppError::Unauthorized("refresh token reuse detected".into()));
    }

    if expires_at < Utc::now() {
        return Err(AppError::Unauthorized("refresh token expired".into()));
    }

    // Rotate: revoke old session and issue a fresh token pair.
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE id = $1")
        .bind(session_id)
        .execute(&state.pg)
        .await?;

    let (_, role) = load_user_membership(&state, user_id, Some(account_id)).await?;
    let tokens = issue_tokens(
        &state,
        user_id,
        account_id,
        role,
        is_super_admin,
        req.device_name.as_deref().unwrap_or("mobile"),
    )
    .await?;
    Ok(Json(tokens))
}

#[derive(Deserialize)]
struct LogoutReq {
    refresh_token: Option<String>,
}

async fn logout(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<LogoutReq>,
) -> AppResult<Json<serde_json::Value>> {
    if let Some(jti) = auth.jti {
        let mut r = state.redis.clone();
        let _: Result<(), _> = redis::cmd("SET")
            .arg(format!("revoked_jti:{jti}"))
            .arg("1")
            .arg("EX")
            .arg(state.config.access_token_ttl_seconds)
            .query_async(&mut r)
            .await;
    }

    if let Some(rt) = req.refresh_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let rt_hash = hash_token(rt);
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE refresh_token_hash = $1")
            .bind(rt_hash)
            .execute(&state.pg)
            .await?;
    }

    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn logout_all(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<serde_json::Value>> {
    let user_id = auth
        .user_id
        .ok_or_else(|| AppError::BadRequest("not available for API key sessions".into()))?;
    if let Some(jti) = auth.jti {
        let mut r = state.redis.clone();
        let _: Result<(), _> = redis::cmd("SET")
            .arg(format!("revoked_jti:{jti}"))
            .arg("1")
            .arg("EX")
            .arg(state.config.access_token_ttl_seconds)
            .query_async(&mut r)
            .await;
    }
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
        .bind(user_id)
        .execute(&state.pg)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Serialize)]
struct MembershipSummary {
    account_id: Uuid,
    account_name: String,
    role: String,
}

async fn me(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<serde_json::Value>> {
    let user_id = auth
        .user_id
        .ok_or_else(|| AppError::BadRequest("not available for API key sessions".into()))?;
    let user_row = sqlx::query(
        "SELECT id, email, full_name, is_super_admin, email_verified_at FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(&state.pg)
    .await?;

    let meta = accounts::get_account_meta(&state, auth.account_id).await?;
    let membership_rows = sqlx::query(
        r#"
        SELECT m.account_id, a.name AS account_name, m.role
        FROM memberships m
        JOIN accounts a ON a.id = m.account_id
        WHERE m.user_id = $1
        ORDER BY m.created_at ASC
        "#,
    )
    .bind(user_id)
    .fetch_all(&state.pg)
    .await?;

    let accounts_list: Vec<MembershipSummary> = membership_rows
        .into_iter()
        .map(|r| MembershipSummary {
            account_id: r.get("account_id"),
            account_name: r.get("account_name"),
            role: r.get("role"),
        })
        .collect();

    Ok(Json(serde_json::json!({
        "user": {
            "id": user_row.get::<Uuid, _>("id"),
            "email": user_row.get::<String, _>("email"),
            "full_name": user_row.get::<String, _>("full_name"),
            "is_super_admin": user_row.get::<bool, _>("is_super_admin"),
            "email_verified": user_row.get::<Option<DateTime<Utc>>, _>("email_verified_at").is_some(),
        },
        "active_account": {
            "account_id": auth.account_id,
            "role": auth.role.as_str(),
            "plan_code": meta.plan_code,
            "plan_name": meta.plan_name,
            "action_log_limit": meta.action_log_limit,
            "action_retention_days": meta.action_retention_days,
        },
        "accounts": accounts_list
    })))
}

#[derive(Deserialize)]
struct SwitchAccountReq {
    account_id: Uuid,
    device_name: Option<String>,
}

async fn switch_account(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<SwitchAccountReq>,
) -> AppResult<Json<TokenPairResp>> {
    let user_id = auth
        .user_id
        .ok_or_else(|| AppError::BadRequest("not available for API key sessions".into()))?;
    let (account_id, role) = load_user_membership(&state, user_id, Some(req.account_id)).await?;
    let tokens = issue_tokens(
        &state,
        user_id,
        account_id,
        role,
        auth.is_super_admin,
        req.device_name.as_deref().unwrap_or("mobile"),
    )
    .await?;
    Ok(Json(tokens))
}

/// Optional idempotent bootstrap of a platform super-admin from env vars.
pub async fn maybe_bootstrap_super_admin(state: &AppState) -> anyhow::Result<()> {
    let email = otp::normalize_email(&state.config.bootstrap_super_admin_email);
    let password = &state.config.bootstrap_super_admin_password;
    if email.is_empty() || password.is_empty() {
        return Ok(());
    }

    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email = $1)")
        .bind(&email)
        .fetch_one(&state.pg)
        .await?;
    if exists {
        return Ok(());
    }

    let pw_hash = hash_password(password)?;
    let mut tx = state.pg.begin().await?;
    let ent_plan_id: Uuid = sqlx::query_scalar("SELECT id FROM plans WHERE code = 'enterprise'")
        .fetch_one(&mut *tx)
        .await?;
    let acct_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (name, slug, plan_id) VALUES ('Platform Admin', $1, $2) RETURNING id",
    )
    .bind(slugify("platform-admin"))
    .bind(ent_plan_id)
    .fetch_one(&mut *tx)
    .await?;
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, full_name, email_verified_at, is_super_admin) VALUES ($1, $2, 'Super Admin', now(), true) RETURNING id",
    )
    .bind(&email)
    .bind(pw_hash)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO memberships (account_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(acct_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(%email, "bootstrapped initial super admin user");
    Ok(())
}
