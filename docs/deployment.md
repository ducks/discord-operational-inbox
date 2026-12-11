# Deployment and operations

## Docker

1. Copy `config/example.toml` to `config/local.toml` and set `bind="0.0.0.0:3000"` for
   the container, exact HTTPS `public_origin`, tenant name, retention and allowlists.
2. Supply `INBOX_MASTER_KEY` as a secret environment variable (64 hex characters).
3. `docker compose build && docker compose up -d`.
4. Create the first user: `docker compose exec inbox inbox create-user --name Admin --admin`.
   Save the printed access token. Pipe credentials to `docker compose exec -T inbox inbox
   set-secret --name discord_token` and similarly `llm_key`.
5. Put an HTTPS reverse proxy in front of loopback port 3000. Forward `/events` without
   buffering and allow long-lived SSE. The app trusts no identity headers. Do not expose
   the HTTP origin directly. Restrict login endpoint rate/concurrency at the proxy.

The image runs as UID 10001 with a read-only root filesystem, writable named data volume,
no Linux capabilities, and health checking. Ensure volume ownership for bind mounts.
Container image build, live bot setup and real provider compatibility are staging gates.
For a binary deployment, place the binary, `config/` and a writable `data/` directory in
one working directory and use a supervised service. SIGINT/SIGTERM drain HTTP before closing the database; container `init` forwards signals.

## Access control

Sign-in trims surrounding whitespace from pasted access tokens. Invalid credentials
return the sign-in form with a clear error (HTTP 401); authentication storage failures
return a temporary-unavailability message (HTTP 503). Logs record only the error
classification/database code, never submitted tokens or database error text.
Signed-out HTML page requests redirect through login with a validated local return
path. Expired HTMX GET requests use a full-page redirect; API and mutation requests
retain their unauthorized response and are never automatically replayed.

Use a distinct user token per person. The token is an unguessable 256-bit secret; only its
SHA-256 hash is stored. Browser sessions expire after 12 hours and are HttpOnly/SameSite.
Channel grants are local administrator-managed authorization, not automatic Discord role
sync. Grant only channels the person is permitted to read and revoke promptly after changes.
To revoke a user, delete their `users` row via a local administrative SQLite session; sessions
and grants cascade. To revoke a channel grant delete that scoped `grants` row. Use the CLI
for creation/granting. Protect administrative filesystem/DB access as privileged access.

## Channel selection and recovery

Configuration is authoritative. Unknown channels and threads default excluded; exclusions
win. Discovery lists channels in authorized guilds, active threads, and explicitly named
archived threads. Gateway events do not advance REST cursors. Catch-up runs every minute,
paginates forward from the durable cursor, and backfills within the configured time window
using a separate backward cursor. Serenity manages rate limits and gateway reconnect/resume.
Edits use local revisions rather than snowflakes. No message is considered processed until
reconciliation and its watermark commit. An unavailable provider leaves jobs queued.

The initial worker has one active model call, a 90-second provider timeout, 180-second lease,
five attempts and exponential retry. Failed jobs appear in settings and can be retried.
Context is byte-bounded, intentionally conservative rather than provider-specific tokenization.
A conversation whose item context exceeds the budget fails visibly; increase `context_bytes`
or archive/resolve work. The provider must support JSON-schema output via chat completions.
No tool calling or agent execution exists. Estimated costs use configured per-million rates;
usage missing from a provider is recorded as zero, not an authoritative billing measurement.

## Retention, deletion, backups

Retention runs at the configured worker interval. It removes expired messages and all items
linked to them, including sources and audit history; model runs expire as well. A deleted
Discord source tombstones its message, redacts derived content, clears old audit snapshots
and flags the item for review while preserving status. Offline deletions may be missed.

Remove a server from configuration, restart, then use the settings deletion form or
`inbox disconnect --server ID`. Remove the bot installation separately. This deletes local
conversations, queues, items, FTS entries and audit records by foreign-key cascade. Credentials
are tenant-level, so remove/revoke them separately if disconnecting the whole workspace.

