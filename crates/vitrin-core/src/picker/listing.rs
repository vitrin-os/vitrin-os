// SPDX-License-Identifier: MPL-2.0
//! One directory listing, and the marks that keep two rows on screen from
//! looking alike.
//!
//! # Why a rule about the screen and not a global one
//!
//! Global pixel-injectivity is impossible and it is worth saying so plainly
//! rather than implying it. A row is a bounded raster — finitely many possible
//! images — while the set of legal 255-byte filenames is not remotely finite.
//! Some pair must collide.
//!
//! What is achievable is the property that actually protects the human: **no
//! two rows on the card at the same time render alike.** The descriptor is
//! minted from the row they touched, and they touched it on that card.
//!
//! [`crate::paint::transcript`] holds the other half — that distinct bytes produce
//! distinct *text* — and that one is global and proven. This module handles
//! what survives it: two distinct transcripts that happen to rasterize alike.
//!
//! # Only the drawn rows are compared
//!
//! Until GHSA-qjrr-fvr4-g8hc every row of the directory was drawn and digested
//! when the picker opened, on the event loop: a second for a full directory,
//! while every other client waited, and a refusal with no card when too many
//! rows were alike. [`marks`] is handed the rows of the window instead, plus
//! one on each side, so the cost is the card's and not the directory's.
//!
//! The one on each side is what keeps a mark from flickering. Rows that elide
//! alike share a long prefix and so sort together; a row alike with the one
//! just outside the window is marked now, not when the human scrolls. What
//! this gives up: two look-alikes that are far apart in the listing, and never
//! on screen together, are not marked.
//!
//! # The gutter, and why a suffix would not work
//!
//! When two rows collide, they are told apart by a mark. The obvious mark is a
//! suffix on the name — and it is wrong, because every truncation primitive in
//! this tree cuts from the **end**. The rows that collide are exactly the ones
//! sharing a long prefix, so they are exactly the ones long enough to be
//! elided, and the mark would be the first thing elided away. The repair would
//! silently undo itself on the only rows that need it.
//!
//! So the mark lives in a **reserved gutter**: a fixed-width column the name
//! field can never grow into, laid out beside the name rather than inside it.
//! Elision shortens the name; it cannot reach the gutter.
//!
//! The mark is the row's **place in the whole listing** (`#1`, `#2`, …), so it
//! names the same file however the human scrolls or filters, two rows never
//! share one, and there is no group too large to label.
//!
//! # Why the rasterizer is injected
//!
//! [`marks`] takes the thing that turns a row into pixels rather than calling
//! it directly. That is not indirection for its own sake: real collisions
//! between real filenames in one real directory are rare and font-dependent,
//! so a test that waited for one would be testing almost nothing. With the
//! rasterizer injected, a test **constructs** the collision it wants to see
//! the repair handle.

#![allow(dead_code)]

use std::cell::OnceCell;

use crate::paint::transcript::{encode, Transcript};

/// A row's rendered identity: the digest of exactly the pixels the human sees
/// in the name field, after elision.
pub(crate) type RowDigest = [u8; 32];

/// One prepared row.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    /// The original bytes. The descriptor is minted from this, never from the
    /// drawn text — what the human touched is a row, and the row remembers
    /// which name it stands for.
    pub(crate) name: Vec<u8>,
    /// [`Self::transcript`], once something has asked for it.
    transcript: OnceCell<Transcript>,
}

impl Row {
    /// What is drawn in the name field.
    ///
    /// Encoded on first use. An agent decides when a folder is opened, and
    /// encoding thousands of long names at once would hold up the event loop
    /// for every other client. Only a human's typing asks for them all.
    pub(crate) fn transcript(&self) -> &Transcript {
        self.transcript.get_or_init(|| encode(&self.name))
    }
}

/// The rows of one directory, in order.
#[derive(Clone, Debug)]
pub(crate) struct Listing {
    pub(crate) rows: Vec<Row>,
}

/// The gutter mark of each row of `window`, given as indices into
/// [`Listing::rows`]: its place in the listing when another row of the window
/// renders the same, `None` otherwise.
///
/// `rasterize` is handed the text that will actually be drawn in the name
/// field — already elided by the caller's own layout — and returns the digest
/// of the pixels it produces. It must be a pure function of that text.
pub(crate) fn marks(
    listing: &Listing,
    window: &[usize],
    mut rasterize: impl FnMut(&Transcript) -> RowDigest,
) -> Vec<Option<String>> {
    let digests: Vec<RowDigest> = window
        .iter()
        .map(|&row| rasterize(listing.rows[row].transcript()))
        .collect();
    window
        .iter()
        .zip(&digests)
        .map(|(row, digest)| {
            let alike = digests.iter().filter(|other| *other == digest).count();
            (alike > 1).then(|| format!("#{}", row + 1))
        })
        .collect()
}

