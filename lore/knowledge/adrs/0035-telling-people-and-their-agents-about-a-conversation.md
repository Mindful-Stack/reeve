---
id: kb/ADR-0035
title: "ADR-0035: A notification context tells people and their bound agents about conversations, written with the comment"
description: "We decided that a new notification context owns follows, the inbox and agent bindings, and writes each recipient's inbox entry in the comment's own transaction through a planning port, because delivery changes for other reasons than the conversation and R5 forbids an asynchronous projection."
tags: [adr, reeve, architecture, domain, cli, agents]
status: proposed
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
related: [kb/ADR-0005, kb/ADR-0007, kb/ADR-0016, kb/ADR-0019, kb/ADR-0029, kb/ADR-0033]
implements: []
rfc:
---

# ADR-0035: A notification context tells people and their bound agents about conversations, written with the comment

## Status
Proposed 2026-12-19.

## Context
kb/ADR-0034 puts the conversation about an item in its comments, with asks and mentions. Nobody can yet follow an item
or be told that a conversation needs them, and Reeve has no notification channel (kb/ADR-0024 turned an option down
partly for that reason). Agents on a person's machine run in herdr, which is local to that machine; the server has no
way to reach them and must not gain one. Following, reading and waking are about who is told, not about the work:
they will change for new delivery paths and wake rules that should never touch planning. The event stream is one
stream for every member, read by polling the activity log. A move makes the mover the owner of an unowned story.

## Facts relied on
- F1 There are three contexts, and adding one is recorded as an observation on kb/ADR-0010 — source: kb/ADR-0010 R1.
- F2 The activity log is written through a planning port inside the mutation's transaction; asynchronous projections are forbidden — source: kb/ADR-0010 R5; `crates/reeve-planning/src/ports/mod.rs` (`ActivitySink`).
- F3 The event stream polls committed activity and sends it to every member — source: `crates/reeve-server/src/routes/events.rs`.
- F4 Executors and local tools reach the planner through its public HTTP API only — source: kb/ADR-0001 R2.
- F5 The reference deployment is one server and PostgreSQL, with no second store — source: kb/ADR-0016 R3; kb/ADR-0007 R1.
- F6 A move sets the mover as owner of an unowned story — source: `crates/reeve-planning/src/domain/items.rs` (`Story::move_to`); kb/ADR-0027 R6.
- F7 Every MCP write is audited with its client — source: kb/ADR-0029 R9.
- F8 herdr exposes `agent.prompt`, `events.subscribe` and `notification.show` on a local socket — source: https://github.com/Zer0XoL/reeve/blob/feat/channel-listen/crates/reeve/src/herdr.rs.

## Considered options
- **Follows and the inbox in planning**: no new context. But planning would learn who reads what, and every new delivery rule would change the context that owns the work.
- **An inbox computed on read** from follows and a last-read marker per item: no extra rows. But read state is per item rather than per comment, and every unread count joins follows, comments and asks.
- **A queue row per bound session per comment, with receipts**: a server record of every delivery. But it duplicates the thread, which is already ordered, adds a table, routes and retention, and needs a claim protocol once two local consumers read it.
- **Email or a chat webhook as well as the inbox**: nothing is missed outside Reeve. But it adds an outbound dependency, preferences and more personal data, before anyone has missed anything.
- **Bindings kept only in the local bridge**: nothing new on the server. But nobody can see whose agents are in a conversation.
- **The bridge in a repository of its own**: herdr code stays out of the CLI. But every agent user installs and updates a second binary.
- **A notification context fed in the comment's transaction, an inbox inside Reeve, bindings with a delivery cursor on the server, the bridge in the CLI** (chosen).

## Decision
We decided that a new notification context owns follows, the inbox and agent bindings, and writes each recipient's
inbox entry in the comment's own transaction through a port planning defines, because who is told changes for other
reasons than the conversation and kb/ADR-0010 R5 forbids building it later from the log.

- **R1** Follows, inbox entries and bindings MUST be owned by the notification context, one crate, naming items by key and comments by id with no foreign key into planning.
- **R2** Planning MUST tell the notification context of a created item, a set owner (a move that sets one included) and a written comment, with whether the item is open, through a port it defines, called in the mutation's transaction before the activity entry. The facts MUST describe what happened; planning MUST NOT compute a recipient, a reason or a wake, and MUST NOT read the notification context. Imports MUST NOT call the port.
- **R3** Each recipient's inbox entry MUST be written in that transaction; no projection, queue or second store MAY build it.
- **R4** A person MUST be followed onto an item they create, own, comment on, or are asked or mentioned on, and MUST stay off an item they unfollowed. A comment carrying an agent session MUST create inbox entries only for the people it asks or mentions. A required decision's comments count as the item's it sits on; following an epic or initiative MUST NOT cover the items under it.
- **R5** Notifications MUST be delivered inside Reeve only. Every read and write of follows, inbox entries and bindings MUST be limited to the caller in the query itself. None of them MAY be an activity entry or travel on the shared event stream, so no MCP tool MAY change them while kb/ADR-0029 R9 audits writes through activity.
- **R6** A person MUST bind only their own agent sessions, each to one thread, with a purpose. The person and the purpose MUST be visible to everyone who can read the item; the session id only to its owner. A session that starts a thread or asks in one MUST be bound to it. A binding MUST NOT be delivered to while its item is not open.
- **R7** A binding MUST record how far its thread was delivered. A comment after that point MUST wake the session only when the binding is `auto`, or the comment asks the binding's person, or it answers an ask the session made.
- **R8** Delivery to a local agent MUST be done by `reeve bridge` in the CLI, through the public API only, as the single consumer of a binding; the server MUST NOT hold any way to reach a person's machine. Comment text MUST reach the agent through one serializer that escapes every field and frames it as data; the receiving agent's own permission settings are the boundary on what it then does.

## Consequences
- Planning stays about the work; new delivery paths and wake rules change one crate.
- Every comment writes a few more rows, and a planning mutation, `move_story` included, now calls two ports in its transaction.
- People are told only while they look at Reeve; the herdr notification helps only agent users.
- No server record says why a delivery failed; the bridge tells the person locally.
- An agent that acts on a comment can act on planted text; the framing marks it as data, but only the agent's own permission prompts stop it.
- Follows, read state and bindings are personal data: the privacy statement and erasure procedure grow (kb/ADR-0019 R1, R5).
- Only reads join the MCP tool set by observation on kb/ADR-0029 R10; following and reading state stay CLI and web only.
- A fourth context is recorded by observation on kb/ADR-0010 R1, with its own migration range.

## Assumptions and invalidation triggers
- *Assumes people look at Reeve often enough.* Trigger: asks routinely wait more than a working day because the person never saw them ⇒ add email or a webhook by a new record.
- *Assumes one server instance.* Trigger: a second instance needs to tell clients of inbox changes ⇒ revisit R5.
- *Assumes herdr is the agent host worth supporting.* Trigger: a second agent host is asked for by the team ⇒ revisit R8's single bridge.
- *Assumes the per-comment fan-out is cheap.* Trigger: a comment's transaction is measurably slowed by fan-out ⇒ revisit R3.
- *Assumes passive listening between wakes is not needed yet.* Trigger: people ask for what their agent missed at its next turn ⇒ add a hook as a second consumer, with a claim, by observation.

## Later observations
<!-- append-only, accepted records only; newest last -->

## See also
- kb/ADR-0034 (the conversation itself)
- kb/ADR-0010 (contexts, ports and R5)
- kb/ADR-0001 (the public-API boundary)
- kb/ADR-0019 (privacy duties)
