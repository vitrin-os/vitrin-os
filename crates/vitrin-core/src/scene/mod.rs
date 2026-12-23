// SPDX-License-Identifier: MPL-2.0
//! Scene composition v0 (P1.3.3): the realm's client surface composited
//! into the **realm view** — the framebuffer that both presentation paths
//! present and that capture serves.
//!
//! In the MVP object model, one view = the realm's composited framebuffer
//! (PRD Doc 2 §3.1 "View", §9 "one virtual framebuffer per realm"). This
//! module is where that becomes real: [`Scene::compose`] is the **single
//! composition implementation** shared by both backends. The headless
//! backend blits its output 1:1 into the retained virtual-output
//! framebuffer (the exact bytes `capture_frame` reads back, P1.3.6); the
//! nested backend uploads the same output as its full-window texture. The
//! two paths therefore present identical composed content by construction
//! — there is no per-backend scene walk to drift.
//!
//! **One [`Scene`] is one realm's view, not the session's** (WS-E.1.3,
//! issue #209). A session holding N realms holds N scenes, in
//! [`RealmScenes`], with exactly one of them bound to the output; a capture
//! composes *the granted realm's* scene, never the output's. Everything
//! below is about a single realm's composition and is unchanged by that —
//! `Scene` never knew which realm it belonged to and still does not. See
//! [`realms`] for the binding, the hidden-realm contract, and why the
//! selection had to become structural.
//!
//! Composition is pure CPU byte assembly, deterministic and renderer-free:
//! a pure function of the committed surface content and the view size.
//! That keeps the pixel goldens exact (integer math only, no filtering, no
//! renderer state) and keeps this module trivially testable.
//!
//! # The surface-content seam (fed by the shim server, P1.3.4 / #21)
//!
//! [`Scene::commit`] / [`Scene::clear_surface`] are the seam the shim-facing
//! protocol server ([`crate::shim`]) drives: on a shim's `commit`, it copies
//! the attached shm/memfd buffer out of the client's fd (buffer path v0 =
//! copy-in, plan D3) and commits the bytes here, then the embedder triggers
//! a backend redraw; on surface loss (shim death) it clears. Deliberately
//! the smallest honest interface: plain bytes in, no protocol, no fds, no
//! Wayland objects. At runtime the seam goes live when the realm spawn
//! manager provides the shim connection (P1.5.2).
//!
//! # Damage tracking (issue #117)
//!
//! [`Scene::commit_with_damage`] additionally accepts the bounding box of
//! the wire `damage` rectangles a commit named, and [`Scene::take_damage_view`]
//! hands a presentation backend the accumulated damage since its last take,
//! mapped into view coordinates through the same [`ViewGeometry::place`]
//! placement [`Scene::compose`] itself uses — reserved rows included, so
//! damage an app names at its own origin lands where that app's pixels
//! actually are (issue #304). This is what lets the nested
//! backend upload only the changed region of its window texture instead of
//! the whole view on every commit — the shim already tracks and forwards
//! real damage (`shim/src/upstream.c`); before this it was latched by
//! [`crate::shim`] and then discarded.
//!
//! # No surface committed → the deterministic test pattern
//!
//! An empty scene composes [`test_pattern::render`] exactly, byte for byte.
//! This keeps the P1.3.2/P1.3.6 capture goldens exact and gives nested mode
//! a recognizable "core is up, no client yet" picture. It is a *documented
//! deterministic background*, not decoration.
//!
//! # Mismatched-size surface → letterbox at 1:1, never scale (the P1.3.3
//! decision)
//!
//! A committed buffer whose size differs from the view is painted
//! **unscaled and centered** over a solid matte ([`LETTERBOX_RGBA`]),
//! center-cropped if larger than the view. Rationale, in order:
//!
//! 1. **No resampling in the TCB.** A capture must show the client's
//!    actual pixels: agents reason over exact bytes and the goldens assert
//!    them. Scaling means choosing a filter, and a filter choice is
//!    presentation policy — exactly what PRD Doc 2 §2 keeps out of the
//!    core (see [`layout`]).
//! 2. **Mismatch is transient by design.** Single-maximized means the shim
//!    is told the view size and commits matching buffers; a mismatch only
//!    occurs mid-resize or from a misbehaving shim. A dumb, obviously
//!    correct fallback beats a pretty one.
//! 3. **It is the simplest honest thing**: a row-wise copy.
//!
//! Client content is composited as **opaque** (alpha forced to `0xFF`):
//! the wire capture format is xrgb8888 with X pinned `0xFF`, and blending
//! against the matte would make composed bytes depend on blend math
//! instead of being the client's bytes.

pub(crate) mod layout;
pub(crate) mod realms;

use std::error::Error;
use std::fmt;

pub(crate) use realms::RealmScenes;

use crate::test_pattern;
use crate::view::ViewGeometry;

/// Bytes per pixel of the composed view: tightly packed RGBA8888, rows
/// top-down — the same layout [`test_pattern::render`] produces and the
/// backends import (DRM fourcc `ABGR8888` on little-endian).
pub(crate) const BYTES_PER_PIXEL: usize = test_pattern::BYTES_PER_PIXEL;

/// The letterbox matte (RGBA): a dark neutral, deliberately matching the
/// nested backend's clear color (0.06, 0.06, 0.08) so the bars read as
/// "background", never as client content. Solid and opaque — deterministic
/// bytes for the goldens.
pub(crate) const LETTERBOX_RGBA: [u8; 4] = [0x0f, 0x0f, 0x14, 0xff];

/// A committed client buffer: tightly packed RGBA8888, rows top-down,
/// exactly `width * height * 4` bytes — validated at construction so a
/// mis-sized commit can never reach composition.
#[derive(Debug, Clone)]
pub(crate) struct SurfaceContent {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

/// A rejected [`SurfaceContent`]: zero dimensions or a byte length that is
/// not exactly `width * height * 4`. The shim-facing server
/// ([`crate::shim`], P1.3.4) maps this to the `invalid_buffer` log-and-close
/// condition at its commit site; composition itself never sees an
/// inconsistent buffer. Constructed only through [`from_rgba`].
///
/// [`from_rgba`]: SurfaceContent::from_rgba
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ContentSizeMismatch {
    pub width: u32,
    pub height: u32,
    pub got_len: usize,
}

impl fmt::Display for ContentSizeMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "surface content must have positive dimensions and exactly \
             width * height * 4 bytes: got {}x{} with {} bytes",
            self.width, self.height, self.got_len
        )
    }
}

impl Error for ContentSizeMismatch {}

