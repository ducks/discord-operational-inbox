# Verification and release boundaries

`make check` runs Rust formatting, Clippy, tests and deterministic evaluation. The fixture
suite covers unanswered requests, completed commitments, deadline changes, ambiguity,
duplicates, multi-day changes, cross-thread references, deletion, injection, decisions and
follow-ups. The mock only recognizes exact fixture content; it is not a heuristic AI model.

The evaluation checks lifecycle/ownership/deadline accuracy and item counts against labeled
expectations, and fails on missing or duplicate items. Supported automatic dates are ISO or English month/day/year dates, and explicitly labeled
today/tomorrow inferences; unsupported expressions require human review.

A perfect mock score establishes
pipeline behavior, not real-model precision. Before choosing a provider, replay held-out
synthetic conversations with that provider and inspect false positives, missing work,
unsupported claims, duplicate rate and erroneous resolutions. Do not use private Discord
content as a training dataset. Evidence/schema validation cannot prove a model's semantic
interpretation correct; keep human review in the operational workflow.

The HTTP smoke script starts an isolated server and checks login, inbox rendering, follow-up
reconciliation, redaction, search and local HTMX serving. Integration tests also cover
cross-tenant denial, channel grants, CSRF/origin checks, escaped HTML, human correction
locking, optimistic versions, retry bounds, stale-source rejection, deletion cascades and
credential authentication.

## Known boundaries requiring staging or later work

- Live Discord installation, gateway reconnect and provider responses are not exercised by
  offline tests. Use an authorized staging guild before production.
- REST cannot replay historical message deletion events. Edits/deletions during downtime
  outside fetched history can be missed. Gateway failures are logged; periodic history
  catch-up repairs new messages, not all historical mutations.
- Threads are included explicitly. Active and explicitly named archived/private threads are
  discovered; there is no automatic ingestion of every archived thread.
- Discord permissions are checked during discovery and channel changes; membership/role
  changes may take until the next discovery pass. Web grants require local admin upkeep.
- Reconciliation is channel-scoped. Cross-thread references are retained, but automatic
  merging across channels is intentionally unavailable because scopes may differ.
- The bounded current-item context is capped at 100 items per channel. Large-volume semantic
  retrieval and splitting large active-item sets are future scalability work.
- One configured workspace/bot/provider and one process per deployment. No onboarding UI,
  OAuth/SSO, billing, or multi-process workers. Opt-in SMTP digests use mocked
  delivery tests; production relay acceptance and mailbox delivery require operator verification.
- Prompt-injection defenses restrict capabilities and validate evidence. They cannot guarantee
  a model never misclassifies text. Model outputs cannot invoke APIs, send messages, or run code.
- Daily/weekly summaries are deterministic audit-based item lists, not narrative model reports.
- Provider token usage/cost is recorded for successful reconciled runs. Failed model calls can
  still incur charges; provider billing remains the authoritative source.

These are release boundaries, not claims of completed production certification.

## Local verification result (2026-12-03)

- 20 Rust integration tests and two Python seeder tests pass; rustfmt and Clippy with warnings denied pass.
- Deterministic evaluation: 10/10 lifecycle expectations, 10 unique items, zero duplicates.
- Real HTTP smoke test passes authentication, inbox, reconciliation, redaction, search and assets.
- Chromium desktop login, inbox and HTMX follow-up replay verified with no horizontal overflow.
  The browser did not honor the requested mobile viewport; mobile CSS remains to be tested on-device.
- Nix flake evaluation (`flake check --no-build`) passes on x86_64-linux.
- Docker build and live Discord/provider integration were not exercised.

## First authorized live run (2026-12-03)

Ingested the 1,000 seeded messages plus Discord's 50 thread-start messages from 12 text
channels and 50 threads. Particle-1 through OpenRouter processed all 62 scopes; the queue
drained with 108 persistent items (60 open, 9 in progress, 9 blocked, 30 resolved).
These are model classifications, not a claim of perfect extraction quality. The first
review also found inconsistent use of awaiting-response versus open, and some campaigns
produced multiple items; semantic tuning remains before a customer-quality claim.

Live testing exposed snowflake citation transcription errors, reasoning-budget truncation,
and future messages leaking into prior context. Short mapped citation IDs, configurable
reasoning effort, and chronological context limits now have regression coverage. Evidence
validation still rejects unsupported proposals; failed batches were retried until valid.
Successful runs recorded approximately $0.099 at configured rates, excluding failed calls
and diagnostic probes. OpenRouter billing is authoritative.
