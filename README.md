# Lead Management Platform (`inventory-warehouse`)

Ultra-lean, multi-tenant, high-volume Lead Management Platform designed to ingest, store, query, and edit billions of leads on minimal compute and storage.

## Stack

| Layer | Choice |
| --- | --- |
| Backend | Rust (Edition 2024), Tokio, Axum 0.8.9, SQLx 0.9 (`rustls`), ClickHouse 0.15.3, Redis 1.x |
| Auth / Mail | `argon2` 0.6, `jsonwebtoken` 12 (`aws_lc_rs`), `lettre` 0.11.26 (`tokio1-rustls-native-certs` + `aws-lc-rs`) |
| Transactional DB | PostgreSQL 19.0-alpine (plans, accounts, users, RBAC, sessions, API keys, integrations) |
| Leads & Audit DB | ClickHouse 26.8-alpine LTS (`ReplacingMergeTree(version)` + append-only `MergeTree` `lead_actions`) |
| OTP / Cache / Queue | Redis 8.12 (atomic Lua OTP verification, rate limits, hot edit cache, Redis Streams) |
| Mobile App | Expo SDK 58 (React Native 0.88, React 19.3, Expo Router, `expo-secure-store`, `@shopify/flash-list`) |

## Architecture Highlights

- **Zero row-level `UPDATE` mutations:** Edits insert a new row into ClickHouse `leads` (`ReplacingMergeTree(version)`) keeping the original immutable `created_at` so it stays in the same monthly partition, with a strictly monotonic nanosecond `version`.
- **Per-account last-`N` actions at read time:** `lead_actions` is append-only `MergeTree` keyed on `(account_id, lead_id, seq)`. Reads enforce `ORDER BY seq DESC LIMIT N` using `COALESCE(account.action_log_limit_override, plan.action_log_limit)` (cached in Redis for 60s and invalidated immediately on plan/override changes). Background retention sweep prunes expired rows in bulk.
- **Instant read-your-own-writes:** Creates and edits push to Redis Streams (`stream:leads`, `stream:lead_actions`) and write 60s hot snapshots (`lead_hot:*`, `lead_actions_hot:*`) so the UI sees updates immediately before the ~1s ClickHouse batch flush.
- **Atomic single-use OTPs:** All OTP flows (`verify_email`, `login_otp`, `reset_password`) store HMAC-SHA256 digests with a pepper, enforce cooldown + hourly rate limits, and verify/delete atomically inside a single Redis Lua script.
- **7 webhook integrations in one file (`webhooks.rs`):** `generic` (Zapier, Make, n8n, Typeform, Tally), `wordpress`, `meta`, `hubspot`, `zoho`, `salesforce`, and `google_ads`.

## Quickstart (Single Server / Local Dev)

Pull the published Docker Hub image (`sahilahlawat/lead-platform:0.1.0`) or build locally:

```bash
cp .env.example .env
# Edit secrets in .env; leave SMTP_HOST blank locally to log OTPs to stdout.
docker pull sahilahlawat/lead-platform:0.1.0
docker compose up -d
```

To build from source instead of pulling:
```bash
docker compose up -d --build
```

Probes:
- `GET http://localhost:8080/healthz` — liveness
- `GET http://localhost:8080/readyz` — readiness (Postgres + ClickHouse + Redis ping)

## Deployment Modes (Single Docker Image)

- `APP_MODE=all`: HTTP server + Redis Streams -> ClickHouse worker in one container (cheapest single VPS).
  ```bash
  docker run -d --name lead-platform --env-file .env -e APP_MODE=all -p 8080:8080 sahilahlawat/lead-platform:0.1.0
  ```
- `APP_MODE=api`: Stateless HTTP API behind ALB / Nginx / K8s Ingress (`deploy/k8s/api.yaml`).
  ```bash
  docker run -d --name lead-api --env-file .env -e APP_MODE=api -p 8080:8080 sahilahlawat/lead-platform:0.1.0
  ```
- `APP_MODE=worker`: Redis Streams consumer group flusher scaled independently (`deploy/k8s/worker.yaml`).
  ```bash
  docker run -d --name lead-worker --env-file .env -e APP_MODE=worker -e STREAM_CONSUMER=worker-1 sahilahlawat/lead-platform:0.1.0
  ```

