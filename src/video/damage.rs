//! Exact 16x16 macroblock damage tracking shared between BGRX -> I420 conversion and
//! libaom's `AOME_SET_ACTIVEMAP`, with tight `[x0..x1) x [y0..y1)` sub-rect conversion and
//! double-buffered per-slot stale-span synchronization (`SlotSync`).

use crate::av1::{ActiveMapRef, ACTIVE_MAP_BLOCK};
use std::time::Instant;

/// Half-open pixel rectangle `[x0, x1) x [y0, y1)` of the desktop framebuffer.
///
/// `x0` and `y0` are always multiples of `ACTIVE_MAP_BLOCK` (`16`, hence even for 4:2:0
/// chroma alignment), and `x1` / `y1` are clamped to the picture dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

/// Copyable summary of whether the capturer currently holds unconsumed damage, and when
/// the earliest dirty rectangle arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Clean,
    Dirty { first: Instant },
}

/// Compact per-macroblock-row half-open dirty column spans `[c0, c1)` (`(0, 0)` = clean).
///
/// Reused in place across frames with zero heap allocations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSpans {
    width: u32,
    height: u32,
    cols: u16,
    spans: Vec<(u16, u16)>,
    any: bool,
}

impl RowSpans {
    pub fn new(width: u32, height: u32) -> Self {
        let cols = width.div_ceil(ACTIVE_MAP_BLOCK) as u16;
        let rows = height.div_ceil(ACTIVE_MAP_BLOCK) as usize;
        Self {
            width,
            height,
            cols,
            spans: vec![(0, 0); rows],
            any: false,
        }
    }

    pub fn clear(&mut self) {
        if self.any {
            self.spans.fill((0, 0));
            self.any = false;
        }
    }

    /// Expands rows `r0..r1` to include the half-open macroblock column interval `[c0, c1)`.
    pub fn mark_cols(&mut self, r0: usize, r1: usize, c0: u16, c1: u16) {
        if r0 >= r1 || c0 >= c1 {
            return;
        }
        let c1 = c1.min(self.cols);
        if c0 >= c1 {
            return;
        }
        for span in &mut self.spans[r0..r1] {
            if span.0 == span.1 {
                *span = (c0, c1);
            } else {
                span.0 = span.0.min(c0);
                span.1 = span.1.max(c1);
            }
        }
        self.any = true;
    }

    /// Unions `other`'s per-row column spans into `self`.
    pub fn merge_from(&mut self, other: &RowSpans) {
        debug_assert_eq!(self.spans.len(), other.spans.len());
        if !other.any {
            return;
        }
        for (dst, &src) in self.spans.iter_mut().zip(&other.spans) {
            if src.0 == src.1 {
                continue;
            }
            if dst.0 == dst.1 {
                *dst = src;
            } else {
                dst.0 = dst.0.min(src.0);
                dst.1 = dst.1.max(src.1);
            }
        }
        self.any = true;
    }

    /// Zero-allocation iterator over tight dirty pixel bands, merging vertically adjacent
    /// rows whose horizontal intervals overlap or touch while keeping disjoint regions apart.
    pub fn bands(&self) -> DirtyBands<'_> {
        DirtyBands {
            spans: &self.spans,
            width: self.width,
            height: self.height,
            next_row: 0,
        }
    }
}

/// Branded identity of one of the two ping-pong `FrameSlot`s (eliminates out-of-bounds
/// slot indices and `1 - id` arithmetic by construction).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SlotId {
    A,
    B,
}

impl SlotId {
    pub const fn other(self) -> Self {
        match self {
            SlotId::A => SlotId::B,
            SlotId::B => SlotId::A,
        }
    }
}

/// Pair of values indexed exclusively by [`SlotId`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair<T> {
    a: T,
    b: T,
}

impl<T> Pair<T> {
    pub const fn new(a: T, b: T) -> Self {
        Self { a, b }
    }
}

impl<T> std::ops::Index<SlotId> for Pair<T> {
    type Output = T;

    fn index(&self, id: SlotId) -> &T {
        match id {
            SlotId::A => &self.a,
            SlotId::B => &self.b,
        }
    }
}

impl<T> std::ops::IndexMut<SlotId> for Pair<T> {
    fn index_mut(&mut self, id: SlotId) -> &mut T {
        match id {
            SlotId::A => &mut self.a,
            SlotId::B => &mut self.b,
        }
    }
}

/// Tracks which macroblock spans each of the two ping-pong `FrameSlot`s missed while the
/// other slot captured, keeping every slot's `I420` buffer pixel-identical to the desktop
/// while its `ActiveMap` carries strictly the single-frame delta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotSync {
    stale: Pair<RowSpans>,
}

