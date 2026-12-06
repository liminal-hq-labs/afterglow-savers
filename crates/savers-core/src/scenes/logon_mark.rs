// The logon saver's drawing parts: a painter that reports what it changed, the Start orb's sun mark, and the name line's mask.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The painter writes a pixel only when it differs from what the frame already holds, and marks the tile it touched in a
//! [`DirtyRows`], so a scene that redraws everything each frame still tells the platform exactly which rectangles to copy (SAV-D98).
//! The mark is the Start orb's: two stepped rings, a gold half sun, a cream horizon line and the sun's reflection. Its rings and line
//! are made once into a sprite; the sun, its pale cap and the reflection are row spans.

use alloc::vec;
use alloc::vec::Vec;

use super::logon::BOOT;
use super::logon_wordmark as word;
use crate::colour::{add, mix, scale};
use crate::dirty::{DirtyRows, RECT_COST};
use crate::frame::Frame;
use crate::math::{floor, sin, sqrt};

/// Draws into a frame, remembering which tiles changed and how many pixels were visited.
pub struct Painter<'a> {
	pub out: &'a mut Frame,
	pub grid: &'a mut DirtyRows,
	/// Pixels visited, counting a pixel once for each time it was drawn.
	pub writes: usize,
	/// Cream pixels that sit on whatever a fill draws under them, as (row, column, strength out of 256), sorted. A fill writes the
	/// final colour of these in one go, so a star that has not changed is not written twice and is not reported as changed.
	pub over: Vec<(usize, i32, u32)>,
	/// In high contrast, the one colour everything but the sky is drawn in (the sky is black).
	pub mono: Option<u32>,
	/// While `Some`, the first and one past the last row written, so a scene can learn where a shape reached.
	pub rows: Option<(usize, usize)>,
}

impl Painter<'_> {
	/// The colour to draw `c` in.
	#[inline]
	fn tone(&self, c: u32) -> u32 {
		match self.mono {
			Some(_) if c == BOOT[0] => 0,
			Some(m) => m,
			None => c,
		}
	}

	/// Fills `x0..x1` of row `y` (clipped to the frame) with one colour, and the cream pixels in `over` on top of it.
	pub fn fill(&mut self, y: usize, x0: i32, x1: i32, c: u32) {
		let c = self.tone(c);
		if self.over.is_empty() {
			return self.fill_plain(y, x0, x1, c);
		}
		let w = self.out.w as i32;
		let (x0, x1) = (x0.clamp(0, w), x1.clamp(0, w));
		let first = self.over.partition_point(|&(oy, ox, _)| (oy, ox) < (y, x0));
		let mut at = x0;
		let mut i = first;
		while i < self.over.len() && self.over[i].0 == y && self.over[i].1 < x1 {
			let (_, x, _) = self.over[i];
			self.fill_plain(y, at, x, c);
			// Stars on the same pixel stack up.
			let mut colour = c;
			while i < self.over.len() && self.over[i].0 == y && self.over[i].1 == x {
				colour = mix(colour, BOOT[15], self.over[i].2);
				i += 1;
			}
			self.set(x, y as i32, colour);
			at = x + 1;
		}
		self.fill_plain(y, at, x1, c);
	}

	fn fill_plain(&mut self, y: usize, x0: i32, x1: i32, c: u32) {
		let w = self.out.w as i32;
		let (x0, x1) = (x0.clamp(0, w) as usize, x1.clamp(0, w) as usize);
		if y >= self.out.h || x1 <= x0 {
			return;
		}
		self.writes += x1 - x0;
		self.reach(y);
		let row = &mut self.out.px[y * self.out.w + x0..y * self.out.w + x1];
		// The changed pixels as runs, split where more than a rectangle's cost of unchanged pixels lies between them: a long fill
		// whose two ends moved is two small changes, not one long one.
		let mut changed: Option<(usize, usize)> = None;
		for (i, p) in row.iter_mut().enumerate() {
			if *p != c {
				*p = c;
				changed = match changed {
					Some((first, last)) if i - last <= RECT_COST => Some((first, i)),
					Some((first, last)) => {
						self.grid.mark(y, x0 + first, x0 + last + 1);
						Some((i, i))
					}
					None => Some((i, i)),
				};
			}
		}
		if let Some((first, last)) = changed {
			self.grid.mark(y, x0 + first, x0 + last + 1);
		}
	}

	#[inline]
	fn reach(&mut self, y: usize) {
		if let Some((first, end)) = &mut self.rows {
			*first = (*first).min(y);
			*end = (*end).max(y + 1);
		}
	}

	/// Sets one pixel, when it is inside the frame.
	#[inline]
	pub fn set(&mut self, x: i32, y: i32, c: u32) {
		if x < 0 || y < 0 || x as usize >= self.out.w || y as usize >= self.out.h {
			return;
		}
		let i = y as usize * self.out.w + x as usize;
		self.writes += 1;
		self.reach(y as usize);
		if self.out.px[i] != c {
			self.out.px[i] = c;
			self.grid.mark(y as usize, x as usize, x as usize + 1);
		}
	}

	/// Mixes a colour over one pixel by `a` (0 to 256).
	#[inline]
	pub fn blend(&mut self, x: i32, y: i32, c: u32, a: u32) {
		if a == 0 || x < 0 || y < 0 || x as usize >= self.out.w || y as usize >= self.out.h {
			return;
		}
		let under = self.out.px[y as usize * self.out.w + x as usize];
		self.set(x, y, mix(under, self.tone(c), a));
	}

	/// Mixes a colour over `x0..x1` of row `y` by `a` (0 to 256).
	pub fn blend_run(&mut self, y: i32, x0: i32, x1: i32, c: u32, a: u32) {
		for x in x0..x1 {
			self.blend(x, y, c, a);
		}
	}
}