impl SurfaceContent {
    /// Wrap client bytes as committable surface content. Zero dimensions
    /// are rejected (a surface with no pixels is [`Scene::clear_surface`],
    /// not a commit), as is any length mismatch (128-bit math, so even
    /// `u32::MAX * u32::MAX * 4` cannot wrap the check — these dimensions
    /// are wire-derived and attacker-controlled: the shim server
    /// ([`crate::shim`]) feeds them off the wire).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_rgba(rgba: Vec<u8>, width: u32, height: u32) -> Result<Self, ContentSizeMismatch> {
        let expected = u128::from(width) * u128::from(height) * BYTES_PER_PIXEL as u128;
        if width == 0 || height == 0 || rgba.len() as u128 != expected {
            return Err(ContentSizeMismatch {
                width,
                height,
                got_len: rgba.len(),
            });
        }
        Ok(Self {
            rgba,
            width,
            height,
        })
    }
}

/// One damage rectangle, verbatim off the wire (buffer-local coordinates;
/// clamping is composition's business, not this type's — out-of-bounds is a
/// non-error per the IDL). Shared between the shim protocol server
/// ([`crate::shim`], which folds a commit's rectangles into one here) and
/// this module (which maps the fold into view space for a damage-limited
/// GPU upload, issue #117).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DamageRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl DamageRect {
    /// Fold `other` into `self` as a bounding box (saturating: damage is a
    /// hint, over-approximation is always legal).
    pub fn union(&mut self, other: DamageRect) {
        let x2 = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let y2 = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        self.x = self.x.min(other.x);
        self.y = self.y.min(other.y);
        self.width = x2.saturating_sub(self.x);
        self.height = y2.saturating_sub(self.y);
    }

    fn area(&self) -> i64 {
        i64::from(self.width) * i64::from(self.height)
    }

    /// Whether `other` lies wholly inside. Both already clipped to a surface.
    fn holds(&self, other: &DamageRect) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && self.x + self.width >= other.x + other.width
            && self.y + self.height >= other.y + other.height
    }
}

/// Where the committed surface was drawn on since its tree last described it
/// ([`Scene::drawn_since_described`]), in the surface's own coordinates.
///
/// It holds at least what was drawn and may hold more: past
/// [`Self::MAX_RECTS`] a rectangle is folded into the one whose box grows
/// least by it, so an app that never stops drawing costs a bounded list and
/// two things it draws far apart stay two rectangles.
#[derive(Debug, Default)]
struct DrawnRegion(Vec<DamageRect>);

impl DrawnRegion {
    const MAX_RECTS: usize = 64;

    /// Add `rect`, clipped to a `size` surface. The clip is what makes the
    /// arithmetic below exact, whatever the shim named.
    fn add(&mut self, rect: DamageRect, size: (u32, u32)) {
        let clip = |lo: i32, len: i32, max: u32| {
            let max = i64::from(max.min(i32::MAX as u32));
            let end = i64::from(lo) + i64::from(len.max(0));
            let lo = i64::from(lo).clamp(0, max);
            (lo as i32, (end.clamp(lo, max) - lo) as i32)
        };
        let (x, width) = clip(rect.x, rect.width, size.0);
        let (y, height) = clip(rect.y, rect.height, size.1);
        let rect = DamageRect {
            x,
            y,
            width,
            height,
        };
        if width == 0 || height == 0 || self.0.iter().any(|held| held.holds(&rect)) {
            return;
        }
        self.0.retain(|held| !rect.holds(held));
        if self.0.len() < Self::MAX_RECTS {
            self.0.push(rect);
            return;
        }
        let growth = |held: &DamageRect| {
            let mut both = *held;
            both.union(rect);
            both.area() - held.area()
        };
        if let Some(nearest) = self.0.iter_mut().min_by_key(|held| growth(held)) {
            nearest.union(rect);
        }
    }
}

/// What has changed in the scene since the last [`Scene::take_damage_view`],
/// in the committed surface's own coordinate space.
///
/// Three states rather than a plain `Option<DamageRect>` because "nothing
/// pending" and "pending, but not boundable" are different facts a caller
/// must not conflate: the first means a redraw can be skipped outright (no
/// caller of this module currently does, but the distinction is what makes
/// that safe to add later), the second means any redraw must treat the
/// *entire* view as changed. Collapsing them would either upload garbage
/// (treating an unbounded change as "nothing") or waste GPU bandwidth on an
/// idle scene (treating "nothing" as "everything").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingDamage {
    /// Nothing has changed since the last take.
    Clean,
    /// Exactly this surface-local rectangle changed; nothing else did.
    Rect(DamageRect),
    /// Something changed that cannot be soundly bounded to a rectangle (a
    /// brand-new surface, a resize, or a commit that named no damage at
    /// all): the next take must report "everything".
    Unbounded,
}

impl PendingDamage {
    /// Fold in one more commit's damage hint: `None` means the commit named
    /// no boundable rectangle (a hostile or merely lazy shim) and must be
    /// treated as unbounded, same as any other unbounded cause.
    fn fold(self, hint: Option<DamageRect>) -> PendingDamage {
        match (self, hint) {
            (PendingDamage::Unbounded, _) | (_, None) => PendingDamage::Unbounded,
            (PendingDamage::Clean, Some(r)) => PendingDamage::Rect(r),
            (PendingDamage::Rect(mut acc), Some(r)) => {
                acc.union(r);
                PendingDamage::Rect(acc)
            }
        }
    }
}

/// **One realm's** scene: at most one client surface in the MVP (single
/// maximized, plan P1.3.3). The realm object (P1.5.1) hangs off this; the
/// consent overlay (P1.7.1) later composites *above* the view this scene
/// produces.
///
/// One per realm since WS-E.1.3 (issue #209) — see [`RealmScenes`], which
/// owns the map and the output binding. "At most one client surface" is a
/// statement about **this realm**, not about the session: it is the MVP's
/// single-maximized model per app, and it is what `scene::layout` says must
/// never grow.
pub(crate) struct Scene {
    surface: Option<SurfaceContent>,
    /// Bumped on every content change; presentation caches (the nested
    /// backend's texture) key on it to know when to re-upload.
    generation: u64,
    /// Damage accumulated since the last [`Self::take_damage_view`] — the
    /// bookkeeping [`Self::take_damage_view`] drains and
    /// [`Self::commit`]/[`Self::clear_surface`] feed.
    pending_damage: PendingDamage,
    /// The surface's committed semantic tree and this view's epoch (P2.1.6,
    /// P2.2.3, [`crate::semantic`]). Here, beside the pixels, because one
    /// surface has one tree and the two latch at the same `commit` and are
    /// dropped by the same [`Self::clear_surface`]. The epoch moves on every
    /// change to what the view shows (D-018(5)): new pixels, a latched tree,
    /// and, through [`Self::bump_epoch`], the geometry and stacking changes
    /// [`realms::RealmScenes`] makes. Not part of [`Self::generation`]: a
    /// tree changes no composed pixel, and a bind is not a repaint.
    tree: crate::semantic::TreeSlot,
    /// What was drawn since the shim last said that `tree` describes the
    /// pixels committed here ([`Self::mark_described`]); `None` when it
    /// describes none of them.
    drawn_since_described: Option<DrawnRegion>,
}

