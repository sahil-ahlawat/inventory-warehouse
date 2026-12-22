use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, patch, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::features::rbac::{AuthCtx, Role};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/current", get(get_current_account).patch(update_current_account))
        .route("/accounts/members", get(list_members).post(invite_member))
        .route("/accounts/members/{user_id}", patch(update_member_role))
        .route("/accounts/plans", get(list_plans))
        .route("/admin/plans", get(list_plans).post(create_or_update_plan))
        .route("/admin/accounts", get(admin_list_accounts))
        .route("/admin/accounts/{account_id}", patch(admin_update_account))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountMeta {
    pub account_id: Uuid,
    pub plan_code: String,
    pub plan_name: String,
    pub action_log_limit: u32,
    pub action_retention_days: i32,
    pub max_leads: i64,
    pub max_users: i32,
    pub status: String,
}

/// Fetches account metadata including effective last-N `action_log_limit`,
/// cached in Redis for 60s and invalidated on any plan/override update.
pub async fn get_account_meta(state: &AppState, account_id: Uuid) -> AppResult<AccountMeta> {
    let key = format!("acct_meta:{account_id}");
    let mut r = state.redis.clone();

    if let Ok(Some(cached)) = redis::cmd("GET")
        .arg(&key)
        .query_async::<Option<String>>(&mut r)
        .await
        && let Ok(meta) = serde_json::from_str::<AccountMeta>(&cached)
    {
        return Ok(meta);
    }

    let row = sqlx::query(
        r#"
        SELECT a.id, a.status, p.code, p.name, p.max_leads, p.max_users,
               p.action_retention_days,
               COALESCE(a.action_log_limit_override, p.action_log_limit) AS effective_limit
        FROM accounts a
        JOIN plans p ON p.id = a.plan_id
        WHERE a.id = $1
        "#,
    )
    .bind(account_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::NotFound("account not found".into()))?;

    let meta = AccountMeta {
        account_id: row.get("id"),
        plan_code: row.get("code"),
        plan_name: row.get("name"),
        action_log_limit: (row.get::<i32, _>("effective_limit")).max(1) as u32,
        action_retention_days: row.get("action_retention_days"),
        max_leads: row.get("max_leads"),
        max_users: row.get("max_users"),
        status: row.get("status"),
    };

    if let Ok(json) = serde_json::to_string(&meta) {
        let _: Result<(), _> = redis::cmd("SET")
            .arg(&key)
            .arg(json)
            .arg("EX")
            .arg(60)
            .query_async(&mut r)
            .await;
    }

    Ok(meta)
}

pub async fn invalidate_account_meta(state: &AppState, account_id: Uuid) {
    let mut r = state.redis.clone();
    let _: Result<(), _> = redis::cmd("DEL")
        .arg(format!("acct_meta:{account_id}"))
        .query_async(&mut r)
        .await;
}

#[derive(Serialize)]
pub struct PlanDto {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub max_leads: i64,
    pub max_users: i32,
    pub action_log_limit: i32,
    pub action_retention_days: i32,
}

async fn list_plans(State(state): State<AppState>, _auth: AuthCtx) -> AppResult<Json<Vec<PlanDto>>> {
    let rows = sqlx::query(
        "SELECT id, code, name, max_leads, max_users, action_log_limit, action_retention_days FROM plans ORDER BY action_log_limit ASC",
    )
    .fetch_all(&state.pg)
    .await?;

    let plans = rows
        .into_iter()
        .map(|r| PlanDto {
            id: r.get("id"),
            code: r.get("code"),
            name: r.get("name"),
            max_leads: r.get("max_leads"),
            max_users: r.get("max_users"),
            action_log_limit: r.get("action_log_limit"),
            action_retention_days: r.get("action_retention_days"),
        })
        .collect();
    Ok(Json(plans))
}

#[derive(Deserialize)]
struct UpsertPlanReq {
    code: String,
    name: String,
    max_leads: i64,
    max_users: i32,
    action_log_limit: i32,
    action_retention_days: i32,
}

