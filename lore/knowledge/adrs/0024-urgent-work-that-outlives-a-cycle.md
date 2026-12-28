---
id: kb/ADR-0024
title: "ADR-0024: An urgent mark lasts until its work is done or a person clears it, and turns stale after a cycle"
description: "An urgent mark stays active until its story is done or a person clears it, and after one sprint length it turns stale and asks the person who set it to renew, clear or promise it, because a mark that expires lets unfinished urgent work fall silently back into the backlog."
tags: [adr, reeve, planning, urgency]
status: accepted
date: 2026-11-11
decided_by: [Daniel Thyselius]
consulted: []
confidence: medium
reversibility: two-way
blast_radius: shared
sensitivity: []
scope: ["reeve:crates/reeve-planning/**", "reeve:crates/reeve-protocol/**", "reeve:crates/reeve-server/**", "reeve:crates/reeve/**", "reeve:web/**"]
supersedes: [kb/ADR-0017]
superseded_by:
depends_on: [kb/ADR-0002, kb/ADR-0010, kb/ADR-0014, kb/ADR-0018]
related: [kb/ADR-0012, kb/ADR-0015, kb/ADR-0016]
implements: []
rfc:
---

# ADR-0024: An urgent mark lasts until its work is done or a person clears it, and turns stale after a cycle

## Status
Proposed 2026-11-11.
Accepted 2026-11-11 by Daniel Thyselius.

## Context
kb/ADR-0017 made urgency a mark that lasts one cycle unless renewed. In the first war room (2026-11-10) the team used
marks two ways: for "do now" fires ("We are losing customers") and for work promised to a sprint goal. When a mark
expires, the item stops showing as urgent on the board, in the backlog and in the drawer; only the war room still lists
it as expired. Work that was urgent and is not finished in time then looks like every other backlog item, and nobody is
asked about it. The opposite failure is also real: a mark that never ends turns into a standing priority that nobody
reviews, which is what kb/ADR-0017 guarded against.

"Do now" is not "done this sprint". A commitment to finish something by a date is a separate concept, a promised-by date
on the item (planned, not yet recorded); an urgent mark that is no longer "now" but still owed belongs there. Only stories
have a done state; epics and initiatives have none, and kb/ADR-0017 refused to add one for urgency.

## Facts relied on
- F1 Only stories have a delivery state and a resolution; initiatives and epics have neither — source: `crates/reeve-planning/migrations/1001_planning.sql`; kb/ADR-0002 R4.
- F2 A mark is active until its timestamp plus the configured sprint length, and a done story's mark is inert — source: `crates/reeve-planning/src/domain/urgency.rs` `expires_at`; `crates/reeve-planning/src/handler/urgent.rs`.
- F3 The war room lists active marks first and expired marks after them, and re-mark renews every listed expired mark — source: `reeve war-room ls|re-mark`; kb/ADR-0017, Later observations.
- F4 The sprint length is instance configuration — source: kb/ADR-0016 R2.

## Considered options
- **Keep the one-cycle expiry (kb/ADR-0017 R2)**: every mark is reviewed at least once a cycle, but an unfinished mark stops showing as urgent everywhere except the war room, so urgent work falls back into the backlog unless someone reads that list.
- **A mark that never ends until done or cleared, with no review**: urgent work never disappears, but marks on epics and initiatives, which are never done (F1), stay forever, and urgency turns into a second priority system nobody prunes.
- **Expiry with a reminder** (a notification when a mark expires): reviews stay timely, but the item still stops showing as urgent in the meantime, and Reeve has no notification channel to carry the reminder.
- **Active until done or cleared, stale after one cycle and asking for an answer** (chosen): nothing urgent disappears without a person deciding so, and nothing stays urgent for longer than a cycle without someone confirming it.

## Decision
We decided that an urgent mark stays active until its story is done or a person clears it, and that after one sprint
length it turns stale, still urgent, and asks the person who set it to renew it, clear it or turn it into a promise,
because a mark that expires lets unfinished urgent work fall silently back into the backlog, while a mark nobody reviews
becomes a standing priority.