#[inline]
pub fn round(x: f32) -> i32 {
	floor(x + 0.5) as i32
}

/// Coverage of a pixel whose centre is `d` pixels outside an edge: 1 inside, 0 outside, linear across one pixel.
#[inline]
fn cov(d: f32) -> f32 {
	(0.5 - d).clamp(0.0, 1.0)
}

/// Where the mark is and how it looks at one moment.
#[derive(Clone, Copy, Debug)]
pub struct Pose {
	/// The centre of the horizon line, in whole pixels.
	pub cx: i32,
	pub cy: i32,
	/// How far the sun is up, 0 (set) to 1 (half above the line).
	pub rise: f32,
	/// The water's phase in radians; the reflection holds still when `shimmer` is off.
	pub shimmer: f32,
	pub reflect: bool,
}

/// The mark's rings and horizon line, made once at the mark's size: premultiplied colour and coverage (0 to 256), the horizon
/// centre at (`ox`, `oy`) in the sprite.
pub struct Mark {
	s: f32,
	th: f32,
	w: usize,
	h: usize,
	ox: i32,
	oy: i32,
	col: Vec<u32>,
	alpha: Vec<u16>,
	/// The first column after the last empty one on each side of a row: the cells from `runs[row].0` to `runs[row].1` may be drawn.
	runs: Vec<(u16, u16)>,
}

impl Mark {
	/// The mark with an outer ring of radius `s` pixels (at least 3), in the boot colours, or all in one colour in high contrast.
	pub fn new(s: f32, mono: Option<u32>) -> Mark {
		let s = s.max(3.0);
		let th = (s * 0.05).max(1.0);
		let w = (2.5 * s) as usize + 3;
		let h = (1.1 * s + th) as usize + 3;
		let ox = (w / 2) as i32;
		let oy = (1.05 * s) as i32 + 1;
		let mut col = vec![0u32; w * h];
		let mut alpha = vec![0u16; w * h];
		let mut runs = vec![(u16::MAX, 0u16); h];
		for (py, run) in runs.iter_mut().enumerate() {
			let y = py as f32 + 0.5 - oy as f32;
			for qx in 0..w {
				let x = qx as f32 + 0.5 - ox as f32;
				// Layers from the bottom up, each a colour and a coverage; `acc` is the premultiplied result.
				let mut acc = [0.0f32; 3];
				let mut a_all = 0.0f32;
				let mut layer = |c: u32, a: f32| {
					if a <= 0.0 {
						return;
					}
					let c = mono.unwrap_or(c);
					let rgb = [(c >> 16 & 0xFF) as f32, (c >> 8 & 0xFF) as f32, (c & 0xFF) as f32];
					for k in 0..3 {
						acc[k] = acc[k] * (1.0 - a) + rgb[k] * a;
					}
					a_all = a_all * (1.0 - a) + a;
				};
				if y < 0.5 {
					let above = cov(y + th * 0.5);
					let dist = sqrt(x * x + y * y);
					layer(BOOT[6], cov((dist - s).max(0.80 * s - dist)) * above);
					layer(BOOT[9], cov((dist - 0.70 * s).max(0.56 * s - dist)) * above);
				}
				let ax = x.abs() / (1.2 * s);
				if ax < 1.0 {
					let a2 = ax * ax;
					layer(BOOT[15], cov(y.abs() - th * 0.5) * (1.0 - a2 * a2) * 0.9);
				}
				let a = (a_all * 256.0 + 0.5) as u32;
				if a > 0 {
					let i = py * w + qx;
					// `acc` is the colour already weighted by coverage, in the 0 to 255 range per channel.
					col[i] = ((acc[0] as u32).min(255) << 16) | ((acc[1] as u32).min(255) << 8) | (acc[2] as u32).min(255);
					alpha[i] = a.min(256) as u16;
					run.0 = run.0.min(qx as u16);
					run.1 = run.1.max(qx as u16 + 1);
				}
			}
		}
		Mark {
			s,
			th,
			w,
			h,
			ox,
			oy,
			col,
			alpha,
			runs,
		}
	}

