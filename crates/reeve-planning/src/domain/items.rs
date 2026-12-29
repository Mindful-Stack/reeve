use chrono::{DateTime, Utc};
use reeve_protocol::{DeliveryState, EpicResolution, Key, Kind, Reason, Resolution, TokenKind};

#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveryMark {
    pub at: DateTime<Utc>,
    pub by: String,
}

/// An owner as a request supplies it: normalised, and a blank one is no owner (lore/knowledge/domain/planning.md).
pub fn supplied_owner(owner: Option<&str>) -> Option<String> {
    owner
        .map(reeve_protocol::normalise_email)
        .filter(|e| !e.is_empty())
}

/// Private fields; constructed only by `new` (validated) or `from_persisted` (trusted rows).
#[derive(Debug, Clone, PartialEq)]
pub struct Initiative {
    key: Key,
    title: String,
    brief: String,
    horizon: String,
    target_month: Option<String>,
    owner: Option<String>,
    discovery: Option<DiscoveryMark>,
    external_ref: Option<String>,
    version: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Epic {
    key: Key,
    title: String,
    initiative: Option<Key>,
    brief: String,
    discovery: Option<DiscoveryMark>,
    external_ref: Option<String>,
    closing: Option<EpicClosing>,
    version: i64,
}

/// How an epic is closed (kb/ADR-0036 R1, R2): a merge names the epic its work went into, and may move its open stories
/// there instead of being refused for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closing {
    Completed,
    Dropped,
    Merged { into: Key, move_stories: bool },
}

impl Closing {
    pub fn resolution(&self) -> EpicResolution {
        match self {
            Closing::Completed => EpicResolution::Completed,
            Closing::Dropped => EpicResolution::Dropped,
            Closing::Merged { .. } => EpicResolution::Merged,
        }
    }
    /// The epic a merge goes into; `None` for any other closing.
    pub fn merged_into(&self) -> Option<&Key> {
        match self {
            Closing::Merged { into, .. } => Some(into),
            _ => None,
        }
    }
}

/// A closed epic's closing as stored; `merged_into` is set exactly when the resolution is `Merged`.
#[derive(Debug, Clone, PartialEq)]
pub struct EpicClosing {
    pub at: DateTime<Utc>,
    pub by: String,
    pub resolution: EpicResolution,
    pub merged_into: Option<Key>,
}

/// Why `Epic::close` refuses: a merge into the epic itself (a malformed request), or a refusal the caller is told.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CloseRefused {
    #[error("an epic cannot be merged into itself")]
    IntoItself,
    #[error("refused: {0:?}")]
    Refused(Reason),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Criterion {
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    key: Key,
    title: String,
    kind: Kind,
    epic: Option<Key>,
    description: String,
    criteria: Vec<Criterion>,
    owner: Option<String>,
    labels: Vec<String>,
    rank: i32,
    delivery: DeliveryState,
    resolution: Option<Resolution>,
    external_ref: Option<String>,
    version: i64,
    done_at: Option<DateTime<Utc>>,
    started_at: Option<DateTime<Utc>>,
}

/// A requested delivery move: the target state, the resolution when entering done, and an override's written reason.
#[derive(Debug, Clone)]
pub struct Move {
    pub to: DeliveryState,
    pub resolution: Option<Resolution>,
    pub override_reason: Option<String>,
}

/// What a move did: nothing (same state, same resolution), or a move from `from`, overriding the gate when
/// `override_reason` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    Unchanged,
    Moved {
        from: DeliveryState,
        override_reason: Option<String>,
        /// The move made its mover the owner (kb/ADR-0027 R6).
        took_owner: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoveRefused {
    #[error("story is not ready")]
    NotReady,
    #[error("automation tokens cannot override the gate")]
    AutomationCannotOverride,
    #[error("an override needs a written reason")]
    OverrideNeedsReason,
    #[error("entering done requires a resolution")]
    ResolutionRequired,
    #[error("completed is only allowed from an active state")]
    CompletedNeedsActiveOrigin,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ItemError {
    #[error("title must be 1..=200 characters")]
    Title,
    #[error("horizon {0:?} is not one of the configured buckets")]
    Horizon(String),
    #[error("a criterion must not be blank")]
    BlankCriterion,
    /// A title holds a character `reeve_protocol::is_off_the_line` names.
    #[error(
        "a title must be one line of plain text (no tabs, line breaks or direction characters)"
    )]
    UnsafeTitle,
    /// Criterion number `n` (counting from 1) holds one.
    #[error(
        "criterion {0} must be one line of plain text (no tabs, line breaks or direction characters)"
    )]
    UnsafeCriterion(usize),
    /// The value is the caller's, cut by `reeve_protocol::echo`.
    #[error("target month must be YYYY-MM, for example 2027-03, not {0:?}")]
    TargetMonth(String),
}

