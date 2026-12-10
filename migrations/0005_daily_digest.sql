CREATE TABLE digest_subscriptions (
 tenant TEXT NOT NULL,
 user_id TEXT NOT NULL,
 destination TEXT NOT NULL,
 enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)),
 local_time TEXT NOT NULL,
 timezone TEXT NOT NULL,
 PRIMARY KEY (tenant,user_id),
 FOREIGN KEY (tenant,user_id) REFERENCES users(tenant,id) ON DELETE CASCADE
);
CREATE TABLE digest_deliveries (
 id TEXT PRIMARY KEY,
 tenant TEXT NOT NULL,
 user_id TEXT NOT NULL,
 local_date TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('reserved','sent','empty','failed','uncertain','cancelled')),
 attempted_at INTEGER NOT NULL,
 finished_at INTEGER,
 item_count INTEGER NOT NULL DEFAULT 0,
 UNIQUE (tenant,user_id,local_date),
 FOREIGN KEY (tenant,user_id) REFERENCES users(tenant,id) ON DELETE CASCADE
);
CREATE TABLE digest_stale_notices (
 tenant TEXT NOT NULL,
 user_id TEXT NOT NULL,
 item TEXT NOT NULL,
 activity INTEGER NOT NULL,
 sent_at INTEGER NOT NULL,
 PRIMARY KEY (tenant,user_id,item),
 FOREIGN KEY (tenant,user_id) REFERENCES users(tenant,id) ON DELETE CASCADE,
 FOREIGN KEY (tenant,item) REFERENCES items(tenant,id) ON DELETE CASCADE
);
