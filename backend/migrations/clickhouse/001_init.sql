-- High-volume analytical/operational storage (ClickHouse 26.8 LTS)
-- Designed for billions of leads with extreme ZSTD compression, monthly
-- partitions, and zero row-level UPDATE mutations.
--
-- Multi-node HA cluster swap (1-line change per table):
--   ENGINE = ReplicatedReplacingMergeTree('/clickhouse/tables/{shard}/leads', '{replica}', version)
--   ENGINE = ReplicatedMergeTree('/clickhouse/tables/{shard}/lead_actions', '{replica}')
--
-- Cold-storage S3/R2 tiering example:
--   TTL toDateTime(created_at) + INTERVAL 90 DAY TO VOLUME 'cold'
--   SETTINGS storage_policy = 'tiered_s3'

CREATE TABLE IF NOT EXISTS leads (
    account_id   UUID,
    lead_id      UUID,
    created_at   DateTime64(3, 'UTC'),           -- IMMUTABLE on edit (keeps lead in same partition!)
    updated_at   DateTime64(3, 'UTC'),
    version      UInt64,                          -- Monotonic unix nanos for ReplacingMergeTree
    is_deleted   UInt8 DEFAULT 0,                 -- Soft delete flag (1 = deleted)
    source       LowCardinality(String),          -- generic|wordpress|meta|hubspot|zoho|salesforce|google_ads|manual|csv
    status       LowCardinality(String),          -- new|contacted|qualified|won|lost|custom
    assigned_to  Nullable(UUID),
    email        String CODEC(ZSTD(3)),
    phone        String CODEC(ZSTD(3)),
    name         String CODEC(ZSTD(3)),
    company      String CODEC(ZSTD(3)),
    tags         Array(LowCardinality(String)),
    payload      String CODEC(ZSTD(6)),           -- Compact JSON of custom/extra fields (high compression)
    external_id  String CODEC(ZSTD(3))
)
ENGINE = ReplacingMergeTree(version)
PARTITION BY toYYYYMM(created_at)
ORDER BY (account_id, created_at, lead_id)
SETTINGS index_granularity = 8192;

CREATE TABLE IF NOT EXISTS lead_actions (
    account_id    UUID,
    lead_id       UUID,
    seq           UInt64,                         -- Monotonic unix nanos
    created_at    DateTime64(3, 'UTC'),
    actor_user_id Nullable(UUID),
    actor_type    LowCardinality(String),         -- user|admin|webhook|api|system
    action        LowCardinality(String),         -- created|updated|status_changed|assigned|deleted
    source        LowCardinality(String),
    diff          String CODEC(ZSTD(6))           -- Compact JSON of ONLY changed fields (old/new)
)
ENGINE = MergeTree()
PARTITION BY toYYYYMM(created_at)
ORDER BY (account_id, lead_id, seq)
SETTINGS index_granularity = 8192;
