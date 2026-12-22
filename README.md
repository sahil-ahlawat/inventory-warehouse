# Lead Management Platform (`inventory-warehouse`)

Ultra-lean, multi-tenant, high-volume Lead Management Platform built with:

- **Backend:** Rust (Edition 2024), Tokio, Axum 0.8, SQLx 0.9 (`rustls`), ClickHouse 0.15, Redis 1.x, Argon2id 0.6, JWT (`jsonwebtoken` 12 + `aws_lc_rs`), Lettre 0.11 (`rustls`)
- **Transactional DB:** PostgreSQL 19 (plans, accounts, users, RBAC, sessions, API keys, integrations)
- **Leads & Audit DB:** ClickHouse 26.8 LTS (`ReplacingMergeTree(version)` + append-only `MergeTree` `lead_actions`)
- **Cache / OTP / Streams:** Redis 8.12 (atomic Lua OTP verification, rate limits, hot edit snapshots, Redis Streams ingestion buffer)
- **Mobile App:** React Native + Expo SDK 58 (React Native 0.88, React 19.3, Expo Router, `expo-secure-store`, `@shopify/flash-list`, strict TypeScript)

## Quickstart (Single Server / Local Dev)

```bash
cp .env.example .env
# Leave SMTP_HOST empty locally to log OTPs to stdout
docker compose up -d
```

Health checks:
- `GET http://localhost:8080/healthz` (liveness)
- `GET http://localhost:8080/readyz` (readiness: Postgres + ClickHouse + Redis)

## Deployment Modes (Single Docker Image)

Set `APP_MODE`:
- `APP_MODE=all` — HTTP API + Redis Stream -> ClickHouse worker in one container (cheapest VPS deploy).
- `APP_MODE=api` — Horizontally scalable stateless HTTP API behind ALB / Ingress (`deploy/k8s/api.yaml`).
- `APP_MODE=worker` — Independent ClickHouse batch flusher consuming Redis Streams via consumer groups (`deploy/k8s/worker.yaml`).