impl SlotSync {
    /// Both slots start fully synchronized with the initial keyframe's `I420` image, so the
    /// second frame never pays a cold-slot full-framebuffer grab and conversion.
    pub fn clean(width: u32, height: u32) -> Self {
        Self {
            stale: Pair::new(RowSpans::new(width, height), RowSpans::new(width, height)),
        }
    }

    /// Unions `delta` into slot `id`'s conversion spans and marks `delta` stale for `id.other()`.
    pub fn prepare_delta(&mut self, id: SlotId, delta: &RowSpans) -> &RowSpans {
        self.stale[id].merge_from(delta);
        self.stale[id.other()].merge_from(delta);
        &self.stale[id]
    }

    /// Returns any stale spans slot `id` must flush before a clean resync keyframe.
    pub fn prepare_clean(&self, id: SlotId) -> &RowSpans {
        &self.stale[id]
    }

    /// Marks slot `id`'s `I420` buffer fully synchronized with the desktop framebuffer.
    pub fn converted(&mut self, id: SlotId) {
        self.stale[id].clear();
    }
}

/// Recycled 16x16 macroblock active map sized to one stream's pixel dimensions.
///
/// Tracks both the exact `rows * cols` byte map handed to `AOME_SET_ACTIVEMAP` and per-row
/// horizontal spans so BGRX -> I420 conversion touches only tight dirty rectangles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveMap {
    width: u32,
    height: u32,
    cols: u32,
    rows: u32,
    cells: Vec<u8>,
    row_spans: RowSpans,
    active_cells: usize,
}

impl ActiveMap {
    pub fn new(width: u32, height: u32) -> Self {
        let cols = width.div_ceil(ACTIVE_MAP_BLOCK);
        let rows = height.div_ceil(ACTIVE_MAP_BLOCK);
        Self {
            width,
            height,
            cols,
            rows,
            cells: vec![0; (cols as usize) * (rows as usize)],
            row_spans: RowSpans::new(width, height),
            active_cells: 0,
        }
    }

    /// Marks every 16x16 macroblock intersecting the half-open pixel rect
    /// `[left, right) x [top, bot)`, clamped to the picture bounds.
    /// Returns `true` iff at least one pixel lay inside the picture.
    pub fn mark_rect(&mut self, left: u32, top: u32, right: u32, bot: u32) -> bool {
        let left = left.min(self.width);
        let right = right.min(self.width);
        let top = top.min(self.height);
        let bot = bot.min(self.height);
        if left >= right || top >= bot {
            return false;
        }
        if self.active_cells == self.cells.len() {
            return true;
        }
        let c0 = (left / ACTIVE_MAP_BLOCK) as usize;
        let c1 = (right.div_ceil(ACTIVE_MAP_BLOCK) as usize).min(self.cols as usize);
        let r0 = (top / ACTIVE_MAP_BLOCK) as usize;
        let r1 = (bot.div_ceil(ACTIVE_MAP_BLOCK) as usize).min(self.rows as usize);
        self.row_spans.mark_cols(r0, r1, c0 as u16, c1 as u16);
        let cols = self.cols as usize;
        for r in r0..r1 {
            let row = &mut self.cells[r * cols + c0..r * cols + c1];
            for cell in row {
                if *cell == 0 {
                    *cell = 1;
                    self.active_cells += 1;
                }
            }
        }
        true
    }

    pub fn clear(&mut self) {
        if self.active_cells > 0 {
            self.cells.fill(0);
            self.row_spans.clear();
            self.active_cells = 0;
        }
    }

    pub fn is_full(&self) -> bool {
        self.active_cells == self.cells.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.active_cells == 0
    }

    /// Borrows this map's per-row horizontal dirty spans.
    pub fn row_spans(&self) -> &RowSpans {
        &self.row_spans
    }

    /// Zero-allocation iterator over tight dirty pixel bands (`16`-px aligned).
    #[cfg(test)]
    pub fn dirty_bands(&self) -> DirtyBands<'_> {
        self.row_spans.bands()
    }

    /// Borrows this active map as an [`ActiveMapRef`] for libaom.
    pub fn as_ref(&self) -> ActiveMapRef<'_> {
        ActiveMapRef {
            rows: self.rows,
            cols: self.cols,
            cells: &self.cells,
        }
    }
}

/// Zero-allocation iterator over tight dirty pixel bands in [`RowSpans`].
pub struct DirtyBands<'a> {
    spans: &'a [(u16, u16)],
    width: u32,
    height: u32,
    next_row: usize,
}

