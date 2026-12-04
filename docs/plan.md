# Implementation phases

1. Foundations: architecture, schema, constraints, configuration, migrations and domain types.
2. Demonstrable slice: synthetic ingestion, deterministic extraction, durable reconciliation,
   inbox and follow-up replay. Prove idempotence and human precedence.
3. Integration: Serenity discovery, explicit inclusion, paginated history and catch-up,
   gateway updates/deletions; configurable OpenAI-compatible structured extraction.
4. Product/security: authentication, grants, CSRF, manual lifecycle, filters/search,
   activity summaries, SSE, encryption, retention, deletion and worker observability.
5. Verification/distribution: adversarial fixtures, evaluation harness, tests, CI, Docker,
   Nix, Makefile and deployment runbook. Document unverified live integration boundaries.

Release gate: automated checks and demo smoke test pass. Before real deployments, validate
bot permissions, privileged intent eligibility, reconnect behavior, provider compatibility,
privacy notice and processor terms with an authorized staging server. No real integration
is enabled by the implementation process.

## Future: ticket exporters

Keep exports separate from ingestion and reconciliation. Begin with human-approved,
one-way exports. Persist a tenant-scoped mapping from an inbox item to the destination
ticket ID so retries and later updates do not create duplicates. Preserve source links
and uncertainty labels. Two-way synchronization requires explicit ownership and conflict
rules, particularly for human corrections and resolution. No exporter is implemented yet.
