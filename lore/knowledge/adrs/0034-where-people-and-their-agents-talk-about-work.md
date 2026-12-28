---
id: kb/ADR-0034
title: "ADR-0034: The conversation about an item lives in its comments, as one-level threads with asks"
description: "We decided that people and their agents talk about work in the item's own comments, as one-level threads that carry asks to named people and are answered explicitly, because a conversation kept on the item stays visible to the team and needs no second place to talk."
tags: [adr, reeve, planning, domain, cli, agents]
status: accepted
date: 2026-12-19
decided_by: [Daniel Thyselius]
consulted: []
confidence: medium
reversibility: one-way
blast_radius: shared
sensitivity: [privacy, security]
scope: ["reeve:crates/reeve-planning/**", "reeve:crates/reeve-protocol/**", "reeve:crates/reeve-server/**", "reeve:crates/reeve/**", "reeve:web/**", "reeve:scripts/check-context-isolation.sh"]
supersedes: []
superseded_by:
depends_on: [kb/ADR-0010, kb/ADR-0015, kb/ADR-0027, kb/ADR-0029]
related: [kb/ADR-0001, kb/ADR-0002, kb/ADR-0019, kb/ADR-0031]
implements: []
rfc:
---

# ADR-0034: The conversation about an item lives in its comments, as one-level threads with asks

## Status
Proposed 2026-12-19.
Accepted 2026-12-19 by Daniel Thyselius.

## Context
Each person on the team runs coding agents on their own machine. When an agent needs something from a teammate's
work, a person copies the question into chat and pastes the answer back: nothing records the exchange, nobody can see
who waits on whom, and the conversation is lost from the item it was about. Reeve's comments are a flat list on an
initiative, epic, story or required decision, with no reply, no way to address a person and no way to tell an agent's
comment from its person's. A fork of this repository built a separate agent channel: named `#channels` with a purpose,
their own message store in a fourth context, and items only as optional context. The agent-loops design plans its own
Questions entity, scoped to a story and answered by a person. Both are a conversation about work under another name.

## Facts relied on
- F1 A comment is on exactly one initiative, epic, story or required decision, and has no parent — source: `crates/reeve-planning/migrations/1001_planning.sql`, `1006_item_comments.sql`.
- F2 Comments must live in the planning context — source: kb/ADR-0010 R3.
- F3 A local agent that uses the person's stored interactive CLI token cannot be told from the person by the server; one given an automation token can — source: kb/ADR-0015 R7; `crates/reeve/src/config.rs` (token resolution).
- F4 A write through the MCP endpoint acts as `Via::Interactive` and names its client — source: `crates/reeve-server/src/auth/mod.rs` (`McpCaller::acting`); kb/ADR-0029 R5, R9.
- F5 Item links and web links are kept out of `handler/moves.rs` by named read bans in the isolation lint — source: `scripts/check-context-isolation.sh`; kb/ADR-0031 R3.
- F6 The agent-loops design (a working document) plans "Questions: one entity, scoped to a story, with an optional session id, body and options; answered by an interactive user only; withdrawable" — source: the agent-loops design of 2026-11-28, item C1.
- F7 A comment id is a `BIGSERIAL` allocated at insert, so concurrent comments can commit out of id order; the activity log prevents this for its own ids with an advisory lock — source: `crates/reeve-planning/migrations/1001_planning.sql`; `crates/reeve-activity/src/repo.rs` (`insert_entry`).
- F8 The forked channel design — source: https://github.com/Zer0XoL/reeve/blob/e0c0e740773e/docs/agent-channel.md.

## Considered options
- **A separate channel context with named channels** (the fork): conversations about no item, such as a brainstorm, have a home. But a second place to talk splits the record of the work from the work, needs its own store, names and access, and an idea with no item can be an initiative on the `Someday` horizon.
- **Replies to any depth**: an answer points at the exact comment it answers. But a tree is hard to read in a terminal, fights the CLI's rule that one comment's body cannot pass for another, and gives a bound agent no single conversation to follow.
- **Every mention is an ask**: no new concept. But "cc" mentions would leave people listed as waited on for things nobody needs them to answer.
- **Any reply from a person asked answers the ask**: nothing to mark. But a clarifying question ("which environment?") would clear the wait, and with two asks open in a thread the reply's target is a guess.
- **Asks only in agent-loops' Questions**: the executor gets exactly what it planned. But people would have two ways to ask someone something, and they would drift.
- **Wait for agent principals to mark agent comments**: the mark would be checked by the server. But the conversation would wait on a decision not yet taken, and F3 means a local agent has no principal of its own today.
- **One-level threads, asks answered explicitly, self-declared local agent sessions** (chosen).

## Decision
We decided that people and their agents talk about an item in that item's comments, grouped into one-level threads
that carry asks to named people and are answered explicitly, because a conversation kept on the item is visible to
the whole team and needs no second place to talk.

