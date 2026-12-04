CREATE TABLE item_links (
 tenant TEXT NOT NULL, source TEXT NOT NULL, target TEXT NOT NULL,
 operation TEXT NOT NULL CHECK(operation IN ('merge','split')),
 PRIMARY KEY(tenant,source,target,operation), CHECK(source<>target),
 FOREIGN KEY(tenant,source) REFERENCES items(tenant,id) ON DELETE CASCADE,
 FOREIGN KEY(tenant,target) REFERENCES items(tenant,id) ON DELETE CASCADE
);
