---
id: kb/ADR-0034
title: "ADR-0034: The conversation about an item lives in its comments, as one-level threads with asks"
description: "We decided that people and their agents talk about work in the item's own comments, as one-level threads that split into linked threads and carry asks to named people, because a conversation kept on the item stays visible to the team and needs no second place to talk."
tags: [adr, reeve, planning, domain, cli, agents]
status: proposed
date: 2026-12-19
decided_by: [Daniel Thyselius]
consulted: []
confidence: medium
reversibility: one-way
blast_radius: shared
sensitivity: [privacy]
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
- F3 A person's local agent calls the CLI with that person's interactive token, so the server cannot tell the agent from the person — source: kb/ADR-0015 R7; `crates/reeve/src/config.rs`.
- F4 A write through the MCP endpoint acts as `Via::Interactive` and names its client — source: `crates/reeve-server/src/auth/mod.rs` (`McpCaller::acting`); kb/ADR-0029 R5, R9.
- F5 Relations that must never gate are kept out of `handler/moves.rs` by the isolation lint — source: `scripts/check-context-isolation.sh`; kb/ADR-0031 R3.
- F6 The agent-loops design plans a Questions entity answered by an interactive user only — source: `docs/agent/specs/2026-11-28-agent-loops-design.md` (C1).
- F7 The forked channel design — source: https://github.com/Zer0XoL/reeve/tree/feat/channel-listen (`docs/agent-channel.md`).

## Considered options
- **A separate channel context with named channels** (the fork): conversations about no item, such as a brainstorm, have a home. But a second place to talk splits the record of the work from the work, needs its own store, names and access, and an idea with no item can be an initiative on the `Someday` horizon.
- **Replies to any depth**: an answer points at the exact comment it answers. But a tree is hard to read in a terminal, fights the CLI's rule that one comment's body cannot pass for another, and gives a bound agent no single conversation to follow.
- **Every mention is an ask**: no new concept. But "cc" mentions would leave people listed as waited on for things nobody needs them to answer.
- **Any reply from a person asked answers the ask**: nothing to mark. But a clarifying question ("which environment?") would clear the wait, and with two asks open in a thread the reply's target is a guess.
- **Asks only in agent-loops' Questions**: the executor gets exactly what it planned. But people would have two ways to ask someone something, and they would drift.
- **Wait for agent principals to mark agent comments**: the mark would be checked by the server. But the conversation would wait on a decision not yet taken, and F3 means a local agent has no principal of its own today.
- **One-level threads with linked splits, asks answered explicitly, self-declared agent sessions** (chosen).

## Decision
We decided that people and their agents talk about an item in that item's comments, grouped into one-level threads
that split into linked threads and carry asks to named people, because a conversation kept on the item is visible to
the whole team and needs no second place to talk.

- **R1** A comment MUST belong to one thread, whose id is the id of its first comment. A comment made on the item starts a thread and its text states what the thread is for; a reply MUST join an existing thread on the same item and MUST NOT reply to a reply.
- **R2** A conversation MUST split by starting a new thread, on the same item or another, that names the comment it split from. The original thread MUST show where it continued.
- **R3** A comment MAY carry mentions and asks as structured lists of people, never parsed from its text. Every person named MUST be one who may be an owner.
- **R4** An ask MUST be answered only by a comment in its thread that names it as answered, written by a person it asked, carrying no agent session and not written through the MCP endpoint. The first answer closes it for everyone asked. Only its asker MAY withdraw it. "Waiting on" MUST mean the open asks.
- **R5** The agent-loops Questions MUST build on asks rather than add a second entity for asking a person something.
- **R6** A comment MAY declare the herdr agent session that wrote it. The declaration MUST be used for display and routing only, compared only among its author's own comments and bindings, and MUST NOT grant or deny anything beyond R4.
- **R7** A comment, a thread, a split, a mention or an ask MUST NOT change an item's version, readiness, delivery, rank or progress, and `handler/moves.rs` MUST NOT read comments, asks or mentions; the isolation lint and a named test MUST hold this.
- **R8** "Thread", "reply", "split", "mention", "ask", "answer", "waiting on" and "agent session" MUST be the words used across API, database, CLI and UI (kb/ADR-0002 R6).

## Consequences
- The team reads every conversation about an item on the item, including what agents said, and sees who waits on whom.
- A conversation about no item needs an item first; a brainstorm becomes an initiative on the `Someday` horizon.
- Reeve cannot tell a person's local agent from the person when it uses their CLI token and leaves its session off (F3), so such an agent can answer an ask. An answer is therefore never an approval; agent-loops needs its own approval path.
- An agent can claim another session of its own person: R6 limits the claim to display and routing within that person's own work.
- Agent comments can bury the people's discussion; clients must collapse threads and agent comments.
- Mentions, asks and agent sessions are new personal data: the privacy statement and the erasure procedure grow (kb/ADR-0019 R1, R5).
- The agent-loops design builds its Questions on asks; who an executor's ask names, and turning an ask into a required decision, are left to its own record.
- The CLI's comment rendering, its hostile tests and Lorekeeper's CLI reference all change.

## Assumptions and invalidation triggers
- *Assumes one level is enough.* Trigger: threads routinely split three or more times to keep separate questions apart ⇒ revisit R1.
- *Assumes local agents have no principal.* Trigger: agent principals are recorded (agent-loops C1) ⇒ supersede R4 and R6 so the server marks agent comments.
- *Assumes every conversation worth keeping is about some item.* Trigger: teams keep holding conversations outside Reeve because no item fits ⇒ revisit a home for item-less conversation.
- *Assumes asks are not used as approvals.* Trigger: a process starts treating an answered ask as consent to act ⇒ supersede R4 with an answer path an agent cannot reach.

## Later observations
<!-- append-only, accepted records only; newest last -->

## See also
- kb/ADR-0035 (who is told, and how agents are woken)
- kb/ADR-0010 (comments live in planning)
- kb/ADR-0031 (the pattern for relations that never gate)
- kb/ADR-0029 (MCP tools are added there by observation)