impl DirtyBands<'_> {
    #[inline]
    fn row_pixels(&self, row: usize, c0: u16, c1: u16) -> u64 {
        let y0 = (row as u32) * ACTIVE_MAP_BLOCK;
        let y1 = (((row + 1) as u32) * ACTIVE_MAP_BLOCK).min(self.height);
        let x0 = u32::from(c0) * ACTIVE_MAP_BLOCK;
        let x1 = (u32::from(c1) * ACTIVE_MAP_BLOCK).min(self.width);
        u64::from(y1.saturating_sub(y0)) * u64::from(x1.saturating_sub(x0))
    }

    #[inline]
    fn box_pixels(&self, start_row: usize, end_row: usize, c0: u16, c1: u16) -> u64 {
        let y0 = (start_row as u32) * ACTIVE_MAP_BLOCK;
        let y1 = ((end_row as u32) * ACTIVE_MAP_BLOCK).min(self.height);
        let x0 = u32::from(c0) * ACTIVE_MAP_BLOCK;
        let x1 = (u32::from(c1) * ACTIVE_MAP_BLOCK).min(self.width);
        u64::from(y1.saturating_sub(y0)) * u64::from(x1.saturating_sub(x0))
    }
}

impl Iterator for DirtyBands<'_> {
    type Item = Band;

    fn next(&mut self) -> Option<Band> {
        let len = self.spans.len();
        while self.next_row < len && self.spans[self.next_row].0 == self.spans[self.next_row].1 {
            self.next_row += 1;
        }
        if self.next_row == len {
            return None;
        }
        let start = self.next_row;
        let (mut c0, mut c1) = self.spans[start];
        let mut span_pixels = self.row_pixels(start, c0, c1);
        self.next_row += 1;
        while self.next_row < len {
            let (nc0, nc1) = self.spans[self.next_row];
            if nc0 == nc1 || nc0 > c1 || nc1 < c0 {
                break;
            }
            let merged_c0 = c0.min(nc0);
            let merged_c1 = c1.max(nc1);
            let next_span_pixels = span_pixels + self.row_pixels(self.next_row, nc0, nc1);
            let merged_pixels = self.box_pixels(start, self.next_row + 1, merged_c0, merged_c1);
            // Prevent L-shaped full-screen band degeneration by refusing merges that inflate
            // converted pixels beyond 2x the sum of individual row spans.
            if merged_pixels > next_span_pixels.saturating_mul(2) {
                break;
            }
            c0 = merged_c0;
            c1 = merged_c1;
            span_pixels = next_span_pixels;
            self.next_row += 1;
        }
        Some(Band {
            x0: u32::from(c0) * ACTIVE_MAP_BLOCK,
            y0: (start as u32) * ACTIVE_MAP_BLOCK,
            x1: (u32::from(c1) * ACTIVE_MAP_BLOCK).min(self.width),
            y1: ((self.next_row as u32) * ACTIVE_MAP_BLOCK).min(self.height),
        })
    }
}

/// Capturer-side damage accumulator maintaining the invariant:
/// `pending` is `Pending::Dirty { .. }` iff `map` has at least one active macroblock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damage {
    pending: Pending,
    map: ActiveMap,
}

impl Damage {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            pending: Pending::Clean,
            map: ActiveMap::new(width, height),
        }
    }

    /// Records damage on pixel rectangle `[left, right) x [top, bot)` at `now`.
    pub fn add_rect(&mut self, left: u32, top: u32, right: u32, bot: u32, now: Instant) {
        if self.map.mark_rect(left, top, right, bot) && self.pending == Pending::Clean {
            self.pending = Pending::Dirty { first: now };
        }
    }

    pub fn pending(&self) -> Pending {
        self.pending
    }

    pub fn clear(&mut self) {
        self.pending = Pending::Clean;
        self.map.clear();
    }

    /// Consumes accumulated damage into `dst` via an O(1) buffer swap (zero heap allocations).
    pub fn take_into(&mut self, dst: &mut ActiveMap) -> Pending {
        debug_assert_eq!(
            (self.map.width, self.map.height),
            (dst.width, dst.height),
            "damage and slot active map must match stream dimensions"
        );
        let pending = std::mem::replace(&mut self.pending, Pending::Clean);
        match pending {
            Pending::Clean => dst.clear(),
            Pending::Dirty { .. } => {
                std::mem::swap(&mut self.map, dst);
                self.map.clear();
            }
        }
        pending
    }
}
