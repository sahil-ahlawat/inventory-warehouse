-- Transactional database schema (PostgreSQL 19)
-- Never store leads here. Only low-volume entities: plans, accounts, users,
-- memberships/RBAC, sessions, API keys, and webhook integrations.

CREATE EXTENSION IF NOT EXISTS pgcrypto;

CREATE TABLE IF NOT EXISTS plans (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    code                  TEXT NOT NULL UNIQUE,
    name                  TEXT NOT NULL,
    max_leads             BIGINT NOT NULL,
    max_users             INT NOT NULL,
    action_log_limit      INT NOT NULL,
    action_retention_days INT NOT NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS accounts (
    id                        UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name                      TEXT NOT NULL,
    slug                      TEXT NOT NULL UNIQUE,
    plan_id                   UUID NOT NULL REFERENCES plans(id),
    action_log_limit_override INT NULL CHECK (action_log_limit_override IS NULL OR action_log_limit_override >= 1),
    status                    TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'suspended')),
    created_at                TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_accounts_plan_id ON accounts(plan_id);

CREATE TABLE IF NOT EXISTS users (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email             TEXT NOT NULL UNIQUE,
    password_hash     TEXT NOT NULL,
    full_name         TEXT NOT NULL,
    email_verified_at TIMESTAMPTZ NULL,
    is_super_admin    BOOLEAN NOT NULL DEFAULT false,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS memberships (
    account_id  UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    user_id     UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role        TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'manager', 'agent', 'viewer')),
    permissions JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_memberships_user_id ON memberships(user_id);

CREATE TABLE IF NOT EXISTS sessions (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id            UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    account_id         UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    refresh_token_hash TEXT NOT NULL UNIQUE,
    device_name        TEXT NOT NULL DEFAULT 'unknown',
    expires_at         TIMESTAMPTZ NOT NULL,
    revoked_at         TIMESTAMPTZ NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions(expires_at) WHERE revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS api_keys (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id   UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    key_prefix   TEXT NOT NULL,
    key_hash     TEXT NOT NULL UNIQUE,
    scopes       TEXT[] NOT NULL DEFAULT ARRAY['leads:read', 'leads:write'],
    last_used_at TIMESTAMPTZ NULL,
    revoked_at   TIMESTAMPTZ NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_api_keys_account_id ON api_keys(account_id);

CREATE TABLE IF NOT EXISTS integrations (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id         UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    platform           TEXT NOT NULL CHECK (
        platform IN ('generic', 'wordpress', 'meta', 'hubspot', 'zoho', 'salesforce', 'google_ads')
    ),
    name               TEXT NOT NULL,
    secret_enc_or_hash TEXT NOT NULL,
    field_map          JSONB NOT NULL DEFAULT '{}'::jsonb,
    enabled            BOOLEAN NOT NULL DEFAULT true,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_integrations_account_id ON integrations(account_id);

-- Idempotent seed of default plans (action_log_limit = N actions shown per lead)
INSERT INTO plans (code, name, max_leads, max_users, action_log_limit, action_retention_days)
VALUES
    ('free',       'Free',       10000,       3,   3,   30),
    ('starter',    'Starter',    250000,      10,  10,  90),
    ('pro',        'Pro',        5000000,     50,  25,  365),
    ('enterprise', 'Enterprise', 1000000000,  500, 100, 1095)
ON CONFLICT (code) DO NOTHING;
