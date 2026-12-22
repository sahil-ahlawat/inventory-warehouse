use hmac::{Hmac, Mac};
use rand::Rng;
use redis::Script;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{AppError, AppResult};

type HmacSha256 = Hmac<Sha256>;

/// Atomic single-use OTP verification Lua script.
/// KEYS[1] = otp:{purpose}:{email_sha256}
/// ARGV[1] = expected HMAC-SHA256 hex digest
/// ARGV[2] = max allowed attempts
///
/// Returns:
///   1  = valid match (key deleted immediately, single-use)
///   0  = mismatch (attempt count incremented)
///  -1  = missing or expired
///  -2  = max attempts exceeded (key deleted)
const VERIFY_OTP_LUA: &str = r#"
local key = KEYS[1]
local expected = ARGV[1]
local max_attempts = tonumber(ARGV[2])

if redis.call('EXISTS', key) == 0 then
    return -1
end

local attempts = tonumber(redis.call('HINCRBY', key, 'attempts', 1))
if attempts > max_attempts then
    redis.call('DEL', key)
    return -2
end

local stored = redis.call('HGET', key, 'hash')
if not stored or #stored ~= #expected then
    return 0
end

local diff = 0
for i = 1, #stored do
    diff = bit.bor(diff, bit.bxor(string.byte(stored, i), string.byte(expected, i)))
end

if diff == 0 then
    redis.call('DEL', key)
    return 1
end

if attempts >= max_attempts then
    redis.call('DEL', key)
    return -2
end

return 0
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OtpPurpose {
    VerifyEmail,
    LoginOtp,
    ResetPassword,
}

impl OtpPurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VerifyEmail => "verify_email",
            Self::LoginOtp => "login_otp",
            Self::ResetPassword => "reset_password",
        }
    }

    pub fn subject(self) -> &'static str {
        match self {
            Self::VerifyEmail => "Verify your email address",
            Self::LoginOtp => "Your sign-in code",
            Self::ResetPassword => "Reset your password",
        }
    }
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    hex::encode(digest)
}

pub fn hash_otp(pepper: &str, purpose: OtpPurpose, email: &str, code: &str) -> String {
    let normalized = normalize_email(email);
    let mut mac =
        HmacSha256::new_from_slice(pepper.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(format!("{}:{normalized}:{}", purpose.as_str(), code.trim()).as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub fn generate_otp_code() -> String {
    let n: u32 = rand::rng().random_range(0..1_000_000);
    format!("{n:06}")
}

pub fn otp_key(purpose: OtpPurpose, email: &str) -> String {
    format!("otp:{}:{}", purpose.as_str(), sha256_hex(&normalize_email(email)))
}

pub fn cooldown_key(purpose: OtpPurpose, email: &str) -> String {
    format!("otp_cd:{}:{}", purpose.as_str(), sha256_hex(&normalize_email(email)))
}

pub async fn issue_otp(
    redis: &mut redis::aio::ConnectionManager,
    config: &Config,
    purpose: OtpPurpose,
    email: &str,
    client_ip: &str,
) -> AppResult<String> {
    let email_norm = normalize_email(email);
    if email_norm.is_empty() || !email_norm.contains('@') {
        return Err(AppError::BadRequest("invalid email address".into()));
    }

    // Per-email cooldown check
    let cd_key = cooldown_key(purpose, &email_norm);
    let set_cd: Option<String> = redis::cmd("SET")
        .arg(&cd_key)
        .arg("1")
        .arg("NX")
        .arg("EX")
        .arg(config.otp_cooldown_seconds)
        .query_async(redis)
        .await?;
    if set_cd.is_none() {
        return Err(AppError::TooManyRequests(format!(
            "please wait {}s before requesting another code",
            config.otp_cooldown_seconds
        )));
    }

    // Hourly rate limit per email and per IP
    let email_rl_key = format!("otp_rl:email:{}", sha256_hex(&email_norm));
    let email_count: u64 = redis::cmd("INCR")
        .arg(&email_rl_key)
        .query_async(redis)
        .await?;
    if email_count == 1 {
        let _: () = redis::cmd("EXPIRE")
            .arg(&email_rl_key)
            .arg(3600)
            .query_async(redis)
            .await?;
    }
    if email_count > config.otp_send_limit_per_email_hour {
        return Err(AppError::TooManyRequests(
            "too many OTP requests for this email; try again later".into(),
        ));
    }

    if !client_ip.is_empty() {
        let ip_rl_key = format!("otp_rl:ip:{}", sha256_hex(client_ip));
        let ip_count: u64 = redis::cmd("INCR")
            .arg(&ip_rl_key)
            .query_async(redis)
            .await?;
        if ip_count == 1 {
            let _: () = redis::cmd("EXPIRE")
                .arg(&ip_rl_key)
                .arg(3600)
                .query_async(redis)
                .await?;
        }
        if ip_count > config.otp_send_limit_per_ip_hour {
            return Err(AppError::TooManyRequests(
                "too many OTP requests from this network; try again later".into(),
            ));
        }
    }

    let code = generate_otp_code();
    let digest = hash_otp(&config.otp_pepper, purpose, &email_norm, &code);
    let key = otp_key(purpose, &email_norm);

    let _: () = redis::pipe()
        .atomic()
        .cmd("HSET")
        .arg(&key)
        .arg("hash")
        .arg(&digest)
        .arg("attempts")
        .arg(0u32)
        .cmd("EXPIRE")
        .arg(&key)
        .arg(config.otp_ttl_seconds)
        .query_async(redis)
        .await?;

    Ok(code)
}

pub async fn verify_otp(
    redis: &mut redis::aio::ConnectionManager,
    config: &Config,
    purpose: OtpPurpose,
    email: &str,
    code: &str,
) -> AppResult<()> {
    let code_trimmed = code.trim();
    if code_trimmed.len() != 6 || !code_trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::BadRequest("OTP must be a 6-digit code".into()));
    }

    let expected = hash_otp(&config.otp_pepper, purpose, email, code_trimmed);
    let key = otp_key(purpose, email);

    let script = Script::new(VERIFY_OTP_LUA);
    let result: i64 = script
        .key(key)
        .arg(expected)
        .arg(config.otp_max_attempts)
        .invoke_async(redis)
        .await?;

    match result {
        1 => Ok(()),
        -1 => Err(AppError::Unauthorized("OTP expired or not found".into())),
        -2 => Err(AppError::TooManyRequests(
            "too many failed attempts; please request a new code".into(),
        )),
        _ => Err(AppError::Unauthorized("invalid OTP code".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_otp_is_six_digits() {
        for _ in 0..50 {
            let code = generate_otp_code();
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn otp_hash_is_purpose_and_email_scoped() {
        let pepper = "test-pepper-at-least-16-bytes";
        let h1 = hash_otp(pepper, OtpPurpose::LoginOtp, "User@Example.com", "123456");
        let h2 = hash_otp(pepper, OtpPurpose::LoginOtp, "user@example.com ", "123456");
        let h3 = hash_otp(pepper, OtpPurpose::ResetPassword, "user@example.com", "123456");
        let h4 = hash_otp(pepper, OtpPurpose::LoginOtp, "other@example.com", "123456");
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
        assert_ne!(h1, h4);
        assert_eq!(h1.len(), 64);
    }

    #[test]
    fn lua_script_contains_atomic_guards() {
        assert!(VERIFY_OTP_LUA.contains("HINCRBY"));
        assert!(VERIFY_OTP_LUA.contains("DEL"));
        assert!(VERIFY_OTP_LUA.contains("bit.bxor"));
    }
}
