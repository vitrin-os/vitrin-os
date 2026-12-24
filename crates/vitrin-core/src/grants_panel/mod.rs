// SPDX-License-Identifier: MPL-2.0
//! **The grants panel** (P2.6.10, issue #194): the card on which a human sees
//! every live grant and everything handed over under one, and revokes one
//! grant without touching the others.
//!
//! # What was missing
//!
//! A standing grant was already a row in the grant table, already revocable in
//! the table's own API, already journaled and already rate-limited. What it was
//! not is *visible*, or revocable by the human one at a time. The dead-man
//! chord revokes everything and seals the table; until this module, the other
//! way to end one grant was to end the agent holding it.
//!
//! # Why the core draws it
//!
//! The panel answers "who may do what to me", so its answer has to come from
//! something the subjects of that answer cannot influence. A wire verb would
//! let one principal enumerate the others. A command-line tool or a socket
//! would run as the uid every agent and every `--isolation=off` app runs as. A
//! client-drawn list would be a list some client drew. So it is a card in the
//! consent surface, framed in the session secret and never in a capture,
//! raised by a physical chord ([`chord`]).
//!
//! # It decides nothing about authority
//!
//! The panel reads [`GrantTable::rows`] and, on a confirm, the session flips
//! one row with [`GrantTable::revoke`]. Refusing the next use stays the
//! chokepoint's, from the same row, so there is no second place where a grant
//! is judged and nothing to keep in step with it.
//!
//! # A repeated key cannot revoke a second grant
//!
//! Nothing is selected when the panel opens, the selection names a **grant**
//! and not a row number, and a revoke clears it. So a list that changes while
//! the human reads it can never move a different grant under their finger, and
//! pressing Enter twice revokes one grant.

pub(crate) mod chord;
pub(crate) mod register;

use std::time::{Duration, Instant};

use crate::consent::render::{GrantsContent, GrantsDetail, StillOpen, PANEL_ROWS};
use crate::consent::{PanelContent, PanelRow};
use crate::designation::{AskedFor, DesignationId};
use crate::grants::{GrantId, GrantRow, GrantState, GrantTable};
use crate::paint::transcript::encode;
use crate::picker::keys::{Motion, PickerStep};
use crate::picker::session::Focus;

use register::{Handed, HandedOver};

/// How long the panel stays up without a key it understands.
///
/// It holds the human's keyboard and it holds back every consent card, so an
/// abandoned one must come down by itself. Every step the human takes starts
/// the interval again.
pub(crate) const PANEL_IDLE: Duration = Duration::from_secs(60);

/// Which thing a row of the list is.
///
/// The selection is one of these and never an index: see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowId {
    Grant(GrantId),
    Handed(DesignationId),
}

/// One row of the list the human was last shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Listed {
    id: RowId,
    /// The grant a revoke on this row ends, or `None` when the grant behind
    /// the row is already gone and there is nothing left to revoke.
    revokes: Option<GrantId>,
}

/// What one step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Applied {
    /// Nothing the card shows moved.
    Unchanged,
    Changed,
    /// The human asked for this grant to be revoked.
    Revoke(GrantId),
    /// The human closed the panel.
    Close,
}

/// The raised panel's state.
#[derive(Debug)]
pub(crate) struct GrantsPanel {
    /// The list as last drawn. A step is judged against this and not against
    /// the tables, because this is what the human was looking at.
    listed: Vec<Listed>,
    cursor: Option<RowId>,
    focus: Focus,
}

impl GrantsPanel {
    /// A panel with nothing selected and nothing drawn yet.
    pub(crate) fn new() -> Self {
        Self {
            listed: Vec::new(),
            cursor: None,
            focus: Focus::Listing,
        }
    }

    fn position(&self) -> Option<usize> {
        let cursor = self.cursor?;
        self.listed.iter().position(|row| row.id == cursor)
    }