	/// The outer ring's radius.
	pub fn size(&self) -> f32 {
		self.s
	}

	/// Draws the mark over what the painter's frame holds.
	pub fn draw(&self, p: &mut Painter, pose: &Pose) {
		for sy in 0..self.h {
			let y = pose.cy - self.oy + sy as i32;
			if y < 0 || y >= p.out.h as i32 {
				continue;
			}
			let (r0, r1) = self.runs[sy];
			for sx in r0 as usize..(r1 as usize).max(r0 as usize) {
				let a = self.alpha[sy * self.w + sx] as u32;
				if a == 0 {
					continue;
				}
				let x = pose.cx - self.ox + sx as i32;
				if x < 0 || x >= p.out.w as i32 {
					continue;
				}
				let under = p.out.px[y as usize * p.out.w + x as usize];
				// Premultiplied over: the sprite's colour, plus what is under it scaled by what the sprite lets through.
				p.set(x, y, add(self.col[sy * self.w + sx], scale(under, 256 - a)));
			}
		}
		self.draw_sun(p, pose);
		if pose.reflect {
			self.draw_water(p, pose);
		}
	}

	/// The sun and its pale cap, as row spans above the horizon line.
	fn draw_sun(&self, p: &mut Painter, pose: &Pose) {
		let s = self.s;
		let r = 0.44 * s;
		let sun_cy = pose.cy as f32 + (1.0 - pose.rise) * r;
		let line_top = pose.cy as f32 - self.th * 0.5;
		let cap_cy = sun_cy - 0.30 * r;
		let cap_r = 0.55 * r;
		let first = floor(sun_cy - r) as i32;
		let last = floor(line_top) as i32;
		for y in first.max(0)..last.min(p.out.h as i32) {
			let yc = y as f32 + 0.5;
			let q = r * r - (yc - sun_cy) * (yc - sun_cy);
			if q <= 0.0 {
				continue;
			}
			let hw = sqrt(q);
			let (l, rr) = (pose.cx as f32 - hw, pose.cx as f32 + hw);
			let (li, ri) = (floor(l) as i32, floor(rr) as i32);
			p.fill(y as usize, li + 1, ri, BOOT[13]);
			// The two end pixels of the row take their share of the sun.
			p.blend(li, y, BOOT[13], ((1.0 - (l - li as f32)) * 256.0) as u32);
			p.blend(ri, y, BOOT[13], ((rr - ri as f32) * 256.0) as u32);
			let qc = cap_r * cap_r - (yc - cap_cy) * (yc - cap_cy);
			if qc > 0.0 {
				let hc = sqrt(qc).min(hw);
				p.blend_run(y, round(pose.cx as f32 - hc), round(pose.cx as f32 + hc), BOOT[14], 154);
			}
		}
	}