SQLite deleted pages/WAL/backups may still contain old bytes. After a deletion maintenance
window, stop the service, run `PRAGMA wal_checkpoint(TRUNCATE); VACUUM;` using sqlite3, then
remove expired backups. Encrypt the volume and backups. Do not claim forensic erasure from
logical SQL deletion alone.

Back up with SQLite's online backup API (`sqlite3 data/inbox.sqlite '.backup backup.sqlite'`),
not by copying only the live main DB file. Keep the master key separately recoverable.
Test restore on an isolated instance with ingestion/model processing disabled. Migrations
apply at startup; back up before upgrading. To roll back schema changes, restore a compatible
backup and previous binary. Never run old binaries blindly against a newer schema.

## Monitoring

`GET /healthz` checks database access. Settings show queue attempts/failures and model usage.
Service logs omit conversation content, tokens, prompts and provider response bodies.
Expose metrics/log collection through deployment tools if needed. Configure a support contact,
incident escalation, deletion SLA and policy-review cadence before real customer onboarding.

## Reusing an OpenRouter credential

Set `llm.key_file` to an owner-readable file containing just the API key, for example
`~/.config/claux/credentials/openrouter`. The app reads that file without copying the key
into configuration or SQLite. An explicit file takes precedence over encrypted database
credentials. Use `llm.endpoint="https://openrouter.ai/api/v1"` and the full provider/model
ID in `llm.model`. Set `llm.provider_require_parameters=true` so OpenRouter routes to an
endpoint supporting the requested JSON-schema output. This routing option is opt-in;
leave it false for endpoints that do not support OpenRouter's provider extension.

`cargo run --locked -- check-config` validates settings without starting ingestion or
making model calls. Start the service with `make run` when ready; enabling both integrations
in the config means startup will ingest the selected channels and submit queued context
to the configured model. Model prices in configuration are estimates and should be refreshed
when switching models. A catalogue capability check does not replace a live extraction test.

## Pond synthetic demonstration

The Pond deployment is declared in `ducks/pond-nix` as `services/doi.nix`, with HTTPS
at `doi.gnarlyvoid.com` and a loopback origin. Its pinned Docker archive is built by
`.github/workflows/release-image.yml` from a specific Git revision, then published as
a versioned GitHub release with `IMAGE_ID` and `SHA256SUMS`. No configuration, credentials,
or SQLite state may be included in that public archive.

Pond stores state under `/var/lib/doi`, private configuration and provider token files
under `/var/lib/doi-secrets`, and consistent SQLite snapshots under `/var/backup/doi`.
The initial database is imported once using SQLite's backup API; upgrades must never
repeat that import. Sessions are cleared during the initial transfer; existing user
access tokens remain valid. The test Discord channel allowlist is preserved explicitly.
Only one installation should operate this bot and workspace during the hosted pilot.

Before upgrades, run `doi-backup.service`. Restore checks must use a separate database
with ingestion and model processing disabled. Nightly local snapshots are not a substitute
for functioning offsite backups; check Pond's restic credentials and a successful restore.

### Daily digest preview rollout (0.1.1)

Migration 0005 adds digest preferences, attempt history and stale reminders.
Back up before activation. Existing configurations omit the new digest section
and therefore keep delivery disabled, with no SMTP worker or recipients.
Authenticated staff can review current eligible work at `/digest` without any
email configuration. Do not enable delivery as part of a preview-only rollout.
See [daily digest](daily-digest.md) for later SMTP setup and explicit user opt-in.

Use the Release image workflow on the merged main commit with version `0.1.1`,
verify its source SHA, download its `doi-image` artifact and publish the archive,
`IMAGE_ID` and `SHA256SUMS` on the matching GitHub release. Pin all three
identifiers (version, archive hash, image config digest) in Pond's DOI module.
The local `make release` binary archive is not Pond's Docker deployment artifact.
