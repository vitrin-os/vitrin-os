// SPDX-License-Identifier: MPL-2.0
//! What has been handed over in this session (issue #194).
//!
//! The grant table knows which authority is live. Nothing in the core knew
//! which *descriptors* were: the ledger ([`crate::designation::Ledger`]) forgets
//! an ask once it is answered, the delivery table
//! ([`crate::picker::delivery::DeliveryTable`]) forgets a descriptor once it is
//! written, and the flight recorder is a file this core only ever appends to.
//! So the one thing a human most needs to see when they revoke a grant, which
//! files outlive it, was nowhere in memory. This table is that list.
//!
//! # A record, never a handle
//!
//! An entry is a name, an inode pair and who was sent a copy. It holds **no
//! descriptor**: the core cannot recall one, and holding a second would only
//! pin the human's file open for the life of the realm.
//!
//! # An entry never goes away
//!
//! Revoking the grant, its expiry and the agent's connection closing leave it
//! in place: an entry whose grant is gone is exactly the residue the panel
//! exists to show. The realm's death leaves it too, and only changes what it
//! says ([`RealmCopy::Ended`]). An agent runs outside every realm and holds a
//! copy of its own, and a realm's app can exit whenever it likes, so an entry
//! that went with the realm would let an app take a file off the list while an
//! agent still had it open.
//!
//! So the list is what was handed over, and never a claim that somebody holds
//! it now. The core cannot see a descriptor being closed or passed on.
//!
//! # What bounds it
//!
//! A human's confirm. An entry exists only for a descriptor that reached the
//! agent, and each of those is one physical confirm on the picker card, so no
//! principal can grow this table by asking.

use std::collections::BTreeMap;

use crate::designation::{AskedFor, DesignationId};
use crate::grants::{GrantId, RealmId};
use crate::identity::PrincipalIdentity;
use crate::picker::delivery::{Half, InFlight};

/// What became of the copy the realm's app is sent beside the agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RealmCopy {
    Sent,
    /// Never sent: every folder ([`Half::for_realm`]), and a file whose realm
    /// half failed.
    NotSent,
    /// The realm has died, and any copy of its own with it.
    Ended,
}

/// One file or folder that was handed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Handed {
    pub(crate) id: DesignationId,
    /// The row it was handed over under. May name a row that is no longer
    /// live, or no longer in the table at all.
    pub(crate) grant: GrantId,
    pub(crate) principal: PrincipalIdentity,
    pub(crate) realm: RealmId,
    /// A file, with the mode it was opened in, or a folder.
    pub(crate) ask: AskedFor,
    /// The `(st_dev, st_ino)` pair the journal's `designation_settled` entry
    /// carries for the same designation, so the two can be matched.
    pub(crate) dev_ino: (u64, u64),
    /// The basename the human chose. **Raw bytes, attacker-influenced**: it
    /// reaches the card only through [`crate::paint::transcript::encode`].
    pub(crate) name: Vec<u8>,
    pub(crate) realm_copy: RealmCopy,
}

/// Every [`Handed`] entry of this session, by designation id.
#[derive(Debug, Default)]
pub(crate) struct HandedOver {
    entries: BTreeMap<DesignationId, Handed>,
}

impl HandedOver {
    /// Record a delivery that has left the delivery table.
    ///
    /// Does nothing unless the agent's copy went out. That is what makes a
    /// designation have happened at all, and the realm's copy is never written
    /// before it.
    pub(crate) fn record(&mut self, entry: &InFlight) {
        if entry.agent != Half::Sent {
            return;
        }
        self.entries.insert(
            entry.id,
            Handed {
                id: entry.id,
                grant: entry.grant,
                principal: entry.principal.clone(),
                realm: entry.realm.clone(),
                ask: entry.ask,
                dev_ino: entry.dev_ino,
                name: entry.name.clone(),
                realm_copy: if entry.shim == Half::Sent {
                    RealmCopy::Sent
                } else {
                    RealmCopy::NotSent
                },
            },
        );
    }