	/// The sun's reflection: three gold dashes below the line, narrowing, with the water's shimmer.
	fn draw_water(&self, p: &mut Painter, pose: &Pose) {
		let (s, th) = (self.s, self.th);
		for k in 0..3 {
			let kf = k as f32;
			let ry = pose.cy as f32 + th + (kf + 1.0) * 0.10 * s;
			let hw = s * (0.34 - 0.09 * kf) * pose.rise * (1.0 + 0.18 * sin(pose.shimmer + kf * 1.7));
			let off = 0.05 * s * sin(pose.shimmer * 0.7 + kf * 2.3);
			let a = ((0.55 - 0.15 * kf) * 256.0) as u32;
			let ya = round(ry - th * 0.5);
			let yb = round(ry + th * 0.5).max(ya + 1);
			for y in ya..yb {
				p.blend_run(
					y,
					round(pose.cx as f32 + off - hw),
					round(pose.cx as f32 + off + hw),
					BOOT[12],
					a,
				);
			}
		}
	}
}

/// An 8-bit coverage mask.
pub struct Mask {
	pub w: usize,
	pub h: usize,
	pub a: Vec<u8>,
}

impl Mask {
	/// "Afterglow" over "FOR REACTOS", `width` pixels wide at most and `height` pixels tall at most, filled even-odd with 4
	/// sub-scanlines and exact coverage along each (SAV-D88).
	pub fn wordmark(width: f32, height: f32) -> Mask {
		let unit = word::UNIT as f32;
		let bw = (word::BOUNDS[2] - word::BOUNDS[0]) as f32 / unit;
		let bh = (word::BOUNDS[3] - word::BOUNDS[1]) as f32 / unit;
		let s = (width / bw).min(height / bh).max(0.05);
		let mw = (bw * s) as usize + 3;
		let mh = (bh * s) as usize + 3;
		let (ox, oy) = (word::BOUNDS[0] as f32 / unit, word::BOUNDS[1] as f32 / unit);
		// Every edge, in mask pixels, as (x0, y0, x1, y1) with y0 above y1; the mask has a one-pixel margin.
		let mut edges: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(word::POINTS.len());
		let mut start = 0usize;
		for &end in word::ENDS.iter() {
			let end = end as usize;
			for i in start..end {
				let a = word::POINTS[i];
				let b = word::POINTS[if i + 1 == end { start } else { i + 1 }];
				let q = |q: (i16, i16)| ((q.0 as f32 / unit - ox) * s + 1.0, (q.1 as f32 / unit - oy) * s + 1.0);
				let (a, b) = (q(a), q(b));
				if a.1 != b.1 {
					edges.push((a.0, a.1, b.0, b.1));
				}
			}
			start = end;
		}
		const SUB: usize = 4;
		let mut a = vec![0u8; mw * mh];
		let mut acc = vec![0u16; mw];
		let mut xs: Vec<f32> = Vec::new();
		for row in 0..mh {
			acc.fill(0);
			for sub in 0..SUB {
				let y = row as f32 + (sub as f32 + 0.5) / SUB as f32;
				xs.clear();
				for &(x0, y0, x1, y1) in &edges {
					let (top, bottom) = if y0 < y1 { (y0, y1) } else { (y1, y0) };
					if y >= top && y < bottom {
						xs.push(x0 + (y - y0) * (x1 - x0) / (y1 - y0));
					}
				}
				xs.sort_unstable_by(|p, q| p.partial_cmp(q).unwrap_or(core::cmp::Ordering::Equal));
				for pair in xs.as_chunks::<2>().0 {
					let (l, r) = (pair[0].max(0.0), pair[1].min(mw as f32));
					if r <= l {
						continue;
					}
					let first = l as usize;
					let last = (r as usize).min(mw - 1);
					for (x, cell) in acc.iter_mut().enumerate().take(last + 1).skip(first) {
						let cover = (r.min(x as f32 + 1.0) - l.max(x as f32)).max(0.0);
						*cell += (cover * (256 / SUB) as f32) as u16;
					}
				}
			}
			for x in 0..mw {
				a[row * mw + x] = acc[x].min(255) as u8;
			}
		}
		Mask { w: mw, h: mh, a }
	}

