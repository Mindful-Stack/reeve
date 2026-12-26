---
id: kb/ADR-0035
title: "ADR-0035: A notification context tells people and their bound agents about conversations, written with the comment"
description: "We decided that a new notification context owns follows, the inbox and agent bindings, and writes each recipient's inbox entry in the comment's own transaction through a planning port, because delivery changes for other reasons than the conversation and R5 forbids an asynchronous projection."
tags: [adr, reeve, architecture, domain, cli, agents]
status: accepted
date: 2026-12-19
decided_by: [Daniel Thyselius]
consulted: []
confidence: medium
reversibility: one-way
blast_radius: shared
sensitivity: [privacy, security]
scope: ["reeve:crates/reeve-notification/**", "reeve:crates/reeve-planning/src/ports/**", "reeve:crates/reeve-planning/src/handler/**", "reeve:crates/reeve-protocol/**", "reeve:crates/reeve-server/**", "reeve:crates/reeve/**", "reeve:web/**", "reeve:scripts/check-context-isolation.sh"]
supersedes: []
superseded_by:
depends_on: [kb/ADR-0034, kb/ADR-0010, kb/ADR-0001]
related: [kb/ADR-0005, kb/ADR-0007, kb/ADR-0015, kb/ADR-0016, kb/ADR-0019, kb/ADR-0024, kb/ADR-0029, kb/ADR-0033]
implements: []
rfc:
---

# ADR-0035: A notification context tells people and their bound agents about conversations, written with the comment

## Status
Proposed 2026-12-19.
Accepted 2026-12-19 by Daniel Thyselius.

## Context
kb/ADR-0034 puts the conversation about an item in its comments, with asks and mentions. Nobody can yet follow an item
or be told that a conversation needs them, and Reeve has no notification channel (kb/ADR-0024 turned an option down
partly for that reason). Agents on a person's machine run locally; the server has no way to reach them and must not
gain one. Following, reading and waking are about who is told, not about the work: they will change for new delivery
paths and wake rules that should never touch planning. The event stream is one stream for every member, read by
polling the activity log. A move into an active state makes the mover the owner of an unowned story.

## Facts relied on
- F1 There are three contexts, and adding one is recorded as an observation on kb/ADR-0010 — source: kb/ADR-0010 R1.
- F2 The activity log is written through a planning port inside the mutation's transaction; asynchronous projections are forbidden — source: kb/ADR-0010 R5; `crates/reeve-planning/src/ports/mod.rs` (`ActivitySink`).
- F3 The event stream polls committed activity and sends it to every member — source: `crates/reeve-server/src/routes/events.rs`.
- F4 Executors and local tools reach the planner through its public HTTP API only — source: kb/ADR-0001 R2.
- F5 The reference deployment is one server and PostgreSQL, with no second store — source: kb/ADR-0016 R3; kb/ADR-0007 R1.
- F6 A move into an active state sets the mover as owner of an unowned story, and a move can write more than one activity entry — source: `crates/reeve-planning/src/domain/items.rs` (`Story::move_to`); `crates/reeve-planning/src/handler/moves.rs`; kb/ADR-0027 R6.
- F7 Every MCP write is audited with its client through activity — source: kb/ADR-0029 R9.
- F8 A required decision has a numeric id and its own open or closed state, and sits on an initiative, epic or story — source: `crates/reeve-planning/migrations/1001_planning.sql` (`required_decisions`).
- F9 herdr exposes `agent.prompt`, `events.subscribe` and `notification.show` on a local socket — source: https://github.com/Zer0XoL/reeve/blob/e0c0e740773e/crates/reeve/src/herdr.rs.

## Considered options
- **Follows and the inbox in planning**: no new context. But planning would learn who reads what, and every new delivery rule would change the context that owns the work.
- **An inbox computed on read** from follows and a last-read marker per item: no extra rows. But read state is per item rather than per comment, and every unread count joins follows, comments and asks.
- **A queue row per bound session per comment, with receipts**: a server record of every delivery, immune to commit order. But it duplicates the thread, which is already ordered once replies are serialised (kb/ADR-0034 R1), adds a table, routes and retention, and needs a claim protocol once two local consumers read it.
- **Email or a chat webhook as well as the inbox**: nothing is missed outside Reeve. But it adds an outbound dependency, preferences and more personal data, before anyone has missed anything.
- **Bindings kept only on the person's machine**: nothing new on the server. But nobody can see whose agents are in a conversation.
- **A notification context fed in the comment's transaction, an inbox inside Reeve, bindings with a delivery cursor on the server, delivery by a local process** (chosen).

## Decision
We decided that a new notification context owns follows, the inbox and agent bindings, and writes each recipient's
inbox entry in the comment's own transaction through a port planning defines, because who is told changes for other
reasons than the conversation and kb/ADR-0010 R5 forbids building it later from the log.

