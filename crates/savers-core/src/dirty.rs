// Which parts of a frame changed, as the rectangles a platform copies instead of the whole frame (SAV-D98, SAV-D106).
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A scene marks the runs of pixels it changed, row by row; [`DirtyRows::rects`] turns them into rectangles. What a copy to the
//! screen costs is almost all in the pixels: ReactOS writes its frame buffer uncached, about 90 ns a pixel in a KVM guest, against
//! about 1 µs for the call itself (SAV-D106). So the rectangles hug the changed pixels: runs in a row closer than a copy's cost are
//! joined, a run that sits nearly under a rectangle extends it when that wastes less than a copy's cost, and only when the rectangles
//! would cost as much as the frame is the whole frame reported.

use alloc::vec;
use alloc::vec::Vec;

use crate::scene::Rect;

/// What one more rectangle costs a platform, in pixels copied: joining two changes is worth it when it copies fewer extra pixels than
/// this.
pub const RECT_COST: usize = 12;

pub struct DirtyRows {
	w: usize,
	h: usize,
	/// The marked runs of each row, as `x0..x1`, in the order they were marked.
	rows: Vec<Vec<(u32, u32)>>,
	/// The rectangles open at the row being joined, kept between frames so that the list is reused.
	open: Vec<(Rect, bool)>,
}

impl DirtyRows {
	pub fn new(w: usize, h: usize) -> DirtyRows {
		DirtyRows {
			w,
			h,
			rows: vec![Vec::new(); h],
			open: Vec::new(),
		}
	}

	pub fn clear(&mut self) {
		for row in &mut self.rows {
			row.clear();
		}
	}

	/// Marks the pixels `x0..x1` of row `y`; a run outside the frame is clipped.
	#[inline]
	pub fn mark(&mut self, y: usize, x0: usize, x1: usize) {
		let x1 = x1.min(self.w);
		if y >= self.h || x0 >= x1 {
			return;
		}
		let row = &mut self.rows[y];
		// Runs usually come left to right: one that touches the last is folded into it at once.
		if let Some(last) = row.last_mut()
			&& x0 as u32 <= last.1 + RECT_COST as u32
			&& x1 as u32 >= last.0
		{
			last.0 = last.0.min(x0 as u32);
			last.1 = last.1.max(x1 as u32);
			return;
		}
		row.push((x0 as u32, x1 as u32));
	}

	/// Marks the pixels of row `y`, from column `x0`, where `new` differs from `old` (the same pixels as last shown), as runs split
	/// where more than a rectangle's cost of equal pixels lies between two changes.
	pub fn mark_changes(&mut self, y: usize, x0: usize, new: &[u32], old: &[u32]) {
		let mut run: Option<(usize, usize)> = None;
		for (i, (a, b)) in new.iter().zip(old).enumerate() {
			if a != b {
				run = match run {
					Some((first, last)) if i - last <= RECT_COST => Some((first, i)),
					Some((first, last)) => {
						self.mark(y, x0 + first, x0 + last + 1);
						Some((i, i))
					}
					None => Some((i, i)),
				};
			}
		}
		if let Some((first, last)) = run {
			self.mark(y, x0 + first, x0 + last + 1);
		}
	}

	/// Sorts each row's runs and joins those closer than a rectangle's cost.
	fn settle(&mut self) {
		for row in &mut self.rows {
			if row.len() < 2 {
				continue;
			}
			// An insertion sort: a row holds a few runs, mostly in order already, and it keeps the logon saver's file small.
			for i in 1..row.len() {
				let mut j = i;
				while j > 0 && row[j - 1] > row[j] {
					row.swap(j - 1, j);
					j -= 1;
				}
			}
			let mut n = 0;
			for i in 1..row.len() {
				if row[i].0 <= row[n].1 + RECT_COST as u32 {
					row[n].1 = row[n].1.max(row[i].1);
				} else {
					n += 1;
					row[n] = row[i];
				}
			}
			row.truncate(n + 1);
		}
	}

	/// How many pixels the marked runs cover, once the close ones are joined.
	pub fn area(&mut self) -> usize {
		self.settle();
		self.rows.iter().flatten().map(|&(a, b)| (b - a) as usize).sum()
	}