	/// Blends cream through the mask over the frame with its top-left corner at (`x`, `y`), at `strength` (0 to 256).
	pub fn draw(&self, p: &mut Painter, x: i32, y: i32, strength: u32) {
		for my in 0..self.h {
			for mx in 0..self.w {
				let c = self.a[my * self.w + mx] as u32;
				if c != 0 {
					p.blend(x + mx as i32, y + my as i32, BOOT[15], (c * strength) >> 8);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::colour::luma;

	fn paint(w: usize, h: usize, f: impl FnOnce(&mut Painter)) -> (Frame, DirtyRows, usize) {
		let mut out = Frame::new(w, h);
		let mut grid = DirtyRows::new(w, h);
		let mut p = Painter {
			out: &mut out,
			grid: &mut grid,
			writes: 0,
			over: Vec::new(),
			mono: None,
			rows: None,
		};
		f(&mut p);
		let writes = p.writes;
		(out, grid, writes)
	}

	#[test]
	fn the_painter_marks_only_what_changes() {
		let mut out = Frame::new(64, 64);
		let mut grid = DirtyRows::new(64, 64);
		let mut p = Painter {
			out: &mut out,
			grid: &mut grid,
			writes: 0,
			over: Vec::new(),
			mono: None,
			rows: None,
		};
		p.fill(5, 0, 64, 0);
		assert_eq!(p.grid.area(), 0, "the frame was already black");
		p.fill(5, 20, 30, 7);
		p.fill(40, -10, 3, 7);
		p.set(63, 63, 9);
		p.set(99, 99, 9);
		p.blend(10, 50, 0xFFFFFF, 0);
		assert_eq!(p.writes, 64 + 10 + 3 + 1);
		let mut rects = Vec::new();
		assert!(grid.rects(&mut rects));
		assert_eq!(rects.len(), 3);
		assert_eq!(out.get(25, 5), 7);
		assert_eq!(out.get(2, 40), 7);
	}

	#[test]
	fn the_mark_is_gold_cream_and_violet_over_a_dark_sky() {
		let s = 60.0;
		let mark = Mark::new(s, None);
		let (frame, _, _) = paint(200, 150, |p| {
			p.fill(0, 0, 0, 0);
			for y in 0..150 {
				p.fill(y, 0, 200, BOOT[0]);
			}
			mark.draw(
				p,
				&Pose {
					cx: 100,
					cy: 90,
					rise: 1.0,
					shimmer: 0.0,
					reflect: true,
				},
			);
		});
		let has = |c: u32| frame.px.contains(&c);
		assert!(has(BOOT[13]), "the sun is the boot screen's gold");
		assert!(
			frame.px.iter().any(|&c| luma(c) > luma(BOOT[14])),
			"the horizon line is cream"
		);
		// Above the line and inside the ring's band there is a violet ring pixel; far outside it is still sky.
		assert_ne!(frame.get(100, 90 - 55), BOOT[0]);
		assert_eq!(frame.get(5, 5), BOOT[0]);
		// The sun sits in the middle of the rings, above the line.
		assert_eq!(frame.get(118, 85), BOOT[13]);
		// With the sun set, no gold is left.
		let (set, _, _) = paint(200, 150, |p| {
			for y in 0..150 {
				p.fill(y, 0, 200, BOOT[0]);
			}
			mark.draw(
				p,
				&Pose {
					cx: 100,
					cy: 90,
					rise: 0.0,
					shimmer: 0.0,
					reflect: true,
				},
			);
		});
		assert!(!set.px.contains(&BOOT[13]));
	}

	#[test]
	fn the_mark_never_draws_outside_the_frame_or_panics() {
		for (w, h, cx, cy, s) in [
			(1, 1, 0, 0, 3.0),
			(16, 9, 8, 4, 4.0),
			(100, 60, -50, 900, 40.0),
			(100, 60, 99, 59, 40.0),
		] {
			let mark = Mark::new(s, None);
			paint(w, h, |p| {
				mark.draw(
					p,
					&Pose {
						cx,
						cy,
						rise: 0.7,
						shimmer: 1.0,
						reflect: true,
					},
				);
			});
		}
	}

	#[test]
	fn the_wordmark_mask_covers_some_of_its_box_and_never_more_than_asked() {
		let m = Mask::wordmark(200.0, 80.0);
		assert!(m.w <= 203 && m.h <= 83);
		let lit = m.a.iter().filter(|&&a| a > 0).count();
		assert!(lit > m.w * m.h / 10 && lit < m.w * m.h * 6 / 10, "{lit} of {}", m.w * m.h);
		let tall = Mask::wordmark(2000.0, 20.0);
		assert!(tall.h <= 23);
	}
}