- **R1** Follows, inbox entries and bindings MUST be owned by the notification context, one crate, naming items by key, required decisions by id and comments by id, with no foreign key into planning.
- **R2** Planning MUST tell the notification context of a created item, a set owner (a move that sets one included) and a written comment, through a port it defines, called after the change is stored and before the mutation's first activity entry, in the same transaction, and only for a change that happened. The facts MUST describe what happened; planning MUST NOT compute a recipient, a reason or a wake, and MUST NOT read the notification context. Imports MUST NOT call the port.
- **R3** Each recipient's inbox entry MUST be written in that transaction; no projection, queue or second store MAY build it.
- **R4** A person MUST become a follower of an item when they create it, become its owner, comment on it, or are asked or mentioned on it, unless they unfollowed it. A comment on a required decision counts as one on the item it sits on; following an epic or initiative MUST NOT cover the items under it. An ask or a mention MUST give its person an inbox entry whether or not they follow. A comment carrying a local agent session MUST give inbox entries only to the people it asks or mentions.
- **R5** The server MUST NOT send a notification through any channel but its own API. Every route that reads or changes a person's follows or inbox entries, or a binding's local agent session, mode or cursor, MUST limit its query to the caller, admins included. None of these MAY be an activity entry or travel on the shared event stream. No MCP tool MAY change them directly; the rows a comment causes are covered by that comment's own activity entry.
- **R6** A binding's person MUST be the caller. A binding joins one local agent session to one thread, with a purpose; a session MAY have several. The person and the purpose MUST be visible to everyone who can read the thread; the session, mode and cursor only to the person. A session that starts a thread or asks in one MUST be bound to it. A binding MUST NOT be delivered to while the thread's item or required decision is not open.
- **R7** A binding MUST record the last comment of its thread delivered to its session. Whether comments wake the session MUST be decided by the notification context, from facts the server reads from planning, over every comment after that point and not over one page. In mode `listen` a comment MUST wake the session only when it asks the binding's person or answers an ask the session made; in mode `auto` every comment wakes it.
- **R8** Delivery to a local agent MUST be done through the public API by a process on the person's own machine, which delivers only to sessions running there; the server MUST NOT hold any way to reach a person's machine. Comment text MUST reach the agent through one serializer that escapes every field and frames it as data.

## Consequences
- Planning stays about the work; new delivery paths and wake rules change one crate.
- Every comment writes a few more rows, and a planning mutation, `move_story` included, now calls two ports in its transaction.
- People are told only while they look at Reeve; the local process can add a desktop or herdr notification on the person's own machine.
- Delivery is at least once: a crash between handing a prompt to the agent and advancing the cursor repeats it. No server record says why a delivery failed; the local process tells the person.
- An agent that acts on a comment can act on planted text. The framing marks it as data; the agent's own permission settings are what stop it.
- Follows, read state and bindings are personal data: the privacy statement and erasure procedure grow (kb/ADR-0019 R1, R5).
- Follows, inbox and bindings are the first tables that change without their own activity entry; the architecture standard says so when the context lands.
- Only a read of the caller's own inbox joins the MCP tool set, by observation on kb/ADR-0029 R10.
- A fourth context is recorded by observation on kb/ADR-0010 R1, with its own migration range.

## Assumptions and invalidation triggers
- *Assumes people look at Reeve often enough.* Trigger: over a month, the median open ask waits more than one working day before its first read by the person asked ⇒ add email or a webhook by a new record.
- *Assumes the per-comment fan-out is cheap.* Trigger: the fan-out's p95 on the comment path exceeds 50 ms ⇒ revisit R3.
- *Assumes delivery by one local process is enough.* Trigger: a second consumer, such as a prompt hook, is wanted ⇒ give the cursor a claim by observation before it ships.
- *Assumes agents have no principal of their own.* Trigger: agent principals are recorded (agent-loops C1) ⇒ revisit R4's and R6's use of the local agent session.

## Later observations
<!-- append-only, accepted records only; newest last -->
- 2026-12-26 (GRA-1368, https://github.com/Mindful-Stack/reeve/pull/116): F3 no longer holds as written. The event stream still polls committed activity, but account entries (entity type `user`: sign-ins, tokens, connections, access and admin grants, disabling and enabling) reach only admins and the account the entry is about (kb/ADR-0019 R6); every other entry still reaches every member. The decision does not rest on account entries reaching everyone, and R5 already keeps follows, inbox entries and bindings off the stream. No trigger fired; the decision holds.

## See also
- kb/ADR-0034 (the conversation itself)
- kb/ADR-0010 (contexts, ports and R5)
- kb/ADR-0001 (the public-API boundary)
- kb/ADR-0019 (privacy duties)
