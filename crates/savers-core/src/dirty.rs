// Which parts of a frame changed, as a short list of rectangles a platform can copy instead of the whole frame (SAV-D98).
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A scene marks the runs of pixels it changed in a grid of 16 × 16 tiles; [`DirtyGrid::rects`] turns the marked tiles into a few
//! rectangles. Copying a rectangle has a fixed cost, so the list is short: runs of tiles that line up are joined, and when there are
//! still too many the two rectangles that waste the least area between them are joined, until the list fits. A frame that would still
//! need most of its area, or whose changes are too scattered to join, is reported as "the whole frame".

use alloc::vec;
use alloc::vec::Vec;

use crate::scene::Rect;

/// The side of a tile, in pixels.
pub const TILE: usize = 16;

/// How many rectangles the tiles may make before they are given up as scattered (the whole frame is copied instead).
const SCATTERED: usize = 48;

pub struct DirtyGrid {
	w: usize,
	h: usize,
	cols: usize,
	rows: usize,
	flags: Vec<u8>,
}

impl DirtyGrid {
	pub fn new(w: usize, h: usize) -> DirtyGrid {
		let (cols, rows) = (w.div_ceil(TILE).max(1), h.div_ceil(TILE).max(1));
		DirtyGrid {
			w,
			h,
			cols,
			rows,
			flags: vec![0; cols * rows],
		}
	}

	pub fn clear(&mut self) {
		self.flags.fill(0);
	}

	/// Marks the pixels `x0..x1` of row `y`; a run outside the frame is clipped.
	#[inline]
	pub fn mark(&mut self, y: usize, x0: usize, x1: usize) {
		if y >= self.h || x0 >= x1 || x0 >= self.w {
			return;
		}
		let row = (y / TILE) * self.cols;
		let last = (x1.min(self.w) - 1) / TILE;
		for flag in &mut self.flags[row + x0 / TILE..=row + last] {
			*flag = 1;
		}
	}

	/// How much of the frame the marked tiles cover, in pixels.
	pub fn area(&self) -> usize {
		let mut total = 0;
		for ty in 0..self.rows {
			let height = ((ty + 1) * TILE).min(self.h) - ty * TILE;
			for tx in 0..self.cols {
				if self.flags[ty * self.cols + tx] != 0 {
					total += height * (((tx + 1) * TILE).min(self.w) - tx * TILE);
				}
			}
		}
		total
	}

	/// Writes the changed areas as at most `max` rectangles into `out` (which is cleared first). Returns false when the whole frame
	/// should be copied instead: the changes cover more than `whole_percent` of the frame, or are too scattered to join.
	pub fn rects(&self, out: &mut Vec<Rect>, max: usize, whole_percent: usize) -> bool {
		out.clear();
		if self.area() * 100 > self.w * self.h * whole_percent {
			return false;
		}
		for ty in 0..self.rows {
			let (y0, y1) = (ty * TILE, ((ty + 1) * TILE).min(self.h));
			let mut tx = 0;
			while tx < self.cols {
				if self.flags[ty * self.cols + tx] == 0 {
					tx += 1;
					continue;
				}
				let start = tx;
				while tx < self.cols && self.flags[ty * self.cols + tx] != 0 {
					tx += 1;
				}
				let (x0, x1) = (start * TILE, (tx * TILE).min(self.w));
				// A run that sits exactly under one in the row above extends it.
				if let Some(above) = out.iter_mut().find(|r| r.x0 == x0 && r.x1 == x1 && r.y1 == y0) {
					above.y1 = y1;
				} else {
					out.push(Rect { x0, y0, x1, y1 });
				}
			}
			if out.len() > SCATTERED {
				out.clear();
				return false;
			}
		}
		while out.len() > max.max(1) {
			let mut best = (usize::MAX, 0, 0);
			for i in 0..out.len() {
				for j in i + 1..out.len() {
					let u = union(out[i], out[j]);
					let waste = u.area().saturating_sub(out[i].area() + out[j].area());
					if waste < best.0 {
						best = (waste, i, j);
					}
				}
			}
			let (_, i, j) = best;
			out[i] = union(out[i], out[j]);
			out.swap_remove(j);
		}
		let covered: usize = out.iter().map(Rect::area).sum();
		covered * 100 <= self.w * self.h * whole_percent
	}
}

fn union(a: Rect, b: Rect) -> Rect {
	Rect {
		x0: a.x0.min(b.x0),
		y0: a.y0.min(b.y0),
		x1: a.x1.max(b.x1),
		y1: a.y1.max(b.y1),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_marked_run_becomes_the_tiles_it_touches() {
		let mut g = DirtyGrid::new(100, 50);
		g.mark(20, 17, 33);
		let mut r = Vec::new();
		assert!(g.rects(&mut r, 8, 100));
		assert_eq!(
			r,
			[Rect {
				x0: 16,
				y0: 16,
				x1: 48,
				y1: 32
			}]
		);
		// Runs outside the frame, empty runs and ends past the width are ignored or clipped.
		g.clear();
		g.mark(50, 0, 10);
		g.mark(3, 5, 5);
		g.mark(3, 90, 400);
		assert!(g.rects(&mut r, 8, 100));
		assert_eq!(
			r,
			[Rect {
				x0: 80,
				y0: 0,
				x1: 100,
				y1: 16
			}]
		);
	}

	#[test]
	fn tiles_that_line_up_join_and_distant_ones_stay_apart() {
		let mut g = DirtyGrid::new(256, 256);
		for y in 0..48 {
			g.mark(y, 32, 64);
		}
		g.mark(200, 200, 210);
		let mut r = Vec::new();
		assert!(g.rects(&mut r, 8, 100));
		assert_eq!(r.len(), 2);
		assert!(r.contains(&Rect {
			x0: 32,
			y0: 0,
			x1: 64,
			y1: 48
		}));
	}

	#[test]
	fn too_many_rectangles_are_joined_by_least_waste() {
		let mut g = DirtyGrid::new(512, 512);
		for k in 0..10 {
			g.mark(k * 48, 0, 16);
			g.mark(k * 48, 496, 512);
		}
		let mut r = Vec::new();
		assert!(g.rects(&mut r, 4, 100));
		assert!(r.len() <= 4);
		// Every marked pixel is inside some rectangle.
		for k in 0..10 {
			for x in [0, 511] {
				assert!(
					r.iter()
						.any(|q| (q.x0..q.x1).contains(&x) && (q.y0..q.y1).contains(&(k * 48)))
				);
			}
		}
	}

	#[test]
	fn a_big_or_scattered_change_is_the_whole_frame() {
		let mut g = DirtyGrid::new(320, 320);
		for y in 0..320 {
			g.mark(y, 0, 200);
		}
		let mut r = Vec::new();
		assert!(!g.rects(&mut r, 8, 50));
		assert!(r.is_empty());
		g.clear();
		for k in 0..20 {
			for j in 0..20 {
				if (k + j) % 2 == 0 {
					g.mark(k * 16, j * 16, j * 16 + 1);
				}
			}
		}
		assert!(!g.rects(&mut r, 8, 100));
	}
}
