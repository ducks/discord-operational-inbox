# Daily email digest

The digest is a deterministic view of persisted work, independent of the model
and ingestion workers. It never invokes a model or posts to Discord.
It includes overdue/upcoming deadlines, awaiting responses and stale work across
each recipient's current authorized channels. Resolved, dismissed and snoozed work
is excluded. Items appear once, with deadline work prioritized, then awaiting
responses, then stale work. It is a workspace digest, not an assignment-only view.

## Configuration and opt-in

1. Configure the disabled-by-default `[digest]` section in
   `config/example.toml`. Set the application's root `public_origin` to its
   HTTPS origin. Supply a sender and a TLS-capable SMTP relay.
2. Add `[[digest.recipients]]` entries using existing DOI user IDs and approved
   email destinations. Use the ID returned by `create-user`; operators can list
   IDs and names with `SELECT id,name FROM users WHERE tenant='your-tenant';`.
   This configuration does not create accounts or grant channel access.
3. For SMTP authentication, set `smtp_username` and an absolute
   `password_file` path outside the repository (owner-readable, chmod 600).
   The file accepts a single token without whitespace, like existing API keys.
   Alternatively pipe the password to
   `cargo run --locked -- --config config/local.toml set-secret --name smtp_password`.
   This encrypts it in SQLite using `INBOX_MASTER_KEY`; supply the same key to
   the service. Passwords containing interior spaces must use encrypted storage.
   Never put passwords in command arguments or committed TOML.
4. Use port 465 with `starttls=false` for implicit TLS, or port 587 with
   `starttls=true` for required STARTTLS. Both verify certificates; there is no
   plaintext fallback. An empty SMTP username means no SMTP authentication.
5. Restart after operator configuration changes. Each recipient visits
   **Daily email digest** in the sidebar (`/digest`), previews current work,
   chooses a local HH:MM time and IANA timezone, and explicitly opts in.
   Unchecking the box stops subsequent attempts. Changing the configured email
   destination requires renewed opt-in. Removing a recipient stops delivery.

Preview and preference editing work while global delivery is disabled. Demo mode
cannot enable delivery. No email verification service is provided: operators
must verify that each approved mailbox belongs to the intended staff member.

## Timing, content and delivery

- A separate Tokio worker checks every minute. Delivery is eligible from the
  selected local time through `delivery_window_minutes` afterward, clipped at
  local midnight. Restarts within this window catch up for that day; missed
  days are never backfilled.
- IANA timezones follow daylight saving. During a spring-forward gap, a skipped
  time becomes eligible after the jump if still within the window. Repeated
  fall-back hours share one local date and cannot cause a second attempt.
- Publication is based on current permissions, channel inclusion and item state
  when generated. Staff see their own settings/history only. All tenants and
  grants are enforced by the content query, including administrators' tenants.
- Default content limits: deadlines within 7 days (including overdue), stale
  age from the existing root `stale_days` setting, and at most 50 items.
  Each email links to authenticated item details for source evidence.
  Owner and due date attribution come from recorded data; inferred due dates
  are marked. HTML text is escaped; emails contain no scripts or tracking.
- Stale-only reminders repeat after 7 days by default, or when the item's
  activity changes. Deadline/awaiting-response items remain eligible daily.
  Items beyond the configured cap remain in the inbox and are explicitly noted.
- Empty emails are suppressed and recorded as `empty`. Preview neither sends
  email nor records a delivery.
- SQLite reserves a unique tenant/user/local-date attempt **before** SMTP.
  `sent` means the relay accepted the message, not that it reached the inbox.
  Timeout/failure is `uncertain`; an abandoned reservation becomes uncertain
  after five minutes. Neither is automatically retried that day. This favors
  avoiding duplicate messages over guaranteed delivery; the next day is eligible
  normally. Inspect the mail relay for delivery/bounce diagnostics.
- The settings page shows the last 14 attempts. Delivery metadata is retained
  for 90 days; email bodies are not stored. User deletion cascades preferences,
  history and stale markers. Item deletion cascades stale markers.
- Saving an opt-out or revoking access cannot recall an email already being
  handed to the relay. Email is a separate data disclosure: review approved
  recipients, relay retention and workspace consent before enabling it.

## Development

`cargo test --locked --test digest` exercises fake SMTP delivery, authorization,
opt-in, empty suppression, concurrent daily reservations, failure/restart
deduplication, stale cooldown, escaping, DST and HTTP settings protections.
No test sends email or needs SMTP credentials. `make check` runs the full suite.
An authenticated local demo can preview via `make demo` and `/digest`;
demo mode intentionally cannot send.

The implementation is in `src/digest/{config,content,delivery}.rs`, with
preferences and scheduling in `src/digest/mod.rs`. The additive migration is
`0005_daily_digest.sql`; SMTP uses lettre and local scheduling uses chrono-tz.
The web adapter uses the existing auth, origin and CSRF protections, and Askama
renders both the settings page and HTML email. Templates reuse existing CSS.
