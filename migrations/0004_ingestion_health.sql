CREATE TABLE ingestion_health (
 tenant TEXT NOT NULL, channel TEXT NOT NULL,
 last_attempt INTEGER, last_success INTEGER, last_received INTEGER,
 sync_failed INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(tenant,channel),
 FOREIGN KEY(tenant,channel) REFERENCES channels(tenant,id) ON DELETE CASCADE
);