/// A title: 1 to 200 characters, on one line (the rule of a web link's title and a template's name,
/// `reeve_protocol::is_off_the_line`). Every write judges it; migration 1019 cleaned the stored ones.
pub(crate) fn check_title(t: &str) -> Result<(), ItemError> {
    let n = t.trim().chars().count();
    if !(1..=200).contains(&n) {
        Err(ItemError::Title)
    } else if !reeve_protocol::is_one_line(t.trim()) {
        Err(ItemError::UnsafeTitle)
    } else {
        Ok(())
    }
}

/// A story's criteria, each judged trimmed: not blank, and on one line (a refusal numbers it from 1).
pub fn check_criteria<'a>(criteria: impl IntoIterator<Item = &'a str>) -> Result<(), ItemError> {
    for (i, c) in criteria.into_iter().enumerate() {
        let c = c.trim();
        if c.is_empty() {
            return Err(ItemError::BlankCriterion);
        }
        if !reeve_protocol::is_one_line(c) {
            return Err(ItemError::UnsafeCriterion(i + 1));
        }
    }
    Ok(())
}

/// A horizon the initiative already has is always valid (its bucket may have been unlisted since); a different one
/// must be a configured bucket.
pub fn check_horizon_change(
    current: &str,
    next: &str,
    buckets: &[String],
) -> Result<(), ItemError> {
    if next == current || buckets.iter().any(|b| b == next) {
        Ok(())
    } else {
        Err(ItemError::Horizon(next.into()))
    }
}

/// A target month a request names must be a month (`reeve_protocol::is_target_month`): any other text would be
/// stored and then silently count as no month in the Now ranking. The one place that rule and its message are
/// written: the server's create and edit actions and plan validation all call it. The refusal repeats the value
/// cut by `reeve_protocol::echo`. It judges only what a request names. A stored month is
/// never passed here, so a month in another shape stays valid to keep, and the constructor (`Initiative::new`)
/// does not call it: an edit rebuilds through the constructor with the stored month, and the import keeps the
/// month the other tool had.
pub fn named_target_month(month: Option<String>) -> Result<Option<String>, ItemError> {
    match month {
        Some(m) if !reeve_protocol::is_target_month(&m) => {
            Err(ItemError::TargetMonth(reeve_protocol::echo(&m)))
        }
        other => Ok(other),
    }
}