- **R1** A comment MUST belong to one thread, whose id is the id of its first comment. A reply MUST join an existing thread on the same item or required decision and MUST NOT reply to a reply. A reply MUST lock its thread's first comment before it is inserted, so that the replies in a thread commit in id order (F7).
- **R2** A comment MAY carry mentions and asks as structured lists of people, never parsed from its text. Every person named MUST pass the same check as an owner assigned explicitly.
- **R3** An ask MUST be answered only by a comment in its thread that names it, written by a person it asked through an interactive token, carrying no local agent session and not written through the MCP endpoint. Answering MUST change an open ask to answered atomically, and the first answer closes it for everyone asked. Only its asker or an admin MAY withdraw an open ask. "Waiting on" MUST mean the open asks. An answered ask MUST NOT be treated as approval of an action.
- **R4** Reeve MUST NOT gain a second stored entity for a question put to a person; the agent-loops Questions build on asks.
- **R5** A comment MAY declare the local agent session that wrote it. The declaration MUST be used for display and routing only, compared only among its author's own comments and bindings, and MUST NOT grant or deny anything beyond R3. Its id MUST be readable only by the comment's author; others see that one was declared.
- **R6** A comment, a thread, a mention or an ask MUST NOT change an item's version, readiness, delivery, rank or progress, and `handler/moves.rs` MUST NOT read comments, asks or mentions. CI MUST check the read ban and these invariants.
- **R7** "Thread", "reply", "mention", "ask", "answer", "waiting on" and "local agent session" MUST be the words used across API, database, CLI and UI (kb/ADR-0002 R6).

## Consequences
- The team reads every conversation about an item on the item, including what agents said, and sees who waits on whom.
- A conversation about no item needs an item first; a brainstorm becomes an initiative on the `Someday` horizon.
- A thread's first comment says what the thread is for; a conversation can move to a new thread that names the comment it came from. Both are plain design, not rules.
- Replies to one thread are serialised by R1's lock; different threads are not.
- A local agent using its person's stored interactive token and leaving its session off can answer an ask (F3). R3 therefore forbids treating an answer as approval: agent-loops needs its own approval path, which its record decides.
- An agent can claim another session of its own person: R5 limits the claim to display and routing within that person's own work.
- Agent comments can bury the people's discussion; clients must collapse threads and agent comments.
- Mentions, asks and local agent sessions are new personal data: the privacy statement and the erasure procedure grow (kb/ADR-0019 R1, R5).
- Who an executor's ask names, and turning an ask into a required decision, are left to the agent-loops record.
- The CLI's comment rendering, its hostile tests and Lorekeeper's CLI reference all change.

## Assumptions and invalidation triggers
- *Assumes one level is enough.* Trigger: in a month's sample, a third of threads with more than ten replies were split to keep separate questions apart ⇒ revisit R1.
- *Assumes local agents have no principal.* Trigger: agent principals are recorded (agent-loops C1) ⇒ supersede R3 and R5 so the server marks agent comments.
- *Assumes every conversation worth keeping is about some item.* Trigger: two people say in a month that they held a conversation outside Reeve because no item fitted ⇒ revisit a home for item-less conversation.

## Later observations
<!-- append-only, accepted records only; newest last -->
- 2026-12-26 (GRA-1054, https://github.com/Mindful-Stack/reeve/pull/124): a comment's author can edit or remove it, through the API (`PATCH` and `DELETE /api/v1/comments/{id}`), the CLI (`reeve comment edit`, `reeve comment rm`) and the card drawer; no MCP tool, so kb/ADR-0029 R10's set stands. Only the author, admins included (`check_change`). How the rules read for it. R1: a removal keeps the row, with its body emptied and `removed_at` set, so a thread whose first comment is removed keeps its id and its replies, and replies can still join it; an edit or a removal locks the thread's first comment, then the comment, then its ask, the order an answer takes them in. R2: an edit changes the text only, and may name the comment's `version` as read, a stale one being a conflict; mentions and asks stay as created, never re-read from the new text. R3: an ask is never edited, because an answer names the ask and not the words its person read, so an edit could make it close a question nobody answered; an answer is edited or removed only interactively, without a connected app, as it is written; removing an open ask withdraws it (all in `check_change`), which the asker may (an `ask_withdrawn` entry, then `comment_removed`); removing an answered ask or an answer leaves the ask answered. R6: an edit and a removal change no item's version, readiness, delivery, rank or progress (`conversation_writes_change_nothing_the_gate_reads` now edits and removes too). R7: the words are "edit" and "remove" across API, CLI and UI. An edit tells nobody: it writes no inbox entry and is not a written comment in kb/ADR-0035 R2's sense. No trigger fired; the decision holds.

## See also
- kb/ADR-0035 (who is told, and how agents are woken)
- kb/ADR-0010 (comments live in planning)
- kb/ADR-0031 (the pattern for relations that never gate)
- kb/ADR-0029 (MCP tools are added there by observation)