async fn create_or_update_plan(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<UpsertPlanReq>,
) -> AppResult<Json<PlanDto>> {
    auth.require_super_admin()?;
    if req.action_log_limit < 1 || req.max_users < 1 || req.action_retention_days < 1 {
        return Err(AppError::BadRequest("limits must be >= 1".into()));
    }

    let code = req.code.trim().to_ascii_lowercase();
    let row = sqlx::query(
        r#"
        INSERT INTO plans (code, name, max_leads, max_users, action_log_limit, action_retention_days)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (code) DO UPDATE SET
            name = EXCLUDED.name,
            max_leads = EXCLUDED.max_leads,
            max_users = EXCLUDED.max_users,
            action_log_limit = EXCLUDED.action_log_limit,
            action_retention_days = EXCLUDED.action_retention_days
        RETURNING id, code, name, max_leads, max_users, action_log_limit, action_retention_days
        "#,
    )
    .bind(&code)
    .bind(req.name.trim())
    .bind(req.max_leads)
    .bind(req.max_users)
    .bind(req.action_log_limit)
    .bind(req.action_retention_days)
    .fetch_one(&state.pg)
    .await?;

    // Invalidate all accounts on this plan so the new N takes effect immediately.
    let plan_id: Uuid = row.get("id");
    let affected: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE plan_id = $1")
        .bind(plan_id)
        .fetch_all(&state.pg)
        .await?;
    for acct_id in affected {
        invalidate_account_meta(&state, acct_id).await;
    }

    Ok(Json(PlanDto {
        id: plan_id,
        code: row.get("code"),
        name: row.get("name"),
        max_leads: row.get("max_leads"),
        max_users: row.get("max_users"),
        action_log_limit: row.get("action_log_limit"),
        action_retention_days: row.get("action_retention_days"),
    }))
}

#[derive(Serialize)]
struct AccountDetailDto {
    id: Uuid,
    name: String,
    slug: String,
    status: String,
    plan_code: String,
    plan_name: String,
    plan_action_log_limit: i32,
    action_log_limit_override: Option<i32>,
    effective_action_log_limit: i32,
    action_retention_days: i32,
    created_at: DateTime<Utc>,
}

async fn get_current_account(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<AccountDetailDto>> {
    let row = sqlx::query(
        r#"
        SELECT a.id, a.name, a.slug, a.status, a.action_log_limit_override, a.created_at,
               p.code AS plan_code, p.name AS plan_name, p.action_log_limit AS plan_limit,
               p.action_retention_days
        FROM accounts a
        JOIN plans p ON p.id = a.plan_id
        WHERE a.id = $1
        "#,
    )
    .bind(auth.account_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| AppError::NotFound("account not found".into()))?;

    let plan_limit: i32 = row.get("plan_limit");
    let override_limit: Option<i32> = row.get("action_log_limit_override");
    Ok(Json(AccountDetailDto {
        id: row.get("id"),
        name: row.get("name"),
        slug: row.get("slug"),
        status: row.get("status"),
        plan_code: row.get("plan_code"),
        plan_name: row.get("plan_name"),
        plan_action_log_limit: plan_limit,
        action_log_limit_override: override_limit,
        effective_action_log_limit: override_limit.unwrap_or(plan_limit),
        action_retention_days: row.get("action_retention_days"),
        created_at: row.get("created_at"),
    }))
}

#[derive(Deserialize)]
struct UpdateAccountReq {
    name: String,
}

async fn update_current_account(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<UpdateAccountReq>,
) -> AppResult<Json<AccountDetailDto>> {
    auth.require_min_role(Role::Admin)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("account name cannot be empty".into()));
    }
    sqlx::query("UPDATE accounts SET name = $1 WHERE id = $2")
        .bind(name)
        .bind(auth.account_id)
        .execute(&state.pg)
        .await?;
    get_current_account(State(state), auth).await
}

