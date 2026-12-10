# Platform and privacy constraints

Reviewed 2026-12-02 against the live official documentation:
- https://support-dev.discord.com/hc/en-us/articles/8563934450327-Discord-Developer-Policy
- https://support-dev.discord.com/hc/en-us/articles/8562894815383-Discord-Developer-Terms-of-Service
- https://docs.discord.com/developers/events/gateway
- https://docs.discord.com/developers/topics/rate-limits

Use a bot account installed by an authorized server administrator, never a user token.
Obtain permission for the stated functionality; honor removal and channel permissions.
Collect only selected conversation content. Do not train models on Discord message content
without Discord's express permission. Do not profile people or commercialize API data.
Inference is not training, but this distinction is not blanket permission to transfer data:
operators must assess their disclosed use, processor terms, retention, user permissions,
and any required Discord review before enabling external processing.

Both ingestion and external processing default off. Enabling ingestion requires an explicit
policy-review acknowledgment and server/channel allowlist. Message Content is a privileged
intent; enable it in the developer portal and obtain approval when required. Serenity
handles gateway heartbeat/resume and REST rate limiting. Never bypass a 429 or permissions.

Publish a privacy notice, processor list, retention period, support/reporting contact,
deletion process, and incident response procedure before onboarding real users. Configure
providers not to train on submitted data and assess their storage and subprocessors. Local
models avoid external transmission only if their endpoint and hosting are actually local.
HTTPS is required for remote providers; loopback HTTP can be explicitly enabled for local
models. No Discord posting, DMs, shell execution, or provider tool calls are implemented.

Database-stored credentials are encrypted with AES-256-GCM using a separately supplied key.
For local setup, an operator may instead supply a Discord token or model API key in an owner-readable
plaintext file outside the repository; the app checks Unix permissions and reads it into
memory without copying it to SQLite. File encryption is then the responsibility of the
operator’s filesystem or secret manager.
SQLite content and backups require encrypted storage/volumes at the deployment layer.
Tokens, prompts and message content must not appear in logs. Backup deletion must be part
of an operator's retention policy. Server disconnection deletes local data; revoke the bot
installation separately. Live policy compliance and production verification remain operator
responsibilities; the acknowledgment is not a certification.

Opt-in daily digests disclose recorded work titles, channel names, owners and
deadlines to operator-approved staff mailboxes through a configured SMTP relay.
Delivery defaults off and users opt in separately. Current grants constrain
content, but email copies cannot be recalled after permission changes or deletion.
Include the relay and mailbox retention in the processor/disclosure policy.
SMTP credentials use the same encrypted database or owner-readable file choices.
See [daily digest](daily-digest.md) for timing and at-most-one-attempt semantics.