	/// Writes the changed areas as rectangles into `out` (which is cleared first). Returns false when the whole frame should be copied
	/// instead, because the rectangles would cost as much.
	pub fn rects(&mut self, out: &mut Vec<Rect>) -> bool {
		out.clear();
		self.settle();
		let mut open = core::mem::take(&mut self.open);
		open.clear();
		for (y, row) in self.rows.iter().enumerate() {
			for flag in open.iter_mut() {
				flag.1 = false;
			}
			for &(a, b) in row {
				let (x0, x1) = (a as usize, b as usize);
				// The open rectangle this run extends most cheaply, if any extends it for less than a new rectangle costs.
				let mut best: Option<(usize, usize)> = None;
				for (i, (r, used)) in open.iter().enumerate() {
					if *used || r.y1 != y || x1 + RECT_COST < r.x0 || r.x1 + RECT_COST < x0 {
						continue;
					}
					let (ux0, ux1) = (r.x0.min(x0), r.x1.max(x1));
					let waste = (ux1 - ux0) - (x1 - x0) + ((ux1 - ux0) - r.width()) * r.height();
					if waste <= RECT_COST && best.is_none_or(|(_, w)| waste < w) {
						best = Some((i, waste));
					}
				}
				match best {
					Some((i, _)) => {
						let r = &mut open[i].0;
						r.x0 = r.x0.min(x0);
						r.x1 = r.x1.max(x1);
						r.y1 = y + 1;
						open[i].1 = true;
					}
					None => open.push((
						Rect {
							x0,
							y0: y,
							x1,
							y1: y + 1,
						},
						true,
					)),
				}
			}
			// A rectangle no run of this row extended is finished.
			let mut i = 0;
			while i < open.len() {
				if open[i].1 {
					i += 1;
				} else {
					out.push(open.swap_remove(i).0);
				}
			}
		}
		out.extend(open.iter().map(|&(r, _)| r));
		self.open = open;
		let cost: usize = out.iter().map(|r| r.area() + RECT_COST).sum();
		if cost >= self.w * self.h {
			out.clear();
			return false;
		}
		true
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn covers(rects: &[Rect], x: usize, y: usize) -> bool {
		rects.iter().any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y))
	}

	#[test]
	fn a_marked_run_becomes_its_own_pixels() {
		let mut d = DirtyRows::new(100, 50);
		d.mark(20, 17, 33);
		let mut r = Vec::new();
		assert!(d.rects(&mut r));
		assert_eq!(
			r,
			[Rect {
				x0: 17,
				y0: 20,
				x1: 33,
				y1: 21
			}]
		);
		// Runs outside the frame and empty runs are ignored, and ends past the width are clipped.
		d.clear();
		d.mark(50, 0, 10);
		d.mark(3, 5, 5);
		d.mark(3, 90, 400);
		assert!(d.rects(&mut r));
		assert_eq!(
			r,
			[Rect {
				x0: 90,
				y0: 3,
				x1: 100,
				y1: 4
			}]
		);
	}

	#[test]
	fn runs_that_line_up_join_and_distant_ones_stay_apart() {
		let mut d = DirtyRows::new(256, 256);
		for y in 0..48 {
			d.mark(y, 32, 64);
		}
		d.mark(200, 200, 210);
		let mut r = Vec::new();
		assert!(d.rects(&mut r));
		assert_eq!(r.len(), 2);
		assert!(r.contains(&Rect {
			x0: 32,
			y0: 0,
			x1: 64,
			y1: 48
		}));
		// Two runs a few pixels apart in a row are one rectangle; two far apart are two.
		d.clear();
		d.mark(10, 0, 10);
		d.mark(10, 14, 20);
		d.mark(10, 200, 210);
		assert!(d.rects(&mut r));
		assert_eq!(r.len(), 2);
	}

	#[test]
	fn a_sloping_edge_is_followed_closely() {
		// A diagonal line two pixels wide, as a ring's edge moving by two pixels makes it: the rectangles cost at most three
		// quarters of one rectangle a row.
		let mut d = DirtyRows::new(400, 400);
		for y in 0..300 {
			d.mark(y, y, y + 2);
		}
		let mut r = Vec::new();
		assert!(d.rects(&mut r));
		let cost: usize = r.iter().map(|q| q.area() + RECT_COST).sum();
		assert!(
			cost * 4 <= 300 * (2 + RECT_COST) * 3,
			"{cost} for a 600-pixel edge in {} rectangles",
			r.len()
		);
		for y in 0..300 {
			assert!(covers(&r, y, y) && covers(&r, y + 1, y));
		}
	}

	#[test]
	fn a_big_change_is_the_whole_frame() {
		let mut d = DirtyRows::new(320, 320);
		for y in 0..320 {
			d.mark(y, 0, 320);
		}
		let mut r = Vec::new();
		assert!(!d.rects(&mut r));
		assert!(r.is_empty());
	}

	#[test]
	fn every_marked_pixel_is_inside_a_rectangle() {
		let mut d = DirtyRows::new(200, 150);
		let mut marked = Vec::new();
		let mut seed = 12345u32;
		for _ in 0..300 {
			seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
			let y = (seed >> 8) as usize % 150;
			let x0 = (seed >> 16) as usize % 200;
			let x1 = (x0 + 1 + (seed as usize % 9)).min(200);
			d.mark(y, x0, x1);
			marked.push((y, x0, x1));
		}
		let mut r = Vec::new();
		assert!(d.rects(&mut r));
		for (y, x0, x1) in marked {
			for x in x0..x1 {
				assert!(covers(&r, x, y), "({x}, {y}) is outside every rectangle");
			}
		}
		// No two rectangles overlap, so no pixel is copied twice.
		for (i, a) in r.iter().enumerate() {
			for b in &r[i + 1..] {
				assert!(
					a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0,
					"{a:?} overlaps {b:?}"
				);
			}
		}
	}

	#[test]
	fn only_pixels_that_differ_from_what_was_shown_are_marked() {
		let mut d = DirtyRows::new(200, 10);
		let old = vec![7u32; 200];
		let mut new = old.clone();
		// Two changes 5 pixels apart join; one 100 pixels on is apart; a pixel drawn and drawn back is not a change.
		new[10] = 1;
		new[16] = 1;
		new[116] = 2;
		d.mark_changes(3, 0, &new, &old);
		let mut r = Vec::new();
		assert!(d.rects(&mut r));
		assert_eq!(
			r,
			[
				Rect {
					x0: 10,
					y0: 3,
					x1: 17,
					y1: 4
				},
				Rect {
					x0: 116,
					y0: 3,
					x1: 117,
					y1: 4
				}
			]
		);
	}
}
