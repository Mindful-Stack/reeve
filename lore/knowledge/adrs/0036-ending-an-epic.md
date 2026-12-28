---
id: kb/ADR-0036
title: "ADR-0036: An epic closes with a resolution of its own, apart from story delivery"
description: "We decided that an epic closes with its own resolution (completed, dropped, or merged into another open epic), not a delivery state, and only once it holds no open story unless a merge moves them, because finished and merged epics must leave the active lists without losing their history or stranding work."
tags: [adr, reeve, planning, domain, hierarchy]
status: accepted
date: 2026-12-27
decided_by: [Daniel Thyselius]
consulted: []
confidence: medium
reversibility: two-way
blast_radius: shared
sensitivity: []
scope: ["reeve:crates/reeve-planning/migrations/1017_epic_closing.sql", "reeve:crates/reeve-planning/src/domain/items.rs", "reeve:crates/reeve-protocol/src/**", "reeve:crates/reeve/src/commands/epic.rs"]
supersedes: []
superseded_by:
depends_on: [kb/ADR-0002]
related: [kb/ADR-0024, kb/ADR-0031]
implements: []
rfc:
---

# ADR-0036: An epic closes with a resolution of its own, apart from story delivery

## Status
Proposed 2026-12-27.
Accepted 2026-12-28 by Daniel Thyselius.

## Context
An epic had no end. Once its work was finished, given up, or folded into another epic, it stayed in every epic list and picker, and teams marked it by renaming it ("Merged into …"). Stories have a delivery state and, on entering done, a resolution of `completed` or `dropped` (kb/ADR-0002 R4); epics have no delivery state, and kb/ADR-0024 R2 keeps a done state off epics for urgency's sake. An epic that disappears entirely would lose its history, its links and the keys other items and documents name.

## Facts relied on
- F1 Epics carry no delivery state; only stories are delivered, with five states and two resolutions — source: kb/ADR-0002 R4, `crates/reeve-planning/src/domain/items.rs`.
- F2 Nothing in Reeve deletes an epic; keys are never reused — source: kb/ADR-0002 R5, kb/ADR-0031 F3.
- F3 Closing is stored on the epic's row as `closed_at`, `closed_by`, `resolution` and `merged_into`, kept whole by a check constraint — source: `crates/reeve-planning/migrations/1017_epic_closing.sql`.

## Considered options
- **Close with a resolution of the epic's own** (`completed`, `dropped`, `merged` naming the other epic) — says why the epic ended, keeps it readable by key, and touches no story rule.
- **Derive "finished" from the stories** (an epic whose stories are all done is closed) — nothing to record, but it cannot say dropped or merged, and an epic with no stories yet would read as finished.
- **Give epics a delivery state** — one vocabulary for both levels, but it adds a third delivery rule to kb/ADR-0002 R4 and the done state kb/ADR-0024 R2 rules out.
- **Record a merge as a `duplicates` item link** — reuses kb/ADR-0031, but R4 there forbids a link that merges or moves items, and a reopen would have to remove the link.

## Decision
We decided that an epic closes with a resolution of its own, `completed`, `dropped` or `merged` into another open epic, which is not a delivery state, because a finished, given-up or merged epic must leave the active lists while keeping its history and never strand open work.

- **R1** Closing an epic MUST record its resolution, who closed it and when; a `merged` closing MUST name another open epic, and no other resolution MAY name one.
- **R2** Closing MUST be refused, naming them, while the epic has stories that are not done, unless the close is a merge asked to move them into the epic it names.
- **R3** Creating, editing or importing a story into an epic that is already closed MUST be refused; a story already under it stays editable. The check is a plain read, so it does not cover a story placed while the close is being written.
- **R4** Closing MUST NOT change any story's delivery state or resolution, and MUST NOT add a delivery rule.
- **R5** Reopening MUST clear the whole closing, the merge target included; stories a merge moved MUST stay where they went.
- **R6** A closed epic MUST stay readable by key and findable by search; lists MAY leave it out unless asked for closed ones.
- **R7** A change to a closed epic's brief MUST be refused `epic_closed`, as a story is under R3; a reopen makes it editable again.

## Consequences
- Finished and merged epics drop out of the default lists and pickers, and the closing says why.
- The refusals `epic_has_open_stories` (naming the stories) and `epic_closed` join the wire contract as refusals of their own (exit 2).
- R3 is a plain check, not a lock. A story placed into an epic while a close or a merge is being written can stay under the closed epic, and a successful merge does not report it; `reeve story ls --epic <closed epic>` shows it, and it is moved, or the epic reopened, by hand.
- A rollback past the migration loses every closing made since the restored backup.
- The web client cannot close or reopen an epic yet; it only shows a closing.

## Assumptions and invalidation triggers
- *Assumes epics end in one of three ways.* Trigger: a fourth way to end an epic is asked for ⇒ supersede.
- *Assumes a story landing in an epic while it closes is rare and harmless.* Trigger: such a story is reported lost or missed ⇒ revisit R3.

## Later observations
<!-- append-only, accepted records only; newest last -->

## See also
- kb/ADR-0002 (delivery states and resolutions), kb/ADR-0024 (no done state for epics), kb/ADR-0031 (item links never merge items).
- GRA-570, [reeve#120](https://github.com/Mindful-Stack/reeve/pull/120).
