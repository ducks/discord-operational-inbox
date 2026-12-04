# Database schema

All platform identifiers are TEXT, preserving unsigned Discord snowflakes. Time is UTC
Unix seconds. Composite tenant keys and foreign keys prevent cross-tenant relationships.

| Table | Responsibility |
| --- | --- |
| tenants | Isolation root |
| users / sessions / grants | Hashed login credentials, expiring browser sessions, channel authorization |
| servers / channels | Authorized configuration and discovery metadata; default excluded |
| messages | Current normalized content, tombstone, author, reply/thread, revision |
| revisions | Monotonic local change sequence for incremental extraction |
| checkpoints | Per-channel REST forward and historical cursors |
| jobs | Durable channel processing, attempts, retry time and lease |
| items | Persistent work, status, explicit/inferred attributes, human lock, version |
| item_sources | Evidence references |
| audit | Actor, old/new snapshots, evidence and prompt version |
| runs | Token usage, estimated cost, model and processing watermark |
| credentials | AEAD-encrypted credentials; encryption key outside database |
| items_fts | FTS5 index maintained by triggers |

Changes to messages, revisions and jobs commit atomically. Reconciliation, audit, usage,
watermark advancement and job completion commit atomically. Manual mutations use optimistic
versions to prevent lost updates. Server deletion cascades all content and derived items.
Retention removes expired conversations and associated derived artifacts, including audit
snapshots and model-run metadata; preserve no raw prompts or provider response bodies.
