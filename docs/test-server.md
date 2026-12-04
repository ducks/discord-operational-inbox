# Synthetic Discord test server

The standalone `scripts/seed_discord.py` tool posts only when explicitly invoked with
`seed --guild SERVER_ID`. It is separate from the read-only inbox service and uses the
local `~/.config/discord-operational-inbox/discord-token` file (chmod 600).

The default plan contains 1,000 messages, 12 text channels and 50 public threads under a
new `doi-synthetic-test` category. Half the messages are in threads and half are ordinary
channel conversations. Named participants are fictional personas in message text; all
messages are visibly sent by the bot. Discord timestamps reflect the actual posting time;
references to earlier days are dialogue, not backdated platform timestamps.

There are 100 conversations covering unanswered requests, resolved commitments, changed
deadlines, ambiguous ownership, duplicate follow-ups, blockers, decisions, unanswered
questions, resolved requests and prompt-injection test text. Each has a labeled expected
outcome in the local plan for review. These labels are not proof of a model's quality.

```sh
python3 scripts/seed_discord.py plan
python3 scripts/seed_discord.py inspect
python3 scripts/seed_discord.py seed --guild SERVER_ID
python3 scripts/seed_discord.py verify
python3 -m unittest discover -s scripts -p 'test_*.py'
```

The plan and progress are stored under ignored `data/`. Keep both to resume a run; do not
regenerate the plan after posting. Resume using the same seed command. The script persists
each returned ID, suppresses all mentions, uses message nonces, observes rate-limit headers
and stops on uncertain write failures. If a write times out, inspect Discord before retrying:
Discord's nonce deduplication has a limited window. An untracked existing category with the
same name is never adopted or modified. The verifier reads back seeded message IDs and
reports any missing messages without printing content or credentials.

Seeding needs Manage Channels, View Channels, Send Messages, Read Message History,
Create Public Threads and Send Messages in Threads. Temporary Administrator on an isolated
test server also works; the application itself only needs read access afterward. The normal
service never invokes this script or sends messages. No invitations or DMs are sent.

To ingest the batch, configure the server ID and every desired text channel/thread ID from
the seed state in `discord.servers` and `discord.include`. Threads are explicit scopes.
Use a real configured model for extracting these natural-language conversations: the small
bundled deterministic mock recognizes only its original exact fixtures.