    /// Apply one key. The keys are the picker's, so the two cards a human
    /// drives by keyboard answer to the same ones.
    pub(crate) fn apply(&mut self, step: PickerStep) -> Applied {
        match step {
            PickerStep::FocusNext => {
                self.focus = match self.focus {
                    Focus::Listing => Focus::Confirm,
                    Focus::Confirm => Focus::Cancel,
                    Focus::Cancel => Focus::Listing,
                };
                Applied::Changed
            }
            PickerStep::FocusPrev => {
                self.focus = match self.focus {
                    Focus::Listing => Focus::Cancel,
                    Focus::Cancel => Focus::Confirm,
                    Focus::Confirm => Focus::Listing,
                };
                Applied::Changed
            }
            PickerStep::Move(motion) => self.move_by(motion),
            PickerStep::Confirm => match self.focus {
                Focus::Cancel => Applied::Close,
                Focus::Listing | Focus::Confirm => self
                    .position()
                    .and_then(|at| self.listed[at].revokes)
                    .map_or(Applied::Unchanged, Applied::Revoke),
            },
            // The list has no filter. A session's live grants fit on a card or
            // two, and a filter would add typed text to a surface that has
            // none.
            PickerStep::Filter(_) | PickerStep::FilterBackspace => Applied::Unchanged,
        }
    }

    fn move_by(&mut self, motion: Motion) -> Applied {
        // Motion belongs to the list, as on the picker card.
        if self.focus != Focus::Listing {
            return Applied::Unchanged;
        }
        let Some(last) = self.listed.len().checked_sub(1) else {
            return Applied::Unchanged;
        };
        let page = usize::from(PANEL_ROWS);
        let from = self.position();
        let to = match motion {
            Motion::Up => from.map_or(0, |at| at.saturating_sub(1)),
            Motion::Down => from.map_or(0, |at| (at + 1).min(last)),
            Motion::PageUp => from.map_or(0, |at| at.saturating_sub(page)),
            Motion::PageDown => from.map_or(0, |at| (at + page).min(last)),
            Motion::First => 0,
            Motion::Last => last,
            // There is nothing to descend into.
            Motion::Out | Motion::In => return Applied::Unchanged,
        };
        if from == Some(to) {
            return Applied::Unchanged;
        }
        self.cursor = Some(self.listed[to].id);
        Applied::Changed
    }

    /// Forget the selection, because the grant it named was just revoked.
    pub(crate) fn clear_selection(&mut self) {
        self.cursor = None;
        self.focus = Focus::Listing;
    }

    /// What is selected, for the test channel.
    #[cfg(any(test, feature = "consent-injector"))]
    pub(crate) fn cursor(&self) -> Option<RowId> {
        self.cursor
    }

    /// Which control the keyboard is on, for the test channel.
    #[cfg(any(test, feature = "consent-injector"))]
    pub(crate) fn focus(&self) -> Focus {
        self.focus
    }

    /// The rows as last drawn, for the test channel.
    #[cfg(any(test, feature = "consent-injector"))]
    pub(crate) fn rows(&self) -> impl Iterator<Item = RowId> + '_ {
        self.listed.iter().map(|row| row.id)
    }

    /// Read the tables again and say what the card shows now.
    ///
    /// Called every round the panel is up, so a grant that expired and an agent
    /// that left leave the list without anyone asking.
    ///
    /// `still_open` says what a grant has open that a revoke would end. A
    /// `once` grant is spent by its one use, and is listed for as long as that
    /// use is not over: a confirm on its file ask still hands a file over, and
    /// its connection still carries data.
    ///
    /// Grants are ordered by realm, then principal, then id, each followed by
    /// what was handed over under it. What was handed over under a grant that
    /// is gone comes last: there is nothing left to revoke.
    pub(crate) fn refresh(
        &mut self,
        grants: &GrantTable,
        still_open: impl Fn(GrantId) -> Option<StillOpen>,
        handed: &HandedOver,
        now: Instant,
    ) -> GrantsContent {
        let mut live: Vec<(&GrantRow, Option<StillOpen>)> = grants
            .rows(now)
            .filter_map(|(row, state)| match state {
                GrantState::Active => Some((row, None)),
                GrantState::Spent => still_open(row.grant_id).map(|what| (row, Some(what))),
                GrantState::Expired | GrantState::Revoked => None,
            })
            .collect();
        live.sort_by(|(a, _), (b, _)| {
            (&a.realm_id, &a.principal_id, a.grant_id).cmp(&(
                &b.realm_id,
                &b.principal_id,
                b.grant_id,
            ))
        });

        let mut rows: Vec<Entry<'_>> = Vec::new();
        for (row, spent) in &live {
            rows.push(Entry::Grant { row, spent: *spent });
            rows.extend(
                handed
                    .under(row.grant_id)
                    .map(|item| Entry::Handed { item, live: true }),
            );
        }
        let mut residue: Vec<&Handed> = handed
            .iter()
            .filter(|item| !live.iter().any(|(row, _)| row.grant_id == item.grant))
            .collect();
        residue.sort_by(|a, b| (&a.realm, a.id).cmp(&(&b.realm, b.id)));
        rows.extend(
            residue
                .into_iter()
                .map(|item| Entry::Handed { item, live: false }),
        );

        self.listed = rows.iter().map(Entry::listed).collect();
        let at = self.position();
        if at.is_none() {
            self.cursor = None;
        }

        // The window is derived from the cursor, never stored, for
        // `PickerSession::panel`'s reason: a stored offset is a second fact
        // that can put the highlight off the card.
        let window = usize::from(PANEL_ROWS);
        let offset = at.map_or(0, |at| at.saturating_sub(window - 1));
        GrantsContent {
            grants: live.len(),
            handed: handed.len(),
            panel: PanelContent {
                rows: rows
                    .iter()
                    .skip(offset)
                    .take(window)
                    .map(Entry::drawn)
                    .collect(),
                highlight: at.and_then(|at| u16::try_from(at - offset).ok()),
                offset: u32::try_from(offset).unwrap_or(u32::MAX),
                total: u32::try_from(rows.len()).unwrap_or(u32::MAX),
                // No filter, so nothing to echo.
                query: encode(b""),
            },
            detail: at.map(|at| rows[at].detail(handed)),
            focus: self.focus,
        }
    }
}