impl Listing {
    pub(crate) fn new(names: impl IntoIterator<Item = Vec<u8>>) -> Self {
        let rows = names
            .into_iter()
            .map(|name| Row {
                transcript: OnceCell::new(),
                name,
            })
            .collect();
        Self { rows }
    }

    /// Rows matching `query`, as indices into [`Listing::rows`].
    ///
    /// Nothing is compared here: [`marks`] judges the rows that are drawn,
    /// whatever filter chose them.
    pub(crate) fn filter(&self, query: &str) -> Vec<usize> {
        if query.is_empty() {
            return (0..self.rows.len()).collect();
        }
        let needle = query.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.transcript().text.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Digest a transcript by its text, so a test can decide exactly which
    /// rows collide. Rows collide iff their drawn text is equal.
    fn by_text(t: &Transcript) -> RowDigest {
        *blake3::hash(t.text.as_bytes()).as_bytes()
    }

    /// Collide rows whose text shares its first `n` characters, standing in
    /// for the elision that makes long shared-prefix names render alike.
    fn by_prefix(n: usize) -> impl FnMut(&Transcript) -> RowDigest {
        move |t: &Transcript| {
            let cut: String = t.text.chars().take(n).collect();
            *blake3::hash(cut.as_bytes()).as_bytes()
        }
    }

    fn listing(names: &[&str]) -> Listing {
        Listing::new(names.iter().map(|name| name.as_bytes().to_vec()))
    }

    #[test]
    fn an_ordinary_listing_needs_no_marks() {
        let listing = listing(&["notes.txt", "report.pdf", "photo.jpg"]);
        assert_eq!(
            marks(&listing, &[0, 1, 2], by_text),
            [None, None, None],
            "a listing with no collisions must draw no marks: the gutter is \
             empty on the overwhelming majority of real directories"
        );
    }

    /// **The case a suffix would have got wrong.** These two names differ only
    /// in their last character, so any elision that shortens them makes them
    /// render alike — and an appended mark would be elided away with the
    /// difference it exists to restore.
    #[test]
    fn rows_that_elide_alike_are_marked_in_the_gutter() {
        let listing = listing(&[
            "IMG_20260909_120001.jpg",
            "IMG_20260909_120002.jpg",
            "unrelated.txt",
        ]);
        // Elide to a width that cuts before the digits diverge.
        assert_eq!(
            marks(&listing, &[0, 1, 2], by_prefix(12)),
            [Some("#1".into()), Some("#2".into()), None],
            "a row that collides with nothing is not marked just because \
             another pair did"
        );
    }

    /// A mark names the same file wherever the window stands and whatever the
    /// filter left out, so a human who scrolls does not see marks move.
    #[test]
    fn a_mark_does_not_depend_on_the_window() {
        let names: Vec<String> = (0..40).map(|i| format!("shared_prefix_{i:03}")).collect();
        let listing = Listing::new(names.iter().map(|name| name.as_bytes().to_vec()));
        for window in [vec![4, 5, 6], vec![5, 6, 7], vec![0, 5, 39]] {
            let at = window.iter().position(|&row| row == 5).unwrap();
            assert_eq!(
                marks(&listing, &window, by_prefix(10))[at].as_deref(),
                Some("#6")
            );
        }
    }

    /// Only the rows of the window are drawn, whatever the directory holds.
    #[test]
    fn only_the_window_is_rasterized() {
        let names = (0..5000).map(|i| format!("alike-{i}").into_bytes());
        let listing = Listing::new(names);
        let mut drawn = 0;
        let marked = marks(&listing, &[4000, 4001, 4002], |_| {
            drawn += 1;
            [0; 32]
        });
        assert_eq!(drawn, 3);
        assert_eq!(
            marked,
            [
                Some("#4001".into()),
                Some("#4002".into()),
                Some("#4003".into())
            ],
            "and no group is too large to label"
        );
    }

    #[test]
    fn a_filter_keeps_the_rows_that_match() {
        let listing = listing(&["alpha.txt", "alpha.log", "beta.txt"]);
        assert_eq!(listing.filter("ALPHA"), [0, 1]);
        assert_eq!(listing.filter(""), [0, 1, 2]);
    }

    /// The row remembers the bytes, not the drawing. The descriptor is minted
    /// from the name, so a transcribed row must still designate the real file.
    #[test]
    fn a_row_carries_the_original_bytes_not_the_drawn_text() {
        let name = "rеsume.pdf".as_bytes().to_vec(); // Cyrillic e
        let listing = Listing::new([name.clone()]);
        assert_eq!(listing.rows[0].name, name);
        assert_ne!(
            listing.rows[0].transcript().text.as_bytes(),
            name.as_slice(),
            "this row is transcribed, so the drawn text differs from the bytes \
             — which is exactly why the bytes are kept"
        );
    }
}