- **R1** The urgent mark MUST be stored only on the marked item, as a timestamp, a person and an optional reason; no derived urgency or staleness MAY be stored.
- **R2** A mark MUST stay active until a person clears it or, on a story, until the story is done; a mark MUST NOT end by time; marking again MUST replace the mark, which restarts its age; no done state for epics or initiatives MAY be introduced for it.
- **R3** A mark MUST be stale exactly when it is older than the configured sprint length; staleness MUST be computed on read; a stale mark MUST make items urgent exactly as an active mark does.
- **R4** Every view that shows a stale mark MUST show its age and offer to renew or clear it; once items can carry a promised-by date, it MUST also offer turning the mark into one, which sets the date and clears the mark in one action.
- **R5** An item MUST be shown as urgent exactly when a mark sits on it, on an ancestor or on a descendant, except a done story; a mark on a done story MUST NOT make any item urgent; urgency MUST NOT spread to siblings, and derived urgency MUST NOT spread further.
- **R6** Marking, renewing and clearing MUST require an interactive token and MUST be logged under their own actions, never `override`.
- **R7** Marking and clearing MUST NOT take or change the item's version; delivery validation, readiness, progress, goals and sprint views MUST NOT depend on urgency or staleness; the GitHub webhook and the importer MUST NOT read or write it.

## Consequences
- The war room lists active marks, then stale marks with their age, so its review step becomes a question that waits for an answer instead of a list of marks that have already stopped counting.
- The person who set a stale mark sees the question on their own home page once that page exists; until then, the war room is the only place it is asked.
- Marks on epics and initiatives end only when a person clears them; staleness is what keeps them reviewed.
- The CLI's and web's "expired" wording becomes "stale", and re-mark becomes renew on stale marks; the TUI changes with them.
- Negative: a mark nobody answers stays urgent indefinitely, and the board can fill with stale urgency if the war room is not reviewed.
- Negative: turning a mark into a promise waits for the promised-by date; until it ships, the only answers are renew and clear.
- Negative: an unfinished urgent item is still not shown in the sprint view or the sprint review (R7), so a sprint can close with stale marks that its verdicts never mention.

## Assumptions and invalidation triggers
- *Assumes urgent work is rare.* Trigger: more than three stale marks on two consecutive planning days ⇒ revisit with a cap or an automatic end.
- *Assumes the person who set a mark answers for it.* Trigger: stale marks whose setter has left the team or not answered within a further cycle ⇒ revisit who is asked.
- *Assumes one sprint length is the right age for the question.* Trigger: most stale marks are renewed without change over two months ⇒ revisit the age.
- *Assumes a person should decide what is urgent.* Trigger: the team asks for automated escalation (an incident hook, a CI failure) ⇒ revisit R6.

## Later observations
<!-- append-only, accepted records only; newest last -->
- 2026-11-12 (kb/ADR-0025): Items can now carry a promised-by date, so R4's conversion is due; it is not built yet (GRA-632). An urgent initiative cannot be converted, because an initiative cannot be promised (kb/ADR-0025 R1). No trigger fired; the decision holds.
- 2026-11-30 (GRA-632): Built. F2 and F3 no longer hold: a mark has no expiry (`stale_since`, `stale` and `age_days` are computed on read, `domain/urgency.rs`), and the war room lists fresh, then stale, then done stories' marks; `reeve war-room renew` renews stale marks (`re-mark` stays a hidden alias). Actions: renewing logs `urgent_renewed`; turning a mark into a promise (`POST /war-room/promise`, `reeve war-room promise`) logs `promised` (only when the promise changes) and `urgent_cleared`, both with `"from": "urgent_mark"`, in one transaction. R3's "older than" is read strictly: at exactly `stale_since` a mark is not yet stale. R4 is read as: the views that show a mark's staleness (the drawer, the epic and initiative pages, the initiative card's menu, the war room, Home's "Your stale marks", the CLI's `show`, `story context` and `war-room`, the TUI drawer) show its age and offer renew, clear and, on a story or an epic, the promise (the CLI's `show` and `story context` offer them as a line naming the commands: `reeve war-room renew KEY --yes`, `reeve <level> urgent KEY --clear`, `reeve war-room promise KEY --on …`); compact surfaces (cards, story rows, the backlog list) show a plain "Urgent" without staleness and are not views of a stale mark. Replacing `expires_at` and `active` on the wire is a deliberate instance of kb/ADR-0030's "outdated clients" trigger, not a fired one: it ships with CLI 0.10.0 and the deployment guide's note. No trigger fired; the decision holds.
- 2026-12-26 (GRA-570, [reeve#120](https://github.com/Mindful-Stack/reeve/pull/120)): F1 no longer holds for epics: an epic can now be closed, with a resolution of its own (completed, dropped or merged). Closing is not a delivery state and is independent of it: a closed epic is not done, R2's "until the story is done" still applies to stories alone, and closing an epic leaves its urgent mark, and the marks on its stories, active until a person clears them. R2's ban on a done state for epics "for it" holds: the closing was added for planning, not for urgency, and urgency does not read it. No trigger fired; the decision holds.

## See also
- kb/ADR-0017 (replaced), kb/ADR-0014 (sprints and goals; promises are not goals), kb/ADR-0002.
