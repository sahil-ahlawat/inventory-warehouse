use axum::extract::FromRequestParts;
use axum::http::{header, request::Parts};
use jsonwebtoken::{DecodingKey, Validation, decode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::features::api_keys;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Viewer,
    Agent,
    Manager,
    Admin,
    Owner,
}

impl Role {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "viewer" => Some(Self::Viewer),
            "agent" => Some(Self::Agent),
            "manager" => Some(Self::Manager),
            "admin" => Some(Self::Admin),
            "owner" => Some(Self::Owner),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Agent => "agent",
            Self::Manager => "manager",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Viewer => 1,
            Self::Agent => 2,
            Self::Manager => 3,
            Self::Admin => 4,
            Self::Owner => 5,
        }
    }

    pub fn can_manage_team(self) -> bool {
        self.rank() >= Self::Admin.rank()
    }

    pub fn can_export_leads(self) -> bool {
        self.rank() >= Self::Manager.rank()
    }

    pub fn can_write_leads(self) -> bool {
        self.rank() >= Self::Agent.rank()
    }

    pub fn can_view_all_leads(self) -> bool {
        self.rank() >= Self::Manager.rank() || self == Self::Viewer
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessClaims {
    pub sub: Uuid,
    pub account_id: Uuid,
    pub role: Role,
    pub is_super_admin: bool,
    pub jti: Uuid,
    pub iss: String,
    pub iat: usize,
    pub exp: usize,
}

/// Authenticated request context derived from either Bearer JWT or `X-API-Key`.
#[derive(Debug, Clone)]
pub struct AuthCtx {
    pub user_id: Option<Uuid>,
    pub account_id: Uuid,
    pub role: Role,
    pub is_super_admin: bool,
    pub jti: Option<Uuid>,
    pub api_key_scopes: Option<Vec<String>>,
}

impl AuthCtx {
    pub fn require_min_role(&self, min: Role) -> AppResult<()> {
        if self.is_super_admin || self.role.rank() >= min.rank() {
            return Ok(());
        }
        Err(AppError::Forbidden(format!(
            "requires role '{}' or higher",
            min.as_str()
        )))
    }

    pub fn require_super_admin(&self) -> AppResult<()> {
        if self.is_super_admin {
            return Ok(());
        }
        Err(AppError::Forbidden("super_admin access required".into()))
    }

    pub fn require_scope(&self, scope: &str) -> AppResult<()> {
        if let Some(scopes) = &self.api_key_scopes {
            if !scopes.iter().any(|s| s == scope || s == "*") {
                return Err(AppError::Forbidden(format!("missing API key scope '{scope}'")));
            }
        }
        Ok(())
    }

    pub fn is_api_key(&self) -> bool {
        self.api_key_scopes.is_some()
    }

    pub fn actor_type(&self) -> &'static str {
        if self.is_api_key() {
            "api"
        } else if self.is_super_admin || self.role.rank() >= Role::Admin.rank() {
            "admin"
        } else {
            "user"
        }
    }

    /// True when the caller is scoped to only their assigned/unassigned leads.
    pub fn restricted_to_assigned(&self) -> bool {
        !self.is_super_admin && !self.is_api_key() && self.role == Role::Agent
    }
}

pub fn decode_access_token(state: &AppState, token: &str) -> AppResult<AccessClaims> {
    let mut validation = Validation::default();
    validation.set_issuer(&[state.config.jwt_issuer.as_str()]);
    let data = decode::<AccessClaims>(
        token,
        &DecodingKey::from_secret(state.config.jwt_secret.as_bytes()),
        &validation,
    )
    .map_err(|_| AppError::Unauthorized("invalid or expired access token".into()))?;
    Ok(data.claims)
}

impl FromRequestParts<AppState> for AuthCtx {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> AppResult<Self> {
        // 1. Check Bearer JWT first
        if let Some(auth_val) = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            && let Some(token) = auth_val.strip_prefix("Bearer ").map(str::trim)
            && !token.is_empty()
        {
            let claims = decode_access_token(state, token)?;
            let revoked_key = format!("revoked_jti:{}", claims.jti);
            let mut r = state.redis.clone();
            let exists: bool = redis::cmd("EXISTS")
                .arg(revoked_key)
                .query_async(&mut r)
                .await
                .unwrap_or(false);
            if exists {
                return Err(AppError::Unauthorized("token has been revoked".into()));
            }
            return Ok(Self {
                user_id: Some(claims.sub),
                account_id: claims.account_id,
                role: claims.role,
                is_super_admin: claims.is_super_admin,
                jti: Some(claims.jti),
                api_key_scopes: None,
            });
        }

        // 2. Fallback to X-API-Key header for programmatic / bulk integrations
        if let Some(raw_key) = parts
            .headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            && !raw_key.is_empty()
        {
            let rec = api_keys::verify_api_key(state, raw_key).await?;
            return Ok(Self {
                user_id: None,
                account_id: rec.account_id,
                role: Role::Manager,
                is_super_admin: false,
                jti: None,
                api_key_scopes: Some(rec.scopes),
            });
        }

        Err(AppError::Unauthorized("missing authentication credentials".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(role: Role, super_admin: bool) -> AuthCtx {
        AuthCtx {
            user_id: Some(Uuid::nil()),
            account_id: Uuid::nil(),
            role,
            is_super_admin: super_admin,
            jti: Some(Uuid::nil()),
            api_key_scopes: None,
        }
    }

    #[test]
    fn role_hierarchy_orders_correctly() {
        assert!(Role::Viewer < Role::Agent);
        assert!(Role::Agent < Role::Manager);
        assert!(Role::Manager < Role::Admin);
        assert!(Role::Admin < Role::Owner);
    }

    #[test]
    fn role_checks_enforce_minimums() {
        assert!(ctx(Role::Viewer, false).require_min_role(Role::Viewer).is_ok());
        assert!(ctx(Role::Viewer, false).require_min_role(Role::Agent).is_err());
        assert!(ctx(Role::Manager, false).require_min_role(Role::Manager).is_ok());
        assert!(ctx(Role::Manager, false).require_min_role(Role::Admin).is_err());
        assert!(ctx(Role::Viewer, true).require_min_role(Role::Owner).is_ok());
        assert!(ctx(Role::Owner, false).require_super_admin().is_err());
        assert!(ctx(Role::Viewer, true).require_super_admin().is_ok());
    }

    #[test]
    fn api_key_scopes_are_enforced() {
        let mut c = ctx(Role::Manager, false);
        c.api_key_scopes = Some(vec!["leads:write".into()]);
        assert!(c.require_scope("leads:write").is_ok());
        assert!(c.require_scope("leads:read").is_err());
    }
}
