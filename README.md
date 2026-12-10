# Discord Operational Inbox

A self-hosted operational inbox for outstanding work in Discord conversations. Rust,
Axum, Askama, HTMX, SQLite/SQLx, Serenity and Tokio; one process and one database.

**Initial implementation:** a working synthetic vertical slice and opt-in Discord and
OpenAI-compatible integrations. Live integrations need authorized staging validation
before production rollout. No Discord credentials or model key are needed for the demo.

## Try it

```sh
cd ~/dev/discord-operational-inbox
make demo
# Open http://127.0.0.1:3817 and choose “Explore the demo”.
```

The demo persists to `data/demo.sqlite`. Open an item to inspect its evidence, change its
owner/status, or snooze it. Click **Process next-day follow-ups** to reconcile later messages:
a delivered rough cut resolves, a deadline changes, a conversation becomes blocked, and
a deleted source is redacted. Repeated replay does not duplicate items. Human corrections
stay protected. Demo is restricted to loopback and cannot connect to Discord or a model.

The synthetic fixtures use December 2026 dates. Relative views such as upcoming deadlines
and stale conversations depend on the actual clock. Daily/weekly summaries use audit time.

## Development

Requires Rust 1.88+ (CI/container: 1.94.1), a C compiler, and Make. SQLite is bundled.

```sh
nix develop             # optional reproducible shell; enable nix-command and flakes
make check              # format, Clippy, tests, deterministic evaluation
cargo build --locked
python3 scripts/smoke.py # isolated real HTTP smoke test
make build              # optimized binary
make release            # checks + local archive + checksums; does not publish
```

`Cargo.lock` and `flake.lock` pin dependencies. HTML, CSS, HTMX, prompt, migrations and
fixtures are embedded into the binary. Runtime settings live in TOML; changing endpoints,
models, intervals, prices, retention, channel selection or workspace names needs no rebuild
(restart after editing). The versioned extraction prompt is part of the application protocol.
HTMX 2.0.4 is vendored under its included license; browsers do not contact a CDN.

## Features

- Persistent, evidence-linked actions, questions, commitments, requests, decisions,
  blockers, deliverables and follow-ups; explicit/inferred provenance.
- Seven lifecycle states, audit history, manual assignment, protected human corrections,
  optimistic edit versions, snooze expiry and conservative automated resolution.
- Unified inbox, follow-ups, awaiting responses, deadlines, stale items, resolved items,
  audit-derived daily/weekly summaries, channel/server/person/status/date filters and FTS5.
- Session authentication, per-channel grants, tenant-scoped storage and queries, CSRF,
  escaped HTML, CSP and AEAD-encrypted service credentials.
- Durable incremental queue, bounded context, processing watermarks, retries, model/token/
  estimated-cost records, retention and server deletion.
- Authorized Serenity bot, configured guild/channel discovery, history pagination,
  reconnect catch-up, thread/reply references, edits and deletion handling.

See [architecture](docs/architecture.md), [schema](docs/schema.md),
[implementation phases](docs/plan.md), [deployment](docs/deployment.md),
[privacy and platform constraints](docs/privacy.md), [real Discord test-data seeding](docs/test-server.md),
and [verification/limitations](docs/verification.md).

## Configure a real workspace

```sh
cp config/example.toml config/local.toml
cargo run --locked -- create-user --name 'Administrator' --admin
# Store the printed high-entropy access token securely; use it to sign in.
```

The default real configuration has live services disabled and secure cookies enabled.
Serve behind HTTPS and set the exact `public_origin`. For local development only, set
`secure_cookies=false` and the loopback origin. Users cannot select a tenant in requests.
Administrators see included channels in their configured tenant; other users require grants:

```sh
cargo run --locked -- create-user --name 'Campaign manager'
cargo run --locked -- grant --user USER_ID --channel CHANNEL_ID
```

For local use, save just the bot token in
`~/.config/discord-operational-inbox/discord-token` and run `chmod 600` on that file.
The app reads it automatically; no encryption-key environment variable is needed for this
file-backed Discord credential. It remains an owner-readable plaintext secret outside the
repository and is not copied into SQLite. Set `discord.token_file` to override the path
(for example, a mounted deployment secret). An explicitly configured file takes precedence;
an invalid file fails startup rather than silently selecting another credential.

Alternatively, store credentials encrypted in SQLite via stdin, with a separately managed master key:

```sh
export INBOX_MASTER_KEY="$(openssl rand -hex 32)" # store securely and persist separately
read -rsp 'Discord bot token: ' BOT_SECRET
printf '%s' "$BOT_SECRET" | cargo run --locked -- set-secret --name discord_token
unset BOT_SECRET
```

Use the same mechanism with `llm_key`. Never commit the master key, tokens, database or
local configuration. Losing the master key requires replacing stored credentials.

Review the platform/privacy document. Set authorized server IDs, explicit included channel
and thread IDs, exclusions, historical bounds, `policy_reviewed=true`, then enable Discord.
Install the bot with View Channels and Read Message History; enable Message Content intent
in the developer portal. No Send Messages permission is needed. `discover` prints discovered
channels. Set an OpenAI-compatible endpoint/model and `llm.enabled=true` only when the
operator has selected a processor and authorized the disclosed analysis. Local loopback
HTTP requires `allow_local_http=true`. A key placeholder can be stored for local providers
that ignore authentication.

A tenant is the configured workspace. The schema and authorization support multiple tenants;
this initial service runs one configured tenant's bot/provider per process. Run separate
instances/databases for independently managed customer deployments. Do not run concurrent
processes against the same SQLite volume.

The **Needs your attention** view flags overdue items, blockers, and unanswered requests,
with a reason on every row. It respects channel grants and filters; it is not restricted
to assignments matching your login name. Closed and snoozed work stays out of this view.

Item details include **Merge duplicate** and **Split task** controls. Merges are limited
 to the same channel to preserve access boundaries; the kept item's fields are retained,
 evidence is combined, and the duplicate is dismissed with links to both histories.
Splits let you rewrite the remaining task and create a new task using a selected source.
Both results are human-protected. New split tasks have no inferred owner or deadline.
Stale forms are rejected rather than overwriting a newer correction.

Expand an audit entry in item details to see **why it changed**: field changes, exact
quotes, and links to the messages used for that specific extraction. Evidence is recorded
for new transitions; older history is explicitly labeled when links were not recorded.
Edited sources are marked, and deletion/retention removes stored evidence with the source.

**Review uncertain items** collects unknown ownership, inferred fields, low confidence
(configurable `review_confidence`, default 0.8), and changed/deleted evidence. Accepting
an item records a human review and protects its current values, including unknown fields.
You can instead open the item and correct owner, deadline, or status. Source changes
return protected items to review; resolved work appears only when explicitly flagged.

**Processing health** refreshes every 30 seconds and shows only authorized channels:
last successful REST sync check, last ingested message, incomplete backfill, queued
revisions, active processing, retries, and failed channels. Model processing being disabled
is shown explicitly. `sync_stale_seconds` controls stale-check warnings (default 300).
A successful check does not assert that the gateway is connected or that all history was
fetched in one bounded pass. Use workspace settings to retry failed analysis jobs.

## Daily email digest

Staff can opt in to a daily email of awaiting responses, deadlines and stale work,
with their own local time and timezone. It respects existing channel permissions,
skips empty emails and needs no additional AI processing. Operators configure
approved recipients and a TLS SMTP relay; delivery defaults off.

See [configuration, preview and delivery behavior](docs/daily-digest.md).