impl Scene {
    /// An empty scene: composes the deterministic test-pattern background.
    pub fn new() -> Self {
        Self {
            surface: None,
            generation: 0,
            pending_damage: PendingDamage::Clean,
            tree: crate::semantic::TreeSlot::default(),
            drawn_since_described: None,
        }
    }

    /// The part of the committed pixels the committed tree does **not**
    /// describe, in surface coordinates: what was drawn since the shim last
    /// said the two fit (`vitrin_shim_surface.mark_described`). Empty when it
    /// describes them all, `None` when it describes none.
    ///
    /// An app that scrolls draws first and is re-read later, and until then
    /// the tree's bounds lie over other elements (GHSA-mfwp-6fhv-hw52). But a
    /// pixel nothing drew on since is the pixel the tree described, and the
    /// tree's rectangles are still the ones it was described by, so cutting it
    /// by them serves what a capture at the mark would have served. Whatever
    /// breaks either half makes this `None` until the next mark: pixels not
    /// known to be the described ones (the first buffer, a buffer of another
    /// size, one with no damage named, a dmabuf, one the core refused, whose
    /// damage the next frame does not repeat) and a tree that puts any node
    /// elsewhere ([`crate::semantic::Prepared::same_places`]).
    pub fn drawn_since_described(&self) -> Option<&[DamageRect]> {
        self.drawn_since_described.as_ref().map(|d| d.0.as_slice())
    }

    /// The commit just latched carried the shim's `mark_described`.
    pub fn mark_described(&mut self) {
        self.drawn_since_described = Some(DrawnRegion::default());
    }

    /// The tree describes none of the pixels until the next mark.
    pub fn undescribe(&mut self) {
        self.drawn_since_described = None;
    }

    /// Latch a committed semantic tree (the shim server's `commit`, when a
    /// `push_tree` was staged). Returns the version it is served at; `None`
    /// only when the view's clock is spent ([`crate::semantic::TreeSlot::finish`]).
    pub fn commit_tree(&mut self, tree: crate::semantic::Prepared) -> Option<u32> {
        let same_places = tree.same_places();
        let version = self.tree.finish(tree);
        if !same_places || version.is_none() {
            self.undescribe();
        }
        version
    }

    /// The view's tree slot, which answers an `observe_tree` (P2.2.4): the
    /// committed tree, the trees retained as delta bases, and the epoch.
    pub fn tree_slot(&self) -> &crate::semantic::TreeSlot {
        &self.tree
    }

