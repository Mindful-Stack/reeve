//! Short text renderers for text mode. `--json` prints the server's values, not these, except where an envelope field
//! is a sentence the CLI writes from them (a refusal's reasons in `reason`'s words, which escape stored titles): the
//! knowledge base lists those fields (`lore/knowledge/general/architecture.md`).
use crate::glyphs::{Level, mark};
use crate::promise;
use crate::relations::{BlockerLine, relations, web_links};
use crate::terminal::{block, line};
use crate::urgency::{own_mark_text, stale_hint, urgent_lines, urgent_marker};
use reeve_protocol::*;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

pub fn state_word(s: DeliveryState) -> &'static str {
    match s {
        DeliveryState::Todo => "todo",
        DeliveryState::InProgress => "in-progress",
        DeliveryState::InReview => "in-review",
        DeliveryState::Testing => "testing",
        DeliveryState::Done => "done",
    }
}

pub fn reason(r: &Reason) -> String {
    match r {
        Reason::Untriaged => "untriaged: no epic yet; triage places it".into(),
        Reason::NoCriteria => "no acceptance criteria".into(),
        Reason::AncestorDiscoveryIncomplete { item } => format!("discovery incomplete on {item}"),
        Reason::DecisionNoRecord { decision_id, title } => {
            format!(
                "decision #{decision_id} \"{}\" has no record linked",
                line(title)
            )
        }
        Reason::DecisionUnchecked { decision_id, title } => {
            format!(
                "decision #{decision_id} \"{}\" has not been checked",
                line(title)
            )
        }
        Reason::DecisionProposedPrOpen { decision_id, title } => {
            format!(
                "decision #{decision_id} \"{}\" is proposed; its PR is linked",
                line(title)
            )
        }
        Reason::DecisionRecordNotFound { decision_id, title } => {
            format!(
                "decision #{decision_id} \"{}\": record not found on the default branch",
                line(title)
            )
        }
        Reason::DecisionRepoNotConfigured { decision_id, title } => {
            format!(
                "decision #{decision_id} \"{}\": record in an unchecked repository",
                line(title)
            )
        }
        Reason::DecisionNotAccepted {
            decision_id,
            title,
            status,
            superseded_by,
        } => match superseded_by {
            Some(s) => {
                format!(
                    "decision #{decision_id} \"{}\": superseded by {}, re-point",
                    line(title),
                    line(s)
                )
            }
            None => format!(
                "decision #{decision_id} \"{}\" is {}",
                line(title),
                line(status)
            ),
        },
        Reason::BlockedBy {
            story,
            delivery,
            owner,
        } => blocked_by_sentence(&mark(Level::Story, story), *delivery, owner.as_deref()),
        Reason::ResolutionRequired => "a resolution is required to move to done".into(),
        Reason::CompletedNeedsActiveOrigin => {
            "completed needs the story to have been in active work".into()
        }
        Reason::OverrideNeedsReason => "an override needs a reason".into(),
        Reason::AutomationCannotOverride => "automation tokens cannot override".into(),
        Reason::SprintActive => "a sprint is already active; close it first".into(),
        Reason::VerdictMissing { goals } => format!(
            "every goal needs a verdict: {}",
            goals
                .iter()
                .map(|g| g.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Reason::SprintNotActive => "the sprint is not active".into(),
        Reason::SprintNotDraft => "only a draft sprint's goals can be removed".into(),
        Reason::SprintClosed => "the sprint is closed".into(),
        Reason::InteractiveOnly => "only an interactive user may do this".into(),
        Reason::EpicHasOpenStories { stories } => format!(
            "the epic has open stories: {}; finish or drop them, or merge with --into <EPIC> --move-stories",
            stories
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Reason::EpicClosed { epic } => format!("epic {epic} is closed; reopen it first"),
    }
}

pub fn reasons(rs: &[Reason]) -> String {
    rs.iter()
        .map(|r| format!("  - {}", reason(r)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Inserts `lines`, indented by two spaces like the detail lines, right after the first line of `text`, keeping the
/// rest; appends them when `text` is one line.
pub fn with_urgency(text: String, lines: Vec<String>) -> String {
    if lines.is_empty() {
        return text;
    }
    let block = lines
        .iter()
        .map(|l| format!("  {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    match text.split_once('\n') {
        Some((first, rest)) => format!("{first}\n{block}\n{rest}"),
        None => format!("{text}\n{block}"),
    }
}

/// " · <chip>" for a story's promise, or nothing.
fn story_chip(s: &StoryDto) -> String {
    s.promise
        .as_ref()
        .map(|p| format!(" · {}", promise::chip_text(p, true)))
        .unwrap_or_default()
}

/// " · <chip>" for an epic's own promise, or nothing.
fn epic_chip(e: &EpicDto) -> String {
    e.promise
        .as_ref()
        .map(|p| format!(" · {}", promise::epic_chip_text(p)))
        .unwrap_or_default()
}

/// `text`, then `block` on the lines after it when there is one.
fn with_block(text: String, block: Option<String>) -> String {
    match block {
        Some(block) => format!("{text}\n{block}"),
        None => text,
    }
}

/// `story` for `story show`: with the urgent lines, then the promise line, after the first line, and the
/// relations block and the web links block last. A blocker is printed by its key and nothing else: a `StoryDto` holds no more of it, and
/// whether it holds the story back is the readiness reasons' to say, not this block's.
pub fn story_show(s: &StoryDto) -> String {
    story_with_relations(s, &[])
}

/// `story_show` for `story context`, which has the blocker stories: a blocker found in `blockers` is printed with
/// its title, state and owner.
pub fn story_with_relations(s: &StoryDto, blockers: &[StoryDto]) -> String {
    let mut lines = urgent_lines(s.urgent_mark.as_ref(), &s.urgent_sources, &s.key);
    lines.extend(stale_hint(ItemType::Story, s.urgent_mark.as_ref(), &s.key));
    lines.extend(s.promise.as_ref().map(promise::line_text));
    let blocked_by: Vec<BlockerLine<'_>> = s
        .blocked_by_titled
        .iter()
        .map(|b| BlockerLine {
            key: &b.key,
            title: &b.title,
            detail: blockers.iter().find(|x| x.key == b.key),
        })
        .collect();
    with_block(
        with_block(
            with_urgency(story(s), lines),
            relations(&blocked_by, s.links.as_deref().unwrap_or(&[])),
        ),
        web_links(s.web_links.as_deref().unwrap_or(&[])),
    )
}

/// A recipient as the answer names it: ` · to <recipient>`, or nothing.
fn to_text(to: Option<&str>) -> String {
    to.filter(|t| !t.is_empty())
        .map(|t| format!(" · to {}", line(t)))
        .unwrap_or_default()
}

/// The answer to promising a story, confirming what was written. One promise: `<key> · <chip>[ · to <recipient>]`,
/// the recipient being the story's own. When its epic's earlier date counts, the chip names the epic and the drawer
/// line follows, indented, giving both promises with the story's own recipient (no `to` on the first line, which
/// would read as the epic's).
pub fn story_promise_answer(s: &StoryDto) -> String {
    let key = mark(Level::of_kind(s.kind), &s.key);
    match &s.promise {
        Some(p) if p.holder == PromiseHolder::Epic => with_urgency(
            format!("{key} · {}", promise::chip_text(p, true)),
            vec![promise::line_text(p)],
        ),
        Some(p) => format!(
            "{key} · {}{}",
            promise::chip_text(p, true),
            to_text(p.own.as_ref().and_then(|f| f.to.as_deref()))
        ),
        None => format!("{key} · no promise"),
    }
}

/// The answer to `story promise --clear`, from the DELETE's answer alone: `<key> · promise cleared`, or `<key> · no
/// promise to clear` when the story had no promise of its own; when its epic's promise still applies, `<key> · own
/// promise cleared; still promised by <day> via <epic>` or `<key> · no own promise to clear; promised by <day> via
/// <epic>` (the epic's promise is not the story's to clear).
pub fn story_promise_cleared(c: &StoryPromiseCleared) -> String {
    let key = mark(Level::of_kind(c.story.kind), &c.story.key);
    let epic = c.story.promise.as_ref().and_then(|p| p.epic.as_ref());
    match (c.cleared, epic) {
        (true, None) => format!("{key} · promise cleared"),
        (false, None) => format!("{key} · no promise to clear"),
        (true, Some(e)) => format!(
            "{key} · own promise cleared; still promised by {} via {}",
            promise::day_label(e.fact.on),
            e.key
        ),
        (false, Some(e)) => format!(
            "{key} · no own promise to clear; promised by {} via {}",
            promise::day_label(e.fact.on),
            e.key
        ),
    }
}

/// The answer to `epic promise --clear`, from the DELETE's answer: `<key> · promise cleared`, or `<key> · no promise to
/// clear` when it had none.
pub fn epic_promise_cleared(c: &EpicPromiseCleared) -> String {
    let key = mark(Level::Epic, &c.epic.key);
    if c.cleared {
        format!("{key} · promise cleared")
    } else {
        format!("{key} · no promise to clear")
    }
}

/// The answer to promising an epic: `<key> · <chip>[ · to <recipient>]`.
pub fn epic_promise_answer(e: &EpicDto) -> String {
    let key = mark(Level::Epic, &e.key);
    match &e.promise {
        Some(p) => {
            format!(
                "{key} · {}{}",
                promise::epic_chip_text(p),
                to_text(p.fact.to.as_deref())
            )
        }
        None => format!("{key} · no promise"),
    }
}

/// `initiative` for `initiative show`: with the urgent lines after the first line, and the relations block
/// and the web links block last.
pub fn initiative_show(i: &InitiativeDto) -> String {
    with_block(
        with_block(
            with_urgency(
                initiative(i),
                urgent_lines(i.urgent_mark.as_ref(), &i.urgent_sources, &i.key)
                    .into_iter()
                    .chain(stale_hint(
                        ItemType::Initiative,
                        i.urgent_mark.as_ref(),
                        &i.key,
                    ))
                    .collect(),
            ),
            relations(&[], i.links.as_deref().unwrap_or(&[])),
        ),
        web_links(i.web_links.as_deref().unwrap_or(&[])),
    )
}

/// `epic` for `epic show`: with when and by whom it was closed, the urgent lines, then the promise line, after the
/// first line, and the relations block and the web links block last.
pub fn epic_show(e: &EpicDto) -> String {
    let mut lines: Vec<String> = e
        .closed
        .iter()
        .map(|c| format!("closed {} by {}", c.at.format("%Y-%m-%d"), line(&c.by)))
        .collect();
    lines.extend(urgent_lines(
        e.urgent_mark.as_ref(),
        &e.urgent_sources,
        &e.key,
    ));
    lines.extend(stale_hint(ItemType::Epic, e.urgent_mark.as_ref(), &e.key));
    lines.extend(e.promise.as_ref().map(promise::epic_line_text));
    with_block(
        with_block(
            with_urgency(epic(e), lines),
            relations(&[], e.links.as_deref().unwrap_or(&[])),
        ),
        web_links(e.web_links.as_deref().unwrap_or(&[])),
    )
}

/// The answer to closing an epic (GRA-570): its line, then the stories the close moved into the epic it was merged
/// into, when it moved any.
pub fn epic_close_answer(c: &EpicCloseAnswer) -> String {
    let into = c.epic.closed.as_ref().and_then(|x| x.merged_into.as_ref());
    match into {
        Some(into) if !c.moved.is_empty() => format!(
            "{}\n  moved into {}: {}",
            epic(&c.epic),
            mark(Level::Epic, into),
            c.moved
                .iter()
                .map(|k| mark(Level::Story, k))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => epic(&c.epic),
    }
}

/// The answer to marking an item urgent: its mark line (`!` after the key once the server counts it urgent), then
/// the urgent lines. The server's `sources` decide urgency, and its `stale` and `age_days` word the mark; nothing here
/// reads a clock.
pub fn urgent_answer(
    level: Level,
    key: &Key,
    own: Option<&UrgentMarkDto>,
    sources: &[ItemRefDto],
) -> String {
    let first = format!("{}{}", mark(level, key), urgent_marker(sources));
    with_urgency(first, urgent_lines(own, sources, key))
}

/// The war room's rows, one per line, or its empty text.
/// `<glyph> <KEY> <title> · in <initiative title> · <own mark text>[ · done: makes nothing urgent]`. An initiative
/// row's `initiative` is the row itself, so only epic and story rows name one.
pub fn war_room_rows<'a>(rows: impl IntoIterator<Item = &'a WarRoomEntryDto>) -> String {
    let lines: Vec<String> = rows
        .into_iter()
        .map(|r| {
            let mut parts = vec![format!(
                "{} {}",
                mark(Level::of_item(r.item.item), &r.item.key),
                line(&r.title)
            )];
            if r.item.item != ItemType::Initiative
                && let Some(i) = &r.initiative
            {
                parts.push(format!("in {}", line(&i.title)));
            }
            parts.push(own_mark_text(&r.mark));
            if r.mark.done {
                parts.push("done: makes nothing urgent".into());
            }
            parts.join(" · ")
        })
        .collect();
    if lines.is_empty() {
        "The war room is empty.".into()
    } else {
        lines.join("\n")
    }
}

pub fn story(s: &StoryDto) -> String {
    let mut out = format!(
        "{}{} [{}] {}{}\n  kind: {:?}  version: {}",
        mark(Level::of_kind(s.kind), &s.key),
        urgent_marker(&s.urgent_sources),
        state_word(s.delivery),
        line(&s.title),
        story_chip(s),
        s.kind,
        s.version
    );
    if let Some(e) = &s.epic {
        let _ = write!(out, "  epic: {}", mark(Level::Epic, e));
    }
    if let Some(o) = &s.owner {
        let _ = write!(out, "  owner: {}", line(o));
    }
    if let Some(r) = &s.resolution {
        let _ = write!(out, "  resolution: {r:?}");
    }
    if !s.labels.is_empty() {
        let labels: Vec<_> = s.labels.iter().map(|l| line(l)).collect();
        let _ = write!(out, "  labels: {}", labels.join(","));
    }
    if let Some(r) = &s.external_ref {
        let _ = write!(out, "  from: {}", line(r));
    }
    for (i, c) in s.criteria.iter().enumerate() {
        let _ = write!(out, "\n  {}", criterion(i, c));
    }
    if !s.prs.is_empty() {
        let _ = write!(out, "\n  Pull requests:");
        for p in &s.prs {
            let _ = write!(
                out,
                "\n    {}#{} [{}] {} {}",
                line(&p.repo),
                p.number,
                pr_status_word(p.status),
                line(&p.title),
                line(&p.url)
            );
        }
    }
    out
}

fn pr_status_word(s: PrStatus) -> &'static str {
    match s {
        PrStatus::Draft => "draft",
        PrStatus::Open => "open",
        PrStatus::Merged => "merged",
        PrStatus::Closed => "closed",
    }
}

/// The delivery state as prose ("in review"), where `state_word` is the hyphenated CLI token.
pub fn state_phrase(s: DeliveryState) -> &'static str {
    match s {
        DeliveryState::Todo => "todo",
        DeliveryState::InProgress => "in progress",
        DeliveryState::InReview => "in review",
        DeliveryState::Testing => "testing",
        DeliveryState::Done => "done",
    }
}

/// kb/ADR-0027's BlockedBy in full: what the blocker is doing and who can unblock it.
fn blocked_by_sentence(story: &str, delivery: DeliveryState, owner: Option<&str>) -> String {
    let state = state_phrase(delivery);
    let owner = owner.map(line);
    match (delivery, owner.as_deref()) {
        (DeliveryState::Todo, None) => {
            format!("blocked by {story}: todo, not yet started by anyone")
        }
        (DeliveryState::Todo, Some(o)) => format!("blocked by {story}: todo, owned by {o}"),
        (_, Some(o)) => format!(
            "blocked by {story}: {state}, owned by {o}; it unblocks when merged, or ask its owner"
        ),
        (_, None) => format!("blocked by {story}: {state}, no owner; it unblocks when merged"),
    }
}

pub fn story_row(s: &StoryDto, r: &Readiness) -> String {
    let ready_word = if r.ready {
        "ready".to_string()
    } else {
        r.reasons
            .first()
            .map(|r| match r {
                Reason::BlockedBy {
                    story, delivery, ..
                } => format!(
                    "blocked by {} ({})",
                    mark(Level::Story, story),
                    state_phrase(*delivery)
                ),
                other => reason(other),
            })
            .unwrap_or_else(|| "not ready".into())
    };
    format!(
        "{}{}\t{}\t{}\t{}{}",
        mark(Level::of_kind(s.kind), &s.key),
        urgent_marker(&s.urgent_sources),
        state_word(s.delivery),
        ready_word,
        line(&s.title),
        story_chip(s)
    )
}

pub fn readiness(r: &Readiness) -> String {
    if r.ready {
        "ready".into()
    } else {
        reasons(&r.reasons)
    }
}

fn check_text(c: &CheckResult) -> String {
    match c {
        CheckResult::Unchecked => "unchecked".into(),
        CheckResult::Accepted { commit, .. } => {
            format!(
                "accepted @ {}",
                line(&commit.chars().take(8).collect::<String>())
            )
        }
        CheckResult::NotAccepted {
            status,
            superseded_by,
            ..
        } => match superseded_by {
            Some(s) => format!("superseded by {}, re-point", line(s)),
            None => line(status).into_owned(),
        },
        CheckResult::ProposedPrOpen => "proposed (PR linked)".into(),
        CheckResult::NotFound => "record not found".into(),
    }
}

pub fn decision(d: &RequiredDecisionDto) -> String {
    let mut out = format!(
        "#{} on {} \"{}\" decider: {} check: {} version: {}",
        d.id,
        mark(Level::of_item(d.on_type), &d.on),
        line(&d.title),
        line(&d.decider),
        check_text(&d.check),
        d.version
    );
    if let Some(due) = d.due {
        let _ = write!(out, " due: {due}");
    }
    if let Some(r) = &d.record {
        let _ = write!(
            out,
            " record: {}:{} ({})",
            line(&r.repo),
            line(&r.path),
            line(&r.record_id)
        );
    }
    if let Some(pr) = &d.pr_url {
        let _ = write!(out, " pr: {}", line(pr));
    }
    if let Some(r) = d.reversibility {
        let _ = write!(
            out,
            " reversibility: {}",
            match r {
                Reversibility::OneWay => "one-way",
                Reversibility::TwoWay => "two-way",
            }
        );
    }
    if let Some(c) = &d.closed {
        let _ = match c.kind {
            Some(ClosureKind::Decided) => write!(out, " closed: decided: {}", line(&c.reason)),
            Some(ClosureKind::Withdrawn) => write!(out, " closed: withdrawn: {}", line(&c.reason)),
            None => write!(out, " closed: {}", line(&c.reason)),
        };
    }
    let _ = write!(
        out,
        " gates {}",
        match d.on_type {
            ItemType::Initiative => "every story under this initiative",
            ItemType::Epic => "the stories in this epic",
            ItemType::Story => "this story",
        }
    );
    out
}

/// A lane of the readiness page, in its order: the web's `PageLane` and `LANE_ORDER` (`web/src/lib/decisions.ts`).
/// The wire's `beyond` splits into Now (a row with a reason) and Later (none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageLane {
    ThisSprint,
    NextSprint,
    Now,
    Later,
    Open,
    Accepted,
    Closed,
}

impl PageLane {
    const ORDER: [PageLane; 7] = [
        PageLane::ThisSprint,
        PageLane::NextSprint,
        PageLane::Now,
        PageLane::Later,
        PageLane::Open,
        PageLane::Accepted,
        PageLane::Closed,
    ];

    /// The web's `LANE_LABEL`, word for word.
    fn label(self) -> &'static str {
        match self {
            PageLane::ThisSprint => "Needed this sprint",
            PageLane::NextSprint => "Needed next sprint",
            PageLane::Now => "Now, no goal yet",
            PageLane::Later => "Later",
            PageLane::Open => "Open, not blocking yet",
            PageLane::Accepted => "Accepted",
            PageLane::Closed => "Closed",
        }
    }

    /// The web's `pageLane`: `beyond` is Now with a reason (any, `unknown` included) and Later without; an older
    /// server's `review` reads as Open.
    fn of(lane: QueueLane, reason: Option<&NeededInReason>) -> Self {
        match lane {
            QueueLane::ThisSprint => PageLane::ThisSprint,
            QueueLane::NextSprint => PageLane::NextSprint,
            QueueLane::Beyond if reason.is_some() => PageLane::Now,
            QueueLane::Beyond => PageLane::Later,
            QueueLane::Review | QueueLane::Open => PageLane::Open,
            QueueLane::Satisfied => PageLane::Accepted,
            QueueLane::Closed => PageLane::Closed,
        }
    }

    /// An entry's lane. A server without lanes sends none, which reads as `open`; it still sends the group, so a closed
    /// or satisfied decision files by that (a server with lanes never pairs those groups with another lane).
    fn of_entry(e: &DecisionQueueEntryDto) -> Self {
        match e.group {
            QueueGroup::Closed => PageLane::Closed,
            QueueGroup::Satisfied => PageLane::Accepted,
            QueueGroup::Blocking | QueueGroup::Open => {
                PageLane::of(e.lane, e.needed_in_reason.as_ref())
            }
        }
    }
}

/// One top-level row of the queue: a standalone decision, or a discovery row with the decisions nested under it.
enum QueueRow<'a> {
    Decision(&'a DecisionQueueEntryDto),
    Discovery {
        row: &'a DiscoveryEntryDto,
        nested: Vec<&'a DecisionQueueEntryDto>,
    },
}

/// The top-level rows with their page lanes, in the server's order, as the web's `queueRows` builds them (without its
/// Mine filter): each discovery row goes before `entries[at]` (`discoveries` arrive in ascending `at`; one at
/// `entries.len()` or beyond goes after the last entry), a decision whose `under` names a row already placed goes
/// inside it and takes its lane, and every other decision stands alone in its own lane. Nothing is re-sorted.
fn queue_rows(q: &DecisionQueueDto) -> Vec<(PageLane, QueueRow<'_>)> {
    let mut rows: Vec<(PageLane, QueueRow<'_>)> = Vec::new();
    let mut by_key: HashMap<&Key, usize> = HashMap::new();
    let mut discoveries = q.discoveries.iter().peekable();
    for i in 0..=q.entries.len() {
        let last = i == q.entries.len();
        while let Some(d) = discoveries.next_if(|d| last || d.at as usize <= i) {
            by_key.insert(&d.key, rows.len());
            rows.push((
                PageLane::of(d.lane, d.needed_in_reason.as_ref()),
                QueueRow::Discovery {
                    row: d,
                    nested: Vec::new(),
                },
            ));
        }
        let Some(e) = q.entries.get(i) else { break };
        if let Some(&at) = e.under.as_ref().and_then(|k| by_key.get(k))
            && let (_, QueueRow::Discovery { nested, .. }) = &mut rows[at]
        {
            nested.push(e);
        } else {
            rows.push((PageLane::of_entry(e), QueueRow::Decision(e)));
        }
    }
    rows
}

/// What a discovery row holds, as the web's `holdsLabel` in lower case: "holds N stories", then " · M under way" when
/// some are, or "M under way" alone when it holds none.
fn holds_label(held: usize, under_way: usize) -> String {
    let away = format!("{under_way} under way");
    if held == 0 {
        return away;
    }
    let stories = if held == 1 { "story" } else { "stories" };
    if under_way == 0 {
        format!("holds {held} {stories}")
    } else {
        format!("holds {held} {stories} · {away}")
    }
}

/// A queue row's reason, as the web's `reasonLine` with ISO dates (planning.md, "What a row says"). A Now
/// `decision_due` gives the date of the decision it names: a standalone decision's own ("Now · due …", or "Now" when it
/// has none), or for a discovery row one nested under it ("Now · decision #N due …"). `held` reads the row's own lists.
fn queue_reason(r: &NeededInReason, row: &QueueRow) -> String {
    let (held, under_way) = match row {
        QueueRow::Decision(e) => (e.blocks.len(), e.under_way.len()),
        QueueRow::Discovery { row, .. } => (row.blocks.len(), row.under_way.len()),
    };
    match r {
        NeededInReason::Goal { outcome, .. } => format!("for goal: {}", line(outcome)),
        NeededInReason::Discovery { key, .. } => format!("{key} is in discovery"),
        NeededInReason::Promise {
            key, on, overdue, ..
        } => format!(
            "promised by {on}{}: {key}",
            if *overdue { ", overdue" } else { "" }
        ),
        NeededInReason::Urgent { key, .. } => format!("Now · urgent via {key}"),
        NeededInReason::TargetMonth { month } => format!("Now · target {}", line(month)),
        NeededInReason::DecisionDue { id } => match row {
            QueueRow::Decision(e) => match e.decision.due {
                Some(due) => format!("Now · due {due}"),
                None => "Now".into(),
            },
            QueueRow::Discovery { nested, .. } => match nested
                .iter()
                .find(|e| e.decision.id == *id)
                .and_then(|e| e.decision.due)
            {
                Some(due) => format!("Now · decision #{id} due {due}"),
                None => format!("Now · decision #{id}"),
            },
        },
        NeededInReason::Held if held > 0 => format!("Now · holds {held}"),
        NeededInReason::Held => format!("Now · holds none, {under_way} under way"),
        NeededInReason::Unknown => "needed (reason not shown)".into(),
    }
}

/// A top-level row's line: a standalone decision's row, what it blocks and its reason; or a discovery row's item,
/// "in discovery", its initiative when that is in discovery too, what it holds and its reason.
fn queue_row_line(row: &QueueRow) -> String {
    let (mut out, reason) = match row {
        QueueRow::Decision(e) => (
            format!("{} blocks: {}", decision(&e.decision), e.blocks.len()),
            e.needed_in_reason.as_ref(),
        ),
        QueueRow::Discovery { row: d, .. } => {
            let mut out = format!(
                "{} \"{}\" in discovery",
                mark(Level::of_item(d.level), &d.key),
                line(&d.title)
            );
            if let Some(also) = &d.also {
                let _ = write!(out, " (also {also})");
            }
            let _ = write!(out, " · {}", holds_label(d.blocks.len(), d.under_way.len()));
            (out, d.needed_in_reason.as_ref())
        }
    };
    if let Some(r) = reason {
        let _ = write!(out, " · {}", queue_reason(r, row));
    }
    out
}

/// The readiness queue as the web's page lays it out: the summary line, then each lane that holds a row under the
/// web's heading, in its order, rows in the server's order (`queue_rows`). A discovery row is followed by the decisions
/// nested under it, indented, without a reason of their own: the row says why.
pub fn queue(q: &DecisionQueueDto) -> String {
    let s = &q.summary;
    let mut out = format!(
        "open: {} · blocking: {} ({} stories) · overdue: {}",
        s.open, s.blocking, s.blocked_stories, s.overdue
    );
    let rows = queue_rows(q);
    for lane in PageLane::ORDER {
        let mut heading = Some(lane.label());
        for (_, row) in rows.iter().filter(|(l, _)| *l == lane) {
            if let Some(h) = heading.take() {
                let _ = write!(out, "\n\n{h}");
            }
            let _ = write!(out, "\n  {}", queue_row_line(row));
            if let QueueRow::Discovery { nested, .. } = row {
                for e in nested {
                    let _ = write!(
                        out,
                        "\n    {} blocks: {}",
                        decision(&e.decision),
                        e.blocks.len()
                    );
                }
            }
        }
    }
    out
}

pub fn initiative(i: &InitiativeDto) -> String {
    let mut out = format!(
        "{}{} {} (horizon: {}, version: {})",
        mark(Level::Initiative, &i.key),
        urgent_marker(&i.urgent_sources),
        line(&i.title),
        line(&i.horizon),
        i.version
    );
    if let Some(m) = &i.target_month {
        let _ = write!(out, " target: {}", line(m));
    }
    if let Some(o) = &i.owner {
        let _ = write!(out, " owner: {}", line(o));
    }
    if let Some(r) = &i.external_ref {
        let _ = write!(out, " from: {}", line(r));
    }
    if let Some(p) = i.progress {
        let _ = write!(out, " progress: {:.0}%", p * 100.0);
    }
    let _ = write!(
        out,
        " discovery: {}",
        if i.discovery_complete.is_some() {
            "complete"
        } else {
            "open"
        }
    );
    out
}

pub fn epic(e: &EpicDto) -> String {
    let mut out = format!(
        "{}{} {}{} (version: {})",
        mark(Level::Epic, &e.key),
        urgent_marker(&e.urgent_sources),
        line(&e.title),
        epic_chip(e),
        e.version
    );
    if let Some(i) = &e.initiative {
        let _ = write!(out, " initiative: {}", mark(Level::Initiative, i));
    }
    if let Some(r) = &e.external_ref {
        let _ = write!(out, " from: {}", line(r));
    }
    let _ = write!(
        out,
        " discovery: {}",
        if e.discovery_complete.is_some() {
            "complete"
        } else {
            "open"
        }
    );
    if let Some(c) = &e.closed {
        let _ = write!(out, " closed: {}", closed_words(c));
    }
    out
}

/// How an epic was closed, for its line: `completed`, `dropped` or `merged into <key>`.
fn closed_words(c: &EpicClosingDto) -> String {
    match &c.merged_into {
        Some(k) => format!("merged into {}", mark(Level::Epic, k)),
        None => c.resolution.as_str().into(),
    }
}

/// Advisory findings under an initiative or an epic; empty when there are none.
pub fn findings(fs: &[Finding]) -> String {
    if fs.is_empty() {
        return String::new();
    }
    let mut out = "findings (advisory, never block a move):".to_string();
    for f in fs {
        let text = match f {
            Finding::EmptyBrief => "the brief is empty".to_string(),
            Finding::BriefCitesWithoutDecision { cites } => format!(
                "the brief cites {} but no required decision is on this item or above it",
                cites.iter().map(|c| line(c)).collect::<Vec<_>>().join(", ")
            ),
            Finding::DiscoveryCompleteWithOpenDecision { decision_id, title } => {
                format!(
                    "discovery is complete while decision #{decision_id} \"{}\" is open",
                    line(title)
                )
            }
            Finding::DiscoveryCompleteWithoutStories => {
                "discovery is complete and there are no stories under it".to_string()
            }
        };
        let _ = write!(out, "\n  - {text}");
    }
    out
}

/// The decisions under an initiative, in its `show`: each where it lives; empty when there are none.
pub fn decisions_block(ds: &[RequiredDecisionDto]) -> String {
    if ds.is_empty() {
        return String::new();
    }
    let mut out = "decisions (on it, its epics and their stories):".to_string();
    for d in ds {
        let _ = write!(out, "\n  - {}", decision(d));
    }
    out
}

/// An initiative's or an epic's comments under its `show`; empty when there are none.
pub fn comments(cs: &[CommentDto]) -> String {
    if cs.is_empty() {
        return String::new();
    }
    let mut out = "comments:".to_string();
    for c in cs {
        // The header's text starts at column 4, past `  - `; the body's further lines start two further in.
        let _ = write!(out, "\n  - {}", comment_continued(c, "      "));
    }
    out
}

/// One comment: its header (`<time> <author>[ (agent)] #<id>: `) and its body, whose lines after the first
/// continue two spaces right of the header's column, so none can pass for another comment.
#[cfg(test)]
pub fn comment(c: &CommentDto) -> String {
    comment_continued(c, "  ")
}

/// A comment whose body's lines after the first start with `continuation`, which the caller sets right of the column
/// its comment headers' text (the time) starts at: stored text cannot take leading spaces away, so no line of a body
/// can start where a comment does, nor put a time in the column a header's time is in (`continued`).
/// A removed comment is a header with no colon and no body (GRA-1054): a body only ever follows `#<id>: `, so none can
/// pass for the marker. An edited one says when, before its colon.
fn comment_continued(c: &CommentDto, continuation: &str) -> String {
    let agent = if c.agent { " (agent)" } else { "" };
    let head = format!(
        "{} {}{agent} #{}",
        c.at.format("%Y-%m-%d %H:%M"),
        line(&c.author),
        c.id
    );
    if let Some(at) = c.removed_at {
        return format!(
            "{head} (removed by its author {})",
            at.format("%Y-%m-%d %H:%M")
        );
    }
    let edited = c
        .edited_at
        .map(|at| format!(" (edited {})", at.format("%Y-%m-%d %H:%M")))
        .unwrap_or_default();
    format!("{head}{edited}: {}", continued(&c.body, continuation))
}

/// Open asks waiting on a person, one line each: `#<ask> <item key or decision #id> <asked by> <time> (thread #<id>): <excerpt> -> <whom>`.
/// The DTO does not say a key's level, so the key is printed without a glyph.
pub fn waiting(ws: &[WaitingDto]) -> String {
    ws.iter()
        .map(|w| {
            let on = match (&w.on_item, w.on_decision) {
                (Some(k), _) => k.to_string(),
                (None, Some(d)) => format!("decision #{d}"),
                (None, None) => "?".to_string(),
            };
            let whom = w
                .waiting_on
                .iter()
                .map(|p| line(p).into_owned())
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "#{} {on} {} {} (thread #{}): {} -> {whom}",
                w.ask,
                line(&w.asked_by),
                w.at.format("%Y-%m-%d %H:%M"),
                w.thread_id,
                line(&w.excerpt)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where `thread` prints a comment's mentions, ask and answers lines: right of the reply headers (and the split line).
const CONVERSATION_INDENT: &str = "      ";
/// Where `thread` continues a body: right of every column a header or a conversation line starts at, so no line of a
/// body can equal one (kb/ADR-0034; the renderer's hostile check).
const BODY_CONTINUATION: &str = "        ";

/// Where a reply's header starts in `thread`: right of its thread's first comment.
pub const REPLY_PREFIX: &str = "    ";

/// Comments grouped into threads (kb/ADR-0034 R1): each thread's first comment, then its replies indented under
/// it, in the order the server sent them. A body's further lines start right of every header column they could
/// forge (`continued`). A reply whose thread is not in the list prints as a thread of its own. The local agent
/// session is never printed: it is for the author's own tooling, and `--json` carries it.
pub fn thread(cs: &[CommentDto]) -> String {
    let mut order: Vec<i64> = vec![];
    let mut by: std::collections::HashMap<i64, Vec<&CommentDto>> = Default::default();
    let ids: std::collections::HashSet<i64> = cs.iter().map(|c| c.id).collect();
    for c in cs {
        let t = c.thread_id.unwrap_or(c.id);
        let t = if ids.contains(&t) { t } else { c.id };
        if !by.contains_key(&t) {
            order.push(t);
        }
        by.entry(t).or_default().push(c);
    }
    let mut out = vec![];
    for t in order {
        for c in &by[&t] {
            if c.id == t {
                // BODY_CONTINUATION (eight spaces): right of the reply headers (4) and the conversation lines (6),
                // so no line of a body can pass for either.
                out.push(comment_continued(c, BODY_CONTINUATION));
                if let Some(from) = c.split_from {
                    out.push(format!("  (split from #{from})"));
                }
                out.extend(conversation_lines(c, CONVERSATION_INDENT));
            } else {
                out.push(format!(
                    "{REPLY_PREFIX}{}",
                    comment_continued(c, BODY_CONTINUATION)
                ));
                out.extend(conversation_lines(c, CONVERSATION_INDENT));
            }
        }
    }
    out.join("\n")
}

/// What a comment mentions, asks and answers, one line each at `indent`. Each starts with a word, never a time, so
/// none can pass for a comment header (`looks_like_a_comment_header`).
fn conversation_lines(c: &CommentDto, indent: &str) -> Vec<String> {
    let people = |ps: &[String]| ps.iter().map(|m| line(m)).collect::<Vec<_>>().join(", ");
    let mut out = vec![];
    if !c.mentions.is_empty() {
        out.push(format!("{indent}mentions: {}", people(&c.mentions)));
    }
    if let Some(a) = &c.ask {
        let state = match (a.state, a.answered_by) {
            (AskState::Open, _) => "open".to_string(),
            (AskState::Answered, Some(id)) => format!("answered in #{id}"),
            (AskState::Answered, None) => "answered".to_string(),
            (AskState::Withdrawn, _) => "withdrawn".to_string(),
        };
        out.push(format!("{indent}ask: {} ({state})", people(&a.asked)));
    }
    if let Some(id) = c.answers {
        out.push(format!("{indent}answers #{id}"));
    }
    out
}

/// Long text laid out under a header that ends where the text starts: its first line as it is, every further line
/// after `indent`, which the caller sets right of the column its headers start at, so no line can pass for a header.
/// The text is normalised with `block` first, so a lone `\r` is a line break here and never one the guard makes after
/// the layout. An empty line stays empty (no trailing spaces), and the text's trailing line breaks are not printed,
/// so what follows starts on the next line whether or not the text ended in one. A server's error message is laid out
/// with it too (`commands::finish`, the decision commands, `auth login`).
pub(crate) fn continued(text: &str, indent: &str) -> String {
    let text = block(text);
    let mut lines = text.trim_end_matches('\n').split('\n');
    let mut out = lines.next().unwrap_or_default().to_string();
    for l in lines {
        if l.is_empty() {
            out.push('\n');
        } else {
            let _ = write!(out, "\n{indent}{l}");
        }
    }
    out
}

/// Stored Markdown (a description, a brief) set into the context document as a blockquote (GRA-994), after `block`:
/// every line behind `  > `, an empty one behind `  >`, and nothing when it is blank. A container closes every block
/// inside it when it ends, so whatever the text leaves open (a code fence, an HTML block, a setext paragraph) ends with
/// the quote and cannot reach the document's own sections after it. The text is otherwise as written, so it still reads
/// as Markdown. The prefix is four columns wide, a tab stop, so tab-indented code stays code and a tab inside a fence
/// stays a tab (a Makefile recipe).
fn stored_markdown(text: &str) -> String {
    let text = block(text);
    if text.trim().is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    for (i, l) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str("  >");
        if !l.is_empty() {
            out.push(' ');
            out.push_str(l);
        }
    }
    out
}

/// A criterion numbered from 1, the position `story check` takes: `2. [x] text`.
fn criterion(i: usize, c: &CriterionDto) -> String {
    format!(
        "{}. [{}] {}",
        i + 1,
        if c.done { "x" } else { " " },
        line(&c.text)
    )
}

/// The context bundle as Markdown. Every required decision's record path appears as stored, unless it
/// holds a character that could drive the terminal; `--json` is the exact form. The story's urgent lines follow its
/// title line. The description and the briefs are long text, through `block` here as at every other long-text site.
pub fn context_markdown(c: &StoryContextDto) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "# Story\n\n{}\n",
        story_with_relations(&c.story, &c.blockers)
    );
    let description = stored_markdown(&c.story.description);
    if !description.is_empty() {
        let _ = writeln!(o, "{description}\n");
    }
    let _ = writeln!(o, "## Readiness\n\n{}\n", readiness(&c.readiness));
    if let Some(i) = &c.initiative {
        let _ = writeln!(
            o,
            "## Initiative brief\n\n{}\n\n{}\n",
            initiative(i),
            stored_markdown(&i.brief)
        );
    }
    if let Some(e) = &c.epic {
        let _ = writeln!(
            o,
            "## Epic brief\n\n{}\n\n{}\n",
            epic(e),
            stored_markdown(&e.brief)
        );
    }
    let _ = writeln!(o, "## Required decisions\n");
    if c.required_decisions.is_empty() {
        let _ = writeln!(o, "none\n");
    }
    for d in &c.required_decisions {
        let _ = writeln!(
            o,
            "- #{} {} (decider: {}) check: {}",
            d.id,
            line(&d.title),
            line(&d.decider),
            check_text(&d.check)
        );
        if let Some(r) = &d.record {
            let _ = writeln!(
                o,
                "  record: {} (repo {}, id {})",
                line(&r.path),
                line(&r.repo),
                line(&r.record_id)
            );
        }
        if let Some(pr) = &d.pr_url {
            let _ = writeln!(o, "  pr: {}", line(pr));
        }
    }
    let _ = writeln!(o, "\n## Blockers\n");
    if c.blockers.is_empty() {
        let _ = writeln!(o, "none");
    }
    for b in &c.blockers {
        let _ = writeln!(
            o,
            "- {} [{}] {}",
            mark(Level::of_kind(b.kind), &b.key),
            state_word(b.delivery),
            line(&b.title)
        );
    }
    let _ = writeln!(o, "\n## Criteria\n");
    if c.story.criteria.is_empty() {
        let _ = writeln!(o, "none");
    }
    for (i, k) in c.story.criteria.iter().enumerate() {
        let _ = writeln!(o, "{}", criterion(i, k));
    }
    let _ = writeln!(o, "\n## Comments\n");
    if c.comments.is_empty() {
        let _ = writeln!(o, "none");
    }
    for k in &c.comments {
        // A list item whose text starts at column 2: the body's further lines start two further in, four spaces, which
        // CommonMark still reads as a continuation of the item's paragraph (an indented code block cannot interrupt a
        // paragraph, and it would need six after a blank line).
        let _ = writeln!(o, "- {}", comment_continued(k, "    "));
    }
    o
}

/// The `reeve import jira` report: what the plan holds and why anything is left out, then (after `--apply`) what was
/// created, what already existed, what failed and what was skipped because its parent failed.
pub fn import_report(r: &crate::commands::import::Report) -> String {
    use crate::commands::import::SKIPPED_COMMENTS;
    /// Past this many lines a group prints its count and the first lines only.
    const LISTED: usize = 20;
    let p = &r.planned;
    let mut out = format!(
        "Planned: {} initiatives, {} epics, {} stories, {} comments ({} warnings)",
        p.initiatives, p.epics, p.stories, p.comments, p.warnings
    );
    let tally = |m: &std::collections::BTreeMap<String, usize>| {
        m.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !p.by_kind.is_empty() {
        let _ = write!(out, "\n  by kind: {}", tally(&p.by_kind));
        let _ = write!(out, "\n  by delivery: {}", tally(&p.by_delivery));
    }
    if r.warnings.is_empty() {
        out.push_str("\n\nWarnings: none");
    } else {
        out.push_str("\n\nWarnings:");
        for g in &r.warnings {
            let _ = write!(out, "\n  {} ({}):", g.group, g.count);
            let shown = if g.group == SKIPPED_COMMENTS {
                LISTED.min(g.lines.len())
            } else {
                g.lines.len()
            };
            // Each warning is one line by construction, so the whole line is one-line text.
            for l in &g.lines[..shown] {
                let _ = write!(out, "\n    {}", line(l));
            }
            if shown < g.lines.len() {
                let _ = write!(out, "\n    ... and {} more", g.lines.len() - shown);
            }
        }
    }
    out.push_str("\n\nLink types seen:");
    if r.link_types_seen.is_empty() {
        out.push_str(" none");
    }
    for (t, n) in &r.link_types_seen {
        let _ = write!(out, "\n  {}: {n}", line(t));
    }
    out.push_str("\n\nGrandfathered (created in their current state, labelled legacy-import):");
    for (what, keys) in [
        ("stories", &r.grandfathered_stories),
        ("epics marked discovery complete", &r.marked_epics),
        (
            "initiatives marked discovery complete",
            &r.marked_initiatives,
        ),
    ] {
        let list = if keys.is_empty() {
            "none".to_string()
        } else {
            keys.iter().map(|k| line(k)).collect::<Vec<_>>().join(", ")
        };
        let _ = write!(out, "\n  {what}: {list}");
    }
    match &r.apply {
        None => out.push_str("\n\nRehearsal: nothing written. Run again with --apply to import."),
        Some(a) => {
            out.push_str("\n\nApplied:");
            for (what, n) in [("created", a.created), ("existing", a.existing)] {
                let _ = write!(
                    out,
                    "\n  {what}: {} initiatives, {} epics, {} stories, {} comments",
                    n.initiatives, n.epics, n.stories, n.comments
                );
            }
            let _ = write!(out, "\n  failed: {}", a.failed.len());
            for f in &a.failed {
                let code = f.code_word();
                let _ = write!(
                    out,
                    "\n    {} ({}): {code}: {}",
                    line(&f.jira_key),
                    f.step,
                    line(&f.message)
                );
            }
            let _ = write!(out, "\n  skipped: {}", a.skipped.len());
            for (k, why) in &a.skipped {
                let _ = write!(out, "\n    {}: {}", line(k), line(why));
            }
            if let Some(why) = &a.stopped {
                let _ = write!(
                    out,
                    "\n  stopped after {}: nothing more was sent",
                    line(why)
                );
            }
        }
    }
    out
}

/// The membership rule (kb/ADR-0014 R2), stated once wherever a sprint's counts are shown.
pub const MEMBERSHIP_RULE: &str =
    "Counts the work completed in this sprint; work started but not finished shows as in flight.";

/// The promise rule (kb/ADR-0025 R8), stated under a sprint's promise list, as the web's sprint history states it.
pub const PROMISE_RULE: &str =
    "A promise is to a date: work done after it counts as late, even inside the sprint.";

/// Whether the counts at close differ from the derived ones, number by number: totals, and each goal's numbers keyed by
/// `goal_id` (the vector order and the serialised text never matter). A goal on one side only is a difference.
/// `blocked_decisions` is a live measure, not part of the window's history, so it never counts as a difference.
pub fn counts_differ(now: &SprintCountsDto, at_close: &SprintCountsDto) -> bool {
    use std::collections::BTreeMap;
    let by_goal = |c: &SprintCountsDto| {
        c.goals
            .iter()
            .map(|g| (g.goal_id, (g.completed, g.in_flight, g.todo, g.in_review)))
            .collect::<BTreeMap<_, _>>()
    };
    now.completed != at_close.completed
        || now.upkeep_completed != at_close.upkeep_completed
        || by_goal(now) != by_goal(at_close)
}

/// A number now, followed by its value at close when that differs.
fn now_then(now: u32, then: Option<u32>) -> String {
    match then {
        Some(t) if t != now => format!("{now} (at close: {t})"),
        _ => now.to_string(),
    }
}

/// "blocked by 1 decision", "blocked by 3 decisions".
fn blocked_by(n: u32) -> String {
    format!("blocked by {n} decision{}", if n == 1 { "" } else { "s" })
}

fn sprint_state_word(s: SprintState) -> &'static str {
    match s {
        SprintState::Draft => "draft",
        SprintState::Active => "active",
        SprintState::Closed => "closed",
    }
}

fn confidence_word(c: Confidence) -> &'static str {
    match c {
        Confidence::OnTrack => "on track",
        Confidence::AtRisk => "at risk",
        Confidence::OffTrack => "off track",
    }
}

fn verdict_word(v: Verdict) -> &'static str {
    match v {
        Verdict::Met => "met",
        Verdict::PartlyMet => "partly met",
        Verdict::Missed => "missed",
    }
}

fn warning_text(w: SprintWarning) -> &'static str {
    match w {
        SprintWarning::NoGoals => "the sprint has no goals",
        SprintWarning::MoreThanThreeGoals => "more than three goals thins focus",
    }
}

/// Advice from the goal count; empty when there is none.
pub fn warnings(ws: &[SprintWarning]) -> String {
    ws.iter()
        .map(|w| format!("warning: {}", warning_text(*w)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn with_note(word: &str, note: &Option<String>) -> String {
    match note.as_deref() {
        Some(n) if !n.is_empty() => format!("{word} ({})", line(n)),
        _ => word.to_string(),
    }
}

/// One goal: its outcome, check, owner, notes, confidence (and a pending suggestion), verdict and links.
pub fn goal(g: &GoalDto) -> String {
    let mut out = format!(
        "goal #{} {} (sprint #{}, version: {})\n  we'll know when: {}\n  owner: {}",
        g.id,
        line(&g.outcome),
        g.sprint_id,
        g.version,
        line(&g.check),
        line(&g.owner)
    );
    if !g.notes.is_empty() {
        // Each line after the first continues four spaces right of the goal's header, so none can pass for a goal or
        // start where a warning does.
        let _ = write!(out, "\n  notes: {}", continued(&g.notes, "    "));
    }
    if let Some(c) = g.confidence {
        let _ = write!(
            out,
            "\n  confidence: {}",
            with_note(confidence_word(c), &g.confidence_note)
        );
    }
    if let Some(c) = g.suggested_confidence {
        let _ = write!(
            out,
            "\n  suggested: {}{} (pending; a person records or discards it)",
            with_note(confidence_word(c), &g.suggested_note),
            g.suggested_by
                .as_deref()
                .map(|b| format!(" by {}", line(b)))
                .unwrap_or_default()
        );
    }
    if let Some(v) = g.verdict {
        let _ = write!(
            out,
            "\n  verdict: {}",
            with_note(verdict_word(v), &g.verdict_note)
        );
    }
    if !g.links.is_empty() {
        let _ = write!(
            out,
            "\n  links: {}",
            g.links
                .iter()
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    out
}

/// A sprint with its goals and warnings (no counts): the answer to open and close.
pub fn sprint(s: &SprintDto) -> String {
    let mut out = format!(
        "sprint #{} [{}] {} – {} (version: {})",
        s.id,
        sprint_state_word(s.state),
        s.starts_on,
        s.ends_on,
        s.version
    );
    for g in &s.goals {
        let _ = write!(out, "\n{}", indent(&goal(g)));
    }
    if !s.warnings.is_empty() {
        let _ = write!(out, "\n{}", warnings(&s.warnings));
    }
    out
}

fn indent(s: &str) -> String {
    s.lines()
        .map(|l| format!("  {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A sprint's promise blocks, or None when both are empty: its own promises under the range heading (kb/ADR-0025 R8),
/// then "Earlier, unfinished" (the active sprint's open and overdue promises dated on or before `promises_after`, each
/// with its state, GRA-648), then once the rule that a promise is to a date. `sprint show` and `sprint planning` print it.
fn promise_blocks(v: &SprintViewDto) -> Option<String> {
    if v.promises.is_empty() && v.earlier_unfinished.is_empty() {
        return None;
    }
    let rows = |out: &mut String, ps: &[SprintPromiseDto]| {
        for p in ps {
            let _ = write!(
                out,
                "\n  {} {} · {}",
                mark(Level::Story, &p.key),
                line(&p.title),
                promise::sprint_row_text(p)
            );
        }
    };
    let mut out = String::new();
    if !v.promises.is_empty() {
        let _ = write!(
            out,
            "{}:",
            promise::promises_heading(v.promises_after, v.sprint.ends_on)
        );
        rows(&mut out, &v.promises);
    }
    if !v.earlier_unfinished.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("Earlier, unfinished:");
        rows(&mut out, &v.earlier_unfinished);
    }
    let _ = write!(out, "\n{PROMISE_RULE}");
    Some(out)
}

/// `reeve sprint show`: the sprint, the membership rule above its counts, each goal with its numbers, the upkeep share,
/// the demo list, and the promises due in the sprint (kb/ADR-0025 R8) with their range and rule and, for the active
/// sprint, the earlier unfinished ones, all as the server sent them. `closed_entry` is a closed sprint's `closed` entry counts: where they differ from the derived ones
/// (`counts_differ`), each differing number shows as `<now> (at close: <then>)`. "Blocked by N decisions" is live for
/// the active sprint; a closed sprint shows only its value at close, from the entry, never the recomputed one. A draft
/// has no window, so it shows no counts.
pub fn sprint_view(v: &SprintViewDto, closed_entry: Option<&SprintCountsDto>) -> String {
    let s = &v.sprint;
    let closed = s.state == SprintState::Closed;
    let entry = closed_entry.filter(|_| closed);
    let at_close = entry.filter(|e| counts_differ(&v.counts, e));
    let mut out = format!(
        "sprint #{} [{}] {} – {} (version: {})",
        s.id,
        sprint_state_word(s.state),
        s.starts_on,
        s.ends_on,
        s.version
    );
    let counted = s.state != SprintState::Draft;
    if counted {
        let _ = write!(out, "\n{MEMBERSHIP_RULE}");
        if at_close.is_some() {
            out.push_str("\nchanged since close: items moved between parents or reopened");
        }
    }
    let numbers = |p: &GoalProgressDto| {
        format!(
            "completed: {}  in flight: {}  in review: {}  todo: {}",
            p.completed, p.in_flight, p.in_review, p.todo
        )
    };
    for g in &s.goals {
        let _ = write!(out, "\n{}", indent(&goal(g)));
        if !counted {
            continue;
        }
        let now = v.counts.goals.iter().find(|p| p.goal_id == g.id);
        let then = at_close.and_then(|a| a.goals.iter().find(|p| p.goal_id == g.id));
        match now {
            Some(p) => {
                let t = |f: fn(&GoalProgressDto) -> u32| then.map(f);
                let blocked = if closed {
                    entry
                        .and_then(|a| a.goals.iter().find(|x| x.goal_id == g.id))
                        .map(|x| format!("  {} at close", blocked_by(x.blocked_decisions)))
                        .unwrap_or_default()
                } else {
                    format!("  {}", blocked_by(p.blocked_decisions))
                };
                let missing = if at_close.is_some() && then.is_none() {
                    "  (not at close)"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "\n    completed: {}  in flight: {}  in review: {}  todo: {}{blocked}{missing}",
                    now_then(p.completed, t(|x| x.completed)),
                    now_then(p.in_flight, t(|x| x.in_flight)),
                    now_then(p.in_review, t(|x| x.in_review)),
                    now_then(p.todo, t(|x| x.todo)),
                );
            }
            None => {
                if let Some(x) = then {
                    let _ = write!(out, "\n    (removed since close) at close: {}", numbers(x));
                }
            }
        }
    }
    // A goal the closed entry counted that the sprint no longer has.
    if let Some(a) = at_close {
        for x in a
            .goals
            .iter()
            .filter(|x| !s.goals.iter().any(|g| g.id == x.goal_id))
        {
            let _ = write!(
                out,
                "\n  goal #{} (removed since close) at close: {}",
                x.goal_id,
                numbers(x)
            );
        }
    }
    if counted {
        let c = &v.counts;
        let share = if c.completed > 0 {
            format!(
                "{}%; ",
                (c.upkeep_completed as f64 * 100.0 / c.completed as f64).round()
            )
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "\n{} of {} completed stories were upkeep ({share}team line {}%)",
            now_then(c.upkeep_completed, at_close.map(|a| a.upkeep_completed)),
            now_then(c.completed, at_close.map(|a| a.completed)),
            v.upkeep_line
        );
        if !v.demo.is_empty() {
            out.push_str("\ndone in the last 7 days:");
            for d in &v.demo {
                let _ = write!(out, "\n  {} {}", mark(Level::Story, &d.key), line(&d.title));
            }
        }
        match promise_blocks(v) {
            Some(b) => {
                let _ = write!(out, "\n{b}");
            }
            None => out.push_str("\nNo promises due in this sprint."),
        }
    }
    if !s.warnings.is_empty() {
        let _ = write!(out, "\n{}", warnings(&s.warnings));
    }
    out
}

/// `reeve sprint ls`: the active sprint, the draft and the closed sprints (newest first), each with its goals, their
/// confidence and verdicts. No counts: `reeve sprint show <id>` gives those.
pub fn sprint_list(x: &SprintsDto) -> String {
    let row = |s: &SprintDto| {
        let mut out = format!(
            "#{} [{}] {} – {}",
            s.id,
            sprint_state_word(s.state),
            s.starts_on,
            s.ends_on
        );
        for g in &s.goals {
            let _ = write!(out, "\n  goal #{} {}", g.id, line(&g.outcome));
            if let Some(c) = g.confidence {
                let _ = write!(out, " [{}]", confidence_word(c));
            }
            if let Some(v) = g.verdict {
                let _ = write!(
                    out,
                    " verdict: {}",
                    with_note(verdict_word(v), &g.verdict_note)
                );
            }
        }
        out
    };
    let mut parts = vec![];
    if let Some(a) = &x.active {
        parts.push(row(&a.sprint));
    }
    if let Some(d) = &x.draft {
        parts.push(row(d));
    }
    parts.extend(x.closed.iter().map(row));
    if parts.is_empty() {
        return "no sprints yet: `reeve goal add` starts the first draft".into();
    }
    parts.join("\n")
}

/// A goal's initiatives in one line: `ABC-1 Now`, `ABC-5 Later !` for one outside the first bucket, `no initiative !`
/// when the links reach none. Without a configured bucket (`marked` false) nothing carries the mark.
fn goal_initiatives(g: &GoalGatesDto, marked: bool) -> String {
    let mark = |outside: bool| if marked && outside { " !" } else { "" };
    if g.initiatives.is_empty() {
        return format!("no initiative{}", mark(true));
    }
    g.initiatives
        .iter()
        .map(|i| format!("{} {}{}", i.key, line(&i.horizon), mark(!i.in_first_bucket)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One goal's lines under its sprint: outcome (with how many earlier openings left it out, when any), initiatives (or
/// that the planning answer lacks the goal), owner, counts when given (the active sprint's, under the membership rule,
/// kb/ADR-0014 R2) and what its work waits on.
fn planned_goal(
    out: &mut String,
    g: &GoalDto,
    gates: Option<&GoalGatesDto>,
    counts: Option<&SprintCountsDto>,
    marked: bool,
    left_out: u32,
) {
    let _ = write!(out, "\n  goal #{} {}", g.id, line(&g.outcome));
    if left_out > 0 {
        let _ = write!(out, " · left out of {left_out} earlier");
    }
    match gates {
        Some(gg) => {
            let _ = write!(out, "\n    initiatives: {}", goal_initiatives(gg, marked));
        }
        None => out.push_str("\n    initiatives: (not in the planning answer)"),
    }
    let _ = write!(out, "\n    owner: {}", line(&g.owner));
    if let Some(c) = counts.and_then(|c| c.goals.iter().find(|c| c.goal_id == g.id)) {
        let _ = write!(
            out,
            "\n    completed: {}  in flight: {}  in review: {}  todo: {}",
            c.completed, c.in_flight, c.in_review, c.todo
        );
    }
    let Some(gg) = gates else { return };
    let n = gg.discoveries.len() + gg.decisions.len();
    if n == 0 {
        return;
    }
    let _ = write!(out, "\n    waits on {n}:");
    for d in &gg.discoveries {
        let item = match d.item {
            ItemType::Initiative => "initiative",
            // Discovery is a mark on initiatives and epics (kb/ADR-0002 R3): the server never gates on a story.
            ItemType::Epic | ItemType::Story => "epic",
        };
        let _ = write!(
            out,
            "\n      {} {}: {item} in discovery · {}",
            d.key,
            line(&d.title),
            goal_holds(d.holds)
        );
    }
    for d in &gg.decisions {
        let _ = write!(
            out,
            "\n      {} (on {}) · {}",
            reason(&d.reason),
            d.on,
            goal_holds(d.holds)
        );
    }
}

/// A gate's count on a goal (GRA-647), worded by its scope: never the queue's bare "holds N stories".
fn goal_holds(n: u32) -> String {
    format!("holds {n} of this goal's stories")
}

/// The first bucket's initiatives with the goals that reach them, each goal's outcome and sprint from the planning
/// answer itself.
fn bucket_section(bucket: &str, p: &SprintPlanningDto) -> String {
    let mut out = format!("{} initiatives", line(bucket));
    if p.first_bucket_initiatives.is_empty() {
        out.push_str("\n  none");
    }
    for i in &p.first_bucket_initiatives {
        let mut notes = vec![];
        if let Some(m) = &i.target_month {
            notes.push(line(m).into_owned());
        }
        if i.discovery_complete.is_none() {
            notes.push("in discovery".into());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join(", "))
        };
        let _ = write!(out, "\n  {} {}{notes}", i.key, line(&i.title));
        if i.goals.is_empty() {
            out.push_str("\n    no goal");
        }
        for g in &i.goals {
            let which = if g.active {
                "this sprint"
            } else {
                "next sprint"
            };
            let _ = write!(out, "\n    #{} {} ({which})", g.id, line(&g.outcome));
        }
    }
    out
}

/// `reeve sprint planning`: the active sprint ("This sprint") and the draft ("Next sprint"), each goal with the
/// initiatives its links reach, its owner, its counts when its sprint is active (under the membership rule,
/// kb/ADR-0014 R2) and what its work waits on, each gate with how many of the goal's todo stories it holds; under the
/// active sprint's goals, its promise blocks from `GET /sprints` (none when it has none); a next-sprint goal with how
/// many earlier openings left it out (`left_out`, which the command counts; 0 prints nothing); then the first horizon
/// bucket's initiatives with their goals. The mark `!` is for display: a goal may link to any initiative or none
/// (kb/ADR-0014 R3).
pub fn sprint_planning(
    x: &SprintsDto,
    p: &SprintPlanningDto,
    left_out: &BTreeMap<i64, u32>,
) -> String {
    let marked = p.first_bucket.is_some();
    let gates = |id: i64| p.goals.iter().find(|g| g.goal_id == id);
    let mut parts = vec![];
    if let Some(a) = &x.active {
        let s = &a.sprint;
        let mut out = format!(
            "This sprint #{} {} – {}\n{MEMBERSHIP_RULE}",
            s.id, s.starts_on, s.ends_on
        );
        for g in &s.goals {
            planned_goal(&mut out, g, gates(g.id), Some(&a.counts), marked, 0);
        }
        if let Some(b) = promise_blocks(a) {
            let _ = write!(out, "\n{b}");
        }
        parts.push(out);
    }
    if let Some(d) = &x.draft {
        let mut out = format!("Next sprint #{} {} – {}", d.id, d.starts_on, d.ends_on);
        for g in &d.goals {
            planned_goal(
                &mut out,
                g,
                gates(g.id),
                None,
                marked,
                left_out.get(&g.id).copied().unwrap_or(0),
            );
        }
        parts.push(out);
    }
    if parts.is_empty() {
        parts.push("no sprints yet: `reeve goal add` starts the first draft".into());
    }
    if let Some(bucket) = &p.first_bucket {
        parts.push(bucket_section(bucket, p));
    }
    parts.join("\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hostile::{Paths, assert_no_stored_text, assert_one_line, assert_shown};
    use chrono::TimeZone;

    fn blocker_of(key: &str) -> BlockerDto {
        BlockerDto {
            key: key.parse().unwrap(),
            title: "Earlier".into(),
        }
    }

    fn dto(prs: Vec<PullRequestDto>) -> StoryDto {
        StoryDto {
            key: "ABC-1".parse().unwrap(),
            title: "Match".into(),
            kind: Kind::Story,
            epic: None,
            description: String::new(),
            criteria: vec![],
            owner: None,
            labels: vec![],
            rank: 1,
            blocked_by: vec![],
            blocked_by_titled: vec![],
            delivery: DeliveryState::Todo,
            resolution: None,
            external_ref: None,
            version: 1,
            prs,
            goals: vec![],
            urgent_mark: None,
            urgent_sources: vec![],
            started_at: None,
            epic_title: None,
            promise: None,
            links: None,
            web_links: None,
        }
    }

    #[test]
    fn story_lists_its_pull_requests_and_omits_the_block_when_none() {
        assert!(!story(&dto(vec![])).contains("Pull requests"));
        let out = story(&dto(vec![PullRequestDto {
            repo: "acme/portal".into(),
            number: 42,
            url: "https://github.com/acme/portal/pull/42".into(),
            title: "fix".into(),
            status: PrStatus::Merged,
            updated_at: chrono::Utc.with_ymd_and_hms(2026, 10, 26, 9, 0, 0).unwrap(),
        }]));
        assert!(out.contains("\n  Pull requests:\n    acme/portal#42 [merged] fix https://github.com/acme/portal/pull/42"), "{out}");
    }

    /// Every Reeve key in text output carries its level's glyph (the default, non-ASCII mode).
    #[test]
    fn keys_carry_their_level_glyph() {
        let bug = StoryDto {
            kind: Kind::Bug,
            epic: Some("ABC-2".parse().unwrap()),
            ..dto(vec![])
        };
        let out = story(&bug);
        assert!(out.starts_with("▲ ABC-1 [todo]"), "{out}");
        assert!(out.contains("epic: ■ ABC-2"), "{out}");
        let ready = Readiness {
            ready: true,
            reasons: vec![],
        };
        assert!(story_row(&dto(vec![]), &ready).starts_with("● ABC-1\t"));
        let e = EpicDto {
            key: "ABC-2".parse().unwrap(),
            title: "Hosting".into(),
            initiative: Some("ABC-3".parse().unwrap()),
            brief: String::new(),
            discovery_complete: None,
            external_ref: None,
            version: 1,
            closed: None,
            urgent_mark: None,
            urgent_sources: vec![],
            promise: None,
            links: None,
            web_links: None,
        };
        let out = epic(&e);
        assert!(
            out.starts_with("■ ABC-2 Hosting") && out.contains("initiative: ◆ ABC-3"),
            "{out}"
        );
        let blocked = |delivery, owner: Option<&str>| {
            reason(&Reason::BlockedBy {
                story: "ABC-4".parse().unwrap(),
                delivery,
                owner: owner.map(str::to_string),
            })
        };
        assert_eq!(
            blocked(DeliveryState::Todo, None),
            "blocked by ● ABC-4: todo, not yet started by anyone"
        );
        assert_eq!(
            blocked(DeliveryState::Todo, Some("dan@example.com")),
            "blocked by ● ABC-4: todo, owned by dan@example.com"
        );
        assert_eq!(
            blocked(DeliveryState::InReview, Some("dan@example.com")),
            "blocked by ● ABC-4: in review, owned by dan@example.com; it unblocks when merged, or ask its owner"
        );
        assert_eq!(
            blocked(DeliveryState::InProgress, None),
            "blocked by ● ABC-4: in progress, no owner; it unblocks when merged"
        );
        assert_eq!(
            reason(&Reason::Untriaged),
            "untriaged: no epic yet; triage places it"
        );
    }

    #[test]
    fn findings_render_one_line_each_and_nothing_when_none() {
        assert_eq!(findings(&[]), "");
        let out = findings(&[
            Finding::EmptyBrief,
            Finding::BriefCitesWithoutDecision {
                cites: vec!["Jira".into(), "decided".into()],
            },
            Finding::DiscoveryCompleteWithOpenDecision {
                decision_id: 7,
                title: "Pick a host".into(),
            },
            Finding::DiscoveryCompleteWithoutStories,
        ]);
        assert_eq!(
            out,
            "findings (advisory, never block a move):\n  - the brief is empty\n  - the brief cites Jira, decided but no required decision is on this item or above it\n  - discovery is complete while decision #7 \"Pick a host\" is open\n  - discovery is complete and there are no stories under it"
        );
    }

    #[test]
    fn each_item_shows_its_external_reference_only_when_it_has_one() {
        assert!(!story(&dto(vec![])).contains("from:"));
        let s = StoryDto {
            external_ref: Some("SCRUM-481".into()),
            ..dto(vec![])
        };
        assert!(story(&s).contains("  from: SCRUM-481"), "{}", story(&s));
        let e = EpicDto {
            key: "ABC-2".parse().unwrap(),
            title: "Hosting".into(),
            initiative: None,
            brief: String::new(),
            discovery_complete: None,
            external_ref: Some("SCRUM-480".into()),
            version: 1,
            closed: None,
            urgent_mark: None,
            urgent_sources: vec![],
            promise: None,
            links: None,
            web_links: None,
        };
        assert!(epic(&e).contains(" from: SCRUM-480"), "{}", epic(&e));
        let i = InitiativeDto {
            key: "ABC-1".parse().unwrap(),
            title: "Leave the old host".into(),
            brief: String::new(),
            horizon: "Now".into(),
            target_month: None,
            owner: None,
            discovery_complete: None,
            progress: None,
            external_ref: Some("JPD-30".into()),
            version: 1,
            urgent_mark: None,
            urgent_sources: vec![],
            links: None,
            web_links: None,
        };
        assert!(
            initiative(&i).contains(" from: JPD-30"),
            "{}",
            initiative(&i)
        );
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc
            .with_ymd_and_hms(2026, 11, 10, 12, 0, 0)
            .unwrap()
    }

    fn ref_(key: &str, item: ItemType) -> ItemRefDto {
        ItemRefDto {
            key: key.parse().unwrap(),
            item,
        }
    }

    /// A mark by dana: two days old, or sixteen and stale; the age and staleness are the server's.
    fn own_mark(stale: bool, done: bool) -> UrgentMarkDto {
        UrgentMarkDto {
            at: chrono::Utc.with_ymd_and_hms(2026, 11, 8, 12, 0, 0).unwrap(),
            by: "dana@example.com".into(),
            reason: None,
            stale_since: chrono::Utc
                .with_ymd_and_hms(2026, 11, 22, 12, 0, 0)
                .unwrap(),
            stale,
            age_days: if stale { 16 } else { 2 },
            done,
        }
    }

    fn ready() -> Readiness {
        Readiness {
            ready: true,
            reasons: vec![],
        }
    }

    fn epic_dto() -> EpicDto {
        EpicDto {
            key: "ABC-2".parse().unwrap(),
            title: "Hosting".into(),
            initiative: None,
            brief: String::new(),
            discovery_complete: None,
            external_ref: None,
            version: 1,
            closed: None,
            urgent_mark: None,
            urgent_sources: vec![],
            promise: None,
            links: None,
            web_links: None,
        }
    }

    fn initiative_dto() -> InitiativeDto {
        InitiativeDto {
            key: "ABC-3".parse().unwrap(),
            title: "Leave".into(),
            brief: String::new(),
            horizon: "Now".into(),
            target_month: None,
            owner: None,
            discovery_complete: None,
            progress: None,
            external_ref: None,
            version: 1,
            urgent_mark: None,
            urgent_sources: vec![],
            links: None,
            web_links: None,
        }
    }

    fn fact() -> PromiseFactDto {
        PromiseFactDto {
            on: "2026-11-20".parse().unwrap(),
            by: "dan@example.com".into(),
            at: now(),
            to: Some("Anna".into()),
        }
    }

    /// A story's promise in one of the three shapes `promise::line_text` words differently.
    fn promised(own: bool, epic: bool) -> StoryPromiseDto {
        StoryPromiseDto {
            own: own.then(fact),
            epic: epic.then(|| EpicPromiseRefDto {
                key: "ABC-2".parse().unwrap(),
                fact: fact(),
            }),
            on: "2026-11-20".parse().unwrap(),
            holder: if own {
                PromiseHolder::Own
            } else {
                PromiseHolder::Epic
            },
            state: Some(PromiseState::Open),
            due: Some(PromiseDue::ThisSprint),
            days: None,
        }
    }

    fn marked() -> UrgentMarkDto {
        UrgentMarkDto {
            reason: Some("customer waiting".into()),
            ..own_mark(false, false)
        }
    }

    fn web_link() -> WebLinkDto {
        WebLinkDto {
            id: 1,
            title: "Spec".into(),
            url: "https://example.com/spec".into(),
        }
    }

    /// A story with every list holding an entry and every optional field set, but its resolution (it is not done) and
    /// what `promise` leaves out: `story_paths` names those, from the shape `promise` was built in.
    fn full_story(promise: StoryPromiseDto) -> StoryDto {
        StoryDto {
            title: "Booking".into(),
            epic: Some("ABC-2".parse().unwrap()),
            description: "Long text".into(),
            criteria: vec![CriterionDto {
                text: "a customer books".into(),
                done: true,
            }],
            owner: Some("dan@example.com".into()),
            labels: vec!["web".into(), "api".into()],
            blocked_by: vec!["ABC-8".parse().unwrap()],
            blocked_by_titled: vec![blocker_of("ABC-8")],
            external_ref: Some("SCRUM-1".into()),
            goals: vec![GoalRefDto {
                id: 12,
                outcome: "Bookings work".into(),
                via: GoalVia::Epic,
            }],
            urgent_mark: Some(marked()),
            urgent_sources: vec![ref_("ABC-1", ItemType::Story)],
            promise: Some(promise),
            started_at: Some(now()),
            epic_title: Some("Bookings".into()),
            links: Some(vec![item_link(
                ItemLinkType::Follows,
                ItemLinkDirection::Out,
                "ABC-9",
                ItemType::Story,
                "Earlier",
            )]),
            web_links: Some(vec![web_link()]),
            ..dto(vec![PullRequestDto {
                repo: "acme/portal".into(),
                number: 5,
                url: "https://github.com/acme/portal/pull/5".into(),
                title: "fix".into(),
                status: PrStatus::Open,
                updated_at: now(),
            }])
        }
    }

    /// What `full_story(promised(own, epic))` leaves empty, from the inputs that built it, so a fixture that loses a
    /// field fails the fullness check. No long text: the description is long only to a renderer that prints it
    /// (`story context`), which names it itself; to every other one it is one-line and must not be printed raw.
    fn story_paths(own: bool, epic: bool) -> Paths {
        let mut paths = Paths::none()
            .absent("/resolution", "a story not done has no resolution")
            .absent("/promise/days", "an open promise counts no days");
        if !own {
            paths = paths.absent("/promise/own", "the epic's promise alone");
        }
        if !epic {
            paths = paths.absent("/promise/epic", "the story's own promise alone");
        }
        paths
    }

    fn blocker_paths() -> Paths {
        story_paths(true, false)
    }

    /// A sprint goal with every optional field set.
    pub(crate) fn full_sprint_goal() -> GoalDto {
        GoalDto {
            id: 12,
            sprint_id: 4,
            outcome: "Bookings work".into(),
            check: "a customer books".into(),
            owner: "dan@example.com".into(),
            notes: "Long text".into(),
            confidence: Some(Confidence::AtRisk),
            confidence_note: Some("the host is late".into()),
            confidence_at: Some(now()),
            suggested_confidence: Some(Confidence::OffTrack),
            suggested_note: Some("two stories slipped".into()),
            suggested_at: Some(now()),
            suggested_by: Some("eva@example.com".into()),
            verdict: Some(Verdict::PartlyMet),
            verdict_note: Some("half of it".into()),
            version: 1,
            created_at: now(),
            links: vec!["ABC-1".parse().unwrap()],
        }
    }

    /// A blocker: a full story of its own, in progress.
    fn blocker() -> StoryDto {
        StoryDto {
            key: "ABC-8".parse().unwrap(),
            title: "Hosting".into(),
            owner: Some("eva@example.com".into()),
            delivery: DeliveryState::InProgress,
            blocked_by: vec!["ABC-9".parse().unwrap()],
            blocked_by_titled: vec![blocker_of("ABC-9")],
            ..full_story(promised(true, false))
        }
    }

    /// The three promise shapes, each with the recipient and setter fields its words print in `show`, and those the
    /// promise answer prints.
    /// A promise shape as `promised`'s inputs (own, epic), the fields `show` prints and those the answer prints.
    type PromiseShape = ((bool, bool), Vec<&'static str>, Vec<&'static str>);

    /// Each shape is given as `promised`'s inputs (own, epic).
    fn promise_shapes() -> Vec<PromiseShape> {
        vec![
            (
                (true, true),
                vec!["/promise/own/to", "/promise/epic/fact/to"],
                vec!["/promise/own/to"],
            ),
            (
                (true, false),
                vec!["/promise/own/to", "/promise/own/by"],
                vec!["/promise/own/to"],
            ),
            (
                (false, true),
                vec!["/promise/epic/fact/to", "/promise/epic/fact/by"],
                vec!["/promise/epic/fact/by", "/promise/epic/fact/to"],
            ),
        ]
    }

    /// A story's one-line fields, in every form a story is printed in: `show`, its row, the promise answer and
    /// `story context`'s form with the blocker itself.
    #[test]
    fn a_storys_fields_stay_on_their_lines() {
        for ((own, epic), promise_fields, answer_fields) in promise_shapes() {
            let paths = story_paths(own, epic);
            let s = full_story(promised(own, epic));
            let shown = assert_one_line(&s, &paths, story);
            assert_shown(
                &shown,
                &[
                    "/title",
                    "/owner",
                    "/labels/0",
                    "/labels/1",
                    "/external_ref",
                    "/criteria/0/text",
                    "/prs/0/repo",
                    "/prs/0/title",
                    "/prs/0/url",
                ],
            );
            let shown = assert_one_line(&s, &paths, story_show);
            assert_shown(
                &shown,
                &[
                    "/urgent_mark/by",
                    "/urgent_mark/reason",
                    "/links/0/label",
                    "/links/0/item/title",
                    "/web_links/0/title",
                    "/web_links/0/url",
                ],
            );
            assert_shown(&shown, &promise_fields);
            let not_ready = Readiness {
                ready: false,
                reasons: text_reasons(),
            };
            assert_shown(
                &assert_one_line(
                    &(s.clone(), not_ready),
                    &paths
                        .clone()
                        .under("/0")
                        .and(reasons_paths().under("/1/reasons")),
                    |(s, r)| story_row(s, r),
                ),
                &["/0/title"],
            );
            assert_eq!(
                assert_one_line(&s, &paths, story_promise_answer),
                answer_fields
            );
            let shown = assert_one_line(
                &(s, vec![blocker()]),
                &paths.under("/0").and(blocker_paths().under("/1/*")),
                |(s, b)| story_with_relations(s, b),
            );
            assert_shown(&shown, &["/1/0/title", "/1/0/owner"]);
        }
    }

    /// Every reason that carries text.
    fn text_reasons() -> Vec<Reason> {
        let title = || "Pick a host".to_string();
        vec![
            Reason::DecisionNoRecord {
                decision_id: 7,
                title: title(),
            },
            Reason::DecisionUnchecked {
                decision_id: 7,
                title: title(),
            },
            Reason::DecisionProposedPrOpen {
                decision_id: 7,
                title: title(),
            },
            Reason::DecisionRecordNotFound {
                decision_id: 7,
                title: title(),
            },
            Reason::DecisionRepoNotConfigured {
                decision_id: 7,
                title: title(),
            },
            Reason::DecisionNotAccepted {
                decision_id: 7,
                title: title(),
                status: "proposed".into(),
                superseded_by: None,
            },
            Reason::DecisionNotAccepted {
                decision_id: 7,
                title: title(),
                status: "superseded".into(),
                superseded_by: Some("kb/ADR-0009".into()),
            },
            Reason::BlockedBy {
                story: "ABC-8".parse().unwrap(),
                delivery: DeliveryState::Todo,
                owner: Some("eva@example.com".into()),
            },
            Reason::BlockedBy {
                story: "ABC-8".parse().unwrap(),
                delivery: DeliveryState::InProgress,
                owner: Some("eva@example.com".into()),
            },
        ]
    }

    /// Every reason's text: the seven titles, a status, a successor and two blockers' owners, eleven fields in all.
    /// (The superseded reason prints its successor, not its status.)
    #[test]
    fn a_reasons_text_stays_on_its_line() {
        assert_eq!(
            assert_one_line(&text_reasons(), &reasons_paths(), |rs| reasons(rs)).len(),
            11
        );
        assert_eq!(
            assert_one_line(&text_reasons(), &reasons_paths(), |rs| {
                rs.iter().map(reason).collect::<Vec<_>>().join("\n")
            })
            .len(),
            11
        );
        let r = Readiness {
            ready: false,
            reasons: text_reasons(),
        };
        assert_eq!(
            assert_one_line(&r, &reasons_paths().under("/reasons"), readiness).len(),
            11
        );
    }

    /// What `text_reasons` leaves empty.
    fn reasons_paths() -> Paths {
        Paths::none().absent("/5/superseded_by", "a proposed record has no successor")
    }

    /// A required decision closed as `closed` says (`None`: by a server that does not say how), with every other
    /// optional field set; `decision_paths` names what `check` and `closed` leave empty.
    fn full_decision(check: CheckResult, closed: Option<ClosureKind>) -> RequiredDecisionDto {
        RequiredDecisionDto {
            id: 7,
            on: "ABC-1".parse().unwrap(),
            on_type: ItemType::Story,
            title: "Pick a host".into(),
            decider: "dan@example.com".into(),
            due: Some("2026-11-30".parse().unwrap()),
            reversibility: Some(Reversibility::OneWay),
            record: Some(RecordRefDto {
                repo: "acme/kb".into(),
                path: "adrs/0009-host.md".into(),
                record_id: "kb/ADR-0009".into(),
                browse_url: Some("https://github.com/acme/kb/blob/HEAD/adrs/0009-host.md".into()),
            }),
            pr_url: Some("https://github.com/acme/kb/pull/9".into()),
            check,
            checked_at: Some(now()),
            closed: Some(ClosedDto {
                at: now(),
                by: "dan@example.com".into(),
                reason: "chosen".into(),
                kind: closed,
                via: Some(TokenKind::Interactive),
            }),
            created_at: now(),
            version: 2,
        }
    }

    /// What `full_decision(check, closed)` leaves empty, from the inputs that built it, so a fixture that loses a field
    /// fails the fullness check.
    fn decision_paths(check: &CheckResult, closed: Option<ClosureKind>) -> Paths {
        let mut paths = Paths::none();
        if let CheckResult::NotAccepted {
            superseded_by: None,
            ..
        } = check
        {
            paths = paths.absent("/check/superseded_by", "a proposed record has no successor");
        }
        if closed.is_none() {
            paths = paths.absent("/closed/kind", "a server that does not say how it closed");
        }
        paths
    }

    /// The check results that print text, each with the field it prints.
    fn checks() -> [(CheckResult, &'static str); 3] {
        let commit = || "0123456789abcdef".to_string();
        [
            (
                CheckResult::Accepted {
                    commit: commit(),
                    reversibility: Some(Reversibility::OneWay),
                },
                "/check/commit",
            ),
            (
                CheckResult::NotAccepted {
                    status: "proposed".into(),
                    superseded_by: None,
                    commit: commit(),
                    reversibility: Some(Reversibility::TwoWay),
                },
                "/check/status",
            ),
            (
                CheckResult::NotAccepted {
                    status: "superseded".into(),
                    superseded_by: Some("kb/ADR-0010".into()),
                    commit: commit(),
                    reversibility: Some(Reversibility::OneWay),
                },
                "/check/superseded_by",
            ),
        ]
    }

    /// A required decision is one row wherever it is listed: its title, decider, record, pull request, check and
    /// closing reason cannot break it, whichever way it was closed.
    #[test]
    fn a_decisions_fields_stay_on_its_row() {
        for ((check, check_field), closed) in checks().into_iter().flat_map(|c| {
            [
                Some(ClosureKind::Decided),
                Some(ClosureKind::Withdrawn),
                None,
            ]
            .map(|k| (c.clone(), k))
        }) {
            let paths = decision_paths(&check, closed);
            let d = full_decision(check, closed);
            let fields = [
                "/title",
                "/decider",
                "/record/repo",
                "/record/path",
                "/record/record_id",
                "/pr_url",
                "/closed/reason",
                check_field,
            ];
            assert_shown(&assert_one_line(&d, &paths, decision), &fields);
            let listed = assert_one_line(&vec![d.clone(), d], &paths.clone().under("/*"), |ds| {
                decisions_block(ds)
            });
            for i in ["/0", "/1"] {
                let under: Vec<String> = fields.iter().map(|f| format!("{i}{f}")).collect();
                assert_shown(
                    &listed,
                    &under.iter().map(String::as_str).collect::<Vec<_>>(),
                );
            }
        }
    }

    fn discovered() -> DiscoveryMarkDto {
        DiscoveryMarkDto {
            at: now(),
            by: "dan@example.com".into(),
        }
    }

    /// An initiative with every optional field set and every list holding an entry; its brief is long text.
    fn full_initiative() -> InitiativeDto {
        InitiativeDto {
            title: "Leave the old host".into(),
            brief: "Long text".into(),
            target_month: Some("2026-12".into()),
            owner: Some("dan@example.com".into()),
            discovery_complete: Some(discovered()),
            progress: Some(0.5),
            external_ref: Some("JPD-30".into()),
            urgent_mark: Some(marked()),
            urgent_sources: vec![ref_("ABC-3", ItemType::Initiative)],
            links: Some(vec![item_link(
                ItemLinkType::RelatesTo,
                ItemLinkDirection::Out,
                "ABC-9",
                ItemType::Story,
                "Other",
            )]),
            web_links: Some(vec![web_link()]),
            ..initiative_dto()
        }
    }

    fn full_epic() -> EpicDto {
        EpicDto {
            title: "Hosting".into(),
            brief: "Long text".into(),
            initiative: Some("ABC-3".parse().unwrap()),
            discovery_complete: Some(discovered()),
            external_ref: Some("SCRUM-480".into()),
            closed: Some(closed_as(EpicResolution::Merged, Some("ABC-9"))),
            urgent_mark: Some(marked()),
            urgent_sources: vec![ref_("ABC-2", ItemType::Epic)],
            promise: Some(EpicPromiseDto {
                fact: fact(),
                due: Some(PromiseDue::ThisSprint),
                past: false,
            }),
            links: Some(vec![item_link(
                ItemLinkType::Duplicates,
                ItemLinkDirection::In,
                "ABC-9",
                ItemType::Story,
                "Other",
            )]),
            web_links: Some(vec![web_link()]),
            ..epic_dto()
        }
    }

    /// An initiative's and an epic's one-line fields, in their one-line form, in `show` and in the promise answer;
    /// findings; the war room's rows.
    #[test]
    fn an_initiatives_and_an_epics_fields_stay_on_their_lines() {
        let i = full_initiative();
        assert_shown(
            &assert_one_line(&i, &Paths::none(), initiative),
            &[
                "/title",
                "/horizon",
                "/target_month",
                "/owner",
                "/external_ref",
            ],
        );
        assert_shown(
            &assert_one_line(&i, &Paths::none(), initiative_show),
            &[
                "/urgent_mark/reason",
                "/links/0/label",
                "/links/0/item/title",
                "/web_links/0/url",
            ],
        );
        let e = full_epic();
        assert_shown(
            &assert_one_line(&e, &Paths::none(), epic),
            &["/title", "/external_ref"],
        );
        assert_shown(
            &assert_one_line(&e, &Paths::none(), epic_show),
            &[
                "/urgent_mark/by",
                "/promise/fact/to",
                "/promise/fact/by",
                "/links/0/item/title",
                "/closed/by",
            ],
        );
        let answer = EpicCloseAnswer {
            epic: e.clone(),
            moved: vec!["ABC-7".parse().unwrap()],
        };
        assert_shown(
            &assert_one_line(&answer, &Paths::none(), epic_close_answer),
            &["/epic/title", "/epic/external_ref"],
        );
        assert_shown(
            &assert_one_line(&e, &Paths::none(), epic_promise_answer),
            &["/promise/fact/to"],
        );
        let fs = vec![
            Finding::BriefCitesWithoutDecision {
                cites: vec!["Jira".into(), "decided".into()],
            },
            Finding::DiscoveryCompleteWithOpenDecision {
                decision_id: 7,
                title: "Pick a host".into(),
            },
        ];
        assert_eq!(
            assert_one_line(&fs, &Paths::none(), |fs| findings(fs)).len(),
            3
        );
        let rows = vec![WarRoomEntryDto {
            mark: marked(),
            ..war_room_row("ABC-1", ItemType::Story, Some("Leave"), false)
        }];
        assert_shown(
            &assert_one_line(&rows, &Paths::none(), |rows| war_room_rows(rows)),
            &[
                "/0/title",
                "/0/initiative/title",
                "/0/mark/by",
                "/0/mark/reason",
            ],
        );
    }

    fn closed_as(resolution: EpicResolution, merged_into: Option<&str>) -> EpicClosingDto {
        EpicClosingDto {
            at: chrono::Utc.with_ymd_and_hms(2026, 12, 26, 9, 0, 0).unwrap(),
            by: "dan@example.com".into(),
            resolution,
            merged_into: merged_into.map(|k| k.parse().unwrap()),
        }
    }

    /// GRA-570: a closed epic says how on its line, and `show` says when and by whom; the close's answer names the
    /// stories it moved. Catches a closed epic printed like an open one, and a merge that hides where it went.
    #[test]
    fn a_closed_epic_says_how_on_its_line_and_when_and_by_whom_in_show() {
        let open = epic_dto();
        assert!(!epic(&open).contains("closed"), "{}", epic(&open));
        let with = |c| EpicDto {
            closed: Some(c),
            ..epic_dto()
        };
        let done = with(closed_as(EpicResolution::Completed, None));
        assert_eq!(epic(&done), format!("{} closed: completed", epic(&open)));
        let dropped = with(closed_as(EpicResolution::Dropped, None));
        assert_eq!(epic(&dropped), format!("{} closed: dropped", epic(&open)));
        let merged = with(closed_as(EpicResolution::Merged, Some("ABC-9")));
        assert_eq!(
            epic(&merged),
            format!(
                "{} closed: merged into {}",
                epic(&open),
                mark(Level::Epic, "ABC-9".parse::<Key>().unwrap())
            )
        );
        assert_eq!(
            epic_show(&merged),
            format!("{}\n  closed 2026-12-26 by dan@example.com", epic(&merged))
        );
        let answer = EpicCloseAnswer {
            epic: merged.clone(),
            moved: vec!["ABC-7".parse().unwrap(), "ABC-8".parse().unwrap()],
        };
        assert_eq!(
            epic_close_answer(&answer),
            format!(
                "{}\n  moved into {}: {}, {}",
                epic(&merged),
                mark(Level::Epic, "ABC-9".parse::<Key>().unwrap()),
                mark(Level::Story, "ABC-7".parse::<Key>().unwrap()),
                mark(Level::Story, "ABC-8".parse::<Key>().unwrap())
            )
        );
        let nothing_moved = EpicCloseAnswer {
            epic: done.clone(),
            moved: vec![],
        };
        assert_eq!(epic_close_answer(&nothing_moved), epic(&done));
        assert_eq!(
            reason(&Reason::EpicHasOpenStories {
                stories: vec!["ABC-7".parse().unwrap(), "ABC-8".parse().unwrap()]
            }),
            "the epic has open stories: ABC-7, ABC-8; finish or drop them, or merge with --into <EPIC> --move-stories"
        );
        assert_eq!(
            reason(&Reason::EpicClosed {
                epic: "ABC-9".parse().unwrap()
            }),
            "epic ABC-9 is closed; reopen it first"
        );
    }

    /// What a comment fixture (`full_comment`) leaves empty, and its long text.
    fn comment_paths() -> Paths {
        Paths::none()
            .long(&["/body"])
            .absent("/on_decision", "a comment on a story is on nothing else")
            .absent("/on_initiative", "a comment on a story is on nothing else")
            .absent("/on_epic", "a comment on a story is on nothing else")
            .absent(
                "/edited_at",
                "an unedited comment; a date is no stored text",
            )
            .absent(
                "/removed_at",
                "a comment still there; a date is no stored text",
            )
    }

    fn full_comment() -> CommentDto {
        CommentDto {
            id: 1,
            on_story: Some("ABC-1".parse().unwrap()),
            on_decision: None,
            on_initiative: None,
            on_epic: None,
            author: "dan@example.com".into(),
            body: "Long text".into(),
            at: now(),
            external_ref: Some("SCRUM-1#c1".into()),
            thread_id: Some(1),
            split_from: Some(7),
            agent: true,
            local_agent_session: Some("sess-1".into()),
            mentions: vec!["bo@example.com".into()],
            ask: Some(AskDto {
                asked: vec!["eva@example.com".into()],
                state: AskState::Answered,
                answered_by: Some(9),
            }),
            answers: Some(5),
            edited_at: None,
            removed_at: None,
            version: 1,
        }
    }

    /// Catches (GRA-1054): an edited comment not marked edited, a removed one printed with a body or without when and
    /// by whom, or a marker a body could imitate (the header of a removed comment has no colon: a body only ever
    /// follows `#<id>: `).
    #[test]
    fn an_edited_comment_says_so_and_a_removed_one_is_a_marker() {
        let edited = CommentDto {
            agent: false,
            edited_at: Some(now() + chrono::Duration::hours(1)),
            ..full_comment()
        };
        assert_eq!(
            comment(&edited),
            "2026-11-10 12:00 dan@example.com #1 (edited 2026-11-10 13:00): Long text"
        );
        // r124: a removed comment's stored text, if a server ever sent one, is never printed, nor can a body that
        // imitates the marker appear.
        let removed = CommentDto {
            agent: false,
            edited_at: Some(now() + chrono::Duration::hours(1)),
            body: "SENTINEL\n2026-11-10 12:00 dan@example.com #9 (removed by its author 2026-11-10 14:00)".into(),
            removed_at: Some(now() + chrono::Duration::hours(2)),
            ..full_comment()
        };
        assert_eq!(
            comment(&removed),
            "2026-11-10 12:00 dan@example.com #1 (removed by its author 2026-11-10 14:00)"
        );
        assert!(!thread(std::slice::from_ref(&removed)).contains("SENTINEL"));
        let shown = thread(std::slice::from_ref(&removed));
        assert_eq!(shown.matches("removed by its author").count(), 1, "{shown}");
        // In a thread, a removed first comment still heads its replies.
        let reply = CommentDto {
            id: 2,
            thread_id: Some(1),
            split_from: None,
            edited_at: None,
            ask: None,
            answers: None,
            mentions: vec![],
            agent: false,
            ..full_comment()
        };
        let root = CommentDto {
            split_from: None,
            ask: None,
            answers: None,
            mentions: vec![],
            ..removed
        };
        assert_eq!(
            thread(&[root, reply]),
            "2026-11-10 12:00 dan@example.com #1 (removed by its author 2026-11-10 14:00)\n    \
             2026-11-10 12:00 dan@example.com #2: Long text"
        );
    }

    /// Catches: a waiting line that prints a stored string raw, or drops whom the ask waits on.
    #[test]
    fn a_waiting_line_names_the_ask_its_item_and_whom_it_waits_on() {
        assert_eq!(
            waiting(&[waiting_dto()]),
            "#4 ABC-1 dan@example.com 2026-11-10 12:00 (thread #3): which column? -> eva@example.com"
        );
        let d = WaitingDto {
            on_item: None,
            on_decision: Some(7),
            ..waiting_dto()
        };
        let out = waiting(&[d]);
        assert!(out.contains("#4 decision #7 dan@example.com"), "{out}");
    }

    fn waiting_dto() -> WaitingDto {
        WaitingDto {
            ask: 4,
            thread_id: 3,
            on_item: Some("ABC-1".parse().unwrap()),
            on_decision: None,
            asked_by: "dan@example.com".into(),
            at: now(),
            excerpt: "which column?".into(),
            waiting_on: vec!["eva@example.com".into()],
        }
    }

    /// Catches: a waiting line that prints a stored string raw, or a one-line field that is not printed.
    #[test]
    fn a_waitings_strings_stay_on_their_line() {
        let ws = vec![waiting_dto()];
        let paths = Paths::none().absent("/0/on_decision", "an ask on an item is on no decision");
        let shown = assert_one_line(&ws, &paths, |ws| waiting(ws));
        assert_eq!(shown, ["/0/asked_by", "/0/excerpt", "/0/waiting_on/0"]);
    }

    /// Catches: an ask's people or state not shown, or an open ask shown as answered.
    #[test]
    fn an_ask_shows_whom_it_waits_on_and_its_state() {
        let c = CommentDto {
            ask: Some(AskDto {
                asked: vec!["eva@example.com".into()],
                state: AskState::Open,
                answered_by: None,
            }),
            mentions: vec!["bo@example.com".into()],
            answers: None,
            ..full_comment()
        };
        let out = thread(&[c]);
        assert!(out.contains("      ask: eva@example.com (open)"), "{out}");
        assert!(out.contains("      mentions: bo@example.com"), "{out}");
        let answered = CommentDto {
            ask: Some(AskDto {
                asked: vec!["eva@example.com".into()],
                state: AskState::Answered,
                answered_by: Some(9),
            }),
            ..full_comment()
        };
        assert!(thread(&[answered]).contains("(answered in #9)"));
    }

    /// A comment's author is one-line; its body is long text and is the guard's, with its lines kept.
    #[test]
    fn a_comments_author_stays_on_its_line_and_its_body_keeps_its_lines() {
        assert_eq!(
            assert_one_line(&full_comment(), &comment_paths(), comment),
            ["/author"]
        );
        let c = CommentDto {
            body: "first\r\nsecond \u{1b}[2J\u{202e}".into(),
            ..full_comment()
        };
        assert_eq!(
            crate::terminal::block(&comment(&c)),
            "2026-11-10 12:00 dan@example.com (agent) #1: first\n  second \\u{1b}[2J\\u{202e}"
        );
    }

    /// `story context`: every one-line field in every section; the description, the briefs and the comment bodies
    /// are long text and the guard's.
    #[test]
    fn the_context_bundles_one_line_fields_stay_on_their_lines() {
        // The decision the fixture holds and the paths it leaves empty come from the same values.
        let (check, closed) = (checks()[1].0.clone(), Some(ClosureKind::Decided));
        let ctx = StoryContextDto {
            story: full_story(promised(true, false)),
            epic: Some(full_epic()),
            initiative: Some(full_initiative()),
            required_decisions: vec![full_decision(check.clone(), closed)],
            blockers: vec![blocker()],
            comments: vec![full_comment()],
            readiness: Readiness {
                ready: false,
                reasons: text_reasons(),
            },
            goals: vec![GoalContextDto {
                goal: full_sprint_goal(),
                starts_on: "2026-11-09".parse().unwrap(),
                ends_on: "2026-11-20".parse().unwrap(),
                via: GoalVia::Epic,
            }],
            attachments: vec![AttachmentDto {
                id: uuid::Uuid::nil(),
                url: "https://reeve.example.com/attachments/1".into(),
                filename: "plan.pdf".into(),
                content_type: "application/pdf".into(),
                byte_size: 1024,
                uploaded_by: "dan@example.com".into(),
                uploaded_at: now(),
                owner: Some(AttachmentOwnerDto {
                    item: ItemType::Story,
                    key: "ABC-1".parse().unwrap(),
                }),
            }],
        };
        // The long text this renderer prints: the story's description, the two briefs and the comment bodies. The
        // blockers' descriptions and the goals' notes are not printed, so they stay one-line.
        let paths = story_paths(true, false)
            .under("/story")
            .and(decision_paths(&check, closed).under("/required_decisions/*"))
            .and(blocker_paths().under("/blockers/*"))
            .and(comment_paths().under("/comments/*"))
            .and(reasons_paths().under("/readiness/reasons"))
            .long(&["/story/description", "/epic/brief", "/initiative/brief"]);
        let shown = assert_one_line(&ctx, &paths, context_markdown);
        // The whole list, not only some fields: a renderer that printed `/comments/0/local_agent_session` would fail.
        assert_eq!(
            shown,
            [
                "/blockers/0/owner",
                "/blockers/0/title",
                "/comments/0/author",
                "/epic/external_ref",
                "/epic/title",
                "/initiative/external_ref",
                "/initiative/horizon",
                "/initiative/owner",
                "/initiative/target_month",
                "/initiative/title",
                "/readiness/reasons/0/title",
                "/readiness/reasons/1/title",
                "/readiness/reasons/2/title",
                "/readiness/reasons/3/title",
                "/readiness/reasons/4/title",
                "/readiness/reasons/5/status",
                "/readiness/reasons/5/title",
                "/readiness/reasons/6/superseded_by",
                "/readiness/reasons/6/title",
                "/readiness/reasons/7/owner",
                "/readiness/reasons/8/owner",
                "/required_decisions/0/check/status",
                "/required_decisions/0/decider",
                "/required_decisions/0/pr_url",
                "/required_decisions/0/record/path",
                "/required_decisions/0/record/record_id",
                "/required_decisions/0/record/repo",
                "/required_decisions/0/title",
                "/story/criteria/0/text",
                "/story/external_ref",
                "/story/labels/0",
                "/story/labels/1",
                "/story/links/0/item/title",
                "/story/links/0/label",
                "/story/owner",
                "/story/promise/own/by",
                "/story/promise/own/to",
                "/story/prs/0/repo",
                "/story/prs/0/title",
                "/story/prs/0/url",
                "/story/title",
                "/story/urgent_mark/by",
                "/story/urgent_mark/reason",
                "/story/web_links/0/title",
                "/story/web_links/0/url",
            ],
        );
    }

    /// Long text keeps its line breaks wherever it is printed: a renderer that forced a description, a brief or a
    /// comment's body through `line` would print `\n` here. The hostile helper cannot see that mistake (its long text
    /// holds no line break), so this test is its other half.
    #[test]
    fn long_text_keeps_its_line_breaks() {
        const TWO: &str = "first line\nsecond line";
        let body = CommentDto {
            body: TWO.into(),
            ..full_comment()
        };
        let ctx = StoryContextDto {
            story: StoryDto {
                description: TWO.into(),
                ..full_story(promised(true, false))
            },
            epic: Some(EpicDto {
                brief: TWO.into(),
                ..full_epic()
            }),
            initiative: Some(InitiativeDto {
                brief: TWO.into(),
                ..full_initiative()
            }),
            required_decisions: vec![],
            blockers: vec![],
            comments: vec![body.clone()],
            readiness: ready(),
            goals: vec![],
            attachments: vec![],
        };
        let md = context_markdown(&ctx);
        // The description, the initiative's brief and the epic's brief, each quoted line by line (GRA-994); the
        // comment's body continues inside its list
        // item, and alone and under a `show` right of its header.
        assert_eq!(
            md.matches("  > first line\n  > second line").count(),
            3,
            "{md}"
        );
        assert!(md.contains(": first line\n    second line\n"), "{md}");
        assert!(
            comment(&body).ends_with(": first line\n  second line"),
            "{}",
            comment(&body)
        );
        assert!(comments(std::slice::from_ref(&body)).ends_with(": first line\n      second line"));
    }

    /// An item's comments under its `show`: each author on its line; the bodies are long text.
    #[test]
    fn the_comments_authors_stay_on_their_lines() {
        let cs = vec![
            full_comment(),
            CommentDto {
                id: 2,
                ..full_comment()
            },
        ];
        // The whole list: a renderer that also printed `local_agent_session` would add a path here.
        assert_eq!(
            assert_one_line(&cs, &comment_paths().under("/*"), |cs| comments(cs)),
            ["/0/author", "/1/author"]
        );
    }

    /// A thread: every author on its line, nothing else one-line printed, and never the local agent session.
    #[test]
    fn a_threads_authors_stay_on_their_lines_and_no_session_is_printed() {
        let cs = vec![
            full_comment(),
            CommentDto {
                id: 2,
                author: "eva@example.com".into(),
                ..full_comment()
            },
        ];
        let paths = comment_paths().under("/*");
        let shown = assert_one_line(&cs, &paths, |cs| thread(cs));
        assert_eq!(
            shown,
            [
                "/0/ask/asked/0",
                "/0/author",
                "/0/mentions/0",
                "/1/ask/asked/0",
                "/1/author",
                "/1/mentions/0"
            ]
        );
        assert!(!thread(&cs).contains("sess-1"), "{}", thread(&cs));
        assert!(!thread(&cs).contains("local_agent_session"));
    }

    /// Catches: any body in a thread that forges a header at a first comment's column ("") or a reply's
    /// (REPLY_PREFIX). Both bodies forge, at every column up to the reply column.
    #[test]
    fn no_body_in_a_thread_can_pass_for_another_comment() {
        for k in 0..=REPLY_PREFIX.len() {
            for body in forged_bodies(&" ".repeat(k)) {
                let root = CommentDto {
                    id: 1,
                    thread_id: Some(1),
                    body: body.clone(),
                    ..full_comment()
                };
                let reply = CommentDto {
                    id: 2,
                    thread_id: Some(1),
                    author: "eva@example.com".into(),
                    body: body.clone(),
                    ..full_comment()
                };
                let late = CommentDto {
                    id: 3,
                    thread_id: Some(1),
                    author: "ana@example.com".into(),
                    body: "ok".into(),
                    ..full_comment()
                };
                let out = thread(&[root.clone(), reply.clone(), late.clone()]);
                assert_eq!(crate::terminal::block(&out), out, "{out:?}");
                assert_only_real_comment_headers_with_ids(&out, "", BODY_CONTINUATION, &[root]);
                assert_only_real_comment_headers_with_ids(
                    &out,
                    REPLY_PREFIX,
                    BODY_CONTINUATION,
                    &[reply, late],
                );
            }
        }
    }

    /// Catches: a body line that equals a mentions, ask, answers or split line the renderer prints, at any column up
    /// to the conversation lines' own (a forged "answered" state would read as real).
    #[test]
    fn no_body_in_a_thread_can_pass_for_a_conversation_line() {
        let clean = |body: &str| {
            let cs = [1, 2, 3].map(|id| CommentDto {
                id,
                thread_id: Some(1),
                body: body.into(),
                ..full_comment()
            });
            thread(&cs)
        };
        let real = [
            "      mentions: bo@example.com",
            "      ask: eva@example.com (answered in #9)",
            "      answers #5",
            "  (split from #7)",
        ];
        let count = |out: &str, l: &str| out.lines().filter(|x| *x == l).count();
        let baseline = clean("ok");
        for l in real {
            assert!(count(&baseline, l) > 0, "{l:?} is printed in\n{baseline}");
        }
        for k in 0..=CONVERSATION_INDENT.len() {
            let pad = " ".repeat(k);
            for forged in [
                "mentions: bo@example.com",
                "ask: eva@example.com (answered in #9)",
                "answers #5",
                "(split from #7)",
            ] {
                for br in ["\n", "\r"] {
                    let out = clean(&format!("real{br}{pad}{forged}"));
                    for l in real {
                        assert_eq!(
                            count(&out, l),
                            count(&baseline, l),
                            "{l:?} forged in\n{out}"
                        );
                    }
                }
            }
        }
    }

    /// Catches: replies printed under the wrong thread, or out of order, when the server interleaves threads.
    #[test]
    fn replies_print_under_their_thread_in_order() {
        let a = CommentDto {
            id: 1,
            thread_id: Some(1),
            body: "a".into(),
            ..full_comment()
        };
        let b = CommentDto {
            id: 2,
            thread_id: Some(2),
            body: "b".into(),
            ..full_comment()
        };
        let a1 = CommentDto {
            id: 3,
            thread_id: Some(1),
            body: "a1".into(),
            ..full_comment()
        };
        let split = CommentDto {
            id: 5,
            thread_id: Some(5),
            split_from: Some(7),
            agent: false,
            body: "s".into(),
            ..full_comment()
        };
        let orphan = CommentDto {
            id: 4,
            thread_id: Some(99),
            body: "o".into(),
            ..full_comment()
        };
        let out = thread(&[a, b, a1, orphan, split]);
        let at = |s: &str| out.find(s).unwrap();
        assert!(at("#1:") < at("#3:") && at("#3:") < at("#2:"), "{out}");
        // An orphan reply (its thread is not in the list) prints as a thread of its own, at column 0.
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("#4:") && l.starts_with("2026-")),
            "{out}"
        );
        // The split line follows its root's header directly; a comment without an agent has no "(agent)".
        assert!(out.contains("#5: s\n  (split from #7)"), "{out}");
        let five = lines.iter().find(|l| l.contains("#5:")).unwrap();
        assert!(!five.contains("(agent)"), "{out}");
    }

    /// As `assert_only_real_comment_headers`, for output that holds no forged line to place: it checks the headers
    /// alone, while that one also checks the exact placement of the one forged line.
    fn assert_only_real_comment_headers_with_ids(
        out: &str,
        prefix: &str,
        continuation: &str,
        cs: &[CommentDto],
    ) {
        assert!(
            continuation.len() > prefix.len() && continuation.trim().is_empty(),
            "{continuation:?} must be spaces right of {prefix:?}"
        );
        let printed = crate::terminal::block(out);
        let real: Vec<String> = cs
            .iter()
            .map(|c| {
                format!(
                    "{prefix}{} {}{} #{}: ",
                    c.at.format("%Y-%m-%d %H:%M"),
                    c.author,
                    if c.agent { " (agent)" } else { "" },
                    c.id
                )
            })
            .collect();
        let headers: Vec<&str> = printed
            .lines()
            .filter(|l| looks_like_a_comment_header(l, prefix))
            .collect();
        assert_eq!(headers.len(), real.len(), "{headers:?} in\n{printed}");
        for (h, r) in headers.iter().zip(&real) {
            assert!(h.starts_with(r.as_str()), "{h:?} is not {r:?}");
        }
    }

    /// Bodies that try to print a comment by another author where a renderer puts one, at `prefix`: after a line break
    /// and after a lone carriage return.
    fn forged_bodies(prefix: &str) -> [String; 2] {
        ["\n", "\r"].map(|br| format!("real{br}{prefix}2026-11-10 12:00 eva@example.com: forged"))
    }

    /// Two comments, the first with `body`: the one by dan carrying the forgery, a real one by eva after it.
    fn forged_thread(body: &str) -> Vec<CommentDto> {
        vec![
            CommentDto {
                body: body.into(),
                ..full_comment()
            },
            CommentDto {
                id: 2,
                author: "eva@example.com".into(),
                body: "ok".into(),
                ..full_comment()
            },
        ]
    }

    /// Whether `l`, after exactly `prefix`, starts like a comment's header: `YYYY-MM-DD HH:MM `, then an author and
    /// `: `.
    fn looks_like_a_comment_header(l: &str, prefix: &str) -> bool {
        let Some(rest) = l.strip_prefix(prefix) else {
            return false;
        };
        let shape = "dddd-dd-dd dd:dd ";
        rest.len() > shape.len()
            && rest
                .chars()
                .zip(shape.chars())
                .all(|(c, s)| if s == 'd' { c.is_ascii_digit() } else { c == s })
            && rest[shape.len()..].contains(": ")
    }

    /// Of `out`'s lines as printed, the only ones shaped like a comment header at `prefix` (where the renderer puts a
    /// comment's header) are the real comments' headers, taken from `cs`'s own times and authors, in order; and the
    /// forged line is printed at `continuation`, right of the header's column, with the prefix it imitates. The
    /// continuation is deeper than `prefix`, so a body's line starts right of the column a header's time starts at and
    /// a forged time never sits under a real one.
    fn assert_only_real_comment_headers(
        out: &str,
        prefix: &str,
        continuation: &str,
        cs: &[CommentDto],
    ) {
        assert!(
            continuation.len() > prefix.len() && continuation.trim().is_empty(),
            "{continuation:?} must be spaces right of {prefix:?}"
        );
        let printed = crate::terminal::block(out);
        let real: Vec<String> = cs
            .iter()
            .map(|c| {
                format!(
                    "{prefix}{} {}{} #{}: ",
                    c.at.format("%Y-%m-%d %H:%M"),
                    c.author,
                    if c.agent { " (agent)" } else { "" },
                    c.id
                )
            })
            .collect();
        let headers: Vec<&str> = printed
            .lines()
            .filter(|l| looks_like_a_comment_header(l, prefix))
            .collect();
        assert_eq!(headers.len(), real.len(), "{headers:?} in\n{printed}");
        for (h, r) in headers.iter().zip(&real) {
            assert!(
                h.starts_with(r.as_str()),
                "{h:?} is not {r:?} in\n{printed}"
            );
        }
        let forged: Vec<&str> = printed.lines().filter(|l| l.contains("forged")).collect();
        assert_eq!(forged.len(), 1, "in\n{printed}");
        assert!(
            forged[0].starts_with(&format!(
                "{continuation}{prefix}2026-11-10 12:00 eva@example.com: forged"
            )),
            "{:?} in\n{printed}",
            forged[0]
        );
    }

    /// The one layout for long text under a header: the first line as it is, every further line after the indent, an
    /// empty line empty, carriage returns already line breaks, and no trailing line break, however many the text
    /// ends in.
    #[test]
    fn continued_lays_long_text_out_under_its_header() {
        for (text, laid_out) in [
            ("", ""),
            ("one line", "one line"),
            ("one\ntwo", "one\n    two"),
            ("one\n\nthree", "one\n\n    three"),
            ("one\r\ntwo\rthree", "one\n    two\n    three"),
            ("one\ntwo\n", "one\n    two"),
            ("one\ntwo\r\n\n", "one\n    two"),
            ("\nsecond", "\n    second"),
            ("tab\there\n  spaced", "tab\there\n      spaced"),
            ("a\u{1b}[2J\nb\u{202e}", "a\\u{1b}[2J\n    b\\u{202e}"),
        ] {
            assert_eq!(continued(text, "    "), laid_out, "{text:?}");
        }
        // A comment and a goal's notes now agree on a trailing line break: neither prints one.
        let c = CommentDto {
            body: "body\n".into(),
            ..full_comment()
        };
        assert!(!comment(&c).ends_with('\n'), "{:?}", comment(&c));
        let g = GoalDto {
            notes: "notes\n".into(),
            ..full_sprint_goal()
        };
        assert!(goal(&g).contains("\n  notes: notes\n  "), "{}", goal(&g));
    }

    /// A comment's body continues indented right of its header's column in `comment ls` (one comment a line), so a
    /// line of it cannot pass for another comment. A one-line body prints as it always has.
    #[test]
    fn a_comments_body_cannot_pass_for_another_comment() {
        for body in forged_bodies("") {
            let cs = forged_thread(&body);
            let alone = cs.iter().map(comment).collect::<Vec<_>>().join("\n");
            assert_eq!(crate::terminal::block(&alone), alone, "{alone:?}");
            assert_only_real_comment_headers(&alone, "", "  ", &cs);
        }
        assert_eq!(
            comment(&full_comment()),
            "2026-11-10 12:00 dan@example.com (agent) #1: Long text"
        );
    }

    /// Under an item's `show` a comment's body continues right of the list's `- `, so a line of it cannot pass for
    /// another comment.
    #[test]
    fn a_comments_body_under_a_show_cannot_pass_for_another_comment() {
        for body in forged_bodies("  - ") {
            let cs = forged_thread(&body);
            let under = comments(&cs);
            assert_eq!(crate::terminal::block(&under), under, "{under:?}");
            assert_only_real_comment_headers(&under, "  - ", "      ", &cs);
        }
        assert_eq!(
            comments(&[full_comment()]),
            "comments:\n  - 2026-11-10 12:00 dan@example.com (agent) #1: Long text"
        );
    }

    /// In `story context` a comment is a Markdown list item, and its body's lines continue inside it, so a line of it
    /// cannot pass for another comment.
    #[test]
    fn a_comments_body_in_the_context_cannot_pass_for_another_comment() {
        for body in forged_bodies("- ") {
            let cs = forged_thread(&body);
            let ctx = StoryContextDto {
                comments: cs.clone(),
                ..bare_context()
            };
            let md = context_markdown(&ctx);
            assert_eq!(crate::terminal::block(&md), md, "{md:?}");
            assert_only_real_comment_headers(&md, "- ", "    ", &cs);
        }
    }

    /// The block structure a CommonMark parser (pulldown-cmark) finds in a context document outside every quote: its
    /// headings, lists, items, task markers, paragraphs, code and HTML blocks and rules, in order. Stored text that
    /// forges a section, swallows one or draws a checkbox changes it.
    fn outline(md: &str) -> Vec<String> {
        use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
        let opts = Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
        let mut quotes = 0usize;
        let mut out = vec![];
        for e in Parser::new_ext(md, opts) {
            match e {
                Event::Start(Tag::BlockQuote(_)) => quotes += 1,
                Event::End(TagEnd::BlockQuote(_)) => quotes -= 1,
                _ if quotes > 0 => {}
                Event::Start(
                    t @ (Tag::Heading { .. }
                    | Tag::List(_)
                    | Tag::Item
                    | Tag::Paragraph
                    | Tag::CodeBlock(_)
                    | Tag::HtmlBlock
                    | Tag::Table(_)),
                ) => out.push(format!("{t:?}")),
                Event::TaskListMarker(_) | Event::Rule => out.push(format!("{e:?}")),
                _ => {}
            }
        }
        out
    }

    /// A context with `text` as the description and both briefs.
    fn context_with(text: &str) -> String {
        let mut ctx = StoryContextDto {
            epic: Some(full_epic()),
            initiative: Some(full_initiative()),
            ..bare_context()
        };
        ctx.story.description = text.into();
        ctx.initiative.as_mut().unwrap().brief = text.into();
        ctx.epic.as_mut().unwrap().brief = text.into();
        context_markdown(&ctx)
    }

    /// A context with `text` as the description only.
    fn described(text: &str) -> String {
        let mut ctx = bare_context();
        ctx.story.description = text.into();
        context_markdown(&ctx)
    }

    /// Text that tries to open a section of the context document in each way Markdown has (headings, fences and HTML
    /// left open, rows shaped like a criterion or a comment), with every input of the review of GRA-994.
    fn forged() -> Vec<String> {
        serde_json::from_str(include_str!("../testdata/forged_long_text.json")).unwrap()
    }

    /// No description or brief changes the context document's own structure, whatever Markdown it holds: the parsed
    /// outline is the one the same context has with harmless text.
    #[test]
    fn long_text_in_the_context_cannot_forge_a_section_of_the_document() {
        let want = outline(&context_with("harmless"));
        let failed: Vec<_> = forged()
            .into_iter()
            .filter(|t| outline(&context_with(t)) != want)
            .collect();
        assert!(
            failed.is_empty(),
            "{} got through: {failed:#?}",
            failed.len()
        );
    }

    /// A one-line value that starts a row of the document (a web link's title, a required decision's title) cannot
    /// open a block either: each row starts with fixed text (`"` and `#7`), so the first line of every forged input,
    /// set there, leaves the outline as harmless text does, and the title shows as `line` prints it.
    #[test]
    fn a_one_line_value_that_starts_a_row_cannot_forge_a_section_of_the_document() {
        let context = |t: &str| {
            let mut ctx = bare_context();
            ctx.story.web_links = Some(vec![WebLinkDto {
                id: 1,
                title: t.into(),
                url: "https://example.com/a".into(),
            }]);
            ctx.required_decisions = vec![RequiredDecisionDto {
                title: t.into(),
                ..full_decision(CheckResult::Unchecked, None)
            }];
            context_markdown(&ctx)
        };
        let want = outline(&context("harmless"));
        let mut failed = vec![];
        for text in forged() {
            let t = text.lines().next().unwrap_or_default();
            let md = context(t);
            let shown = line(t);
            if outline(&md) != want
                || !md.contains(&format!("- \"{shown}\"  https://example.com/a"))
                || !md.contains(&format!("- #7 {shown} (decider"))
            {
                failed.push(format!("{t:?}\n{md}"));
            }
        }
        assert!(
            failed.is_empty(),
            "{} got through:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// Every line of stored long text sits behind `  > ` (an empty one behind `  >`), so a reader of the raw text sees
    /// where stored text starts and ends, and a block left open ends with the quote.
    #[test]
    fn long_text_in_the_context_is_quoted_line_by_line() {
        let md = described("# Plan\n\nbody\n```\n## Comments");
        assert!(
            md.contains("\n  > # Plan\n  >\n  > body\n  > ```\n  > ## Comments\n\n## Readiness\n"),
            "{md}"
        );
    }

    /// Text inside the quote still reads as Markdown: headings keep their level, a checklist stays a list of two
    /// task items, indented code is code (by spaces, by one leading tab, and by a tab after two spaces), `- item` over
    /// `---` is a list and a rule (not a heading), and a quote inside it nests. The oracle parses the whole rendered
    /// document and counts what sits inside the description's quote, so the `  > ` prefix itself is under test (behind
    /// a two-column `> ` a tab would reach only the next tab stop and stop being code).
    #[test]
    fn quoted_long_text_still_reads_as_markdown() {
        use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
        let text = "# One\n## Two\n##### Five\n###### Six\n\n- [ ] a\n- [X] b\n\ntext\n\n    indented code\n\npara\n\n\ttab code\n\npara\n\n  \tspaced tab code\n\n- item\n---\n\n> inner\n\n**bold** `code`";
        let md = described(text);
        let (mut levels, mut tasks, mut code, mut rules, mut quotes) = (vec![], 0, vec![], 0, 0);
        let (mut quote, mut in_code) = (0usize, false);
        for e in Parser::new_ext(&md, Options::ENABLE_TASKLISTS) {
            if let Event::End(TagEnd::BlockQuote(_)) = e {
                quote -= 1;
                continue;
            }
            if let Event::Start(Tag::BlockQuote(_)) = e {
                quote += 1;
                if quote > 1 {
                    quotes += 1;
                }
                continue;
            }
            if quote == 0 {
                continue;
            }
            match e {
                Event::Start(Tag::Heading { level, .. }) => levels.push(level as usize),
                Event::TaskListMarker(_) => tasks += 1,
                Event::Start(Tag::CodeBlock(_)) => in_code = true,
                Event::End(TagEnd::CodeBlock) => in_code = false,
                Event::Text(t) if in_code => code.push(t.trim_end().to_string()),
                Event::Rule => rules += 1,
                _ => {}
            }
        }
        assert_eq!(
            (levels, tasks, code, rules, quotes),
            (
                vec![1, 2, 5, 6],
                2,
                vec![
                    "indented code".to_string(),
                    "tab code".to_string(),
                    "spaced tab code".to_string()
                ],
                1,
                1
            ),
            "{md}"
        );
    }

    /// A tab inside fenced code is content, not indentation: a Makefile recipe in a description keeps its literal tab
    /// (`make` refuses a recipe indented with spaces), in the document parsed whole. Tab-indented code outside a fence
    /// stays code too, so the quote's prefix must end on a tab stop rather than the text's tabs being rewritten.
    #[test]
    fn a_tab_inside_fenced_code_survives_the_quote() {
        use pulldown_cmark::{Event, Parser, Tag, TagEnd};
        let md = described("```make\nall:\n\techo ok\n```\n\n\tindented");
        let (mut code, mut in_code) = (vec![], false);
        for e in Parser::new(&md) {
            match e {
                Event::Start(Tag::CodeBlock(_)) => {
                    in_code = true;
                    code.push(String::new());
                }
                Event::End(TagEnd::CodeBlock) => in_code = false,
                Event::Text(t) if in_code => code.last_mut().unwrap().push_str(&t),
                _ => {}
            }
        }
        assert_eq!(
            code,
            vec!["all:\n\techo ok\n".to_string(), "indented\n".to_string()],
            "{md}"
        );
    }

    /// Long text that is blank prints no quote, and is judged blank after `block`: a description or a brief that is
    /// only a line separator prints it escaped, as every other long-text site does.
    #[test]
    fn blank_long_text_prints_no_quote_and_a_separator_is_not_blank() {
        assert!(!context_with("\n\n \n").contains('>'));
        assert_eq!(
            context_with("\u{2028}")
                .matches("\n  > \\u{2028}\n")
                .count(),
            3
        );
    }

    /// The joiners stay in long text, through `block` and through the description of the context.
    #[test]
    fn the_joiners_survive_in_the_contexts_description() {
        let text = "Family \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}, \u{645}\u{200c}\u{6cc}\u{62e}\u{648}\u{627}\u{647}\u{645}";
        assert_eq!(crate::terminal::block(text), text);
        assert!(described(text).contains(&format!("\n  > {text}\n")));
    }

    /// A context bundle with nothing but its story.
    fn bare_context() -> StoryContextDto {
        StoryContextDto {
            story: full_story(promised(true, false)),
            epic: None,
            initiative: None,
            required_decisions: vec![],
            blockers: vec![],
            comments: vec![],
            readiness: ready(),
            goals: vec![],
            attachments: vec![],
        }
    }

    fn affected(key: &str, title: &str) -> AffectedStoryDto {
        AffectedStoryDto {
            key: key.parse().unwrap(),
            title: title.into(),
            kind: Kind::Story,
            delivery: DeliveryState::InProgress,
            owner: Some("eva@example.com".into()),
            urgent: true,
            needed_in: NeededIn::ThisSprint,
        }
    }

    /// A minimal decision on `on`: only its id, item and due date vary.
    fn qd(id: i64, on: &str, on_type: ItemType, due: Option<&str>) -> RequiredDecisionDto {
        RequiredDecisionDto {
            id,
            on: on.parse().unwrap(),
            on_type,
            title: format!("Decision {id}"),
            decider: "dan@example.com".into(),
            due: due.map(|d| d.parse().unwrap()),
            reversibility: None,
            record: None,
            pr_url: None,
            check: CheckResult::Unchecked,
            checked_at: None,
            closed: None,
            created_at: now(),
            version: 1,
        }
    }

    /// The queue entry of `d` in `lane`, holding `blocks` todo stories, nested under `under` when given.
    fn qe(
        d: RequiredDecisionDto,
        lane: QueueLane,
        reason: Option<NeededInReason>,
        under: Option<&str>,
        blocks: usize,
    ) -> DecisionQueueEntryDto {
        let id = d.id;
        DecisionQueueEntryDto {
            decision: d,
            group: match lane {
                QueueLane::Satisfied => QueueGroup::Satisfied,
                QueueLane::Closed => QueueGroup::Closed,
                _ if blocks > 0 => QueueGroup::Blocking,
                _ => QueueGroup::Open,
            },
            lane,
            needed_in: NeededIn::None,
            needed_in_reason: reason,
            next_step: None,
            blocks: (0..blocks)
                .map(|i| affected(&format!("ABC-{}", id * 10 + i as i64), "Held"))
                .collect(),
            under_way: vec![],
            under: under.map(|k| k.parse().unwrap()),
        }
    }

    /// A discovery row before `entries[at]`, holding `held` todo and `under_way` started stories; titled "Discovery".
    fn qrow(
        key: &str,
        level: ItemType,
        lane: QueueLane,
        reason: Option<NeededInReason>,
        (held, under_way): (usize, usize),
        at: u32,
    ) -> DiscoveryEntryDto {
        DiscoveryEntryDto {
            key: key.parse().unwrap(),
            level,
            title: "Discovery".into(),
            also: None,
            lane,
            needed_in_reason: reason,
            blocks: (0..held)
                .map(|i| affected(&format!("ABC-{}", 700 + i), "Held"))
                .collect(),
            under_way: (0..under_way)
                .map(|i| affected(&format!("ABC-{}", 800 + i), "Started"))
                .collect(),
            at,
        }
    }

    fn for_goal(goal_id: i64, outcome: &str) -> Option<NeededInReason> {
        Some(NeededInReason::Goal {
            goal_id,
            outcome: outcome.into(),
        })
    }

    /// Every lane, every reason and every placement rule of the readiness queue, in one answer (indices in comments).
    fn lanes_queue() -> DecisionQueueDto {
        let story = ItemType::Story;
        let promise = |key: &str, level: ItemType, on: &str, overdue: bool| {
            Some(NeededInReason::Promise {
                key: key.parse().unwrap(),
                level,
                on: on.parse().unwrap(),
                overdue,
            })
        };
        DecisionQueueDto {
            entries: vec![
                // 0: nested under ABC-10; its own reason must not print
                qe(
                    qd(20, "ABC-10", ItemType::Epic, None),
                    QueueLane::ThisSprint,
                    for_goal(3, "Ship tiers"),
                    Some("ABC-10"),
                    2,
                ),
                // 1: an older server's review lane, before a sprint entry: prints under Open
                qe(
                    qd(21, "ABC-30", story, None),
                    QueueLane::Review,
                    None,
                    None,
                    0,
                ),
                // 2-5: standalone in this sprint, one reason each
                qe(
                    qd(22, "ABC-31", story, None),
                    QueueLane::ThisSprint,
                    promise("ABC-31", ItemType::Story, "2026-12-02", false),
                    None,
                    1,
                ),
                qe(
                    qd(23, "ABC-32", story, None),
                    QueueLane::ThisSprint,
                    promise("ABC-5", ItemType::Epic, "2026-11-20", true),
                    None,
                    1,
                ),
                qe(
                    qd(24, "ABC-33", story, None),
                    QueueLane::ThisSprint,
                    Some(NeededInReason::Discovery {
                        key: "ABC-2".parse().unwrap(),
                        level: ItemType::Initiative,
                    }),
                    None,
                    1,
                ),
                qe(
                    qd(25, "ABC-34", story, None),
                    QueueLane::ThisSprint,
                    Some(NeededInReason::Unknown),
                    None,
                    1,
                ),
                // 6: `under` names a row the answer lacks: standalone
                qe(
                    qd(26, "ABC-40", ItemType::Epic, None),
                    QueueLane::Beyond,
                    Some(NeededInReason::Unknown),
                    Some("ABC-40"),
                    1,
                ),
                // 7: nested under the Now row ABC-6, `beyond` with no reason of its own
                qe(
                    qd(27, "ABC-6", ItemType::Initiative, Some("2026-12-01")),
                    QueueLane::Beyond,
                    None,
                    Some("ABC-6"),
                    1,
                ),
                // 8-11: standalone Now reasons
                qe(
                    qd(28, "ABC-50", story, None),
                    QueueLane::Beyond,
                    Some(NeededInReason::Urgent {
                        key: "ABC-50".parse().unwrap(),
                        level: story,
                    }),
                    None,
                    1,
                ),
                qe(
                    qd(29, "ABC-51", story, Some("2026-12-03")),
                    QueueLane::Beyond,
                    Some(NeededInReason::DecisionDue { id: 29 }),
                    None,
                    1,
                ),
                qe(
                    qd(30, "ABC-52", story, None),
                    QueueLane::Beyond,
                    Some(NeededInReason::DecisionDue { id: 30 }),
                    None,
                    1,
                ),
                qe(
                    qd(31, "ABC-53", story, None),
                    QueueLane::Beyond,
                    Some(NeededInReason::TargetMonth {
                        month: "2026-12".into(),
                    }),
                    None,
                    1,
                ),
                // 12: standalone `beyond` without a reason: Later
                qe(
                    qd(32, "ABC-60", story, None),
                    QueueLane::Beyond,
                    None,
                    None,
                    1,
                ),
                // 13-15: Open, Accepted, Closed
                qe(
                    qd(33, "ABC-61", story, None),
                    QueueLane::Open,
                    None,
                    None,
                    0,
                ),
                qe(
                    qd(34, "ABC-62", story, None),
                    QueueLane::Satisfied,
                    None,
                    None,
                    0,
                ),
                qe(
                    qd(35, "ABC-63", story, None),
                    QueueLane::Closed,
                    None,
                    None,
                    0,
                ),
            ],
            discoveries: vec![
                DiscoveryEntryDto {
                    title: "Tiers".into(),
                    also: Some("ABC-1".parse().unwrap()),
                    ..qrow(
                        "ABC-10",
                        ItemType::Epic,
                        QueueLane::ThisSprint,
                        for_goal(3, "Ship tiers"),
                        (2, 1),
                        0,
                    )
                },
                DiscoveryEntryDto {
                    title: "Leave the old host".into(),
                    ..qrow(
                        "ABC-6",
                        ItemType::Initiative,
                        QueueLane::Beyond,
                        Some(NeededInReason::DecisionDue { id: 27 }),
                        (0, 2),
                        7,
                    )
                },
                // two rows sharing an `at`, kept in order
                DiscoveryEntryDto {
                    title: "Scraper".into(),
                    ..qrow(
                        "ABC-7",
                        ItemType::Epic,
                        QueueLane::Beyond,
                        Some(NeededInReason::Held),
                        (3, 0),
                        12,
                    )
                },
                DiscoveryEntryDto {
                    title: "Search".into(),
                    ..qrow(
                        "ABC-8",
                        ItemType::Epic,
                        QueueLane::Beyond,
                        Some(NeededInReason::Held),
                        (0, 1),
                        12,
                    )
                },
                // after the last entry, alone in its lane
                DiscoveryEntryDto {
                    title: "Exports".into(),
                    ..qrow(
                        "ABC-9",
                        ItemType::Epic,
                        QueueLane::NextSprint,
                        for_goal(4, "Exports ship"),
                        (1, 0),
                        16,
                    )
                },
            ],
            summary: DecisionQueueSummaryDto {
                open: 9,
                blocking: 7,
                blocked_stories: 8,
                overdue: 1,
                ..Default::default()
            },
        }
    }

    /// Each top-level row with its page lane, in placement order: a decision as `#id`, a row as its key and nested ids.
    fn shape(q: &DecisionQueueDto) -> Vec<(PageLane, String)> {
        queue_rows(q)
            .into_iter()
            .map(|(lane, r)| {
                let text = match r {
                    QueueRow::Decision(e) => format!("#{}", e.decision.id),
                    QueueRow::Discovery { row, nested } => format!(
                        "{} {:?}",
                        row.key,
                        nested.iter().map(|e| e.decision.id).collect::<Vec<_>>()
                    ),
                };
                (lane, text)
            })
            .collect()
    }

    /// Rows are rebuilt as the web's `queueRows`: a row goes before `entries[at]` (rows sharing an `at` in order, one at
    /// `entries.len()` after the last), a decision whose `under` names a placed row goes inside it, one whose `under`
    /// names no row stands alone, `beyond` splits into Now and Later by its reason, and `review` reads as Open.
    #[test]
    fn queue_rows_place_discovery_rows_and_nest_their_decisions() {
        use PageLane::*;
        let s = |l: PageLane, t: &str| (l, t.to_string());
        assert_eq!(
            shape(&lanes_queue()),
            vec![
                s(ThisSprint, "ABC-10 [20]"),
                s(Open, "#21"),
                s(ThisSprint, "#22"),
                s(ThisSprint, "#23"),
                s(ThisSprint, "#24"),
                s(ThisSprint, "#25"),
                s(Now, "#26"),
                s(Now, "ABC-6 [27]"),
                s(Now, "#28"),
                s(Now, "#29"),
                s(Now, "#30"),
                s(Now, "#31"),
                s(Now, "ABC-7 []"),
                s(Now, "ABC-8 []"),
                s(Later, "#32"),
                s(Open, "#33"),
                s(Accepted, "#34"),
                s(Closed, "#35"),
                s(NextSprint, "ABC-9 []"),
            ]
        );
        // A queue with no decisions: every row sits at `entries.len()` and still prints.
        let rows_only = DecisionQueueDto {
            entries: vec![],
            discoveries: vec![
                qrow(
                    "ABC-7",
                    ItemType::Epic,
                    QueueLane::Beyond,
                    Some(NeededInReason::Held),
                    (1, 0),
                    0,
                ),
                qrow(
                    "ABC-9",
                    ItemType::Epic,
                    QueueLane::ThisSprint,
                    for_goal(4, "Exports ship"),
                    (1, 0),
                    0,
                ),
            ],
            summary: DecisionQueueSummaryDto::default(),
        };
        assert_eq!(
            shape(&rows_only),
            vec![s(Now, "ABC-7 []"), s(ThisSprint, "ABC-9 []")]
        );
    }

    /// The queue prints as the web's page: the summary, then each lane that holds a row under the web's heading, in
    /// `LANE_ORDER`, rows in the server's order. A discovery row says what it holds and why; its decisions follow it,
    /// indented, with no reason of their own. Reasons read as planning.md's "What a row says", dates in ISO form.
    #[test]
    fn the_queue_prints_in_lanes_with_discovery_rows_and_their_reasons() {
        let q = lanes_queue();
        let d = |n: usize| decision(&q.entries[n].decision);
        let want = [
            "open: 9 · blocking: 7 (8 stories) · overdue: 1".to_string(),
            String::new(),
            "Needed this sprint".into(),
            "  ■ ABC-10 \"Tiers\" in discovery (also ABC-1) · holds 2 stories · 1 under way · for goal: Ship tiers".into(),
            format!("    {} blocks: 2", d(0)),
            format!("  {} blocks: 1 · promised by 2026-12-02: ABC-31", d(2)),
            format!("  {} blocks: 1 · promised by 2026-11-20, overdue: ABC-5", d(3)),
            format!("  {} blocks: 1 · ABC-2 is in discovery", d(4)),
            format!("  {} blocks: 1 · needed (reason not shown)", d(5)),
            String::new(),
            "Needed next sprint".into(),
            "  ■ ABC-9 \"Exports\" in discovery · holds 1 story · for goal: Exports ship".into(),
            String::new(),
            "Now, no goal yet".into(),
            format!("  {} blocks: 1 · needed (reason not shown)", d(6)),
            "  ◆ ABC-6 \"Leave the old host\" in discovery · 2 under way · Now · decision #27 due 2026-12-01".into(),
            format!("    {} blocks: 1", d(7)),
            format!("  {} blocks: 1 · Now · urgent via ABC-50", d(8)),
            format!("  {} blocks: 1 · Now · due 2026-12-03", d(9)),
            format!("  {} blocks: 1 · Now", d(10)),
            format!("  {} blocks: 1 · Now · target 2026-12", d(11)),
            "  ■ ABC-7 \"Scraper\" in discovery · holds 3 stories · Now · holds 3".into(),
            "  ■ ABC-8 \"Search\" in discovery · 1 under way · Now · holds none, 1 under way".into(),
            String::new(),
            "Later".into(),
            format!("  {} blocks: 1", d(12)),
            String::new(),
            "Open, not blocking yet".into(),
            format!("  {} blocks: 0", d(1)),
            format!("  {} blocks: 0", d(13)),
            String::new(),
            "Accepted".into(),
            format!("  {} blocks: 0", d(14)),
            String::new(),
            "Closed".into(),
            format!("  {} blocks: 0", d(15)),
        ];
        assert_eq!(queue(&q), want.join("\n"));
    }

    /// A discovery row's `decision_due` names the nested decision it reads the date from, whatever order they sit in:
    /// both children print in the server's order, and the reason uses #27's date, not #28's.
    #[test]
    fn a_discovery_rows_decision_due_reads_the_named_nested_decisions_date() {
        let q = DecisionQueueDto {
            entries: vec![
                qe(
                    qd(28, "ABC-6", ItemType::Initiative, Some("2026-12-09")),
                    QueueLane::Beyond,
                    None,
                    Some("ABC-6"),
                    1,
                ),
                qe(
                    qd(27, "ABC-6", ItemType::Initiative, Some("2026-12-01")),
                    QueueLane::Beyond,
                    None,
                    Some("ABC-6"),
                    1,
                ),
            ],
            discoveries: vec![qrow(
                "ABC-6",
                ItemType::Initiative,
                QueueLane::Beyond,
                Some(NeededInReason::DecisionDue { id: 27 }),
                (0, 2),
                0,
            )],
            summary: DecisionQueueSummaryDto::default(),
        };
        let d = |n: usize| decision(&q.entries[n].decision);
        let want = [
            "open: 0 · blocking: 0 (0 stories) · overdue: 0".to_string(),
            String::new(),
            "Now, no goal yet".into(),
            "  ◆ ABC-6 \"Discovery\" in discovery · 2 under way · Now · decision #27 due 2026-12-01".into(),
            format!("    {} blocks: 1", d(0)),
            format!("    {} blocks: 1", d(1)),
        ];
        assert_eq!(queue(&q), want.join("\n"));
    }

    /// An older server sends no lane, which reads as `open`: a closed or satisfied decision files by its group, a
    /// blocking one stays where its lane puts it.
    #[test]
    fn a_pre_lane_entry_files_by_its_group() {
        let mut q = lanes_queue();
        for n in [14, 15] {
            q.entries[n].lane = QueueLane::Open; // what a missing `lane` deserialises as
        }
        q.entries[2].lane = QueueLane::Open;
        let shape = shape(&q);
        let lane = |t: &str| shape.iter().find(|(_, s)| s == t).unwrap().0;
        assert_eq!(lane("#34"), PageLane::Accepted);
        assert_eq!(lane("#35"), PageLane::Closed);
        assert_eq!(lane("#22"), PageLane::Open);
    }

    /// A Now row's nested decision is `beyond` without a reason; it prints under its row, so with no standalone Later
    /// decision there is no Later heading at all.
    #[test]
    fn a_nested_decision_without_a_reason_stays_in_its_rows_lane() {
        let mut q = lanes_queue();
        q.entries[12].lane = QueueLane::Open; // the only standalone Later decision
        let text = queue(&q);
        let lines: Vec<&str> = text.lines().collect();
        assert!(!lines.contains(&"Later"), "{text}");
        let row = lines
            .iter()
            .position(|l| l.starts_with("  ◆ ABC-6 "))
            .unwrap();
        assert_eq!(
            lines[row + 1],
            format!("    {} blocks: 1", decision(&q.entries[7].decision)),
            "{text}"
        );
    }

    /// An empty queue is the summary line alone: an empty lane prints nothing, not even its heading.
    #[test]
    fn an_empty_queue_is_its_summary_alone() {
        assert_eq!(
            queue(&DecisionQueueDto::default()),
            "open: 0 · blocking: 0 (0 stories) · overdue: 0"
        );
    }

    /// The decision queue: each entry is its decision's row, a discovery row its item's line, and no stored text (a
    /// title, a goal's outcome) can break either; a nested decision's own reason is not printed.
    #[test]
    fn a_queue_entrys_decision_stays_on_its_row() {
        // Through JSON: the entry's lane, window, next step and nesting take their defaults, as from an older server.
        let older: DecisionQueueEntryDto = serde_json::from_value(serde_json::json!({
            "decision": full_decision(checks()[0].0.clone(), Some(ClosureKind::Decided)),
            "group": "blocking",
            "blocks": [{"key": "ABC-1", "title": "Booking", "owner": "dan@example.com"}],
        }))
        .unwrap();
        let goal = || NeededInReason::Goal {
            goal_id: 12,
            outcome: "Bookings work".into(),
        };
        let full = DecisionQueueEntryDto {
            decision: full_decision(checks()[2].0.clone(), Some(ClosureKind::Withdrawn)),
            group: QueueGroup::Open,
            lane: QueueLane::ThisSprint,
            needed_in: NeededIn::ThisSprint,
            needed_in_reason: Some(goal()),
            next_step: Some(NextStep::ConfigureRepo {
                repo: "acme/kb".into(),
            }),
            blocks: vec![affected("ABC-4", "Checkout")],
            under_way: vec![affected("ABC-5", "Payments")],
            under: Some("ABC-3".parse().unwrap()),
        };
        let standalone = DecisionQueueEntryDto {
            decision: full_decision(checks()[0].0.clone(), Some(ClosureKind::Decided)),
            needed_in_reason: Some(NeededInReason::Goal {
                goal_id: 13,
                outcome: "Checkout ships".into(),
            }),
            under: None,
            ..full.clone()
        };
        let month = DecisionQueueEntryDto {
            lane: QueueLane::Beyond,
            needed_in_reason: Some(NeededInReason::TargetMonth {
                month: "2026-12\nLater".into(),
            }),
            ..standalone.clone()
        };
        let q = DecisionQueueDto {
            entries: vec![older, full, standalone, month],
            discoveries: vec![DiscoveryEntryDto {
                key: "ABC-3".parse().unwrap(),
                level: ItemType::Initiative,
                title: "Leave the old host".into(),
                also: Some("ABC-2".parse().unwrap()),
                lane: QueueLane::ThisSprint,
                needed_in_reason: Some(goal()),
                blocks: vec![affected("ABC-6", "Hosting")],
                under_way: vec![affected("ABC-7", "Moving")],
                at: 1,
            }],
            summary: DecisionQueueSummaryDto {
                open: 2,
                blocking: 1,
                blocked_stories: 1,
                overdue: 0,
                review: 0,
                this_sprint: 1,
                next_sprint: 0,
            },
        };
        let paths = Paths::none()
            .absent(
                "/entries/0/needed_in_reason",
                "an older server sends no window",
            )
            .absent("/entries/0/next_step", "an older server sends no next step")
            .absent(
                "/entries/0/under_way",
                "an older server sends no work under way",
            )
            .absent("/entries/0/under", "an older server sends no nesting")
            .absent(
                "/entries/2/under",
                "a standalone decision sits under no row",
            )
            .absent(
                "/entries/3/under",
                "a standalone decision sits under no row",
            );
        let shown = assert_one_line(&q, &paths, queue);
        assert_shown(
            &shown,
            &[
                "/entries/0/decision/title",
                "/entries/0/decision/decider",
                "/entries/0/decision/record/path",
                "/entries/0/decision/closed/reason",
                "/entries/1/decision/title",
                "/entries/1/decision/check/superseded_by",
                "/entries/1/decision/closed/reason",
                "/entries/2/decision/title",
                "/entries/2/needed_in_reason/outcome",
                "/entries/3/decision/title",
                "/entries/3/decision/closed/reason",
                "/entries/3/needed_in_reason/month",
                "/discoveries/0/title",
                "/discoveries/0/needed_in_reason/outcome",
            ],
        );
        // `entries[1]` is nested under `discoveries[0]`: its own reason is never printed, its row's is.
        assert!(
            !shown
                .iter()
                .any(|p| p == "/entries/1/needed_in_reason/outcome"),
            "a nested decision printed its own reason: {shown:?}"
        );
    }

    /// The answer to marking an item urgent: the mark's author and reason, each on its line.
    #[test]
    fn an_urgent_answers_mark_stays_on_its_line() {
        let fixture = (
            "ABC-1".parse::<Key>().unwrap(),
            Some(marked()),
            vec![
                ref_("ABC-1", ItemType::Story),
                ref_("ABC-3", ItemType::Initiative),
            ],
        );
        let shown = assert_one_line(&fixture, &Paths::none(), |(key, own, sources)| {
            urgent_answer(Level::Story, key, own.as_ref(), sources)
        });
        assert_shown(&shown, &["/1/by", "/1/reason"]);
    }

    /// The answer to `story promise --clear` prints keys, a date and its own words only, in all four of its shapes:
    /// with every string of the story hostile, none reaches it.
    #[test]
    fn a_cleared_promise_prints_no_stored_text() {
        for (cleared, epic) in [(true, false), (false, false), (true, true), (false, true)] {
            let c = StoryPromiseCleared {
                cleared,
                story: full_story(promised(true, epic)),
            };
            assert_no_stored_text(
                &c,
                &story_paths(true, epic).under("/story"),
                story_promise_cleared,
            );
        }
    }

    /// The answer to `epic promise --clear` prints a key and its own words only, cleared or not: with every string of
    /// the epic hostile, none reaches it.
    #[test]
    fn an_epics_cleared_promise_prints_no_stored_text() {
        for cleared in [true, false] {
            let c = EpicPromiseCleared {
                cleared,
                epic: full_epic(),
            };
            assert_no_stored_text(&c, &Paths::none(), epic_promise_cleared);
        }
    }

    /// The parts other renderers are built from, each checked on its own so a new caller inherits a checked part:
    /// the promise chips and lines, a sprint's promise row, an urgent mark's words and lines, and the relations block.
    #[test]
    fn every_part_renderer_keeps_stored_text_on_its_line() {
        use crate::promise::{
            chip_text, epic_chip_text, epic_line_text, line_text, sprint_row_text,
        };
        use crate::relations::{BlockerLine, relations};
        use crate::urgency::{own_mark_text, urgent_lines};
        for ((own, epic), promise_fields, _) in promise_shapes() {
            let s = full_story(promised(own, epic));
            let paths = story_paths(own, epic);
            for via in [true, false] {
                assert_no_stored_text(&s, &paths, |s| chip_text(s.promise.as_ref().unwrap(), via));
            }
            // `show`'s promise words name at least the recipients its line names.
            let shown = assert_one_line(&s, &paths, |s| line_text(s.promise.as_ref().unwrap()));
            let to: Vec<&str> = promise_fields
                .into_iter()
                .filter(|f| f.ends_with("/to"))
                .collect();
            assert_shown(&shown, &to);
        }
        let e = full_epic();
        assert_no_stored_text(&e, &Paths::none(), |e| {
            epic_chip_text(e.promise.as_ref().unwrap())
        });
        assert_shown(
            &assert_one_line(&e, &Paths::none(), |e| {
                epic_line_text(e.promise.as_ref().unwrap())
            }),
            &["/promise/fact/to", "/promise/fact/by"],
        );
        let row = full_view().promises.remove(0);
        assert_eq!(
            assert_one_line(
                &row,
                &Paths::none()
                    .absent("/epic_key", "the story's own promise")
                    .absent("/done_on", "an open promise is not done")
                    .absent("/days", "an open promise counts no days"),
                sprint_row_text,
            ),
            ["/to"]
        );
        let m = marked();
        assert_shown(
            &assert_one_line(&m, &Paths::none(), own_mark_text),
            &["/by", "/reason"],
        );
        let fixture = (
            "ABC-1".parse::<Key>().unwrap(),
            Some(marked()),
            vec![
                ref_("ABC-1", ItemType::Story),
                ref_("ABC-3", ItemType::Initiative),
            ],
        );
        assert_shown(
            &assert_one_line(&fixture, &Paths::none(), |(key, own, sources)| {
                urgent_lines(own.as_ref(), sources, key).join("\n")
            }),
            &["/1/by", "/1/reason"],
        );
        let block = (
            vec![blocker()],
            vec![item_link(
                ItemLinkType::Follows,
                ItemLinkDirection::Out,
                "ABC-9",
                ItemType::Story,
                "Earlier",
            )],
        );
        let shown = assert_one_line(&block, &blocker_paths().under("/0/*"), |(bs, ls)| {
            let lines: Vec<BlockerLine<'_>> = bs
                .iter()
                .map(|b| BlockerLine {
                    key: &b.key,
                    title: &b.title,
                    detail: Some(b),
                })
                .collect();
            relations(&lines, ls).unwrap_or_default()
        });
        assert_shown(&shown, &["/0/0/title", "/1/0/label", "/1/0/item/title"]);
    }

    #[test]
    fn an_urgent_item_carries_a_bang_after_its_key_in_every_one_line_form() {
        let key: Key = "ABC-1".parse().unwrap();
        let s = StoryDto {
            urgent_sources: vec![ref_("ABC-1", ItemType::Story)],
            ..dto(vec![])
        };
        assert_eq!(
            story_row(&s, &ready()),
            format!("{} !\ttodo\tready\tMatch", mark(Level::Story, &key))
        );
        assert!(
            story(&s).starts_with(&format!("{} !", mark(Level::Story, &key))),
            "{}",
            story(&s)
        );
        // Not urgent: unchanged.
        assert_eq!(
            story_row(&dto(vec![]), &ready()),
            format!("{}\ttodo\tready\tMatch", mark(Level::Story, &key))
        );
        let i = InitiativeDto {
            urgent_sources: vec![ref_("ABC-40", ItemType::Epic)],
            ..initiative_dto()
        };
        let ik: Key = "ABC-3".parse().unwrap();
        assert!(
            initiative(&i).starts_with(&format!("{} ! ", mark(Level::Initiative, &ik))),
            "{}",
            initiative(&i)
        );
        let e = EpicDto {
            urgent_sources: vec![ref_("ABC-1", ItemType::Story)],
            ..epic_dto()
        };
        let ek: Key = "ABC-2".parse().unwrap();
        assert!(
            epic(&e).starts_with(&format!("{} ! ", mark(Level::Epic, &ek))),
            "{}",
            epic(&e)
        );
    }

    #[test]
    fn a_list_row_shortens_only_blocked_by() {
        let r = Readiness {
            ready: false,
            reasons: vec![Reason::BlockedBy {
                story: "ABC-4".parse().unwrap(),
                delivery: DeliveryState::InReview,
                owner: Some("dan@example.com".into()),
            }],
        };
        let row = story_row(&dto(vec![]), &r);
        assert!(row.contains("blocked by ● ABC-4 (in review)"), "{row}");
        assert!(!row.contains("it unblocks"), "{row}");
        let d = Readiness {
            ready: false,
            reasons: vec![Reason::DecisionProposedPrOpen {
                decision_id: 7,
                title: "Use Postgres".into(),
            }],
        };
        let row = story_row(&dto(vec![]), &d);
        assert!(row.contains("decision #7 \"Use Postgres\""), "{row}");
    }

    #[test]
    fn a_done_storys_active_mark_gets_no_bang() {
        let s = StoryDto {
            delivery: DeliveryState::Done,
            urgent_mark: Some(own_mark(false, true)),
            urgent_sources: vec![],
            ..dto(vec![])
        };
        let key: Key = "ABC-1".parse().unwrap();
        assert_eq!(
            story_row(&s, &ready()),
            format!("{}\tdone\tready\tMatch", mark(Level::Story, &key))
        );
        assert!(
            story(&s).starts_with(&format!("{} [done]", mark(Level::Story, &key))),
            "{}",
            story(&s)
        );
    }

    #[test]
    fn story_show_puts_the_urgent_lines_right_after_the_first_line() {
        let s = StoryDto {
            criteria: vec![CriterionDto {
                text: "It works".into(),
                done: false,
            }],
            urgent_mark: Some(own_mark(false, false)),
            urgent_sources: vec![ref_("ABC-1", ItemType::Story)],
            ..dto(vec![])
        };
        let plain = story(&s);
        let mut want: Vec<&str> = plain.lines().collect();
        want.insert(1, "  urgent · marked by dana, 2 d ago");
        assert_eq!(story_show(&s), want.join("\n"));
        assert!(plain.contains("\n  1. [ ] It works"), "{plain}");
    }

    /// Criteria are numbered from 1 in both renderers, the number being the position `story check` takes. Catches a
    /// renderer that drops the number or counts from 0.
    #[test]
    fn criteria_are_numbered_from_one_in_show_and_context() {
        let s = StoryDto {
            criteria: vec![
                CriterionDto {
                    text: "a".into(),
                    done: true,
                },
                CriterionDto {
                    text: "b".into(),
                    done: false,
                },
            ],
            ..dto(vec![])
        };
        let shown = story(&s);
        assert!(shown.contains("\n  1. [x] a\n  2. [ ] b"), "{shown}");
        let md = context_markdown(&StoryContextDto {
            story: s,
            ..bare_context()
        });
        assert!(md.contains("\n1. [x] a\n2. [ ] b\n"), "{md}");
    }

    #[test]
    fn urgent_answer_is_the_mark_line_then_the_urgent_lines() {
        let key: Key = "ABC-1".parse().unwrap();
        let m = own_mark(false, false);
        let out = urgent_answer(
            Level::Story,
            &key,
            Some(&m),
            &[ref_("ABC-1", ItemType::Story)],
        );
        assert_eq!(
            out,
            format!(
                "{} !\n  urgent · marked by dana, 2 d ago",
                mark(Level::Story, &key)
            )
        );
        // Nothing urgent by the server's count: no bang, and the done own mark gets its line, never called stale.
        let m = own_mark(true, true);
        let out = urgent_answer(Level::Epic, &key, Some(&m), &[]);
        assert!(out.starts_with(&mark(Level::Epic, &key)), "{out}");
        assert!(!out.lines().next().unwrap().ends_with('!'), "{out}");
        assert_eq!(
            out.lines().nth(1),
            Some("  urgent mark · done: makes nothing urgent"),
            "{out}"
        );
        // A done story's fresh mark: urgency comes from the sources (none), never from the mark.
        let m = own_mark(false, true);
        let out = urgent_answer(Level::Story, &key, Some(&m), &[]);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], mark(Level::Story, &key), "{out}");
        assert_eq!(
            lines[1], "  urgent mark · done: makes nothing urgent",
            "{out}"
        );
        assert_eq!(lines.len(), 2, "{out}");
    }

    fn war_room_row(
        key: &str,
        item: ItemType,
        initiative: Option<&str>,
        done: bool,
    ) -> WarRoomEntryDto {
        WarRoomEntryDto {
            item: ref_(key, item),
            title: format!("t-{key}"),
            initiative: initiative.map(|t| WarRoomInitiativeDto {
                key: "ABC-2".parse().unwrap(),
                title: t.into(),
                horizon: "h".into(),
            }),
            mark: own_mark(false, done),
        }
    }

    #[test]
    fn war_room_rows_name_the_initiative_once_and_never_for_an_initiative_row() {
        let rows = [
            war_room_row("ABC-2", ItemType::Initiative, Some("Payments"), false),
            war_room_row("ABC-40", ItemType::Epic, Some("Payments"), false),
            war_room_row("ABC-9", ItemType::Story, None, true),
        ];
        let out = war_room_rows(&rows);
        let lines: Vec<&str> = out.lines().collect();
        let tail = "marked by dana, 2 d ago";
        assert_eq!(
            lines[0],
            format!(
                "{} t-ABC-2 · {tail}",
                mark(Level::Initiative, &rows[0].item.key)
            )
        );
        assert_eq!(
            lines[1],
            format!(
                "{} t-ABC-40 · in Payments · {tail}",
                mark(Level::Epic, &rows[1].item.key)
            )
        );
        assert_eq!(
            lines[2],
            format!(
                "{} t-ABC-9 · {tail} · done: makes nothing urgent",
                mark(Level::Story, &rows[2].item.key)
            )
        );
        assert_eq!(war_room_rows(&[]), "The war room is empty.");
    }

    #[test]
    fn with_urgency_appends_when_the_text_is_one_line_and_changes_nothing_without_lines() {
        assert_eq!(with_urgency("a".into(), vec!["u".into()]), "a\n  u");
        assert_eq!(
            with_urgency("a\nb".into(), vec!["u".into(), "v".into()]),
            "a\n  u\n  v\nb"
        );
        assert_eq!(with_urgency("a\nb".into(), vec![]), "a\nb");
    }

    #[test]
    fn initiative_and_epic_show_add_their_urgent_lines() {
        let i = InitiativeDto {
            urgent_sources: vec![ref_("ABC-40", ItemType::Epic)],
            ..initiative_dto()
        };
        assert_eq!(
            initiative_show(&i),
            format!("{}\n  urgent · via epic ABC-40", initiative(&i))
        );
        let e = EpicDto {
            urgent_sources: vec![ref_("ABC-9", ItemType::Story)],
            ..epic_dto()
        };
        assert_eq!(
            epic_show(&e),
            format!("{}\n  urgent · via story ABC-9", epic(&e))
        );
    }

    #[test]
    fn show_and_context_name_the_commands_for_a_stale_own_mark() {
        let hint = |level: &str, key: &str, promise: bool| {
            let mut h = format!(
                "  still urgent? renew: reeve war-room renew {key} --yes · clear: reeve {level} urgent {key} --clear"
            );
            if promise {
                h.push_str(&format!(
                    " · promise: reeve war-room promise {key} --on DATE (DATE: this-sprint, next-sprint or YYYY-MM-DD)"
                ));
            }
            h
        };
        let s = StoryDto {
            urgent_mark: Some(own_mark(true, false)),
            urgent_sources: vec![ref_("ABC-1", ItemType::Story)],
            ..dto(vec![])
        };
        let mut want: Vec<String> = story(&s).lines().map(String::from).collect();
        want.insert(1, "  urgent · marked by dana, 16 d ago · stale".into());
        want.insert(2, hint("story", "ABC-1", true));
        assert_eq!(story_show(&s), want.join("\n"));
        let c = StoryContextDto {
            story: s.clone(),
            epic: None,
            initiative: None,
            required_decisions: vec![],
            blockers: vec![],
            comments: vec![],
            readiness: ready(),
            goals: vec![],
            attachments: vec![],
        };
        assert!(context_markdown(&c).contains(&hint("story", "ABC-1", true)));
        let e = EpicDto {
            urgent_mark: Some(own_mark(true, false)),
            urgent_sources: vec![ref_("ABC-2", ItemType::Epic)],
            ..epic_dto()
        };
        assert!(
            epic_show(&e).contains(&hint("epic", &e.key.to_string(), true)),
            "{}",
            epic_show(&e)
        );
        let i = InitiativeDto {
            urgent_mark: Some(own_mark(true, false)),
            urgent_sources: vec![ref_("ABC-3", ItemType::Initiative)],
            ..initiative_dto()
        };
        assert!(
            initiative_show(&i).contains(&hint("initiative", &i.key.to_string(), false)),
            "{}",
            initiative_show(&i)
        );
        // A fresh mark and a done story's mark name no commands.
        for m in [own_mark(false, false), own_mark(true, true)] {
            let s = StoryDto {
                urgent_mark: Some(m),
                urgent_sources: vec![ref_("ABC-1", ItemType::Story)],
                ..dto(vec![])
            };
            assert!(!story_show(&s).contains("still urgent?"));
        }
    }

    #[test]
    fn context_puts_the_stories_urgent_line_right_after_its_title_line() {
        let c = StoryContextDto {
            story: StoryDto {
                urgent_sources: vec![ref_("ABC-40", ItemType::Epic)],
                ..dto(vec![])
            },
            epic: None,
            initiative: None,
            required_decisions: vec![],
            blockers: vec![],
            comments: vec![],
            readiness: ready(),
            goals: vec![],
            attachments: vec![],
        };
        let out = context_markdown(&c);
        let lines: Vec<&str> = out.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.contains("[todo] Match"))
            .unwrap();
        assert_eq!(lines[at + 1], "  urgent · via epic ABC-40", "{out}");
        assert!(lines[at].contains(" !"), "{out}");
    }

    fn progress(goal_id: i64, completed: u32, in_flight: u32) -> GoalProgressDto {
        GoalProgressDto {
            goal_id,
            completed,
            in_flight,
            ..Default::default()
        }
    }

    fn counts(goals: Vec<GoalProgressDto>) -> SprintCountsDto {
        SprintCountsDto {
            goals,
            completed: 3,
            upkeep_completed: 1,
        }
    }

    /// kb/ADR-0014 R6: "at close" shows only when a number differs, compared per goal_id, never by order or by text.
    #[test]
    fn counts_differ_compares_numbers_per_goal_not_order() {
        let a = counts(vec![progress(1, 1, 2), progress(2, 0, 1)]);
        assert!(!counts_differ(&a, &a.clone()), "equal counts");
        let reordered = counts(vec![progress(2, 0, 1), progress(1, 1, 2)]);
        assert!(
            !counts_differ(&a, &reordered),
            "the same goals in another order"
        );
        let changed = counts(vec![progress(1, 2, 2), progress(2, 0, 1)]);
        assert!(counts_differ(&a, &changed), "one goal's completed differs");
        let one_side = counts(vec![progress(1, 1, 2)]);
        assert!(counts_differ(&a, &one_side), "a goal on one side only");
        assert!(
            counts_differ(&one_side, &a),
            "a goal on the other side only"
        );
        let totals = SprintCountsDto {
            upkeep_completed: 2,
            ..a.clone()
        };
        assert!(counts_differ(&a, &totals), "a total differs");
    }

    /// Every compared number on its own makes a difference: each goal field and each total.
    #[test]
    fn counts_differ_compares_every_number() {
        let a = counts(vec![progress(1, 1, 2)]);
        let goal_fields: [fn(&mut GoalProgressDto); 4] = [
            |g| g.completed += 1,
            |g| g.in_flight += 1,
            |g| g.todo += 1,
            |g| g.in_review += 1,
        ];
        for (i, f) in goal_fields.iter().enumerate() {
            let mut b = a.clone();
            f(&mut b.goals[0]);
            assert!(counts_differ(&a, &b), "goal field {i}");
        }
        let total_fields: [fn(&mut SprintCountsDto); 2] =
            [|c| c.completed += 1, |c| c.upkeep_completed += 1];
        for (i, f) in total_fields.iter().enumerate() {
            let mut b = a.clone();
            f(&mut b);
            assert!(counts_differ(&a, &b), "total field {i}");
        }
    }

    /// A goal on one side only is marked: not at close, or removed since close; one decision is singular.
    #[test]
    fn a_goal_on_one_side_only_is_marked() {
        let entry = SprintCountsDto {
            goals: vec![progress(99, 1, 0)],
            completed: 4,
            upkeep_completed: 1,
        };
        let mut now = progress(12, 1, 1);
        now.blocked_decisions = 1;
        let out = sprint_view(&view(SprintState::Closed, vec![now.clone()]), Some(&entry));
        assert!(out.contains("(not at close)"), "{out}");
        assert!(
            out.contains("goal #99 (removed since close) at close: completed: 1"),
            "{out}"
        );
        let active = sprint_view(&view(SprintState::Active, vec![now]), None);
        assert!(active.contains("blocked by 1 decision"), "{active}");
        assert!(!active.contains("blocked by 1 decisions"), "{active}");
    }

    /// "Blocked by N decisions" is live, not window history: it alone never makes a difference.
    #[test]
    fn counts_differ_ignores_blocked_decisions() {
        let a = counts(vec![progress(1, 1, 2)]);
        let mut b = a.clone();
        b.goals[0].blocked_decisions = 3;
        assert!(!counts_differ(&a, &b));
    }

    /// A closed sprint shows blocked-by-decisions from its closed entry, labelled at close; the active one the live value.
    #[test]
    fn a_closed_sprint_shows_blocked_decisions_at_close_only() {
        let mut live = progress(12, 1, 1);
        live.blocked_decisions = 0;
        let mut then = progress(12, 1, 1);
        then.blocked_decisions = 2;
        let entry = SprintCountsDto {
            goals: vec![then],
            completed: 4,
            upkeep_completed: 1,
        };
        let out = sprint_view(&view(SprintState::Closed, vec![live.clone()]), Some(&entry));
        assert!(out.contains("blocked by 2 decisions at close"), "{out}");
        assert!(!out.contains("blocked by 0"), "{out}");
        assert!(!out.contains("(at close:"), "{out}");
        assert!(!out.contains("changed since close"), "{out}");
        let active = sprint_view(&view(SprintState::Active, vec![live]), None);
        assert!(active.contains("blocked by 0 decisions"), "{active}");
        assert!(!active.contains("at close"), "{active}");
    }

    fn goal_dto(id: i64) -> GoalDto {
        goal_named(id, 4, "Bookings work")
    }

    fn goal_named(id: i64, sprint_id: i64, outcome: &str) -> GoalDto {
        GoalDto {
            id,
            sprint_id,
            outcome: outcome.into(),
            check: "a customer books".into(),
            owner: "dan@example.com".into(),
            notes: String::new(),
            confidence: Some(Confidence::AtRisk),
            confidence_note: Some("slow".into()),
            confidence_at: None,
            suggested_confidence: Some(Confidence::OnTrack),
            suggested_note: Some("2 in review".into()),
            suggested_at: None,
            suggested_by: Some("bot@example.com".into()),
            verdict: None,
            verdict_note: None,
            version: 3,
            created_at: "2026-11-03T09:00:00Z".parse().unwrap(),
            links: vec!["ABC-1".parse().unwrap()],
        }
    }

    fn bucket_goal(id: i64, outcome: &str, active: bool) -> BucketGoalDto {
        BucketGoalDto {
            id,
            outcome: outcome.into(),
            active,
        }
    }
    fn discovery_mark() -> DiscoveryMarkDto {
        DiscoveryMarkDto {
            at: "2026-11-01T10:00:00Z".parse().unwrap(),
            by: "dan@example.com".into(),
        }
    }

    fn reaches(key: &str, horizon: &str, in_first_bucket: bool) -> GoalInitiativeDto {
        GoalInitiativeDto {
            key: key.parse().unwrap(),
            title: format!("I {key}"),
            horizon: horizon.into(),
            in_first_bucket,
        }
    }
    fn gates_of(goal_id: i64, initiatives: Vec<GoalInitiativeDto>) -> GoalGatesDto {
        GoalGatesDto {
            goal_id,
            initiatives,
            discoveries: vec![],
            decisions: vec![],
            discovery_total: 0,
            decisions_total: 0,
        }
    }

    /// `reeve sprint planning`: both sprints' goals with their initiatives, the rule beside the counts, what a goal
    /// waits on, and the first bucket's initiatives with their goals.
    #[test]
    fn sprint_planning_lists_both_sprints_and_the_first_bucket() {
        // A counts row for a draft goal too: the text must not show it under the draft.
        let mut active = view(
            SprintState::Active,
            vec![progress(12, 1, 2), progress(20, 5, 5)],
        );
        active.sprint.id = 2;
        active.sprint.goals = vec![goal_named(12, 2, "Bookings work")];
        active.promises_after = Some("2026-11-02".parse().unwrap());
        active.promises = vec![export_promise()];
        active.earlier_unfinished = vec![old_promise()];
        let mut draft = active.sprint.clone();
        draft.id = 3;
        draft.state = SprintState::Draft;
        draft.goals = vec![
            goal_named(20, 3, "Reports work"),
            goal_named(21, 3, "Tidy up"),
        ];
        let sprints = SprintsDto {
            active: Some(active),
            draft: Some(draft),
            closed: vec![],
            today: None,
        };
        let mut waiting = gates_of(12, vec![reaches("ABC-1", "Now", true)]);
        waiting.discoveries = vec![
            DiscoveryGateDto {
                key: "ABC-1".parse().unwrap(),
                item: ItemType::Initiative,
                title: "I ABC-1".into(),
                holds: 1,
            },
            DiscoveryGateDto {
                key: "ABC-3".parse().unwrap(),
                item: ItemType::Epic,
                title: "E ABC-3".into(),
                holds: 0,
            },
        ];
        waiting.decisions = vec![DecisionGateDto {
            on: "ABC-1".parse().unwrap(),
            reason: Reason::DecisionUnchecked {
                decision_id: 7,
                title: "Region".into(),
            },
            holds: 2,
        }];
        let p = SprintPlanningDto {
            goals: vec![
                waiting,
                gates_of(
                    20,
                    vec![
                        reaches("ABC-1", "Now", true),
                        reaches("ABC-5", "Later", false),
                    ],
                ),
                gates_of(21, vec![]),
            ],
            first_bucket: Some("Now".into()),
            first_bucket_initiatives: vec![
                BucketInitiativeDto {
                    key: "ABC-1".parse().unwrap(),
                    title: "I ABC-1".into(),
                    target_month: Some("2026-12".into()),
                    discovery_complete: None,
                    goals: vec![
                        bucket_goal(12, "Bookings work", true),
                        bucket_goal(20, "Reports work", false),
                    ],
                },
                BucketInitiativeDto {
                    key: "ABC-8".parse().unwrap(),
                    title: "I ABC-8".into(),
                    target_month: None,
                    discovery_complete: Some(discovery_mark()),
                    goals: vec![],
                },
            ],
        };
        let out = sprint_planning(&sprints, &p, &BTreeMap::from([(20, 3), (12, 2)]));
        // The draft goal says how often it was left out; an active goal never does, whatever the map holds.
        assert!(
            out.contains("goal #20 Reports work · left out of 3 earlier\n"),
            "{out}"
        );
        assert!(out.contains("goal #12 Bookings work\n"), "{out}");
        assert!(out.contains("goal #21 Tidy up\n"), "{out}");
        assert!(out.contains("This sprint #2"), "{out}");
        assert!(out.contains(MEMBERSHIP_RULE), "{out}");
        assert!(
            out.contains("goal #12 Bookings work\n    initiatives: ABC-1 Now\n"),
            "{out}"
        );
        assert!(out.contains("completed: 1  in flight: 2"), "{out}");
        assert!(
            out.contains(
                "waits on 3:\n      ABC-1 I ABC-1: initiative in discovery · holds 1 of this goal's stories\n      ABC-3 E ABC-3: epic in discovery · holds 0 of this goal's stories\n      decision #7 \"Region\" has not been checked (on ABC-1) · holds 2 of this goal's stories\nPromises due"
            ),
            "{out}"
        );
        // The active sprint's promise blocks (GRA-648) close the This sprint part.
        assert!(
            out.contains(&format!("\n{}\nNext sprint #3", both_blocks())),
            "{out}"
        );
        // One initiative outside the bucket marks only that one; a goal reaching none is marked too.
        assert!(
            out.contains("goal #20 Reports work · left out of 3 earlier\n    initiatives: ABC-1 Now, ABC-5 Later !"),
            "{out}"
        );
        assert!(
            out.contains("goal #21 Tidy up\n    initiatives: no initiative !"),
            "{out}"
        );
        assert!(
            out.contains("Now initiatives\n  ABC-1 I ABC-1 (2026-12, in discovery)\n    #12 Bookings work (this sprint)\n    #20 Reports work (next sprint)\n  ABC-8 I ABC-8\n    no goal"),
            "{out}"
        );
        // The draft has no window: no counts line under its goals.
        let next = out.split("\nNext sprint #3").nth(1).unwrap();
        assert!(!next.contains("completed:"), "{next}");
    }

    /// The two reads are two snapshots: a goal the planning answer lacks says so, and a bucket with no initiative says
    /// `none`.
    #[test]
    fn sprint_planning_says_so_when_the_two_reads_disagree() {
        let mut active = view(SprintState::Active, vec![progress(12, 0, 0)]);
        active.sprint.goals = vec![
            goal_named(12, active.sprint.id, "Bookings work"),
            goal_named(13, active.sprint.id, "Newly added"),
        ];
        let sprints = SprintsDto {
            active: Some(active),
            draft: None,
            closed: vec![],
            today: None,
        };
        let known = gates_of(12, vec![reaches("ABC-1", "Now", true)]);
        let mut p = SprintPlanningDto {
            goals: vec![known],
            first_bucket: Some("Now".into()),
            first_bucket_initiatives: vec![BucketInitiativeDto {
                key: "ABC-1".parse().unwrap(),
                title: "I ABC-1".into(),
                target_month: None,
                discovery_complete: Some(discovery_mark()),
                goals: vec![bucket_goal(12, "Bookings work", true)],
            }],
        };
        let out = sprint_planning(&sprints, &p, &BTreeMap::new());
        assert!(
            out.contains("goal #13 Newly added\n    initiatives: (not in the planning answer)\n"),
            "{out}"
        );
        assert!(
            out.contains("ABC-1 I ABC-1\n    #12 Bookings work (this sprint)"),
            "{out}"
        );
        assert!(!out.contains("no goal"), "{out}");
        // An active sprint with no promise of either kind prints no promise block, not even "No promises due".
        for absent in ["Promises due", "Earlier, unfinished", "No promises due"] {
            assert!(!out.contains(absent), "{absent}: {out}");
        }
        p.first_bucket_initiatives = vec![];
        let out = sprint_planning(&sprints, &p, &BTreeMap::new());
        assert!(out.ends_with("Now initiatives\n  none"), "{out}");
    }

    /// Without a configured bucket nothing is marked and no bucket section prints.
    #[test]
    fn sprint_planning_marks_nothing_without_a_bucket() {
        let mut active = view(SprintState::Active, vec![progress(12, 0, 0)]);
        active.sprint.goals = vec![goal_named(12, active.sprint.id, "Bookings work")];
        let sprints = SprintsDto {
            active: Some(active),
            draft: None,
            closed: vec![],
            today: None,
        };
        let p = SprintPlanningDto {
            goals: vec![gates_of(12, vec![])],
            first_bucket: None,
            first_bucket_initiatives: vec![],
        };
        let out = sprint_planning(&sprints, &p, &BTreeMap::new());
        assert!(out.contains("initiatives: no initiative\n"), "{out}");
        assert!(!out.contains('!'), "{out}");
        assert!(!out.contains("initiatives\n  "), "{out}");
        let empty = sprint_planning(
            &SprintsDto {
                active: None,
                draft: None,
                closed: vec![],
                today: None,
            },
            &p,
            &BTreeMap::new(),
        );
        assert_eq!(
            empty,
            "no sprints yet: `reeve goal add` starts the first draft"
        );
    }

    /// With no sprint yet the first bucket's initiatives still print: that is when someone starts planning.
    #[test]
    fn sprint_planning_lists_the_bucket_before_any_sprint_exists() {
        let p = SprintPlanningDto {
            goals: vec![],
            first_bucket: Some("Now".into()),
            first_bucket_initiatives: vec![BucketInitiativeDto {
                key: "ABC-1".parse().unwrap(),
                title: "I ABC-1".into(),
                target_month: None,
                discovery_complete: Some(discovery_mark()),
                goals: vec![],
            }],
        };
        let out = sprint_planning(
            &SprintsDto {
                active: None,
                draft: None,
                closed: vec![],
                today: None,
            },
            &p,
            &BTreeMap::new(),
        );
        assert_eq!(
            out,
            "no sprints yet: `reeve goal add` starts the first draft\nNow initiatives\n  ABC-1 I ABC-1\n    no goal"
        );
    }

    fn view(state: SprintState, goals: Vec<GoalProgressDto>) -> SprintViewDto {
        SprintViewDto {
            sprint: SprintDto {
                id: 4,
                state,
                starts_on: "2026-11-03".parse().unwrap(),
                ends_on: "2026-11-17".parse().unwrap(),
                opened_at: None,
                closed_at: None,
                version: 2,
                goals: vec![goal_dto(12)],
                warnings: vec![],
            },
            counts: SprintCountsDto {
                goals,
                completed: 4,
                upkeep_completed: 1,
            },
            upkeep_line: 20,
            demo: vec![DemoStoryDto {
                key: "ABC-7".parse().unwrap(),
                title: "Demo me".into(),
            }],
            promises: vec![],
            promises_after: None,
            earlier_unfinished: vec![],
        }
    }

    /// What a sprint fixture built from `full_view` leaves empty. No long text: each renderer that prints a goal's
    /// notes names them itself.
    fn sprint_absent() -> Paths {
        Paths::none()
            .absent("/closed_at", "a sprint not closed")
            .absent("/warnings", "a sprint of one goal has no warning")
    }

    /// An active sprint with a full goal, a demo story, a promise and an earlier, unfinished one.
    fn full_view() -> SprintViewDto {
        let mut v = view(SprintState::Active, vec![progress(12, 1, 2)]);
        v.sprint.opened_at = Some("2026-11-03T09:00:00Z".parse().unwrap());
        v.sprint.goals = vec![full_sprint_goal()];
        v.promises = vec![SprintPromiseDto {
            key: "ABC-7".parse().unwrap(),
            title: "Demo me".into(),
            on: "2026-11-12".parse().unwrap(),
            to: Some("Anna".into()),
            holder: PromiseHolder::Own,
            epic_key: None,
            state: PromiseState::Open,
            done_on: None,
            days: None,
        }];
        v.promises_after = Some("2026-11-02".parse().unwrap());
        v.earlier_unfinished = vec![SprintPromiseDto {
            key: "ABC-8".parse().unwrap(),
            title: "Old work".into(),
            on: "2026-10-30".parse().unwrap(),
            to: Some("Bo".into()),
            holder: PromiseHolder::Own,
            epic_key: None,
            state: PromiseState::Overdue,
            done_on: None,
            days: None,
        }];
        v
    }

    /// What `full_view` leaves empty.
    fn view_absent() -> Paths {
        sprint_absent()
            .under("/sprint")
            .absent("/promises/0/epic_key", "the story's own promise")
            .absent("/promises/0/done_on", "an open promise is not done")
            .absent("/promises/0/days", "an open promise counts no days")
            .absent("/earlier_unfinished/0/epic_key", "the story's own promise")
            .absent(
                "/earlier_unfinished/0/done_on",
                "an unfinished promise is not done",
            )
            .absent("/earlier_unfinished/0/days", "no days in this fixture")
    }

    fn draft_of(v: &SprintViewDto) -> SprintDto {
        SprintDto {
            state: SprintState::Draft,
            opened_at: None,
            ..v.sprint.clone()
        }
    }

    fn closed_of(v: &SprintViewDto) -> SprintDto {
        SprintDto {
            state: SprintState::Closed,
            closed_at: Some("2026-11-17T17:00:00Z".parse().unwrap()),
            ..v.sprint.clone()
        }
    }

    /// `sprint ls`'s and `sprint planning`'s fixture: `full_view` active, its draft, and (`closed`) a closed copy;
    /// with the paths it leaves empty, from the inputs that built it. No long text: neither renderer prints a goal's
    /// notes, so they are one-line there and must not be printed raw.
    fn full_sprints(closed: bool) -> (SprintsDto, Paths) {
        let v = full_view();
        let mut paths = view_absent().under("/active").and(
            sprint_absent()
                .under("/draft")
                .absent("/draft/opened_at", "a draft is not open"),
        );
        paths = if closed {
            paths.absent("/closed/0/warnings", "a sprint of one goal has no warning")
        } else {
            paths.absent("/closed", "no sprint closed yet")
        };
        let sprints = SprintsDto {
            active: Some(v.clone()),
            draft: Some(draft_of(&v)),
            closed: if closed { vec![closed_of(&v)] } else { vec![] },
            today: Some("2026-11-10".parse().unwrap()),
        };
        (sprints, paths)
    }

    /// A goal's one-line fields, alone and under its sprint, in `sprint show`, `sprint ls` and the open and close
    /// answers. `notes` is long text where it is printed (a goal alone, a sprint, `sprint show`).
    #[test]
    fn a_goals_fields_stay_on_their_lines() {
        let fields = [
            "/outcome",
            "/check",
            "/owner",
            "/confidence_note",
            "/suggested_note",
            "/suggested_by",
            "/verdict_note",
        ];
        assert_shown(
            &assert_one_line(&full_sprint_goal(), &Paths::none().long(&["/notes"]), goal),
            &fields,
        );
        let under: Vec<String> = fields.iter().map(|f| format!("/goals/0{f}")).collect();
        assert_shown(
            &assert_one_line(
                &full_view().sprint,
                &sprint_absent().long(&["/goals/*/notes"]),
                sprint,
            ),
            &under.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let under: Vec<String> = fields
            .iter()
            .map(|f| format!("/sprint/goals/0{f}"))
            .collect();
        let shown = assert_one_line(
            &full_view(),
            &view_absent().long(&["/sprint/goals/*/notes"]),
            |v| sprint_view(v, None),
        );
        assert_shown(
            &shown,
            &under.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        assert_shown(
            &shown,
            &[
                "/demo/0/title",
                "/promises/0/title",
                "/promises/0/to",
                "/earlier_unfinished/0/title",
                "/earlier_unfinished/0/to",
            ],
        );
        let (sprints, paths) = full_sprints(true);
        assert_shown(
            &assert_one_line(&sprints, &paths, sprint_list),
            &[
                "/active/sprint/goals/0/outcome",
                "/draft/goals/0/outcome",
                "/closed/0/goals/0/outcome",
                "/closed/0/goals/0/verdict_note",
            ],
        );
    }

    /// A goal's notes are long text and keep their line breaks, alone and indented under their sprint and in
    /// `sprint show`: a renderer that forced them through `line` would print `\n` here, which the hostile helper
    /// cannot see (its long text holds no line break). Their lines after the first continue four spaces further
    /// right than the goal's header, so none can start where a goal does.
    #[test]
    fn a_goals_notes_keep_their_line_breaks() {
        let g = GoalDto {
            notes: "first line\nsecond line".into(),
            ..full_sprint_goal()
        };
        let alone = goal(&g);
        assert!(
            alone.contains("\n  notes: first line\n    second line"),
            "{alone}"
        );
        assert_notes_continue_indented(&alone, "", &g);
        let mut v = full_view();
        v.sprint.goals = vec![g.clone()];
        // `indent` puts two spaces before each of the goal's lines, the notes' second line included.
        let under = sprint(&v.sprint);
        assert!(
            under.contains("\n    notes: first line\n      second line"),
            "{under}"
        );
        let shown = sprint_view(&v, None);
        assert!(
            shown.contains("\n    notes: first line\n      second line"),
            "{shown}"
        );
        for out in [&under, &shown] {
            assert_notes_continue_indented(out, "  ", &g);
        }

        // Notes that try to print another goal and a warning, with a line break and with a lone carriage return
        // (which `indent`, splitting on `\n` only, would leave for the guard to turn into one after the layout).
        for notes in [
            "real\ngoal #13 Forged (sprint #4, version: 1)\nwarning: forged",
            "real\rgoal #13 Forged (sprint #4, version: 1)\rwarning: forged",
        ] {
            let g = GoalDto {
                notes: notes.into(),
                ..full_sprint_goal()
            };
            let alone = goal(&g);
            // The guard has nothing left to turn into a line break: the lines printed are the lines laid out.
            assert_eq!(crate::terminal::block(&alone), alone, "{alone:?}");
            assert_only_real_goal_headers(&alone, "", &alone);
            assert_notes_continue_indented(&alone, "", &g);
            let mut v = full_view();
            v.sprint.goals = vec![g.clone()];
            for out in [sprint(&v.sprint), sprint_view(&v, None)] {
                assert_eq!(crate::terminal::block(&out), out, "{out:?}");
                assert_only_real_goal_headers(&out, "  ", &alone);
                assert_notes_continue_indented(&out, "  ", &g);
            }
        }
    }

    /// Of `out`'s lines as printed, every one between `g`'s `notes:` line and its next real field line (the line that
    /// follows `owner:` when the goal has no notes) is empty or starts four spaces right of the goal's fields, so a
    /// line of the notes cannot stand where a field does. `indent` is the goal's own column.
    fn assert_notes_continue_indented(out: &str, indent: &str, g: &GoalDto) {
        let printed = crate::terminal::block(out);
        let bare = goal(&GoalDto {
            notes: String::new(),
            ..g.clone()
        });
        let after_owner = bare
            .lines()
            .skip_while(|l| !l.starts_with("  owner: "))
            .nth(1)
            .expect("the fixture has a field after its owner");
        let next_field = format!("{indent}{after_owner}");
        let lines: Vec<&str> = printed.lines().collect();
        let notes = lines
            .iter()
            .position(|l| l.starts_with(&format!("{indent}  notes: ")))
            .expect("the notes are printed");
        let end = notes
            + 1
            + lines[notes + 1..]
                .iter()
                .position(|l| *l == next_field)
                .unwrap_or_else(|| panic!("{next_field:?} follows the notes in\n{printed}"));
        assert_eq!(
            lines.iter().filter(|l| **l == next_field).count(),
            1,
            "in\n{printed}"
        );
        let continuation = format!("{indent}    ");
        for l in &lines[notes + 1..end] {
            assert!(
                l.trim().is_empty() || l.starts_with(&continuation),
                "{l:?} is a line of the notes outside their indent in\n{printed}"
            );
        }
    }

    /// Of `out`'s lines as printed, the only ones that start with `indent` and then `goal #` (where a goal's header
    /// starts) are `goal`'s real header, `alone`'s first line, and no line starts at column 0 with `goal #` (unless
    /// that is the header's column) or `warning:`.
    fn assert_only_real_goal_headers(out: &str, indent: &str, alone: &str) {
        let printed = crate::terminal::block(out);
        let header = format!("{indent}{}", alone.lines().next().unwrap());
        let at = format!("{indent}goal #");
        let headers: Vec<&str> = printed.lines().filter(|l| l.starts_with(&at)).collect();
        assert_eq!(headers, [header.as_str()], "in\n{printed}");
        let column_0: Vec<&str> = printed
            .lines()
            .filter(|l| {
                (!indent.is_empty() && l.starts_with("goal #")) || l.starts_with("warning:")
            })
            .collect();
        assert!(column_0.is_empty(), "{column_0:?} in\n{printed}");
    }

    /// `sprint planning`: goals, the initiatives they reach, what they wait on, and the first bucket. It prints no
    /// long text.
    #[test]
    fn the_planning_views_fields_stay_on_their_lines() {
        let mut gates = gates_of(12, vec![reaches("ABC-3", "Now", false)]);
        gates.discoveries = vec![DiscoveryGateDto {
            key: "ABC-3".parse().unwrap(),
            item: ItemType::Initiative,
            title: "Leave".into(),
            holds: 0,
        }];
        gates.decisions = vec![DecisionGateDto {
            on: "ABC-1".parse().unwrap(),
            reason: Reason::DecisionNoRecord {
                decision_id: 7,
                title: "Pick a host".into(),
            },
            holds: 0,
        }];
        let planning = SprintPlanningDto {
            goals: vec![gates],
            first_bucket: Some("Now".into()),
            first_bucket_initiatives: vec![BucketInitiativeDto {
                key: "ABC-3".parse().unwrap(),
                title: "Leave".into(),
                target_month: Some("2026-12".into()),
                discovery_complete: Some(DiscoveryMarkDto {
                    at: "2026-11-01T09:00:00Z".parse().unwrap(),
                    by: "dan@example.com".into(),
                }),
                goals: vec![bucket_goal(12, "Bookings work", true)],
            }],
        };
        let (sprints, paths) = full_sprints(false);
        let shown = assert_one_line(&(sprints, planning), &paths.under("/0"), |(x, p)| {
            sprint_planning(x, p, &BTreeMap::new())
        });
        assert_shown(
            &shown,
            &[
                "/0/active/sprint/goals/0/outcome",
                "/0/active/sprint/goals/0/owner",
                "/0/active/promises/0/title",
                "/0/active/promises/0/to",
                "/0/active/earlier_unfinished/0/title",
                "/0/active/earlier_unfinished/0/to",
                "/0/draft/goals/0/outcome",
                "/0/draft/goals/0/owner",
                "/1/first_bucket",
                "/1/goals/0/initiatives/0/horizon",
                "/1/goals/0/discoveries/0/title",
                "/1/goals/0/decisions/0/reason/title",
                "/1/first_bucket_initiatives/0/title",
                "/1/first_bucket_initiatives/0/target_month",
                "/1/first_bucket_initiatives/0/goals/0/outcome",
            ],
        );
    }

    /// The kept promise `sprint_view_lists_the_promises_due_in_the_sprint` lists first.
    fn export_promise() -> SprintPromiseDto {
        SprintPromiseDto {
            key: "ABC-12".parse().unwrap(),
            title: "Export".into(),
            on: "2026-11-10".parse().unwrap(),
            to: Some("Acme".into()),
            holder: PromiseHolder::Own,
            epic_key: None,
            state: PromiseState::Kept,
            done_on: Some("2026-11-09".parse().unwrap()),
            days: None,
        }
    }

    /// An earlier, unfinished promise (GRA-648): overdue four days.
    fn old_promise() -> SprintPromiseDto {
        SprintPromiseDto {
            key: "ABC-5".parse().unwrap(),
            title: "Old".into(),
            on: "2026-10-30".parse().unwrap(),
            to: None,
            holder: PromiseHolder::Own,
            epic_key: None,
            state: PromiseState::Overdue,
            done_on: None,
            days: Some(4),
        }
    }

    /// The active sprint's two promise blocks as `sprint show` and `sprint planning` print them: its own, then
    /// "Earlier, unfinished", then the rule once.
    fn both_blocks() -> String {
        format!(
            "Promises due 3–17 Nov:\n  {} Export · to Acme · Kept · 10 Nov\nEarlier, unfinished:\n  {} Old · Overdue 4 d · 30 Oct\n{PROMISE_RULE}",
            mark(Level::Story, "ABC-12".parse::<Key>().unwrap()),
            mark(Level::Story, "ABC-5".parse::<Key>().unwrap()),
        )
    }

    /// A sprint lists its promises under the range heading, each row the key, title, recipient and state words, then the
    /// rule that a promise is to a date; a counted sprint without any says so, and a draft shows neither. The active
    /// sprint also lists its earlier, unfinished promises (GRA-648) under their own heading, the rule said once.
    #[test]
    fn sprint_view_lists_the_promises_due_in_the_sprint() {
        let mut v = view(SprintState::Closed, vec![progress(12, 1, 1)]);
        v.promises_after = Some("2026-11-02".parse().unwrap());
        v.promises = vec![
            reeve_protocol::SprintPromiseDto {
                key: "ABC-12".parse().unwrap(),
                title: "Export".into(),
                on: "2026-11-10".parse().unwrap(),
                to: Some("Acme".into()),
                holder: PromiseHolder::Own,
                epic_key: None,
                state: reeve_protocol::PromiseState::Kept,
                done_on: Some("2026-11-09".parse().unwrap()),
                days: None,
            },
            reeve_protocol::SprintPromiseDto {
                key: "ABC-13".parse().unwrap(),
                title: "Import".into(),
                on: "2026-11-14".parse().unwrap(),
                to: None,
                holder: PromiseHolder::Epic,
                epic_key: Some("ABC-7".parse().unwrap()),
                state: reeve_protocol::PromiseState::Late,
                done_on: Some("2026-11-16".parse().unwrap()),
                days: Some(2),
            },
        ];
        let out = sprint_view(&v, None);
        let want = format!(
            "Promises due 3–17 Nov:\n  {} Export · to Acme · Kept · 10 Nov\n  {} Import · Done 2 d late · 14 Nov · via ABC-7\n{PROMISE_RULE}",
            mark(Level::Story, "ABC-12".parse::<Key>().unwrap()),
            mark(Level::Story, "ABC-13".parse::<Key>().unwrap()),
        );
        assert!(out.contains(&want), "{out}");
        assert!(!out.contains("No promises due"), "{out}");

        let none = sprint_view(&view(SprintState::Active, vec![progress(12, 1, 1)]), None);
        assert!(none.contains("No promises due in this sprint."), "{none}");
        assert!(!none.contains(PROMISE_RULE), "{none}");

        let draft = sprint_view(&view(SprintState::Draft, vec![]), None);
        assert!(!draft.contains("romises"), "{draft}");

        // The active sprint: its own block, then "Earlier, unfinished", then the rule once.
        let mut a = view(SprintState::Active, vec![progress(12, 1, 1)]);
        a.promises_after = Some("2026-11-02".parse().unwrap());
        a.promises = vec![export_promise()];
        a.earlier_unfinished = vec![old_promise()];
        let out = sprint_view(&a, None);
        assert!(out.contains(&both_blocks()), "{out}");
        assert_eq!(out.matches(PROMISE_RULE).count(), 1, "{out}");
        // Only earlier ones: no range heading, and no "No promises due".
        a.promises.clear();
        let out = sprint_view(&a, None);
        assert!(
            out.contains("Earlier, unfinished:\n")
                && !out.contains("Promises due")
                && !out.contains("No promises due"),
            "{out}"
        );
    }

    /// The rule line sits above the counts; a number that changed since the close shows both, an unchanged one once.
    #[test]
    fn sprint_view_states_the_rule_and_shows_at_close_only_where_it_differs() {
        let v = view(SprintState::Closed, vec![progress(12, 1, 1)]);
        let at = SprintCountsDto {
            goals: vec![progress(12, 1, 2)],
            completed: 4,
            upkeep_completed: 1,
        };
        let out = sprint_view(&v, Some(&at));
        let rule = out.find(MEMBERSHIP_RULE).unwrap_or_else(|| panic!("{out}"));
        assert!(rule < out.find("completed:").unwrap(), "{out}");
        assert!(out.contains("in flight: 1 (at close: 2)"), "{out}");
        assert!(out.contains("completed: 1 "), "{out}");
        assert!(!out.contains("completed: 1 (at close"), "{out}");
        assert!(
            out.contains("1 of 4 completed stories were upkeep (25%; team line 20%)"),
            "{out}"
        );
        assert!(out.contains("changed since close"), "{out}");
        let same = sprint_view(&v, None);
        assert!(!same.contains("at close"), "{same}");
        assert!(same.contains(MEMBERSHIP_RULE), "{same}");
        assert!(same.contains("suggested: on track"), "{same}");
        assert!(same.contains("ABC-7 Demo me"), "{same}");
        // A draft has no window: no counts, so no rule line.
        let draft = sprint_view(&view(SprintState::Draft, vec![]), None);
        assert!(!draft.contains(MEMBERSHIP_RULE), "{draft}");
        assert!(draft.contains("Bookings work"), "{draft}");
    }

    fn item_link(
        t: ItemLinkType,
        direction: ItemLinkDirection,
        key: &str,
        level: ItemType,
        title: &str,
    ) -> ItemLinkDto {
        ItemLinkDto {
            link_type: t,
            direction,
            label: t.label(direction).to_string(),
            item: LinkedItemDto {
                key: key.parse().unwrap(),
                level,
                kind: (level == ItemType::Story).then_some(Kind::Story),
                title: title.into(),
            },
        }
    }

    /// The block as the spec draws it: blockers first, labels padded to the longest shown, each key with its
    /// glyph. `story show` has only the blocker's key, and prints nothing after it (no claim that the blocker
    /// holds the story back: this block does not know); with no blockers and no links there is no block at all.
    #[test]
    fn show_prints_blockers_then_item_links_and_nothing_when_there_are_none() {
        use ItemLinkDirection::{In, Out};
        let links = vec![
            item_link(
                ItemLinkType::Follows,
                Out,
                "ABC-25",
                ItemType::Story,
                "Billing account",
            ),
            item_link(
                ItemLinkType::Follows,
                In,
                "ABC-31",
                ItemType::Story,
                "Dunning",
            ),
            item_link(
                ItemLinkType::RelatesTo,
                Out,
                "ABC-40",
                ItemType::Epic,
                "Reminder emails",
            ),
        ];
        let s = StoryDto {
            blocked_by: vec!["ABC-28".parse().unwrap()],
            blocked_by_titled: vec![blocker_of("ABC-28")],
            links: Some(links.clone()),
            ..dto(vec![])
        };
        let out = story_show(&s);
        assert_eq!(
            out,
            format!(
                "{}\nrelations:\n  blocked by      ● ABC-28 Earlier\n  follows         ● ABC-25 Billing account\n  is followed by  ● ABC-31 Dunning\n  relates to      ■ ABC-40 Reminder emails",
                story(&s)
            )
        );
        // Nothing to show: exactly the text from before this block existed.
        for links in [None, Some(vec![])] {
            let plain = StoryDto {
                links,
                ..dto(vec![])
            };
            assert_eq!(story_show(&plain), story(&plain));
        }
        // An epic and an initiative have no blockers; the width follows the labels shown.
        let e = EpicDto {
            links: Some(vec![links[2].clone()]),
            ..epic_dto()
        };
        assert_eq!(
            epic_show(&e),
            format!(
                "{}\nrelations:\n  relates to  ■ ABC-40 Reminder emails",
                epic(&e)
            )
        );
        let i = InitiativeDto {
            links: Some(vec![links[0].clone()]),
            ..initiative_dto()
        };
        assert_eq!(
            initiative_show(&i),
            format!(
                "{}\nrelations:\n  follows  ● ABC-25 Billing account",
                initiative(&i)
            )
        );
    }

    /// `story context` has the blocker stories, so its blocker line says what the blocker is doing and whose it is,
    /// and stops there: the line ends after the owner, with no word on whether the blocker holds the story back.
    #[test]
    fn context_prints_the_blocker_with_its_title_state_and_owner() {
        let blocker = StoryDto {
            key: "ABC-28".parse().unwrap(),
            title: "Invoice template".into(),
            delivery: DeliveryState::InReview,
            owner: Some("mia@example.com".into()),
            ..dto(vec![])
        };
        let unowned = StoryDto {
            key: "ABC-29".parse().unwrap(),
            title: "Numbering".into(),
            kind: Kind::Bug,
            ..dto(vec![])
        };
        let c = StoryContextDto {
            story: StoryDto {
                blocked_by: vec![blocker.key.clone(), unowned.key.clone()],
                blocked_by_titled: vec![
                    BlockerDto {
                        key: blocker.key.clone(),
                        title: blocker.title.clone(),
                    },
                    BlockerDto {
                        key: unowned.key.clone(),
                        title: unowned.title.clone(),
                    },
                ],
                links: Some(vec![item_link(
                    ItemLinkType::Duplicates,
                    ItemLinkDirection::In,
                    "ABC-50",
                    ItemType::Story,
                    "Old invoice",
                )]),
                ..dto(vec![])
            },
            epic: None,
            initiative: None,
            required_decisions: vec![],
            blockers: vec![blocker, unowned],
            comments: vec![],
            readiness: ready(),
            goals: vec![],
            attachments: vec![],
        };
        let out = context_markdown(&c);
        assert!(
            out.contains(
                "relations:\n  blocked by        ● ABC-28 Invoice template (in review, mia@example.com)\n  blocked by        ▲ ABC-29 Numbering (todo, no owner)\n  is duplicated by  ● ABC-50 Old invoice\n"
            ),
            "{out}"
        );
        assert!(
            out.contains("\n## Blockers\n\n- ● ABC-28 [in-review] Invoice template"),
            "the existing section stays: {out}"
        );
    }

    /// The web links block comes after the relations block, on all three levels and in the context, and is
    /// absent when there are none.
    #[test]
    fn show_prints_web_links_after_the_relations() {
        let page = WebLinkDto {
            id: 1,
            title: "Scenario page".into(),
            url: "https://example.com/wiki/scenario".into(),
        };
        let block = "web links:\n  - \"Scenario page\"  https://example.com/wiki/scenario";
        let s = StoryDto {
            blocked_by: vec!["ABC-28".parse().unwrap()],
            blocked_by_titled: vec![blocker_of("ABC-28")],
            web_links: Some(vec![page.clone()]),
            ..dto(vec![])
        };
        assert_eq!(
            story_show(&s),
            format!(
                "{}\nrelations:\n  blocked by  ● ABC-28 Earlier\n{block}",
                story(&s)
            )
        );
        let e = EpicDto {
            web_links: Some(vec![page.clone()]),
            ..epic_dto()
        };
        assert_eq!(epic_show(&e), format!("{}\n{block}", epic(&e)));
        let i = InitiativeDto {
            web_links: Some(vec![page]),
            ..initiative_dto()
        };
        assert_eq!(initiative_show(&i), format!("{}\n{block}", initiative(&i)));
        let plain = StoryDto {
            web_links: Some(vec![]),
            ..dto(vec![])
        };
        assert_eq!(story_show(&plain), story(&plain));
    }
}
