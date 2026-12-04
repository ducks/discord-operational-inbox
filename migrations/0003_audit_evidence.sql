CREATE UNIQUE INDEX audit_tenant_seq ON audit(tenant,seq);
CREATE TABLE audit_evidence (
 tenant TEXT NOT NULL, audit_seq INTEGER NOT NULL, message TEXT NOT NULL,
 field TEXT NOT NULL, quote TEXT NOT NULL, source_edited INTEGER NOT NULL,
 PRIMARY KEY(tenant,audit_seq,message,field),
 FOREIGN KEY(tenant,audit_seq) REFERENCES audit(tenant,seq) ON DELETE CASCADE,
 FOREIGN KEY(tenant,message) REFERENCES messages(tenant,id) ON DELETE CASCADE
);
