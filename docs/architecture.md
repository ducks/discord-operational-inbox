# Architecture

A single Rust process runs Axum and Tokio workers against SQLite (WAL, foreign keys,
busy timeout). HTML is rendered with Askama; local HTMX progressively enhances forms.
The product is an operational inbox, not a chat agent. No component sends Discord messages.

## Boundaries

- `platform`: async adapter contract; Serenity gateway and REST catch-up; synthetic adapter.
- `normalization`: platform-neutral messages with platform IDs, thread/reply references and revision timestamps.
- `conversation`: bounded incremental batches plus relevant current items, never full channel histories.
- `llm`: typed extraction protocol, deterministic mock and OpenAI-compatible HTTP provider.
- `reconciliation`: evidence validation, stable identity, conservative transitions and human locks.
- `storage`: transactions, migrations, durable jobs/checkpoints, retention and deletion.
- `scheduler`: durable retry queue, processing intervals, snooze wakeups, retention.
- `notifications`: in-app invalidation with authenticated SSE.
- `digest`: opt-in, permission-scoped daily email with durable daily reservations,
  timezone scheduling, SMTP transport and no model calls. See [daily digest](daily-digest.md).
- `web`: scoped queries, inbox views, source context and manual corrections.
- `auth`: hashed login tokens, expiring sessions, CSRF and channel grants. No trusting client tenant IDs.
- `secrets`: authenticated encryption for credentials, key kept outside SQLite.

## Vertical slice

An authorized adapter normalizes a message. One transaction upserts it and advances
its local revision, queues the channel, and records ingestion progress. A worker reads
messages beyond the processing watermark, includes bounded earlier context and current
items from that channel, calls the selected provider, validates references and claims,
and reconciles items and audit records in one transaction with the processing watermark.
New arrivals during a run remain queued. Failed jobs use bounded exponential retry and
a visible terminal failure. Replaying a message or batch must not duplicate work.

The mock is a deterministic fixture interpreter, not a claimed natural-language model.
A two-stage demo first creates work then ingests follow-ups to show persistent reconciliation.

## Trust and authorization

Tenant IDs are obtained from authenticated sessions. Every record lookup is scoped to
tenant; every web item query additionally checks channel grants (administrators see all
channels in their tenant). Model context never crosses channel boundaries. Explicit
cross-thread message references are retained; automatic cross-channel inference is
intentionally prohibited. A platform guild belongs to one configured tenant per deployment.
Unknown channels default to excluded. Threads require their own explicit inclusion.

Model output is a proposal, never an instruction. Each mutation needs source evidence
from the submitted batch/context. Resolution requires explicit evidence and high
confidence. A human correction locks the item against all later automatic changes;
unlocking is explicit. Every accepted/rejected proposal and manual edit has an audit trail.
Deleted sources redact message content and flag items for review rather than resolve them.

## Operational model

One active process per SQLite volume. Worker leases survive crashes; HTTP calls are
bounded by timeouts. Local revision sequence is independent of Discord snowflakes so
edits to old messages are not skipped. REST checkpoints are separate from extraction
watermarks. REST catch-up repairs new-message gaps after restart; Discord does not offer
a historical deletion event feed, so deletions missed while offline cannot be guaranteed.
Backups must include SQLite WAL or use SQLite's online backup command. Multi-process
scheduling, OAuth membership sync and commercial billing are later phases.