For Kubernetes:
```bash
kubectl apply -f deploy/k8s/config.yaml   # replace secret placeholders first
kubectl apply -f deploy/k8s/api.yaml
kubectl apply -f deploy/k8s/worker.yaml
```

For multi-node ClickHouse HA, swap table engines in `backend/migrations/clickhouse/001_init.sql` to `ReplicatedReplacingMergeTree` / `ReplicatedMergeTree` and attach an S3/R2 cold-storage `TTL` policy.

## API Reference & `curl` Examples

### 1. Register & Verify Email OTP
```bash
curl -X POST http://localhost:8080/api/v1/auth/register \
  -H "Content-Type: application/json" \
  -d '{"email":"alice@example.com","password":"strongpassword","full_name":"Alice","account_name":"Acme"}'

# Grab the 6-digit OTP from stdout (dev mail mode) or inbox, then verify:
curl -X POST http://localhost:8080/api/v1/auth/otp/verify \
  -H "Content-Type: application/json" \
  -d '{"email":"alice@example.com","purpose":"verify_email","code":"123456"}'
```

### 2. Passwordless OTP Login
```bash
curl -X POST http://localhost:8080/api/v1/auth/otp/send \
  -H "Content-Type: application/json" \
  -d '{"email":"alice@example.com","purpose":"login_otp"}'

curl -X POST http://localhost:8080/api/v1/auth/otp/verify \
  -H "Content-Type: application/json" \
  -d '{"email":"alice@example.com","purpose":"login_otp","code":"654321"}'
```

### 3. Bulk Lead Ingestion (JWT or `X-API-Key`, up to 1,000 leads/request)
```bash
curl -X POST http://localhost:8080/api/v1/leads/bulk \
  -H "Content-Type: application/json" \
  -H "X-API-Key: lp_live_YOUR_KEY" \
  -d '[{"name":"Bob","email":"bob@acme.com","phone":"+15550001","company":"Acme","source":"csv"}]'
```

### 4. Generic Webhook Ingestion
```bash
curl -X POST http://localhost:8080/api/v1/webhooks/generic/<INTEGRATION_ID> \
  -H "Content-Type: application/json" \
  -H "X-Webhook-Secret: whsec_YOUR_SECRET" \
  -d '{"name":"Carol","email":"carol@beta.io","phone":"+15550002","company":"Beta"}'
```

### 5. Query Leads (Keyset Pagination) & Last-`N` Actions
```bash
curl "http://localhost:8080/api/v1/leads?status=new&limit=30" \
  -H "Authorization: Bearer <ACCESS_TOKEN>"

curl "http://localhost:8080/api/v1/leads/<LEAD_ID>/actions" \
  -H "Authorization: Bearer <ACCESS_TOKEN>"
```

## Full Endpoint List

- **Auth:** `/api/v1/auth/{register,otp/send,otp/verify,login,password/reset,refresh,logout,logout-all,me,switch-account}`
- **Accounts & Plans:** `/api/v1/accounts/{current,members,members/{user_id},plans}`, `/api/v1/admin/{plans,accounts,accounts/{account_id}}`
- **API Keys:** `/api/v1/api-keys`, `/api/v1/api-keys/{key_id}`
- **Leads:** `/api/v1/leads`, `/api/v1/leads/bulk`, `/api/v1/leads/export`, `/api/v1/leads/{lead_id}`, `/api/v1/leads/{lead_id}/actions`
- **Integrations & Webhooks:** `/api/v1/integrations`, `/api/v1/integrations/{integration_id}`, `/api/v1/integrations/{integration_id}/rotate-secret`, `/api/v1/webhooks/{platform}/{integration_id}`

## Verification Commands

Run locally where Rust, Node 26 LTS, and Docker are installed:

```bash
# Infra config
docker compose config

# Backend
cd backend && cargo check && cargo clippy -- -D warnings && cargo test

# Mobile (Expo SDK 58)
cd mobile && npm install && npx expo install --fix && npx tsc --noEmit

# Container build
docker build -t lead-platform:local ./backend
```
