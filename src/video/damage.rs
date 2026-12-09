//! Exact 16x16 macroblock damage tracking shared between BGRX -> I420 conversion and
//! libaom's `AOME_SET_ACTIVEMAP`, with zero per-frame heap allocations.

use crate::av1::{ActiveMapRef, ACTIVE_MAP_BLOCK};
use std::time::Instant;

/// Half-open pixel row interval `y0..y1` of the desktop framebuffer (always even-aligned
/// at `y0`, and even at `y1` whenever the framebuffer height is even).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub y0: u32,
    pub y1: u32,
}

/// Copyable summary of whether the capturer currently holds unconsumed damage, and when
/// the earliest dirty rectangle arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Clean,
    Dirty { first: Instant },
}

/// Recycled 16x16 macroblock active map sized to one stream's pixel dimensions.
///
/// Tracks both the exact `rows * cols` byte map handed to `AOME_SET_ACTIVEMAP` and per-row
/// dirtiness so BGRX -> I420 conversion touches only contiguous dirty 16-row bands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveMap {
    width: u32,
    height: u32,
    cols: u32,
    rows: u32,
    cells: Vec<u8>,
    dirty_rows: Vec<u8>,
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
            dirty_rows: vec![0; rows as usize],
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
        let cols = self.cols as usize;
        for r in r0..r1 {
            self.dirty_rows[r] = 1;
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
            self.dirty_rows.fill(0);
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

    /// Zero-allocation iterator over contiguous dirty pixel row bands (`16`-row aligned).
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn dirty_bands(&self) -> DirtyBands<'_> {
        DirtyBands {
            dirty_rows: &self.dirty_rows,
            height: self.height,
            next_row: 0,
        }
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

/// Zero-allocation iterator over contiguous dirty pixel row bands in an [`ActiveMap`].
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub struct DirtyBands<'a> {
    dirty_rows: &'a [u8],
    height: u32,
    next_row: usize,
}

impl Iterator for DirtyBands<'_> {
    type Item = Band;

    fn next(&mut self) -> Option<Band> {
        let len = self.dirty_rows.len();
        while self.next_row < len && self.dirty_rows[self.next_row] == 0 {
            self.next_row += 1;
        }
        if self.next_row == len {
            return None;
        }
        let start = self.next_row;
        while self.next_row < len && self.dirty_rows[self.next_row] != 0 {
            self.next_row += 1;
        }
        let y0 = (start as u32) * ACTIVE_MAP_BLOCK;
        let y1 = ((self.next_row as u32) * ACTIVE_MAP_BLOCK).min(self.height);
        Some(Band { y0, y1 })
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
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            pending: Pending::Clean,
            map: ActiveMap::new(width, height),
        }
    }

    /// Records damage on pixel rectangle `[left, right) x [top, bot)` at `now`.
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn add_rect(&mut self, left: u32, top: u32, right: u32, bot: u32, now: Instant) {
        if self.map.mark_rect(left, top, right, bot) && self.pending == Pending::Clean {
            self.pending = Pending::Dirty { first: now };
        }
    }

    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn pending(&self) -> Pending {
        self.pending
    }

    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn clear(&mut self) {
        self.pending = Pending::Clean;
        self.map.clear();
    }

    /// Consumes accumulated damage into `dst` via an O(1) buffer swap (zero heap allocations).
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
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