impl Initiative {
    pub fn new(
        key: Key,
        title: &str,
        brief: &str,
        horizon: &str,
        buckets: &[String],
        target_month: Option<String>,
        owner: Option<String>,
    ) -> Result<Self, ItemError> {
        check_title(title)?;
        if !buckets.iter().any(|b| b == horizon) {
            return Err(ItemError::Horizon(horizon.into()));
        }
        Ok(Self {
            key,
            title: title.trim().into(),
            brief: brief.into(),
            horizon: horizon.into(),
            target_month,
            owner: supplied_owner(owner.as_deref()),
            discovery: None,
            external_ref: None,
            version: 1,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub fn from_persisted(
        key: Key,
        title: String,
        brief: String,
        horizon: String,
        target_month: Option<String>,
        owner: Option<String>,
        discovery: Option<DiscoveryMark>,
        external_ref: Option<String>,
        version: i64,
    ) -> Self {
        Self {
            key,
            title,
            brief,
            horizon,
            target_month,
            owner,
            discovery,
            external_ref,
            version,
        }
    }
    pub fn key(&self) -> &Key {
        &self.key
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn brief(&self) -> &str {
        &self.brief
    }
    pub fn horizon(&self) -> &str {
        &self.horizon
    }
    pub fn target_month(&self) -> Option<&str> {
        self.target_month.as_deref()
    }
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }
    pub fn discovery(&self) -> Option<&DiscoveryMark> {
        self.discovery.as_ref()
    }
    /// The origin a hand-created item records (a Jira key it was migrated from); validated by the handler.
    pub fn with_external_ref(mut self, external_ref: Option<String>) -> Self {
        self.external_ref = external_ref;
        self
    }
    pub fn external_ref(&self) -> Option<&str> {
        self.external_ref.as_deref()
    }
    pub fn version(&self) -> i64 {
        self.version
    }
}

impl Epic {
    pub fn new(
        key: Key,
        title: &str,
        initiative: Option<Key>,
        brief: &str,
    ) -> Result<Self, ItemError> {
        check_title(title)?;
        Ok(Self {
            key,
            title: title.trim().into(),
            initiative,
            brief: brief.into(),
            discovery: None,
            external_ref: None,
            closing: None,
            version: 1,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub fn from_persisted(
        key: Key,
        title: String,
        initiative: Option<Key>,
        brief: String,
        discovery: Option<DiscoveryMark>,
        external_ref: Option<String>,
        closing: Option<EpicClosing>,
        version: i64,
    ) -> Self {
        Self {
            key,
            title,
            initiative,
            brief,
            discovery,
            external_ref,
            closing,
            version,
        }
    }
    /// How the epic was closed; `None` while it is open.
    pub fn closing(&self) -> Option<&EpicClosing> {
        self.closing.as_ref()
    }
    /// A closed epic takes no story (kb/ADR-0036 R3): it is not placed in, imported into or merged into.
    pub fn takes_stories(&self) -> Result<(), Reason> {
        match self.closing {
            Some(_) => Err(Reason::EpicClosed {
                epic: self.key.clone(),
            }),
            None => Ok(()),
        }
    }
    /// A closed epic takes no new brief (kb/ADR-0036 R7), refused as it refuses a story; a brief equal to the
    /// stored one is not a change and passes.
    pub fn takes_brief(&self, brief: &str) -> Result<(), Reason> {
        if brief == self.brief {
            return Ok(());
        }
        self.takes_stories()
    }
    /// Closes the epic as `how` says (kb/ADR-0036 R1, R2), given the epic a merge goes into and the keys of its stories
    /// that are not done: the closing to write, or `None` when it is already closed this way (nothing to do). Refused
    /// when it is closed another way, when the merge's epic is closed, and while it has open stories unless a merge
    /// moves them.
    pub fn close(
        &self,
        how: &Closing,
        into: Option<&Epic>,
        open: Vec<Key>,
        by: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<EpicClosing>, CloseRefused> {
        if how.merged_into() == Some(&self.key) {
            return Err(CloseRefused::IntoItself);
        }
        if let Some(was) = &self.closing {
            if was.resolution == how.resolution() && was.merged_into.as_ref() == how.merged_into() {
                return Ok(None);
            }
            return Err(CloseRefused::Refused(Reason::EpicClosed {
                epic: self.key.clone(),
            }));
        }
        if let Some(target) = into {
            target.takes_stories().map_err(CloseRefused::Refused)?;
        }
        let moves = matches!(
            how,
            Closing::Merged {
                move_stories: true,
                ..
            }
        );
        if !open.is_empty() && !moves {
            return Err(CloseRefused::Refused(Reason::EpicHasOpenStories {
                stories: open,
            }));
        }
        Ok(Some(EpicClosing {
            at,
            by: by.into(),
            resolution: how.resolution(),
            merged_into: how.merged_into().cloned(),
        }))
    }
    /// The closing a reopen clears (kb/ADR-0036 R5); `None` when the epic is open and there is nothing to do.
    pub fn reopen(&self) -> Option<&EpicClosing> {
        self.closing.as_ref()
    }
    pub fn key(&self) -> &Key {
        &self.key
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn initiative(&self) -> Option<&Key> {
        self.initiative.as_ref()
    }
    pub fn brief(&self) -> &str {
        &self.brief
    }
    pub fn discovery(&self) -> Option<&DiscoveryMark> {
        self.discovery.as_ref()
    }
    /// The origin a hand-created item records (a Jira key it was migrated from); validated by the handler.
    pub fn with_external_ref(mut self, external_ref: Option<String>) -> Self {
        self.external_ref = external_ref;
        self
    }
    pub fn external_ref(&self) -> Option<&str> {
        self.external_ref.as_deref()
    }
    pub fn version(&self) -> i64 {
        self.version
    }
}

impl Story {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        key: Key,
        title: &str,
        kind: Kind,
        epic: Option<Key>,
        description: &str,
        criteria: Vec<String>,
        owner: Option<String>,
        labels: Vec<String>,
    ) -> Result<Self, ItemError> {
        check_title(title)?;
        check_criteria(criteria.iter().map(String::as_str))?;
        Ok(Self {
            key,
            title: title.trim().into(),
            kind,
            epic,
            description: description.into(),
            criteria: criteria
                .into_iter()
                .map(|t| Criterion {
                    text: t.trim().into(),
                    done: false,
                })
                .collect(),
            owner,
            labels,
            rank: 0,
            delivery: DeliveryState::Todo,
            resolution: None,
            external_ref: None,
            version: 1,
            done_at: None,
            started_at: None,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub fn from_persisted(
        key: Key,
        title: String,
        kind: Kind,
        epic: Option<Key>,
        description: String,
        criteria: Vec<Criterion>,
        owner: Option<String>,
        labels: Vec<String>,
        rank: i32,
        delivery: DeliveryState,
        resolution: Option<Resolution>,
        external_ref: Option<String>,
        version: i64,
    ) -> Self {
        Self {
            key,
            title,
            kind,
            epic,
            description,
            criteria,
            owner,
            labels,
            rank,
            delivery,
            resolution,
            external_ref,
            version,
            done_at: None,
            started_at: None,
        }
    }
    /// When the story entered done, as the store holds it: the store sets it on a move into done and clears it on a
    /// move out (kb/ADR-0025), so it is only as current as the row this story was read or written from.
    pub fn with_done_at(mut self, done_at: Option<DateTime<Utc>>) -> Self {
        self.done_at = done_at;
        self
    }
    pub fn done_at(&self) -> Option<DateTime<Utc>> {
        self.done_at
    }
    /// When the story last left `todo` or `done` for an active state, as the store holds it (as `with_done_at`).
    pub fn with_started_at(mut self, started_at: Option<DateTime<Utc>>) -> Self {
        self.started_at = started_at;
        self
    }
    pub fn started_at(&self) -> Option<DateTime<Utc>> {
        self.started_at
    }
    pub fn key(&self) -> &Key {
        &self.key
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn epic(&self) -> Option<&Key> {
        self.epic.as_ref()
    }
    pub fn description(&self) -> &str {
        &self.description
    }
    pub fn criteria(&self) -> &[Criterion] {
        &self.criteria
    }
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }
    pub fn labels(&self) -> &[String] {
        &self.labels
    }
    pub fn rank(&self) -> i32 {
        self.rank
    }
    pub fn delivery(&self) -> DeliveryState {
        self.delivery
    }
    pub fn resolution(&self) -> Option<Resolution> {
        self.resolution
    }
    /// The origin a hand-created item records (a Jira key it was migrated from); validated by the handler.
    pub fn with_external_ref(mut self, external_ref: Option<String>) -> Self {
        self.external_ref = external_ref;
        self
    }
    /// A migrated story created in the state its ticket had; the handler allows it only with a reference.
    pub fn grandfathered(mut self, delivery: DeliveryState) -> Self {
        self.delivery = delivery;
        self
    }
    pub fn external_ref(&self) -> Option<&str> {
        self.external_ref.as_deref()
    }
    pub fn version(&self) -> i64 {
        self.version
    }
    /// The delivery policy: two rules, everything else free (kb/ADR-0002 R4). Readiness is computed by the caller
    /// (kb/ADR-0027 R1); nothing about sprints or goals is an input (kb/ADR-0014 R4). On `Moved` the story carries
    /// the new delivery, the resolution (the given one when entering done, none otherwise) and, when it enters an
    /// active state without an owner, `actor_email` (normalised by the caller) as its owner (kb/ADR-0027 R6). Untouched on
    /// `Unchanged` and on refusal.
    pub fn move_to(
        &mut self,
        m: Move,
        ready: bool,
        via: TokenKind,
        actor_email: &str,
    ) -> Result<Moved, MoveRefused> {
        use DeliveryState::*;
        let from = self.delivery;
        // Done to done changes nothing unless a different resolution is named; then the done rule below applies to it,
        // so a completed story may be re-resolved as dropped, but a dropped one cannot become completed without
        // active work.
        let re_resolve = from == Done
            && m.to == Done
            && m.resolution.is_some()
            && m.resolution != self.resolution;
        if from == m.to && !re_resolve {
            return Ok(Moved::Unchanged);
        }
        let (resolution, override_reason) = if m.to == Done {
            match m.resolution {
                None => return Err(MoveRefused::ResolutionRequired),
                Some(Resolution::Completed) if !from.is_active() => {
                    return Err(MoveRefused::CompletedNeedsActiveOrigin);
                }
                Some(r) => (Some(r), None),
            }
        } else if m.to.is_active() && !from.is_active() && !ready {
            match (m.override_reason, via) {
                (None, _) => return Err(MoveRefused::NotReady),
                (Some(_), TokenKind::Automation) => {
                    return Err(MoveRefused::AutomationCannotOverride);
                }
                (Some(r), TokenKind::Interactive) if r.trim().is_empty() => {
                    return Err(MoveRefused::OverrideNeedsReason);
                }
                (Some(r), TokenKind::Interactive) => (None, Some(r.trim().to_string())),
            }
        } else {
            (None, None)
        };
        self.delivery = m.to;
        self.resolution = resolution;
        let took_owner = m.to.is_active() && self.owner.is_none();
        if took_owner {
            self.owner = Some(actor_email.to_string());
        }
        Ok(Moved::Moved {
            from,
            override_reason,
            took_owner,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(n: u64) -> Key {
        Key::new("ABC", n).unwrap()
    }
    fn epic_at(n: u64, closing: Option<EpicClosing>) -> Epic {
        Epic::from_persisted(
            k(n),
            "t".into(),
            None,
            String::new(),
            None,
            None,
            closing,
            1,
        )
    }
    fn merged(into: u64, move_stories: bool) -> Closing {
        Closing::Merged {
            into: k(into),
            move_stories,
        }
    }

    /// kb/ADR-0036 R1-R3 on the epic itself. Catches a merge into itself, a second close that replaces the first one's
    /// resolution, a replay that writes again, a merge into a closed epic, and open stories left behind by anything
    /// but a merge that moves them.
    #[test]
    fn an_epic_closes_once_into_an_open_epic_and_never_strands_open_stories() {
        let at = Utc::now();
        let open = epic_at(1, None);
        let refused = |r| Err(CloseRefused::Refused(r));
        assert_eq!(
            open.close(&merged(1, false), Some(&open), vec![], "dan", at),
            Err(CloseRefused::IntoItself)
        );
        let done = open
            .close(&Closing::Completed, None, vec![], "dan", at)
            .unwrap()
            .unwrap();
        assert_eq!(
            (done.resolution, done.merged_into.clone()),
            (EpicResolution::Completed, None)
        );
        let closed = epic_at(2, Some(done));
        assert_eq!(
            closed.close(&Closing::Completed, None, vec![], "dan", at),
            Ok(None)
        );
        assert_eq!(
            closed.close(&Closing::Dropped, None, vec![], "dan", at),
            refused(Reason::EpicClosed { epic: k(2) })
        );
        assert_eq!(
            closed.takes_stories(),
            Err(Reason::EpicClosed { epic: k(2) })
        );
        assert_eq!(
            open.close(&merged(2, true), Some(&closed), vec![], "dan", at),
            refused(Reason::EpicClosed { epic: k(2) })
        );
        let stories = vec![k(7), k(8)];
        for how in [Closing::Completed, Closing::Dropped, merged(3, false)] {
            assert_eq!(
                open.close(&how, Some(&epic_at(3, None)), stories.clone(), "dan", at),
                refused(Reason::EpicHasOpenStories {
                    stories: stories.clone()
                }),
                "{how:?}"
            );
        }
        let into = open
            .close(
                &merged(3, true),
                Some(&epic_at(3, None)),
                stories,
                "dan",
                at,
            )
            .unwrap()
            .unwrap();
        assert_eq!(into.merged_into, Some(k(3)));
        assert_eq!(
            closed.reopen().map(|c| c.resolution),
            Some(EpicResolution::Completed)
        );
        assert_eq!(open.reopen(), None);
    }

    /// A closed epic refuses a new brief the way it refuses a story; reopened, it takes one again. Catches a closed
    /// brief that can still be rewritten, and an unchanged brief (a form that sends every field) refused.
    #[test]
    fn a_closed_epic_refuses_a_new_brief_until_it_is_reopened() {
        let closing = epic_at(1, None)
            .close(&Closing::Completed, None, vec![], "dan", Utc::now())
            .unwrap()
            .unwrap();
        let closed = epic_at(2, Some(closing));
        assert_eq!(
            closed.takes_brief("new"),
            Err(Reason::EpicClosed { epic: k(2) })
        );
        assert_eq!(closed.takes_brief(""), Ok(()));
        assert_eq!(epic_at(2, None).takes_brief("new"), Ok(()));
    }

    /// The one rule for a month a request names. Catches: a shape other than YYYY-MM accepted; a missing month
    /// refused; a message other than the API's.
    #[test]
    fn a_named_target_month_must_be_yyyy_mm() {
        assert_eq!(named_target_month(None), Ok(None));
        assert_eq!(
            named_target_month(Some("2027-03".into())),
            Ok(Some("2027-03".into()))
        );
        for bad in ["soon", "March 2027", "2027-3", "2027-13", ""] {
            let e = named_target_month(Some(bad.into())).unwrap_err();
            assert_eq!(e, ItemError::TargetMonth(bad.into()), "{bad:?}");
            assert_eq!(
                e.to_string(),
                format!("target month must be YYYY-MM, for example 2027-03, not {bad:?}")
            );
        }
    }

    /// The value echoed in the refusal is cut at 200 characters, with a count of what was left out. Catches: a
    /// refusal that repeats 5,000 characters of caller text; a rule that does not echo through
    /// `reeve_protocol::echo`.
    #[test]
    fn a_long_named_target_month_is_echoed_cut() {
        let long = "å".repeat(5_000);
        let e = named_target_month(Some(long.clone())).unwrap_err();
        assert_eq!(e, ItemError::TargetMonth(reeve_protocol::echo(&long)));
        let ItemError::TargetMonth(echoed) = &e else {
            panic!("{e:?}")
        };
        assert_eq!(
            echoed,
            &format!("{}[cut: 4800 more characters]", "å".repeat(200))
        );
        assert!(
            e.to_string().chars().count() < 300,
            "{}",
            e.to_string().chars().count()
        );
    }
    const UNSAFE: [&str; 6] = [
        "a\tb",
        "a\nb",
        "a\u{1b}[2Jb",
        "a\u{2028}b",
        "a\u{202e}b",
        "a\0b",
    ];

    /// Catches: a title or criterion with a control character, line or paragraph separator or bidirectional control
    /// being stored from a create, at the item levels the constructors serve.
    #[test]
    fn a_new_item_refuses_an_unsafe_title_or_criterion() {
        let b = vec!["Now".to_string()];
        for bad in UNSAFE {
            let k = || "ABC-1".parse().unwrap();
            assert_eq!(
                Initiative::new(k(), bad, "", "Now", &b, None, None).unwrap_err(),
                ItemError::UnsafeTitle,
                "{bad:?}"
            );
            assert_eq!(
                Epic::new(k(), bad, None, "").unwrap_err(),
                ItemError::UnsafeTitle
            );
            assert_eq!(
                Story::new(k(), bad, Kind::Story, None, "", vec![], None, vec![]).unwrap_err(),
                ItemError::UnsafeTitle
            );
            assert_eq!(
                Story::new(
                    k(),
                    "t",
                    Kind::Story,
                    None,
                    "",
                    vec!["ok".into(), bad.into()],
                    None,
                    vec![]
                )
                .unwrap_err(),
                ItemError::UnsafeCriterion(2)
            );
        }
        assert!(
            Epic::new(
                "ABC-1".parse().unwrap(),
                "Åke \u{200d} 😀",
                None,
                "multi\nline brief"
            )
            .is_ok()
        );
    }

    #[test]
    fn new_validates_title_and_horizon() {
        let b = vec!["Now".to_string(), "Later".to_string()];
        assert_eq!(
            Initiative::new("ABC-1".parse().unwrap(), " ", "", "Now", &b, None, None).unwrap_err(),
            ItemError::Title
        );
        assert!(matches!(
            Initiative::new("ABC-1".parse().unwrap(), "x", "", "Soon", &b, None, None).unwrap_err(),
            ItemError::Horizon(_)
        ));
        assert_eq!(
            Story::new(
                "ABC-2".parse().unwrap(),
                "t",
                Kind::Story,
                None,
                "",
                vec!["ok".into(), " ".into()],
                None,
                vec![]
            )
            .unwrap_err(),
            ItemError::BlankCriterion
        );
    }
    #[test]
    fn a_kept_horizon_is_valid_and_a_changed_one_must_be_a_bucket() {
        let b = vec!["Soon".to_string(), "Later".to_string()];
        assert_eq!(check_horizon_change("Now", "Now", &b), Ok(()));
        assert_eq!(check_horizon_change("Now", "Soon", &b), Ok(()));
        assert_eq!(
            check_horizon_change("Now", "Someday", &b),
            Err(ItemError::Horizon("Someday".into()))
        );
        assert_eq!(check_horizon_change("Soon", "Soon", &[]), Ok(()));
    }
    #[test]
    fn title_and_criteria_are_trimmed() {
        let s = Story::new(
            "ABC-2".parse().unwrap(),
            "  t  ",
            Kind::Story,
            None,
            "",
            vec!["  ok ".into()],
            None,
            vec![],
        )
        .unwrap();
        assert_eq!(s.title(), "t");
        assert_eq!(s.criteria()[0].text, "ok");
    }
    #[test]
    fn title_length_boundary() {
        let new = |t: &str| Epic::new("ABC-2".parse().unwrap(), t, None, "");
        assert!(new(&"a".repeat(200)).is_ok());
        assert_eq!(new(&"a".repeat(201)).unwrap_err(), ItemError::Title);
    }
    #[test]
    fn horizon_match_is_exact() {
        let b = vec!["Now".to_string()];
        for h in ["now", " Now"] {
            assert!(matches!(
                Initiative::new("ABC-1".parse().unwrap(), "x", "", h, &b, None, None).unwrap_err(),
                ItemError::Horizon(_)
            ));
        }
    }

    mod moves {
        use super::super::*;
        use reeve_protocol::{DeliveryState::*, Resolution, TokenKind};

        fn story(
            delivery: DeliveryState,
            resolution: Option<Resolution>,
            owner: Option<&str>,
        ) -> Story {
            Story::from_persisted(
                "ABC-1".parse().unwrap(),
                "t".into(),
                Kind::Story,
                None,
                "".into(),
                vec![],
                owner.map(Into::into),
                vec![],
                0,
                delivery,
                resolution,
                None,
                3,
            )
        }
        fn mv(to: DeliveryState, resolution: Option<Resolution>, why: Option<&str>) -> Move {
            Move {
                to,
                resolution,
                override_reason: why.map(Into::into),
            }
        }
        /// One move of a fresh story: it starts in `from` (with `current` as its resolution), unowned; returns the
        /// outcome and the story after the call.
        #[allow(clippy::too_many_arguments)]
        fn go(
            from: DeliveryState,
            current: Option<Resolution>,
            to: DeliveryState,
            ready: bool,
            resolution: Option<Resolution>,
            why: Option<&str>,
            via: TokenKind,
        ) -> (Result<Moved, MoveRefused>, Story) {
            let mut s = story(from, current, None);
            let r = s.move_to(mv(to, resolution, why), ready, via, "dan@example.com");
            (r, s)
        }
        /// `go`'s story has no owner, so a move into work makes its mover the owner.
        fn plain(from: DeliveryState, to: DeliveryState) -> Result<Moved, MoveRefused> {
            Ok(Moved::Moved {
                from,
                override_reason: None,
                took_owner: to.is_active(),
            })
        }
        const I: TokenKind = TokenKind::Interactive;
        const A: TokenKind = TokenKind::Automation;

        #[test]
        fn ready_story_may_enter_active_from_todo_or_done() {
            for from in [Todo, Done] {
                for to in [InProgress, InReview, Testing] {
                    let (r, s) = go(from, None, to, true, None, None, I);
                    assert_eq!(r, plain(from, to));
                    assert_eq!((s.delivery(), s.resolution()), (to, None));
                }
            }
        }
        #[test]
        fn unready_story_needs_an_interactive_override_to_enter_active() {
            assert_eq!(
                go(Todo, None, Testing, false, None, None, I).0,
                Err(MoveRefused::NotReady)
            );
            let (r, s) = go(Todo, None, Testing, false, None, Some("urgent fix"), I);
            assert_eq!(
                r,
                Ok(Moved::Moved {
                    from: Todo,
                    override_reason: Some("urgent fix".into()),
                    took_owner: true
                })
            );
            assert_eq!(s.delivery(), Testing);
            assert_eq!(
                go(Todo, None, Testing, false, None, Some("urgent fix"), A).0,
                Err(MoveRefused::AutomationCannotOverride)
            );
            assert_eq!(
                go(Todo, None, InProgress, false, None, Some("   "), I).0,
                Err(MoveRefused::OverrideNeedsReason)
            );
        }
        #[test]
        fn moves_between_active_states_are_free() {
            for (a, b) in [
                (InProgress, InReview),
                (InReview, Testing),
                (Testing, InProgress),
                (InReview, InProgress),
            ] {
                assert_eq!(go(a, None, b, false, None, None, I).0, plain(a, b));
            }
            assert_eq!(
                go(InProgress, None, Todo, false, None, None, I).0,
                plain(InProgress, Todo),
                "release is free"
            );
        }
        #[test]
        fn done_needs_a_resolution_and_completed_needs_an_active_origin() {
            assert_eq!(
                go(Testing, None, Done, false, None, None, I).0,
                Err(MoveRefused::ResolutionRequired)
            );
            let (r, s) = go(
                Testing,
                None,
                Done,
                false,
                Some(Resolution::Completed),
                None,
                I,
            );
            assert_eq!(r, plain(Testing, Done));
            assert_eq!(s.resolution(), Some(Resolution::Completed));
            assert_eq!(
                go(
                    Todo,
                    None,
                    Done,
                    false,
                    Some(Resolution::Completed),
                    None,
                    I
                )
                .0,
                Err(MoveRefused::CompletedNeedsActiveOrigin)
            );
            let (r, s) = go(Todo, None, Done, false, Some(Resolution::Dropped), None, I);
            assert_eq!(
                r,
                plain(Todo, Done),
                "dropping from todo is the one ungated exit"
            );
            assert_eq!(s.resolution(), Some(Resolution::Dropped));
        }
        #[test]
        fn edge_cases() {
            for (from, to) in [(Todo, InProgress), (Done, Testing)] {
                for tk in [I, A] {
                    let (r, _) = go(from, None, to, true, None, Some("why"), tk);
                    assert_eq!(r, plain(from, to));
                }
            }
            let dropped = Some(Resolution::Dropped);
            assert_eq!(
                go(Done, dropped, Done, false, dropped, None, I).0,
                Ok(Moved::Unchanged),
                "same resolution"
            );
            assert_eq!(
                go(Done, dropped, Done, false, None, None, I).0,
                Ok(Moved::Unchanged),
                "no resolution named"
            );
            assert_eq!(
                go(
                    Done,
                    dropped,
                    Done,
                    false,
                    Some(Resolution::Completed),
                    None,
                    I
                )
                .0,
                Err(MoveRefused::CompletedNeedsActiveOrigin),
                "dropped cannot become completed without active work"
            );
            let (r, s) = go(
                Done,
                Some(Resolution::Completed),
                Done,
                false,
                dropped,
                None,
                I,
            );
            assert_eq!(
                r,
                plain(Done, Done),
                "a completed story may be re-resolved as dropped"
            );
            assert_eq!(s.resolution(), dropped);
            assert_eq!(
                go(Done, None, Todo, false, None, None, I).0,
                plain(Done, Todo)
            );
            assert_eq!(
                go(Done, None, InProgress, false, None, None, I).0,
                Err(MoveRefused::NotReady)
            );
            for from in [InProgress, InReview, Testing] {
                let (r, s) = go(
                    from,
                    None,
                    Done,
                    false,
                    Some(Resolution::Completed),
                    None,
                    I,
                );
                assert_eq!(r, plain(from, Done));
                assert_eq!(s.resolution(), Some(Resolution::Completed));
            }
            assert_eq!(
                go(Todo, None, Testing, false, None, Some("  "), A).0,
                Err(MoveRefused::AutomationCannotOverride)
            );
            assert_eq!(
                go(Todo, None, Testing, false, None, Some("  urgent  "), I).0,
                Ok(Moved::Moved {
                    from: Todo,
                    override_reason: Some("urgent".into()),
                    took_owner: true
                })
            );
        }
        #[test]
        fn same_state_is_a_no_op() {
            assert_eq!(
                go(Todo, None, Todo, false, None, None, I).0,
                Ok(Moved::Unchanged)
            );
        }

        /// A refusal leaves the story exactly as it was. Catches a move_to that assigns before validating.
        #[test]
        fn a_refused_move_leaves_the_story_untouched() {
            for (s, m, ready, via) in [
                (
                    story(Todo, None, None),
                    mv(InProgress, None, None),
                    false,
                    I,
                ),
                (
                    story(Todo, None, None),
                    mv(InProgress, None, Some("x")),
                    false,
                    A,
                ),
                (
                    story(Todo, None, None),
                    mv(InProgress, None, Some(" ")),
                    false,
                    I,
                ),
                (story(InProgress, None, None), mv(Done, None, None), true, I),
                (
                    story(Todo, None, None),
                    mv(Done, Some(Resolution::Completed), None),
                    true,
                    I,
                ),
            ] {
                let mut after = s.clone();
                assert!(after.move_to(m, ready, via, "dan@example.com").is_err());
                assert_eq!(after, s);
            }
        }

        /// Owner on entering any active state: an unowned story gets the mover, from todo, done or another active state;
        /// an owner is kept; leaving for done assigns nobody. Catches a rule limited to one state or to entries from
        /// outside active work, and one applied over an existing owner.
        #[test]
        fn entering_an_active_state_assigns_an_unowned_story_to_the_mover() {
            let mut a = story(Todo, None, None);
            a.move_to(mv(InProgress, None, None), true, I, "dan@example.com")
                .unwrap();
            assert_eq!(a.owner(), Some("dan@example.com"));
            let mut b = story(Todo, None, Some("mia@example.com"));
            b.move_to(mv(InProgress, None, None), true, I, "dan@example.com")
                .unwrap();
            assert_eq!(b.owner(), Some("mia@example.com"));
            let mut c = story(Todo, None, None);
            c.move_to(mv(Testing, None, None), true, I, "dan@example.com")
                .unwrap();
            assert_eq!(
                c.owner(),
                Some("dan@example.com"),
                "todo to testing assigns too (R6)"
            );
            let mut c2 = story(Done, Some(Resolution::Dropped), None);
            c2.move_to(mv(InReview, None, None), true, I, "dan@example.com")
                .unwrap();
            assert_eq!(
                c2.owner(),
                Some("dan@example.com"),
                "done to in review assigns too (R6)"
            );
            let mut c3 = story(InReview, None, None);
            c3.move_to(mv(Testing, None, None), true, I, "dan@example.com")
                .unwrap();
            assert_eq!(
                c3.owner(),
                Some("dan@example.com"),
                "any active entry assigns"
            );
            let mut c4 = story(Todo, None, None);
            c4.move_to(
                mv(Done, Some(Resolution::Dropped), None),
                true,
                I,
                "dan@example.com",
            )
            .unwrap();
            assert_eq!(c4.owner(), None, "dropping is not starting");
            let mut d = story(InProgress, None, None);
            let before = d.clone();
            assert_eq!(
                d.move_to(mv(InProgress, None, None), true, I, "dan@example.com")
                    .unwrap(),
                Moved::Unchanged
            );
            assert_eq!(d, before, "Unchanged leaves the whole story as it was");
            let mut e = story(Done, Some(Resolution::Completed), None);
            let before = e.clone();
            assert_eq!(
                e.move_to(mv(Done, Some(Resolution::Completed), None), true, I, "d")
                    .unwrap(),
                Moved::Unchanged
            );
            assert_eq!(e, before);
        }

        /// A successful move sets delivery and resolution and reports where it came from; leaving done clears the
        /// resolution.
        #[test]
        fn a_move_sets_delivery_and_resolution_and_reports_from() {
            let mut s = story(InProgress, None, None);
            assert_eq!(
                s.move_to(mv(Done, Some(Resolution::Completed), None), true, I, "d")
                    .unwrap(),
                Moved::Moved {
                    from: InProgress,
                    override_reason: None,
                    took_owner: false
                }
            );
            assert_eq!(
                (s.delivery(), s.resolution()),
                (Done, Some(Resolution::Completed))
            );
            assert_eq!(
                s.move_to(mv(InProgress, None, None), true, I, "d").unwrap(),
                Moved::Moved {
                    from: Done,
                    override_reason: None,
                    took_owner: true
                }
            );
            assert_eq!((s.delivery(), s.resolution()), (InProgress, None));
        }

        #[test]
        fn move_refusals_keep_their_messages() {
            assert_eq!(MoveRefused::NotReady.to_string(), "story is not ready");
            assert_eq!(
                MoveRefused::AutomationCannotOverride.to_string(),
                "automation tokens cannot override the gate"
            );
            assert_eq!(
                MoveRefused::OverrideNeedsReason.to_string(),
                "an override needs a written reason"
            );
            assert_eq!(
                MoveRefused::ResolutionRequired.to_string(),
                "entering done requires a resolution"
            );
            assert_eq!(
                MoveRefused::CompletedNeedsActiveOrigin.to_string(),
                "completed is only allowed from an active state"
            );
        }
    }
}
