use std::env;

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMode {
    All,
    Api,
    Worker,
}

impl AppMode {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Ok(Self::All),
            "api" => Ok(Self::Api),
            "worker" => Ok(Self::Worker),
            other => bail!("invalid APP_MODE '{other}'; expected one of: all, api, worker"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTlsMode {
    StartTls,
    Tls,
    None,
}

impl SmtpTlsMode {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "starttls" => Ok(Self::StartTls),
            "tls" => Ok(Self::Tls),
            "none" => Ok(Self::None),
            other => bail!("invalid SMTP_TLS_MODE '{other}'; expected starttls, tls, or none"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub app_mode: AppMode,
    pub host: String,
    pub port: u16,
    pub run_migrations: bool,
    pub cors_origins: Vec<String>,
    pub public_base_url: String,

    pub database_url: String,
    pub pg_max_connections: u32,

    pub clickhouse_url: String,
    pub clickhouse_db: String,
    pub clickhouse_user: String,
    pub clickhouse_password: String,

    pub redis_url: String,

    pub jwt_secret: String,
    pub jwt_issuer: String,
    pub access_token_ttl_seconds: i64,
    pub refresh_token_ttl_seconds: i64,

    pub otp_pepper: String,
    pub otp_ttl_seconds: u64,
    pub otp_cooldown_seconds: u64,
    pub otp_max_attempts: u32,
    pub otp_send_limit_per_email_hour: u64,
    pub otp_send_limit_per_ip_hour: u64,

    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_user: String,
    pub smtp_pass: String,
    pub smtp_from: String,
    pub smtp_from_name: String,
    pub smtp_tls_mode: SmtpTlsMode,

    pub stream_leads: String,
    pub stream_actions: String,
    pub stream_group: String,
    pub stream_consumer: String,
    pub stream_maxlen: usize,
    pub batch_max_rows: usize,
    pub batch_flush_ms: u64,
    pub retention_sweep_interval_seconds: u64,

    pub bootstrap_super_admin_email: String,
    pub bootstrap_super_admin_password: String,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::dotenv();

        let app_mode = AppMode::parse(&env_or("APP_MODE", "all"))?;
        let smtp_tls_mode = SmtpTlsMode::parse(&env_or("SMTP_TLS_MODE", "starttls"))?;

        let cors_raw = env_or("CORS_ORIGINS", "*");
        let cors_origins = cors_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        let jwt_secret = required_env("JWT_SECRET")?;
        if jwt_secret.len() < 16 {
            bail!("JWT_SECRET must be at least 16 characters");
        }

        let otp_pepper = required_env("OTP_PEPPER")?;
        if otp_pepper.len() < 16 {
            bail!("OTP_PEPPER must be at least 16 characters");
        }

        Ok(Self {
            app_mode,
            host: env_or("HOST", "0.0.0.0"),
            port: parse_env("PORT", 8080)?,
            run_migrations: parse_env("RUN_MIGRATIONS", true)?,
            cors_origins,
            public_base_url: env_or("PUBLIC_BASE_URL", "http://localhost:8080")
                .trim_end_matches('/')
                .to_owned(),

            database_url: required_env("DATABASE_URL")?,
            pg_max_connections: parse_env("PG_MAX_CONNECTIONS", 10)?,

            clickhouse_url: env_or("CLICKHOUSE_URL", "http://127.0.0.1:8123"),
            clickhouse_db: env_or("CLICKHOUSE_DB", "leads"),
            clickhouse_user: env_or("CLICKHOUSE_USER", "default"),
            clickhouse_password: env_or("CLICKHOUSE_PASSWORD", ""),

            redis_url: env_or("REDIS_URL", "redis://127.0.0.1:6379"),

            jwt_secret,
            jwt_issuer: env_or("JWT_ISSUER", "lead-platform"),
            access_token_ttl_seconds: parse_env("ACCESS_TOKEN_TTL_SECONDS", 900)?,
            refresh_token_ttl_seconds: parse_env("REFRESH_TOKEN_TTL_SECONDS", 2_592_000)?,

            otp_pepper,
            otp_ttl_seconds: parse_env("OTP_TTL_SECONDS", 300)?,
            otp_cooldown_seconds: parse_env("OTP_COOLDOWN_SECONDS", 60)?,
            otp_max_attempts: parse_env("OTP_MAX_ATTEMPTS", 5)?,
            otp_send_limit_per_email_hour: parse_env("OTP_SEND_LIMIT_PER_EMAIL_HOUR", 5)?,
            otp_send_limit_per_ip_hour: parse_env("OTP_SEND_LIMIT_PER_IP_HOUR", 20)?,

            smtp_host: env_or("SMTP_HOST", ""),
            smtp_port: parse_env("SMTP_PORT", 587)?,
            smtp_user: env_or("SMTP_USER", ""),
            smtp_pass: env_or("SMTP_PASS", ""),
            smtp_from: env_or("SMTP_FROM", "no-reply@example.com"),
            smtp_from_name: env_or("SMTP_FROM_NAME", "Lead Platform"),
            smtp_tls_mode,

            stream_leads: env_or("STREAM_LEADS", "stream:leads"),
            stream_actions: env_or("STREAM_ACTIONS", "stream:lead_actions"),
            stream_group: env_or("STREAM_GROUP", "ch-flusher"),
            stream_consumer: env_or("STREAM_CONSUMER", "worker-1"),
            stream_maxlen: parse_env("STREAM_MAXLEN", 500_000)?,
            batch_max_rows: parse_env("BATCH_MAX_ROWS", 5000)?,
            batch_flush_ms: parse_env("BATCH_FLUSH_MS", 1000)?,
            retention_sweep_interval_seconds: parse_env("RETENTION_SWEEP_INTERVAL_SECONDS", 3600)?,

            bootstrap_super_admin_email: env_or("BOOTSTRAP_SUPER_ADMIN_EMAIL", ""),
            bootstrap_super_admin_password: env_or("BOOTSTRAP_SUPER_ADMIN_PASSWORD", ""),
        })
    }
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn required_env(key: &str) -> Result<String> {
    env::var(key).with_context(|| format!("missing required environment variable {key}"))
}

fn parse_env<T>(key: &str, default: T) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match env::var(key) {
        Ok(val) if !val.trim().is_empty() => val
            .trim()
            .parse::<T>()
            .map_err(|e| anyhow::anyhow!("invalid value for {key}: {e}")),
        _ => Ok(default),
    }
}