/// One row while the list is being built, borrowing the tables.
enum Entry<'a> {
    /// `spent`: for a `once` grant that was used, what that use left open.
    Grant {
        row: &'a GrantRow,
        spent: Option<StillOpen>,
    },
    Handed {
        item: &'a Handed,
        live: bool,
    },
}

impl Entry<'_> {
    fn listed(&self) -> Listed {
        match self {
            Entry::Grant { row, .. } => Listed {
                id: RowId::Grant(row.grant_id),
                revokes: Some(row.grant_id),
            },
            Entry::Handed { item, live } => Listed {
                id: RowId::Handed(item.id),
                revokes: live.then_some(item.grant),
            },
        }
    }

    /// The row's one line.
    ///
    /// A grant's line is core-authored and holds a `/`; a file's is the name
    /// it was picked by, which cannot. The gutter tag is core-authored on
    /// both, so a file named like a grant is still tagged as a file.
    fn drawn(&self) -> PanelRow {
        match self {
            Entry::Grant { row, .. } => PanelRow {
                name: encode(format!("{}: {}", row.realm_id, row.principal_id).as_bytes()),
                tag: Some(encode(format!("#{}", row.grant_id.as_u64()).as_bytes())),
            },
            Entry::Handed { item, .. } => PanelRow {
                name: encode(&item.name),
                tag: Some(encode(match item.ask {
                    AskedFor::File { .. } => &b"file"[..],
                    AskedFor::Dir => &b"dir"[..],
                })),
            },
        }
    }

    fn detail(&self, handed: &HandedOver) -> GrantsDetail {
        match self {
            Entry::Grant { row, spent } => GrantsDetail::Grant {
                grant: row.grant_id,
                principal: row.principal_id.clone(),
                realm: row.realm_id.clone(),
                resource: row.resource_ref.clone(),
                verbs: row.verbs,
                persistence: row.persistence,
                expiry: row.constraints.expiry,
                spent: *spent,
                handed: handed.under(row.grant_id).count(),
            },
            Entry::Handed { item, live } => GrantsDetail::Handed {
                designation: item.id,
                name: encode(&item.name),
                ask: item.ask,
                principal: item.principal.clone(),
                realm: item.realm.clone(),
                realm_copy: item.realm_copy,
                dev_ino: item.dev_ino,
                grant: item.grant,
                live: *live,
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::grants::{GrantSpec, Issuer, PersistenceRung, RealmId, ResourceRef};
    use crate::identity::PrincipalIdentity;
    use std::num::NonZeroU32;
    use vitrin_protocol::generated::vitrin_grant::Verb;

    const EDITOR: &str = "vitrin://local/agent/editor";
    const MAILER: &str = "vitrin://local/agent/mailer";

    pub(crate) fn who(identity: &str) -> PrincipalIdentity {
        PrincipalIdentity::parse(identity).expect("a fixture identity parses")
    }

    fn grant(table: &mut GrantTable, identity: &str, realm: &str, now: Instant) -> GrantId {
        table
            .insert(
                GrantSpec {
                    principal_id: who(identity),
                    realm_id: RealmId::new(realm),
                    resource_ref: ResourceRef::WholeRealm,
                    verbs: Verb::OBSERVE | Verb::DESIGNATE_FILE,
                    expiry: None,
                    max_event_rate: NonZeroU32::new(20).unwrap(),
                    persistence: PersistenceRung::WhileRunning,
                    issuer: Issuer::HumanConsent,
                    pinned_addrs: None,
                },
                now,
            )
            .expect("a valid row")
    }

    pub(crate) fn handed(id: u32, grant: GrantId, identity: &str, realm: &str) -> Handed {
        Handed {
            id: DesignationId::from_u32_for_test(id),
            grant,
            principal: who(identity),
            realm: RealmId::new(realm),
            ask: AskedFor::File { write: false },
            dev_ino: (7, 40 + u64::from(id)),
            name: format!("file-{id}.txt").into_bytes(),
            realm_copy: register::RealmCopy::Sent,
        }
    }

    /// Two realms, three grants, three files: the first grant handed over two,
    /// the second none, the third one.
    struct World {
        grants: GrantTable,
        handed: HandedOver,
        panel: GrantsPanel,
        now: Instant,
        g: [GrantId; 3],
    }

    fn world() -> World {
        let now = Instant::now();
        let mut grants = GrantTable::new();
        // Inserted out of the order the panel lists them in, so the order
        // below is the panel's and not the table's.
        let g2 = grant(&mut grants, EDITOR, "realm-1", now);
        let g1 = grant(&mut grants, MAILER, "realm-0", now);
        let g0 = grant(&mut grants, EDITOR, "realm-0", now);
        let mut register = HandedOver::default();
        for entry in [
            handed(1, g0, EDITOR, "realm-0"),
            handed(2, g0, EDITOR, "realm-0"),
            handed(3, g2, EDITOR, "realm-1"),
        ] {
            register.insert_for_test(entry);
        }
        World {
            grants,
            handed: register,
            panel: GrantsPanel::new(),
            now,
            g: [g0, g1, g2],
        }
    }

    impl World {
        fn refresh(&mut self) -> GrantsContent {
            self.panel
                .refresh(&self.grants, |_| None, &self.handed, self.now)
        }

        fn select(&mut self, id: RowId) {
            self.refresh();
            self.panel.apply(PickerStep::Move(Motion::First));
            while self.panel.cursor() != Some(id) {
                assert_eq!(
                    self.panel.apply(PickerStep::Move(Motion::Down)),
                    Applied::Changed,
                    "{id:?} is not on the list"
                );
            }
        }
    }

    fn handed_row(id: u32) -> RowId {
        RowId::Handed(DesignationId::from_u32_for_test(id))
    }

    /// Every live grant and every file handed over is on the list, each file
    /// under the grant it came from.
    #[test]
    fn the_list_is_every_live_grant_with_what_it_handed_over() {
        let mut w = world();
        let content = w.refresh();
        assert_eq!((content.grants, content.handed), (3, 3));
        assert_eq!(content.panel.total, 6);
        assert_eq!(content.panel.highlight, None, "nothing starts selected");
        assert_eq!(
            w.panel.rows().collect::<Vec<_>>(),
            [
                RowId::Grant(w.g[0]),
                handed_row(1),
                handed_row(2),
                RowId::Grant(w.g[1]),
                RowId::Grant(w.g[2]),
                handed_row(3),
            ]
        );
    }

    /// Revoking is per grant, and what it handed over stays listed: behind a
    /// row that no longer revokes anything, after every live grant.
    #[test]
    fn a_revoked_grant_leaves_the_list_and_its_files_stay_on_it() {
        let mut w = world();
        w.select(RowId::Grant(w.g[0]));
        assert_eq!(
            w.panel.apply(PickerStep::Confirm),
            Applied::Revoke(w.g[0]),
            "Enter on the list is the picker card's Enter on the list"
        );
        assert!(w.grants.revoke(w.g[0]));
        w.panel.clear_selection();
        let content = w.refresh();
        assert_eq!((content.grants, content.handed), (2, 3));
        assert_eq!(
            w.panel.rows().collect::<Vec<_>>(),
            [
                RowId::Grant(w.g[1]),
                RowId::Grant(w.g[2]),
                handed_row(3),
                handed_row(1),
                handed_row(2),
            ]
        );
        assert!(content.detail.is_none());

        w.select(handed_row(1));
        assert!(matches!(
            w.refresh().detail,
            Some(GrantsDetail::Handed { live: false, grant, .. }) if grant == w.g[0]
        ));
        assert_eq!(
            w.panel.apply(PickerStep::Confirm),
            Applied::Unchanged,
            "there is nothing left to revoke behind this row"
        );
    }

    /// A second Enter after a revoke revokes nothing: the selection went with
    /// the grant it named.
    #[test]
    fn a_repeated_enter_revokes_one_grant() {
        let mut w = world();
        w.select(RowId::Grant(w.g[1]));
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Revoke(w.g[1]));
        w.grants.revoke(w.g[1]);
        w.panel.clear_selection();
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Unchanged);
        w.refresh();
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Unchanged);
    }

    /// The selection is a grant, not a row number: rows that vanish above it
    /// leave it on the same grant, and a grant that vanishes under it takes
    /// the selection away instead of passing it to a neighbour.
    #[test]
    fn a_list_that_moves_never_moves_the_selection_to_another_grant() {
        let mut w = world();
        w.select(RowId::Grant(w.g[2]));
        w.grants.revoke(w.g[1]);
        let before = w.panel.position();
        w.refresh();
        assert_ne!(w.panel.position(), before, "fixture check: the row moved");
        assert_eq!(w.panel.cursor(), Some(RowId::Grant(w.g[2])));
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Revoke(w.g[2]));

        w.grants.remove(w.g[2]);
        w.refresh();
        assert_eq!(w.panel.cursor(), None);
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Unchanged);
    }

    /// Selecting a file and confirming revokes the grant it came from, which
    /// is what the card says it does.
    #[test]
    fn confirming_on_a_file_revokes_the_grant_behind_it() {
        let mut w = world();
        w.select(handed_row(3));
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Revoke(w.g[2]));
    }

    /// Tab walks list, Revoke, Close, and only Close closes.
    #[test]
    fn the_buttons_are_reached_by_tab_and_close_changes_nothing() {
        let mut w = world();
        w.select(RowId::Grant(w.g[0]));
        assert_eq!(w.panel.apply(PickerStep::FocusNext), Applied::Changed);
        assert_eq!(w.panel.focus(), Focus::Confirm);
        assert_eq!(
            w.panel.apply(PickerStep::Move(Motion::Down)),
            Applied::Unchanged,
            "an arrow on a button does not move the list"
        );
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Revoke(w.g[0]));
        w.panel.apply(PickerStep::FocusNext);
        assert_eq!(w.panel.apply(PickerStep::Confirm), Applied::Close);
        w.panel.apply(PickerStep::FocusNext);
        assert_eq!(w.panel.focus(), Focus::Listing);
        for (step, focus) in [
            (PickerStep::FocusPrev, Focus::Cancel),
            (PickerStep::FocusPrev, Focus::Confirm),
            (PickerStep::FocusPrev, Focus::Listing),
        ] {
            w.panel.apply(step);
            assert_eq!(w.panel.focus(), focus);
        }
    }

    /// Keys the picker has and this card has no use for do nothing.
    #[test]
    fn a_letter_and_a_sideways_arrow_do_nothing() {
        let mut w = world();
        w.select(RowId::Grant(w.g[0]));
        for step in [
            PickerStep::Filter('r'),
            PickerStep::FilterBackspace,
            PickerStep::Move(Motion::In),
            PickerStep::Move(Motion::Out),
        ] {
            assert_eq!(w.panel.apply(step), Applied::Unchanged, "{step:?}");
        }
        assert_eq!(w.panel.cursor(), Some(RowId::Grant(w.g[0])));
    }

    /// An empty session has an empty panel, which every key leaves alone.
    #[test]
    fn an_empty_session_has_nothing_to_choose() {
        let mut panel = GrantsPanel::new();
        let content = panel.refresh(
            &GrantTable::new(),
            |_| None,
            &HandedOver::default(),
            Instant::now(),
        );
        assert_eq!(
            (content.grants, content.handed, content.panel.total),
            (0, 0, 0)
        );
        for motion in Motion::ALL {
            assert_eq!(panel.apply(PickerStep::Move(motion)), Applied::Unchanged);
        }
        assert_eq!(panel.apply(PickerStep::Confirm), Applied::Unchanged);
    }

    /// The highlighted row is on the card at every position of a list longer
    /// than the card, in both directions.
    #[test]
    fn the_selection_is_always_on_the_card() {
        let now = Instant::now();
        let mut grants = GrantTable::new();
        for _ in 0..(3 * PANEL_ROWS) {
            grant(&mut grants, EDITOR, "realm-0", now);
        }
        let register = HandedOver::default();
        let mut panel = GrantsPanel::new();
        panel.refresh(&grants, |_| None, &register, now);
        for motion in [Motion::Down, Motion::Up, Motion::PageDown, Motion::PageUp] {
            for _ in 0..(3 * PANEL_ROWS + 2) {
                panel.apply(PickerStep::Move(motion));
                let content = panel.refresh(&grants, |_| None, &register, now);
                let at = content.panel.highlight.expect("a row is selected");
                let shown = &content.panel.rows[usize::from(at)];
                let Some(RowId::Grant(id)) = panel.cursor() else {
                    panic!("every row here is a grant");
                };
                let tag = shown.tag.as_ref().expect("a grant row is tagged");
                assert_eq!(tag.text, format!("#{}", id.as_u64()));
                assert!(content.panel.rows.len() <= usize::from(PANEL_ROWS));
            }
        }
    }

    /// A spent grant is listed for as long as its file ask is open, marked as
    /// used, and not after.
    #[test]
    fn a_spent_grant_is_listed_until_its_ask_is_answered() {
        let now = Instant::now();
        let mut grants = GrantTable::new();
        let once = grants
            .insert(
                GrantSpec {
                    principal_id: who(EDITOR),
                    realm_id: RealmId::new("realm-0"),
                    resource_ref: ResourceRef::WholeRealm,
                    verbs: Verb::DESIGNATE_FILE,
                    expiry: None,
                    max_event_rate: NonZeroU32::new(20).unwrap(),
                    persistence: PersistenceRung::Once,
                    issuer: Issuer::HumanConsent,
                    pinned_addrs: None,
                },
                now,
            )
            .expect("a valid row");
        assert!(grants.commit_use(once), "fixture check: the ask spends it");
        let register = HandedOver::default();
        let mut panel = GrantsPanel::new();
        let asked = |id| (id == once).then_some(StillOpen::FileAsk);
        panel.refresh(&grants, asked, &register, now);
        panel.apply(PickerStep::Move(Motion::First));
        let content = panel.refresh(&grants, asked, &register, now);
        assert_eq!(content.grants, 1);
        assert!(matches!(
            content.detail,
            Some(GrantsDetail::Grant {
                spent: Some(StillOpen::FileAsk),
                ..
            })
        ));
        assert_eq!(panel.apply(PickerStep::Confirm), Applied::Revoke(once));
        let answered = panel.refresh(&grants, |_| None, &register, now);
        assert_eq!(answered.grants, 0);
    }

    /// An expired grant is not live, whatever the sweep has got to: the list is
    /// read at `now`.
    #[test]
    fn a_grant_that_ran_out_is_not_on_the_list() {
        let now = Instant::now();
        let mut grants = GrantTable::new();
        grants
            .insert(
                GrantSpec {
                    principal_id: who(EDITOR),
                    realm_id: RealmId::new("realm-0"),
                    resource_ref: ResourceRef::WholeRealm,
                    verbs: Verb::OBSERVE,
                    expiry: Some(Duration::from_secs(10)),
                    max_event_rate: NonZeroU32::new(20).unwrap(),
                    persistence: PersistenceRung::WhileRunning,
                    issuer: Issuer::HumanConsent,
                    pinned_addrs: None,
                },
                now,
            )
            .expect("a valid row");
        let mut panel = GrantsPanel::new();
        let register = HandedOver::default();
        assert_eq!(panel.refresh(&grants, |_| None, &register, now).grants, 1);
        let later = now + Duration::from_secs(11);
        assert_eq!(panel.refresh(&grants, |_| None, &register, later).grants, 0);
    }
}