    /// The committed tree, or the empty tree at version 0 when none is
    /// stored: what a full-tree `observe_tree` serves. The serving path asks
    /// [`Self::tree_slot`], which also answers deltas (P2.2.4); tests read
    /// the stored tree here.
    #[cfg(test)]
    pub fn tree(&self) -> crate::semantic::TreeSnapshot<'_> {
        self.tree.snapshot()
    }

    /// This view's epoch ([`crate::semantic::TreeSlot::epoch`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn epoch(&self) -> u32 {
        self.tree.epoch()
    }

    /// Move this view's epoch for a change made outside the scene: its
    /// geometry or its stacking, which [`realms::RealmScenes`] owns, or new
    /// frame content held outside it (a retained dmabuf), which the tree then
    /// describes nothing of.
    pub fn bump_epoch(&mut self, cause: crate::semantic::EpochCause) {
        if matches!(cause, crate::semantic::EpochCause::Frame) {
            self.undescribe();
        }
        self.tree.bump(cause);
    }

    /// Commit new surface content with no damage hint — every change is
    /// presumed to cover the whole surface. A thin wrapper over
    /// [`Self::commit_with_damage`] for the many call sites (mostly tests)
    /// that have no damage rectangle to offer; the shim protocol server
    /// ([`crate::shim`], P1.3.4), which does, calls the full form directly.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn commit(&mut self, content: SurfaceContent) {
        self.commit_with_damage(content, &[]);
    }

    /// Commit new surface content — the seam the shim protocol server
    /// ([`crate::shim`], P1.3.4) feeds after its shm copy-in — together with
    /// the wire `damage` rectangles that produced it, in
    /// the *surface's own* coordinates (buffer-local, exactly as the shim
    /// sent them). None at all means the commit named no boundable damage — a
    /// legal but coarse shim, or none of the callers that do not track
    /// damage at all — and is treated exactly like a change this scene
    /// cannot bound to a rectangle. The caller is responsible for
    /// triggering a redraw.
    ///
    /// A geometry change (the new content's size differs from what was
    /// committed before, or there was no prior surface at all) always
    /// widens the pending damage to "everything": the *placement* of the
    /// surface within the view moves too ([`ViewGeometry::place`] is a function of
    /// both sizes), so a rectangle bounded in the old geometry could name
    /// the wrong pixels in the new one.
    ///
    /// The rectangles are kept one by one for
    /// [`Self::drawn_since_described`], and folded to one bounding box for
    /// the upload hint.
    pub fn commit_with_damage(&mut self, content: SurfaceContent, damage: &[DamageRect]) {
        let same_geometry = self
            .surface
            .as_ref()
            .is_some_and(|prev| prev.width == content.width && prev.height == content.height);
        let size = (content.width, content.height);
        self.surface = Some(content);
        self.generation = self.generation.wrapping_add(1);
        self.tree.bump(crate::semantic::EpochCause::Frame);
        match &mut self.drawn_since_described {
            Some(drawn) if same_geometry && !damage.is_empty() => {
                damage.iter().for_each(|&rect| drawn.add(rect, size));
            }
            _ => self.undescribe(),
        }
        self.pending_damage = if same_geometry {
            self.pending_damage
                .fold(damage.iter().copied().reduce(|mut acc, r| {
                    acc.union(r);
                    acc
                }))
        } else {
            PendingDamage::Unbounded
        };
    }

    /// Drop the committed surface (shim death — the shim server's
    /// connection-teardown path, P1.3.4/P1.5.3): the view falls back to
    /// the deterministic background, never a stale frame.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn clear_surface(&mut self) {
        self.surface = None;
        // The tree describes the surface that just went away; serving it
        // would be serving a stale view. The epoch is kept, and moves: the
        // view now shows the background.
        self.tree.clear();
        self.bump_epoch(crate::semantic::EpochCause::Frame);
        self.generation = self.generation.wrapping_add(1);
        // The whole view changes (background replaces whatever was there),
        // which no surface-local rectangle from before this call could name.
        self.pending_damage = PendingDamage::Unbounded;
    }

    /// Take (and reset) the damage accumulated since the last call, mapped
    /// into `geom`'s view coordinates through the same
    /// [`ViewGeometry::place`] placement [`Self::compose`] uses — so a
    /// caller's idea of "what changed on screen" can never drift from what
    /// composition itself would draw differently. **Including the reserved
    /// rows**: the placement is translated below the core's own chrome, so a
    /// damage rectangle from an app that thinks its origin is `(0, 0)` lands
    /// where that app's pixels actually are.
    ///
    /// `None` means "the caller must treat the whole view as changed": no
    /// surface is committed, or the pending damage is
    /// [`PendingDamage::Unbounded`]. `Some(rect)` is exact — including the
    /// degenerate all-zero rectangle when the accumulated surface-local
    /// damage clips away entirely outside the view (e.g. it landed in a
    /// center-cropped margin), which tells the caller correctly that
    /// nothing *visible* changed and no GPU upload at all is owed.
    ///
    /// Exists for the nested backend's damage-limited texture upload (issue
    /// #117): the shim already tracks and forwards real damage
    /// (`shim/src/upstream.c`), and the core already latches it
    /// ([`crate::shim`]'s `handle_damage`/`handle_commit`) — this is the
    /// seam that stops it being discarded at the shim→core→GPU boundary.
    pub fn take_damage_view(&mut self, geom: ViewGeometry) -> Option<DamageRect> {
        let pending = std::mem::replace(&mut self.pending_damage, PendingDamage::Clean);
        let (local, surface) = match (pending, &self.surface) {
            (PendingDamage::Rect(r), Some(s)) => (r, s),
            _ => return None,
        };
        let view = geom.output();
        let placement = geom.place((surface.width, surface.height));
        let x1 = (placement.x + i64::from(local.x)).clamp(0, i64::from(view.0));
        let y1 = (placement.y + i64::from(local.y)).clamp(0, i64::from(view.1));
        let x2 = (placement.x + i64::from(local.x) + i64::from(local.width.max(0)))
            .clamp(0, i64::from(view.0));
        let y2 = (placement.y + i64::from(local.y) + i64::from(local.height.max(0)))
            .clamp(0, i64::from(view.1));
        Some(DamageRect {
            x: x1 as i32,
            y: y1 as i32,
            width: (x2 - x1).max(0) as i32,
            height: (y2 - y1).max(0) as i32,
        })
    }

    /// The content generation: changes exactly when composed output may
    /// have changed (for a fixed view size).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Size of the committed client surface, if any — the geometry the
    /// input router (P1.3.7, [`crate::input`]) maps pointer coordinates
    /// through. Router and composition use the same deterministic
    /// [`ViewGeometry::place`], so they can never disagree about where the
    /// surface sits in the view.
    pub fn surface_size(&self) -> Option<(u32, u32)> {
        self.surface.as_ref().map(|s| (s.width, s.height))
    }

    /// Compose the realm view at `geom`'s **output** size: tightly packed
    /// RGBA8888, rows top-down, every pixel opaque. Pure and deterministic —
    /// same scene + same geometry = same bytes. Zero-sized views yield an
    /// empty buffer.
    ///
    /// This is the one composition implementation both backends present
    /// (module docs); everything below is byte assembly, no renderer.
    ///
    /// **The buffer is the whole output; the client is placed inside the
    /// usable rectangle** (issue #304). The rows the core reserves for the
    /// trusted band — and for the status strip when `--status` is on — are
    /// matte here, and the human-visible output stage draws over exactly
    /// them. So a client committing the size it was told at `configure`
    /// keeps every row of it, and a *capture* of this view shows the app
    /// where the human sees it rather than 28 rows higher.
    pub fn compose(&self, geom: ViewGeometry) -> Vec<u8> {
        let (width, height) = geom.output();
        let Some(surface) = &self.surface else {
            // Empty scene: the documented deterministic background, byte
            // for byte — the P1.3.2/P1.3.6 goldens assert exactly this.
            // Deliberately NOT inset: there is no client to reserve rows
            // for, and the pattern is the background of the whole output.
            return test_pattern::render(width, height);
        };

        let vw = width as usize;
        let vh = height as usize;
        let mut out = vec![0u8; vw * vh * BYTES_PER_PIXEL];
        if out.is_empty() {
            return out;
        }

        // Single-maximized placement (the quarantined policy module) inside
        // the usable rectangle, then clip the placed rectangle to the view.
        // The clip is against the *whole* view rather than the usable
        // rectangle: a surface larger than what it was configured with is
        // still center-cropped rather than refused, exactly as before, and
        // the band overdraws whatever reaches its rows — which is the
        // behaviour an app that ignores its `configure` has always had.
        let placement = geom.place((surface.width, surface.height));
        let dst_x = placement.x.max(0) as usize;
        let dst_y = (placement.y.max(0) as usize).min(vh);
        let src_x = (-placement.x).max(0) as usize;
        let src_y = (-placement.y).max(0) as usize;
        let sw = surface.width as usize;
        let sh = surface.height as usize;
        let copy_w = (vw.saturating_sub(dst_x)).min(sw - src_x);
        let copy_h = (vh - dst_y).min(sh.saturating_sub(src_y));

        // **The matte is painted only where the client will not cover it.**
        //
        // Byte-for-byte what a full-view fill followed by the copy below
        // produces — the destination rectangle is written unconditionally on
        // the next loop — and in the maximized case, which is every session
        // this core currently runs, it is the difference between touching
        // every pixel twice and touching it once. That mattered enough to fix
        // when the bare-metal backend's first run on hardware composed a
        // 2560x1600 view twice per dirty round: at 4.1 M pixels a whole-view
        // 4-byte-at-a-time fill is ~40% of this function and 100% of it is
        // thrown away.
        //
        // `letterbox_rows` fills whole rows above and below the client;
        // `letterbox_cols` fills the two side bars beside it. Kept as two
        // named steps rather than one clever loop because the failure mode of
        // getting it wrong is a strip of uninitialised black along an edge
        // that no assertion about the client's own pixels would notice —
        // `compose_matches_a_whole_view_fill` compares against the naive
        // implementation over a matrix of geometries for exactly that reason.
        let row_bytes = vw * BYTES_PER_PIXEL;
        let fill_rows = |out: &mut [u8], from: usize, to: usize| {
            for px in out[from * row_bytes..to * row_bytes].chunks_exact_mut(BYTES_PER_PIXEL) {
                px.copy_from_slice(&LETTERBOX_RGBA);
            }
        };
        fill_rows(&mut out, 0, dst_y);
        fill_rows(&mut out, dst_y + copy_h, vh);
        for row in dst_y..dst_y + copy_h {
            let base = row * row_bytes;
            for px in out[base..base + dst_x * BYTES_PER_PIXEL].chunks_exact_mut(BYTES_PER_PIXEL) {
                px.copy_from_slice(&LETTERBOX_RGBA);
            }
            for px in out[base + (dst_x + copy_w) * BYTES_PER_PIXEL..base + row_bytes]
                .chunks_exact_mut(BYTES_PER_PIXEL)
            {
                px.copy_from_slice(&LETTERBOX_RGBA);
            }
        }

        for row in 0..copy_h {
            let src_off = ((src_y + row) * sw + src_x) * BYTES_PER_PIXEL;
            let dst_off = ((dst_y + row) * vw + dst_x) * BYTES_PER_PIXEL;
            let dst = &mut out[dst_off..dst_off + copy_w * BYTES_PER_PIXEL];
            dst.copy_from_slice(&surface.rgba[src_off..src_off + copy_w * BYTES_PER_PIXEL]);
            // Opaque composition (module docs): the client's alpha byte is
            // never presented or captured.
            for px in dst.chunks_exact_mut(BYTES_PER_PIXEL) {
                px[3] = 0xff;
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A deterministic synthetic client buffer, visibly distinct from the
    /// test pattern and from the matte: pure integer function of (x, y).
    pub(crate) fn client_pixels(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(width as usize * height as usize * BYTES_PER_PIXEL);
        for y in 0..height {
            for x in 0..width {
                out.extend_from_slice(&[
                    (x % 251) as u8,
                    (y % 241) as u8,
                    ((x ^ y) % 239) as u8,
                    0xff,
                ]);
            }
        }
        out
    }

    /// The RGBA quadruple at `(x, y)` of a tightly packed `width`-wide
    /// buffer.
    fn px(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let off = (y as usize * width as usize + x as usize) * BYTES_PER_PIXEL;
        buf[off..off + BYTES_PER_PIXEL].try_into().unwrap()
    }

    #[test]
    fn empty_scene_composes_the_test_pattern() {
        // The documented deterministic background: byte-exact, so the
        // pre-existing headless/capture goldens keep holding.
        assert_eq!(
            Scene::new().compose((1280, 800).into()),
            test_pattern::render(1280, 800)
        );
        assert!(Scene::new().compose((0, 600).into()).is_empty());
    }

    #[test]
    fn a_surface_at_the_configured_size_is_the_view_below_the_reserved_rows() {
        // The steady state of single-maximized **since issue #304**: the app
        // commits the size `configure` gave it — the usable view — and the
        // composed view is the reserved rows as matte followed by that buffer,
        // byte for byte, with no pixel of it moved sideways and none of it
        // overdrawn. Before the inset the app was configured at the output's
        // full height and the composed view *was* the client buffer; what
        // changed is which size the app is told, not how it is placed.
        for strip_h in [0, crate::status::DEFAULT_HEIGHT] {
            let geom = ViewGeometry::new((64, 48), strip_h);
            let (w, h) = geom.usable();
            let pixels = client_pixels(w, h);
            let mut scene = Scene::new();
            scene.commit(SurfaceContent::from_rgba(pixels.clone(), w, h).unwrap());
            let out = scene.compose(geom);

            let reserved_bytes = geom.reserved_top() as usize * 64 * BYTES_PER_PIXEL;
            assert!(reserved_bytes > 0, "every session reserves the band's rows");
            assert!(
                out[..reserved_bytes]
                    .chunks_exact(BYTES_PER_PIXEL)
                    .all(|px| px == LETTERBOX_RGBA),
                "the reserved rows are the core's, and the client is not in them"
            );
            assert_eq!(
                &out[reserved_bytes..],
                pixels.as_slice(),
                "every row the app was configured for is on screen, unmoved"
            );
        }
    }

    #[test]
    fn smaller_surface_is_letterboxed_centered_unscaled() {
        let (vw, vh) = (100, 80);
        let (sw, sh) = (40, 20);
        let geom: ViewGeometry = (vw, vh).into();
        let (uw, uh) = geom.usable();
        let pixels = client_pixels(sw, sh);
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(pixels.clone(), sw, sh).unwrap());
        let out = scene.compose(geom);

        // Matte in all four view corners.
        for (x, y) in [(0, 0), (vw - 1, 0), (0, vh - 1), (vw - 1, vh - 1)] {
            assert_eq!(px(&out, vw, x, y), LETTERBOX_RGBA);
        }
        // The client bytes sit centered at 1:1 **inside the usable
        // rectangle** (issue #304): every surface pixel is exactly where the
        // placement puts it, unresampled.
        let (ox, oy) = ((uw - sw) / 2, geom.reserved_top() + (uh - sh) / 2);
        for y in 0..sh {
            for x in 0..sw {
                assert_eq!(px(&out, vw, ox + x, oy + y), px(&pixels, sw, x, y));
            }
        }
        // Matte immediately outside the placed rectangle.
        assert_eq!(px(&out, vw, ox - 1, oy), LETTERBOX_RGBA);
        assert_eq!(px(&out, vw, ox + sw, oy), LETTERBOX_RGBA);
        assert_eq!(px(&out, vw, ox, oy - 1), LETTERBOX_RGBA);
        assert_eq!(px(&out, vw, ox, oy + sh), LETTERBOX_RGBA);
    }

    #[test]
    fn wider_but_shorter_surface_letterboxes_x_and_crops_y() {
        // The mixed case: surface taller than the view but narrower than it
        // is wide relative to the surface — here view 100x20, surface 40x50,
        // so the destination x-offset (30) and the source y-offset (15) are
        // simultaneously nonzero on different axes. Pins the clip math in
        // compose against regression.
        let (vw, vh) = (100, 20);
        let (sw, sh) = (40, 50);
        let geom: ViewGeometry = (vw, vh).into();
        let pixels = client_pixels(sw, sh);
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(pixels.clone(), sw, sh).unwrap());
        let out = scene.compose(geom);

        // Horizontally centered at 1:1; vertically the surface is cropped
        // against the USABLE rectangle (issue #304) and then clipped to the
        // view, so a vh-tall band of it still fills the whole view height —
        // just a different band. Read off the placement rather than restated,
        // because restating it would be a second copy of the inset.
        let placement = geom.place((sw, sh));
        let ox = placement.x as u32;
        let cy = (-placement.y) as u32;
        assert!(cy > 0, "the fixture must actually crop vertically");
        for y in 0..vh {
            for x in 0..sw {
                assert_eq!(px(&out, vw, ox + x, y), px(&pixels, sw, x, cy + y));
            }
        }
        // Matte in the side bars, immediately outside the placed rectangle
        // and in all four view corners.
        for y in [0, vh - 1] {
            for x in [0, ox - 1, ox + sw, vw - 1] {
                assert_eq!(px(&out, vw, x, y), LETTERBOX_RGBA);
            }
        }
    }

    #[test]
    fn larger_surface_is_center_cropped_unscaled() {
        let (vw, vh) = (40, 30);
        let (sw, sh) = (60, 50);
        let geom: ViewGeometry = (vw, vh).into();
        let pixels = client_pixels(sw, sh);
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(pixels.clone(), sw, sh).unwrap());
        let out = scene.compose(geom);

        // The view shows a vw x vh window of the surface, 1:1 — centred
        // horizontally and, since issue #304, centred in the usable rectangle
        // vertically and then clipped to the view.
        let placement = geom.place((sw, sh));
        let (cx, cy) = ((-placement.x) as u32, (-placement.y) as u32);
        for y in 0..vh {
            for x in 0..vw {
                assert_eq!(px(&out, vw, x, y), px(&pixels, sw, cx + x, cy + y));
            }
        }
    }

    #[test]
    fn client_alpha_is_forced_opaque() {
        // A translucent client buffer composites as opaque bytes: only the
        // alpha byte changes, the color bytes are the client's own. The view
        // is one pixel wide and exactly one row taller than the reservation,
        // so the single client pixel has a row of its own to land in.
        let geom: ViewGeometry = (1u32, crate::consent::TRUST_BAND_HEIGHT + 1).into();
        assert_eq!(geom.usable(), (1, 1));
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(vec![0x10, 0x20, 0x30, 0x00], 1, 1).unwrap());
        let out = scene.compose(geom);
        assert_eq!(
            px(&out, 1, 0, geom.reserved_top()),
            [0x10, 0x20, 0x30, 0xff]
        );
        assert_eq!(
            px(&out, 1, 0, 0),
            LETTERBOX_RGBA,
            "the band's rows are reserved"
        );
    }

    /// **The matte painted only where the client will not cover it is
    /// byte-for-byte the whole-view fill it replaced** (WS-E.3.5).
    ///
    /// The optimisation is worth having — the bare-metal backend composes a
    /// 2560x1600 view twice per dirty round, and a whole-view 4-byte-at-a-time
    /// fill is ~40% of this function and entirely thrown away in the maximized
    /// case — and it is exactly the kind of change whose failure mode nothing
    /// else would catch: a strip of uninitialised **black** along one edge,
    /// which no assertion about the client's own pixels would notice and which
    /// looks like a rendering artifact rather than a bug.
    ///
    /// So this compares against the naive implementation directly, over a
    /// matrix of geometries chosen to hit every letterbox shape: client
    /// smaller than the view in one axis, in both, exactly equal, larger
    /// (clipped), and degenerate.
    #[test]
    fn compose_matches_a_whole_view_fill() {
        /// The implementation this replaced: fill every pixel, then blit.
        fn naive(scene: &Scene, geom: ViewGeometry) -> Vec<u8> {
            let composed = scene.compose(geom);
            let Some(surface) = &scene.surface else {
                return composed;
            };
            let (width, height) = geom.output();
            let (vw, vh) = (width as usize, height as usize);
            let mut out = vec![0u8; vw * vh * BYTES_PER_PIXEL];
            for px in out.chunks_exact_mut(BYTES_PER_PIXEL) {
                px.copy_from_slice(&LETTERBOX_RGBA);
            }
            if out.is_empty() {
                return out;
            }
            // The one thing this naive version does NOT re-derive is the
            // placement: it asks the same `ViewGeometry::place` the
            // implementation does, because what is under test here is the
            // matte's coverage, not where the client goes. A second copy of
            // the placement arithmetic would make the comparison agree with a
            // broken inset.
            let placement = geom.place((surface.width, surface.height));
            let dst_x = placement.x.max(0) as usize;
            let dst_y = (placement.y.max(0) as usize).min(vh);
            let src_x = (-placement.x).max(0) as usize;
            let src_y = (-placement.y).max(0) as usize;
            let sw = surface.width as usize;
            let sh = surface.height as usize;
            let copy_w = vw.saturating_sub(dst_x).min(sw - src_x);
            let copy_h = (vh - dst_y).min(sh.saturating_sub(src_y));
            for row in 0..copy_h {
                let src_off = ((src_y + row) * sw + src_x) * BYTES_PER_PIXEL;
                let dst_off = ((dst_y + row) * vw + dst_x) * BYTES_PER_PIXEL;
                let dst = &mut out[dst_off..dst_off + copy_w * BYTES_PER_PIXEL];
                dst.copy_from_slice(&surface.rgba[src_off..src_off + copy_w * BYTES_PER_PIXEL]);
                for px in dst.chunks_exact_mut(BYTES_PER_PIXEL) {
                    px[3] = 0xff;
                }
            }
            out
        }

        for (cw, ch) in [
            (1u32, 1u32),
            (33, 17),
            (64, 8),
            (8, 64),
            (64, 64),
            (200, 90),
        ] {
            for (vw, vh) in [(64u32, 64u32), (101, 59), (17, 33), (1, 1), (0, 0), (5, 0)] {
                // **Over both halves of the reservation** (issue #304): a
                // `--status`-off session, which reserves the band's rows, and a
                // `--status` one, which reserves the strip's on top of them.
                // The matte's coverage is the property, and a taller
                // reservation is the case most likely to leave an edge black.
                for strip_h in [0, crate::status::DEFAULT_HEIGHT] {
                    let geom = ViewGeometry::new((vw, vh), strip_h);
                    let mut scene = Scene::new();
                    scene.commit(SurfaceContent::from_rgba(client_pixels(cw, ch), cw, ch).unwrap());
                    assert_eq!(
                        scene.compose(geom),
                        naive(&scene, geom),
                        "client {cw}x{ch} in view {vw}x{vh} (strip {strip_h}): the matte must be \
                         painted everywhere the client does not cover, or an edge of the view is \
                         left black"
                    );
                    // ...and the letterbox really is present in at least one of
                    // these, or the comparison above is between two identical
                    // no-ops.
                    if (vw > cw || vh > ch) && vw > 0 && vh > 0 {
                        assert!(
                            scene
                                .compose(geom)
                                .chunks_exact(BYTES_PER_PIXEL)
                                .any(|px| px == LETTERBOX_RGBA),
                            "client {cw}x{ch} in view {vw}x{vh} must letterbox"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn compose_is_deterministic() {
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(client_pixels(33, 17), 33, 17).unwrap());
        assert_eq!(
            scene.compose((101, 59).into()),
            scene.compose((101, 59).into())
        );
    }

    #[test]
    fn clear_surface_restores_the_background() {
        let mut scene = Scene::new();
        let g0 = scene.generation();
        scene.commit(SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap());
        let g1 = scene.generation();
        assert_ne!(g0, g1, "commit must bump the generation");
        scene.clear_surface();
        assert_ne!(g1, scene.generation(), "clear must bump the generation");
        assert_eq!(scene.compose((64, 64).into()), test_pattern::render(64, 64));
    }

    // ------------------------------------------------------------------
    // Damage tracking (issue #117): the view-space bounding box
    // `take_damage_view` hands the nested backend for its damage-limited
    // GPU upload.
    // ------------------------------------------------------------------

    #[test]
    fn a_fresh_or_resized_surface_reports_unbounded_damage() {
        let mut scene = Scene::new();
        // No prior surface at all.
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap(),
            &[DamageRect {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            }],
        );
        assert_eq!(
            scene.take_damage_view((64u32, 64u32).into()),
            None,
            "the very first commit must report unbounded damage regardless of the hint"
        );

        // A same-generation resize likewise cannot be bounded: the surface's
        // placement in the view moved.
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap(),
            &[DamageRect {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            }],
        );
        scene.take_damage_view((64u32, 64u32).into()); // drain, so the next take is clean
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(16, 8), 16, 8).unwrap(),
            &[DamageRect {
                x: 0,
                y: 0,
                width: 16,
                height: 8,
            }],
        );
        assert_eq!(
            scene.take_damage_view((64u32, 64u32).into()),
            None,
            "a geometry change must report unbounded damage"
        );
    }

    #[test]
    fn a_commit_naming_no_damage_is_unbounded() {
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap());
        scene.take_damage_view((64u32, 64u32).into()); // drain the initial unbounded state
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap(),
            &[],
        );
        assert_eq!(
            scene.take_damage_view((64u32, 64u32).into()),
            None,
            "a commit with no boundable hint must be treated as unbounded, not skipped"
        );
    }

    #[test]
    fn a_bounded_hint_maps_through_the_same_placement_composition_uses() {
        let (vw, vh) = (100, 80);
        let (sw, sh) = (40, 20);
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(client_pixels(sw, sh), sw, sh).unwrap());
        scene.take_damage_view((vw, vh).into()); // drain the initial unbounded state

        // A 10x6 rectangle at (2, 3) in the surface's own coordinates.
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(sw, sh), sw, sh).unwrap(),
            &[DamageRect {
                x: 2,
                y: 3,
                width: 10,
                height: 6,
            }],
        );
        let placement = ViewGeometry::from((vw, vh)).place((sw, sh));
        assert_eq!(
            scene.take_damage_view((vw, vh).into()),
            Some(DamageRect {
                x: placement.x as i32 + 2,
                y: placement.y as i32 + 3,
                width: 10,
                height: 6,
            }),
            "the surface-local rectangle must land exactly where compose() would place it"
        );
        // Taken: a further take with nothing new pending is unbounded
        // (nothing has changed, but there is also nothing bounded to hand
        // back — see PendingDamage::Clean).
        assert_eq!(scene.take_damage_view((vw, vh).into()), None);
    }

    #[test]
    fn damage_outside_the_view_clips_to_a_degenerate_rect() {
        // A surface larger than the view, center-cropped (module docs):
        // damage entirely inside the cropped-away margin clips to a
        // zero-area rectangle rather than reporting unbounded — nothing
        // visible changed, and the caller can skip the GPU upload outright.
        let (vw, vh) = (40, 30);
        let (sw, sh) = (60, 50);
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(client_pixels(sw, sh), sw, sh).unwrap());
        scene.take_damage_view((vw, vh).into());

        let placement = ViewGeometry::from((vw, vh)).place((sw, sh));
        assert!(placement.x < 0, "the fixture must actually crop");
        // Damage confined to the cropped-away left margin (x in [0, -placement.x)).
        let margin = (-placement.x) as i32;
        assert!(margin > 0);
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(sw, sh), sw, sh).unwrap(),
            &[DamageRect {
                x: 0,
                y: 0,
                width: margin,
                height: 1,
            }],
        );
        let rect = scene.take_damage_view((vw, vh).into()).expect("bounded");
        assert_eq!((rect.width, rect.height), (0, 0));
    }

    #[test]
    fn clearing_the_surface_is_unbounded_damage() {
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap());
        scene.take_damage_view((64u32, 64u32).into());
        scene.clear_surface();
        assert_eq!(scene.take_damage_view((64u32, 64u32).into()), None);
    }

    #[test]
    fn multiple_commits_accumulate_a_bounding_box_before_the_next_take() {
        let (vw, vh) = (64, 64);
        let mut scene = Scene::new();
        scene.commit(SurfaceContent::from_rgba(client_pixels(64, 64), 64, 64).unwrap());
        scene.take_damage_view((vw, vh).into());

        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(64, 64), 64, 64).unwrap(),
            &[DamageRect {
                x: 0,
                y: 0,
                width: 4,
                height: 4,
            }],
        );
        scene.commit_with_damage(
            SurfaceContent::from_rgba(client_pixels(64, 64), 64, 64).unwrap(),
            &[DamageRect {
                x: 20,
                y: 20,
                width: 4,
                height: 4,
            }],
        );
        // The union, translated by the same placement the composite draws
        // with — read off `ViewGeometry::place` rather than restated, so a
        // broken inset cannot be agreed with by a second copy of it.
        let placement = ViewGeometry::from((vw, vh)).place((64, 64));
        assert_eq!(
            scene.take_damage_view((vw, vh).into()),
            Some(DamageRect {
                x: placement.x as i32,
                y: placement.y as i32,
                width: 24,
                height: 24,
            }),
            "two commits coalesced by one take must union, exactly as a coalesced dispatch \
             round presents them"
        );
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> DamageRect {
        DamageRect {
            x,
            y,
            width,
            height,
        }
    }

    fn pixels(width: u32, height: u32) -> SurfaceContent {
        SurfaceContent::from_rgba(client_pixels(width, height), width, height).unwrap()
    }

    /// What a `node:` capture may not be cut from (GHSA-mfwp-6fhv-hw52): every
    /// rectangle drawn since the mark, over all the commits since, and the
    /// whole surface as soon as one of them does not say what it drew.
    #[test]
    fn what_was_drawn_since_the_mark_accumulates_until_it_is_not_known() {
        let marked = || {
            let mut scene = Scene::new();
            scene.commit(pixels(64, 64));
            assert_eq!(scene.drawn_since_described(), None, "never described");
            scene.mark_described();
            assert_eq!(scene.drawn_since_described(), Some(&[][..]));
            scene
        };

        let mut scene = marked();
        scene.commit_with_damage(pixels(64, 64), &[rect(0, 0, 4, 4), rect(50, 50, 4, 4)]);
        scene.commit_with_damage(pixels(64, 64), &[rect(1, 1, 2, 2), rect(60, -5, 90, 9)]);
        // A redraw takes the upload hint and leaves this alone.
        scene.take_damage_view((64u32, 92u32).into());
        assert_eq!(
            scene.drawn_since_described(),
            Some(&[rect(0, 0, 4, 4), rect(50, 50, 4, 4), rect(60, 0, 4, 4)][..]),
            "one by one, clipped to the surface, and none twice"
        );
        scene.mark_described();
        assert_eq!(scene.drawn_since_described(), Some(&[][..]));

        for (why, end) in [
            (
                "no damage named",
                (|s| s.commit_with_damage(pixels(64, 64), &[])) as fn(&mut Scene),
            ),
            ("another size", |s| {
                s.commit_with_damage(pixels(32, 64), &[rect(0, 0, 1, 1)])
            }),
            ("a dmabuf", |s| {
                s.bump_epoch(crate::semantic::EpochCause::Frame)
            }),
            ("no surface", Scene::clear_surface),
        ] {
            let mut scene = marked();
            end(&mut scene);
            assert_eq!(scene.drawn_since_described(), None, "{why}");
            // Only a mark brings it back, not a frame that says what it drew.
            scene.commit(pixels(64, 64));
            scene.commit_with_damage(pixels(64, 64), &[rect(0, 0, 1, 1)]);
            assert_eq!(scene.drawn_since_described(), None, "{why}, one frame on");
        }
    }

    /// The list of drawn rectangles is bounded however long an app draws, and
    /// what it covers never shrinks for it; two places far apart stay two.
    #[test]
    fn the_drawn_region_is_bounded_and_covers_everything_drawn() {
        const SIDE: i32 = 400;
        let mut scene = Scene::new();
        scene.commit(pixels(SIDE as u32, SIDE as u32));
        scene.mark_described();
        let mut state = 0x2f3c_u32;
        let mut next = |below: i32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as i32 % below
        };
        // Two corners, 1,000 small rectangles each.
        let mut all = Vec::new();
        for i in 0..2_000 {
            let at = if i % 2 == 0 { 0 } else { SIDE - 80 };
            all.push(rect(at + next(70), at + next(70), 1 + next(9), 1 + next(9)));
        }
        for frame in all.chunks(20) {
            scene.commit_with_damage(pixels(SIDE as u32, SIDE as u32), frame);
        }
        let drawn = scene.drawn_since_described().unwrap();
        assert!(drawn.len() <= DrawnRegion::MAX_RECTS, "{}", drawn.len());
        for (x, y) in all.iter().flat_map(|r| {
            (r.y..r.y + r.height).flat_map(move |y| (r.x..r.x + r.width).map(move |x| (x, y)))
        }) {
            assert!(
                drawn.iter().any(|d| d.holds(&rect(x, y, 1, 1))),
                "({x},{y}) was drawn"
            );
        }
        assert!(
            !drawn.iter().any(|d| d.holds(&rect(200, 200, 1, 1))),
            "nothing was drawn between the corners: {drawn:?}"
        );
    }

    /// A new tree leaves the pixels described only if every `node:` grant
    /// still covers what it covered. If a node moved, came or went, the new
    /// rectangles would be cut from pixels the shim never held them against,
    /// and going back to the old places does not undo that.
    #[test]
    fn a_tree_that_moves_a_node_ends_the_description() {
        use crate::semantic::ReadTree;
        use vitrin_protocol::tree::{Bounds, Node, Tree};
        let node = |x: i32, key: u8, children: &[u32]| Node {
            role: 18,
            bounds: Some(Bounds {
                x,
                y: 0,
                width: 10,
                height: 10,
            }),
            states: Vec::new(),
            children: children.to_vec(),
            properties: [(1, format!("node {key}").into_bytes())].into(),
        };
        let tree = |x: i32, name: u8, second: bool| Tree {
            root: 1,
            nodes: if second {
                [
                    (1, node(0, 0, &[2, 3])),
                    (2, node(x, name, &[])),
                    (3, node(40, 9, &[])),
                ]
                .into()
            } else {
                [(1, node(0, 0, &[2])), (2, node(x, name, &[]))].into()
            },
        };
        let latch = |scene: &mut Scene, tree: Tree| {
            let read = ReadTree::read(tree.encode().into_boxed_slice()).unwrap();
            let prepared = scene.tree_slot().latch_base().prepare(read);
            scene.commit_tree(prepared).unwrap();
        };
        let described = || {
            let mut scene = Scene::new();
            scene.commit(pixels(64, 64));
            latch(&mut scene, tree(20, 1, true));
            assert_eq!(scene.drawn_since_described(), None, "never described");
            scene.mark_described();
            scene.commit_with_damage(pixels(64, 64), &[rect(1, 2, 3, 4)]);
            scene
        };

        let mut scene = described();
        latch(&mut scene, tree(20, 1, true));
        assert_eq!(
            scene.drawn_since_described(),
            Some(&[rect(1, 2, 3, 4)][..]),
            "the same places: what was drawn stays what is not described"
        );

        for (why, other) in [
            ("a node moved", tree(21, 1, true)),
            ("a node went", tree(20, 1, false)),
        ] {
            let mut scene = described();
            latch(&mut scene, other);
            assert_eq!(scene.drawn_since_described(), None, "{why}");
            latch(&mut scene, tree(20, 1, true));
            assert_eq!(scene.drawn_since_described(), None, "{why}, and back");
        }
    }

    #[test]
    fn mis_sized_or_degenerate_content_is_rejected() {
        // Length mismatch in both directions.
        assert!(SurfaceContent::from_rgba(vec![0; 4 * 3], 2, 2).is_err());
        assert!(SurfaceContent::from_rgba(vec![0; 4 * 5], 2, 2).is_err());
        // Zero dimensions are a clear_surface, not a commit.
        assert!(SurfaceContent::from_rgba(Vec::new(), 0, 4).is_err());
        assert!(SurfaceContent::from_rgba(Vec::new(), 4, 0).is_err());
        // Huge dimensions whose byte count would wrap 64-bit math
        // (2^31 * 2^31 * 4 = 2^64) must be rejected, not wrap to an
        // expected length of 0 — these are wire-derived once P1.3.4 lands.
        assert!(SurfaceContent::from_rgba(Vec::new(), 0x8000_0000, 0x8000_0000).is_err());
        assert!(SurfaceContent::from_rgba(Vec::new(), u32::MAX, u32::MAX).is_err());
        // The well-formed case constructs.
        assert!(SurfaceContent::from_rgba(vec![0; 4 * 4], 2, 2).is_ok());
    }
}