async fn admin_list_accounts(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<Vec<AccountDetailDto>>> {
    auth.require_super_admin()?;
    let rows = sqlx::query(
        r#"
        SELECT a.id, a.name, a.slug, a.status, a.action_log_limit_override, a.created_at,
               p.code AS plan_code, p.name AS plan_name, p.action_log_limit AS plan_limit,
               p.action_retention_days
        FROM accounts a
        JOIN plans p ON p.id = a.plan_id
        ORDER BY a.created_at DESC
        LIMIT 200
        "#,
    )
    .fetch_all(&state.pg)
    .await?;

    let items = rows
        .into_iter()
        .map(|row| {
            let plan_limit: i32 = row.get("plan_limit");
            let override_limit: Option<i32> = row.get("action_log_limit_override");
            AccountDetailDto {
                id: row.get("id"),
                name: row.get("name"),
                slug: row.get("slug"),
                status: row.get("status"),
                plan_code: row.get("plan_code"),
                plan_name: row.get("plan_name"),
                plan_action_log_limit: plan_limit,
                action_log_limit_override: override_limit,
                effective_action_log_limit: override_limit.unwrap_or(plan_limit),
                action_retention_days: row.get("action_retention_days"),
                created_at: row.get("created_at"),
            }
        })
        .collect();
    Ok(Json(items))
}

#[derive(Deserialize)]
struct AdminUpdateAccountReq {
    plan_code: Option<String>,
    /// Set to `Some(Some(n))` to override N, `Some(None)` to clear override, `None` to leave unchanged.
    #[serde(default, deserialize_with = "double_option")]
    action_log_limit_override: Option<Option<i32>>,
    status: Option<String>,
}

fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

async fn admin_update_account(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(account_id): Path<Uuid>,
    Json(req): Json<AdminUpdateAccountReq>,
) -> AppResult<Json<AccountDetailDto>> {
    auth.require_super_admin()?;

    if let Some(plan_code) = req.plan_code {
        let plan_id: Uuid = sqlx::query_scalar("SELECT id FROM plans WHERE code = $1")
            .bind(plan_code.trim().to_ascii_lowercase())
            .fetch_optional(&state.pg)
            .await?
            .ok_or_else(|| AppError::NotFound("plan not found".into()))?;
        sqlx::query("UPDATE accounts SET plan_id = $1 WHERE id = $2")
            .bind(plan_id)
            .bind(account_id)
            .execute(&state.pg)
            .await?;
    }

    if let Some(limit_opt) = req.action_log_limit_override {
        if let Some(n) = limit_opt
            && n < 1
        {
            return Err(AppError::BadRequest("action_log_limit_override must be >= 1".into()));
        }
        sqlx::query("UPDATE accounts SET action_log_limit_override = $1 WHERE id = $2")
            .bind(limit_opt)
            .bind(account_id)
            .execute(&state.pg)
            .await?;
    }

    if let Some(status) = req.status {
        if status != "active" && status != "suspended" {
            return Err(AppError::BadRequest("status must be 'active' or 'suspended'".into()));
        }
        sqlx::query("UPDATE accounts SET status = $1 WHERE id = $2")
            .bind(status)
            .bind(account_id)
            .execute(&state.pg)
            .await?;
    }

    invalidate_account_meta(&state, account_id).await;

    let dummy = AuthCtx {
        account_id,
        ..auth
    };
    get_current_account(State(state), dummy).await
}

#[derive(Serialize)]
struct MemberDto {
    user_id: Uuid,
    email: String,
    full_name: String,
    role: String,
    email_verified: bool,
    created_at: DateTime<Utc>,
}

async fn list_members(
    State(state): State<AppState>,
    auth: AuthCtx,
) -> AppResult<Json<Vec<MemberDto>>> {
    auth.require_min_role(Role::Admin)?;
    let rows = sqlx::query(
        r#"
        SELECT u.id AS user_id, u.email, u.full_name, m.role,
               (u.email_verified_at IS NOT NULL) AS verified, m.created_at
        FROM memberships m
        JOIN users u ON u.id = m.user_id
        WHERE m.account_id = $1
        ORDER BY m.created_at ASC
        "#,
    )
    .bind(auth.account_id)
    .fetch_all(&state.pg)
    .await?;

    let members = rows
        .into_iter()
        .map(|r| MemberDto {
            user_id: r.get("user_id"),
            email: r.get("email"),
            full_name: r.get("full_name"),
            role: r.get("role"),
            email_verified: r.get("verified"),
            created_at: r.get("created_at"),
        })
        .collect();
    Ok(Json(members))
}

#[derive(Deserialize)]
struct InviteMemberReq {
    email: String,
    full_name: Option<String>,
    role: Role,
}

async fn invite_member(
    State(state): State<AppState>,
    auth: AuthCtx,
    Json(req): Json<InviteMemberReq>,
) -> AppResult<Json<MemberDto>> {
    auth.require_min_role(Role::Admin)?;
    if req.role == Role::Owner && auth.role != Role::Owner && !auth.is_super_admin {
        return Err(AppError::Forbidden("only owners can assign owner role".into()));
    }

    let email = req.email.trim().to_ascii_lowercase();
    if email.is_empty() || !email.contains('@') {
        return Err(AppError::BadRequest("invalid email address".into()));
    }

    let meta = get_account_meta(&state, auth.account_id).await?;
    let current_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM memberships WHERE account_id = $1")
            .bind(auth.account_id)
            .fetch_one(&state.pg)
            .await?;
    if current_count >= i64::from(meta.max_users) {
        return Err(AppError::Forbidden("account user limit reached for current plan".into()));
    }

    let user_row = sqlx::query("SELECT id, full_name, email_verified_at FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.pg)
        .await?;

    let (user_id, full_name, verified) = if let Some(u) = user_row {
        (
            u.get::<Uuid, _>("id"),
            u.get::<String, _>("full_name"),
            u.get::<Option<DateTime<Utc>>, _>("email_verified_at").is_some(),
        )
    } else {
        // Create placeholder password hash; invited user sets password via OTP reset or OTP login.
        let random_pw = Uuid::new_v4().to_string();
        let hash = crate::features::auth::hash_password(&random_pw)?;
        let fname = req
            .full_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Team Member")
            .to_owned();
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, password_hash, full_name) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(&email)
        .bind(hash)
        .bind(&fname)
        .fetch_one(&state.pg)
        .await?;
        (id, fname, false)
    };

    sqlx::query(
        r#"
        INSERT INTO memberships (account_id, user_id, role)
        VALUES ($1, $2, $3)
        ON CONFLICT (account_id, user_id) DO UPDATE SET role = EXCLUDED.role
        "#,
    )
    .bind(auth.account_id)
    .bind(user_id)
    .bind(req.role.as_str())
    .execute(&state.pg)
    .await?;

    Ok(Json(MemberDto {
        user_id,
        email,
        full_name,
        role: req.role.as_str().to_owned(),
        email_verified: verified,
        created_at: Utc::now(),
    }))
}

#[derive(Deserialize)]
struct UpdateRoleReq {
    role: Role,
}

async fn update_member_role(
    State(state): State<AppState>,
    auth: AuthCtx,
    Path(user_id): Path<Uuid>,
    Json(req): Json<UpdateRoleReq>,
) -> AppResult<Json<serde_json::Value>> {
    auth.require_min_role(Role::Admin)?;
    if req.role == Role::Owner && auth.role != Role::Owner && !auth.is_super_admin {
        return Err(AppError::Forbidden("only owners can assign owner role".into()));
    }

    let result = sqlx::query(
        "UPDATE memberships SET role = $1 WHERE account_id = $2 AND user_id = $3",
    )
    .bind(req.role.as_str())
    .bind(auth.account_id)
    .bind(user_id)
    .execute(&state.pg)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("member not found".into()));
    }

    Ok(Json(serde_json::json!({ "ok": true, "role": req.role.as_str() })))
}