    /// A realm has died: mark what was handed over into it.
    pub(crate) fn end_realm(&mut self, realm: &RealmId) {
        for handed in self.entries.values_mut() {
            if &handed.realm == realm {
                handed.realm_copy = RealmCopy::Ended;
            }
        }
    }

    /// Every entry, oldest designation first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Handed> {
        self.entries.values()
    }

    /// The entries handed over under one grant, oldest first.
    pub(crate) fn under(&self, grant: GrantId) -> impl Iterator<Item = &Handed> {
        self.iter().filter(move |handed| handed.grant == grant)
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Test-only: put an entry in without a descriptor behind it.
    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, handed: Handed) {
        self.entries.insert(handed.id, handed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn in_flight(id: u32, realm: &str, agent: Half, shim: Half) -> InFlight {
        InFlight {
            id: DesignationId::from_u32_for_test(id),
            fd: rustix::fs::open(
                "/dev/null",
                rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
            )
            .expect("/dev/null opens"),
            dev_ino: (7, 40 + u64::from(id)),
            ask: AskedFor::File { write: false },
            grant: GrantId::from_u64_for_test(1),
            principal: PrincipalIdentity::parse("vitrin://local/agent/demo").unwrap(),
            connection: crate::petitions::PetitionRegistry::new(
                crate::petitions::ConsentPolicy::AutoApprove,
                crate::petitions::PetitionConfig::default(),
            )
            .register_connection(),
            realm: RealmId::new(realm),
            name: b"notes.txt".to_vec(),
            facet_id: 7,
            grant_wire_id: 9,
            agent,
            shim,
            deadline: Instant::now(),
        }
    }

    /// Only a descriptor the agent received is one somebody holds.
    #[test]
    fn a_delivery_the_agent_never_got_is_not_recorded() {
        let mut table = HandedOver::default();
        for agent in [Half::Owed, Half::Failed, Half::Withheld] {
            table.record(&in_flight(1, "realm-0", agent, Half::Owed));
            assert_eq!(table.len(), 0, "{agent:?}");
        }
        table.record(&in_flight(1, "realm-0", Half::Sent, Half::Sent));
        assert_eq!(table.len(), 1);
    }

    /// The card says who holds a copy, so the entry has to.
    #[test]
    fn who_was_sent_a_copy_is_recorded() {
        let mut table = HandedOver::default();
        table.record(&in_flight(1, "realm-0", Half::Sent, Half::Sent));
        table.record(&in_flight(2, "realm-0", Half::Sent, Half::Withheld));
        table.record(&in_flight(3, "realm-0", Half::Sent, Half::Failed));
        let copies: Vec<RealmCopy> = table.iter().map(|h| h.realm_copy).collect();
        assert_eq!(
            copies,
            [RealmCopy::Sent, RealmCopy::NotSent, RealmCopy::NotSent]
        );
        assert_eq!(table.iter().nth(1).map(|h| h.dev_ino), Some((7, 42)));
    }

    /// **An app cannot take a file off the list by exiting**: its realm's
    /// entries stay, marked, and nobody else's change.
    #[test]
    fn a_dead_realm_marks_its_own_entries_and_removes_none() {
        let mut table = HandedOver::default();
        table.record(&in_flight(1, "realm-0", Half::Sent, Half::Sent));
        table.record(&in_flight(2, "realm-1", Half::Sent, Half::Sent));
        table.record(&in_flight(3, "realm-0", Half::Sent, Half::Withheld));
        table.end_realm(&RealmId::new("realm-0"));
        let copies: Vec<(u32, RealmCopy)> =
            table.iter().map(|h| (h.id.get(), h.realm_copy)).collect();
        assert_eq!(
            copies,
            [
                (1, RealmCopy::Ended),
                (2, RealmCopy::Sent),
                (3, RealmCopy::Ended)
            ]
        );
    }
}
