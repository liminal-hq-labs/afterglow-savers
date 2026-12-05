// Design study: five candidate scenes (A to E) for a second logon saver, drawn the cheap way. Not shipped.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Every concept is a pure function of the time, drawn with the boot screen's 16 colours. Shapes are filled as row spans or as
//! small anti-aliased boxes, so most of a frame is flat runs and only a few small areas change from one frame to the next: that
//! is what makes a dirty-rectangle blit pay. `Stage::Preview` is the same scene with the mark larger and the motion faster, so
//! the little monitor shows something moving.

use alloc::vec;
use alloc::vec::Vec;

use super::logon::{BOOT, Logon};
use crate::colour::mix;
use crate::frame::Frame;
use crate::math::{PI, TAU, floor, sin, sqrt};
use crate::rng::{hash2, hash32};
use crate::scene::{Ctx, Scene};
use crate::settings::Settings;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Concept {
	/// The sun mark wandering a dark sky with its own stepped glow.
	A,
	/// Today's arcs with the sun back and the water moving.
	B,
	/// Stepped halos rippling out from a sun on the horizon.
	C,
	/// Warm lanterns rising from behind the hills.
	D,
	/// Stars over the hills while a striped sun slides along the horizon.
	E,
}

impl Concept {
	pub fn from_letter(s: &str) -> Option<Concept> {
		match s {
			"A" | "a" => Some(Concept::A),
			"B" | "b" => Some(Concept::B),
			"C" | "c" => Some(Concept::C),
			"D" | "d" => Some(Concept::D),
			"E" | "e" => Some(Concept::E),
			_ => None,
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
	Full,
	Preview,
}

pub struct Logon2 {
	concept: Concept,
	stage: Stage,
	w: usize,
	h: usize,
	seed: u32,
	phase: [f32; 8],
	arcs: Option<Logon>,
	/// Hill heights per column (far, near), in rows, for D and E.
	hills: Vec<(u16, u16)>,
	writes: usize,
	/// Draw A the cheap way: a cached sprite for the rings and line, row spans for the sun and the water.
	fast: bool,
	sprite: Option<Sprite>,
}

/// The mark's rings and horizon line, made once: premultiplied colour and coverage (0 to 256), with the horizon centre at (ox, oy).
struct Sprite {
	w: usize,
	h: usize,
	ox: i32,
	oy: i32,
	px: Vec<(u32, u32)>,
	/// The first and last column with any coverage, per row.
	runs: Vec<(u16, u16)>,
}

impl Sprite {
	fn new(s: f32) -> Sprite {
		let th = (s * 0.05).max(1.0);
		let w = (2.5 * s) as usize + 3;
		let h = (1.1 * s + th) as usize + 3;
		let ox = (w / 2) as i32;
		let oy = (1.05 * s) as i32 + 1;
		let mut px = vec![(0u32, 0u32); w * h];
		let mut runs = vec![(u16::MAX, 0u16); h];
		for py in 0..h {
			let y = py as f32 + 0.5 - oy as f32;
			for qx in 0..w {
				let x = qx as f32 + 0.5 - ox as f32;
				// Composite once over black and once over white; the difference is the coverage.
				let mut black = 0u32;
				let mut white = 0xFFFFFFu32;
				for c in [&mut black, &mut white] {
					if y < 0.5 {
						let above = cov(y + th * 0.5);
						let dist = sqrt(x * x + y * y);
						blend(c, BOOT[6], cov((dist - s).max(0.80 * s - dist)) * above);
						blend(c, BOOT[9], cov((dist - 0.70 * s).max(0.56 * s - dist)) * above);
					}
					let ax = x.abs() / (1.2 * s);
					if ax < 1.0 {
						let a4 = ax * ax * ax * ax;
						blend(c, BOOT[15], cov(y.abs() - th * 0.5) * (1.0 - a4) * 0.9);
					}
				}
				let a = 256 - ((white & 0xFF) - (black & 0xFF)).min(255) - 1;
				let a = if white == 0xFFFFFF && black == 0 { 0 } else { a + 1 };
				if a > 0 {
					px[py * w + qx] = (black, a.min(256));
					let r = &mut runs[py];
					r.0 = r.0.min(qx as u16);
					r.1 = r.1.max(qx as u16 + 1);
				}
			}
		}
		Sprite { w, h, ox, oy, px, runs }
	}
}

fn turn(t: f64, period: f64, start: f32) -> f32 {
	let q = t / period;
	let f = (q - floor_f64(q)) as f32 + start;
	(f - floor(f)) * TAU
}

fn floor_f64(x: f64) -> f64 {
	let i = x as i64 as f64;
	if i > x { i - 1.0 } else { i }
}

/// The triangle wave 0 → 1 → 0 over one turn of `x`.
fn tri(x: f32) -> f32 {
	let f = x - floor(x);
	1.0 - (2.0 * f - 1.0).abs()
}

#[inline]
fn cov(d: f32) -> f32 {
	(0.5 - d).clamp(0.0, 1.0)
}

#[inline]
fn blend(px: &mut u32, c: u32, a: f32) {
	if a > 0.004 {
		*px = mix(*px, c, (a.min(1.0) * 256.0) as u32);
	}
}

#[inline]
fn round(x: f32) -> i32 {
	floor(x + 0.5) as i32
}

/// Where the sun mark is and how it looks at one moment.
#[derive(Clone, Copy)]
pub struct MarkPose {
	/// The centre of the horizon line.
	pub cx: f32,
	pub cy: f32,
	/// The outer ring's radius.
	pub s: f32,
	/// How far the sun is up, 0 (set) to 1 (half above the line).
	pub rise: f32,
	/// The water's phase, in radians.
	pub shimmer: f32,
	pub alpha: f32,
}

impl Logon2 {
	pub fn new(_settings: &Settings, concept: Concept, stage: Stage, seed: u32, w: usize, h: usize) -> Logon2 {
		let mut phase = [0.0f32; 8];
		for (i, p) in phase.iter_mut().enumerate() {
			*p = (hash32(seed ^ (i as u32).wrapping_mul(0x9E37_79B1)) >> 8) as f32 / 16_777_216.0;
		}
		let arcs = if concept == Concept::B {
			let mut s = Settings::defaults(crate::settings::SaverKind::Logon);
			s.set(crate::settings::Key::NameLine, 0);
			Some(Logon::new(&s, seed, w, h))
		} else {
			None
		};
		let mut hills = vec![(0u16, 0u16); w];
		let (wf, hf) = (w as f32, h as f32);
		let (far_base, near_base) = match concept {
			Concept::E => (0.745, 0.80),
			_ => (0.80, 0.87),
		};
		for (x, hill) in hills.iter_mut().enumerate() {
			let u = x as f32 / wf;
			let far = hf * (far_base - 0.025 * sin(u * TAU * 1.3 + phase[6] * TAU) - 0.012 * sin(u * TAU * 3.1 + 1.0));
			let near = hf * (near_base - 0.03 * sin(u * TAU * 0.8 + phase[7] * TAU + 2.0) - 0.01 * sin(u * TAU * 4.3));
			*hill = (far.max(0.0) as u16, near.max(0.0) as u16);
		}
		Logon2 {
			concept,
			stage,
			w,
			h,
			seed,
			phase,
			arcs,
			hills,
			writes: 0,
			fast: false,
			sprite: None,
		}
	}

	/// Draws A from a cached sprite and spans, as the shipped saver would.
	pub fn set_fast(&mut self, fast: bool) {
		self.fast = fast;
	}

	/// Pixels written by the last frame, counting overdraw.
	pub fn pixels_written(&self) -> usize {
		self.writes
	}

	fn preview(&self) -> bool {
		self.stage == Stage::Preview
	}

	fn fill(&mut self, out: &mut Frame, y: usize, x0: i32, x1: i32, c: u32) {
		let x0 = x0.clamp(0, self.w as i32) as usize;
		let x1 = x1.clamp(0, self.w as i32) as usize;
		if x1 > x0 {
			out.px[y * self.w + x0..y * self.w + x1].fill(c);
			self.writes += x1 - x0;
		}
	}

	/// Fills the part of row `y` inside a circle (or an ellipse squashed by `squash` vertically) about (cx, cy).
	fn disc_row(&mut self, out: &mut Frame, y: usize, cx: f32, cy: f32, r: f32, squash: f32, c: u32) {
		let dy = (y as f32 + 0.5 - cy) / squash;
		let q = r * r - dy * dy;
		if q > 0.0 {
			let hw = sqrt(q);
			self.fill(out, y, round(cx - hw), round(cx + hw), c);
		}
	}

	/// The Afterglow mark: two stepped rings and a gold half sun over a cream horizon line, with the sun's reflection below.
	pub fn draw_mark(&mut self, out: &mut Frame, p: &MarkPose) {
		let s = p.s;
		let th = (s * 0.05).max(1.0);
		let x0 = ((p.cx - 1.25 * s) as i32).max(0);
		let x1 = ((p.cx + 1.25 * s) as i32 + 1).min(self.w as i32);
		let y0 = ((p.cy - 1.05 * s) as i32).max(0);
		let y1 = ((p.cy + 0.42 * s) as i32 + 1).min(self.h as i32);
		let sun_r = 0.44 * s;
		let sun_y = (1.0 - p.rise) * sun_r;
		for py in y0..y1 {
			let y = py as f32 + 0.5 - p.cy;
			let row = py as usize * self.w;
			for px in x0..x1 {
				let x = px as f32 + 0.5 - p.cx;
				let d2 = x * x + y * y;
				let mut c = out.px[row + px as usize];
				let before = c;
				if y < 0.5 && d2 < (1.02 * s) * (1.02 * s) {
					let above = cov(y + th * 0.5);
					let dist = sqrt(d2);
					blend(&mut c, BOOT[6], cov((dist - s).max(0.80 * s - dist)) * above * p.alpha);
					blend(&mut c, BOOT[9], cov((dist - 0.70 * s).max(0.56 * s - dist)) * above * p.alpha);
					let ds = sqrt(x * x + (y - sun_y) * (y - sun_y)) - sun_r;
					let sun = cov(ds) * above;
					blend(&mut c, BOOT[13], sun * p.alpha);
					let cap_y = sun_y - 0.30 * sun_r;
					let dc = sqrt(x * x + (y - cap_y) * (y - cap_y)) - 0.55 * sun_r;
					blend(&mut c, BOOT[14], cov(dc).min(sun) * 0.6 * p.alpha);
				}
				let ax = x.abs() / (1.2 * s);
				if ax < 1.0 {
					let a4 = ax * ax * ax * ax;
					blend(&mut c, BOOT[15], cov(y.abs() - th * 0.5) * (1.0 - a4) * 0.9 * p.alpha);
				}
				if y > th {
					for k in 0..3 {
						let kf = k as f32;
						let ry = th + (kf + 1.0) * 0.10 * s;
						let hw = s * (0.34 - 0.09 * kf) * p.rise * (1.0 + 0.18 * sin(p.shimmer + kf * 1.7));
						let off = 0.05 * s * sin(p.shimmer * 0.7 + kf * 2.3);
						let d = ((y - ry).abs() - th * 0.5).max((x - off).abs() - hw);
						blend(&mut c, BOOT[12], cov(d) * (0.55 - 0.15 * kf) * p.alpha);
					}
				}
				if c != before {
					out.px[row + px as usize] = c;
					self.writes += 1;
				}
			}
		}
	}

	// A: the sun mark wanders a dark sky, carrying its own stepped glow.
	fn concept_a(&mut self, t: f64, out: &mut Frame) {
		let (w, h) = (self.w as f32, self.h as f32);
		let pv = self.preview();
		let s = if pv { 0.17 * h } else { 0.13 * h };
		// Mean speed in pixels a second; a sine of amplitude A and period P averages 4A / P.
		let v = if pv { 0.14 * h } else { 0.018 * h };
		let ax = (w * 0.5 - 1.3 * s).max(1.0);
		let ay = ((h - 1.55 * s) * 0.5).max(1.0);
		// A gentle bounce: constant speed along each axis, turning at the edges, with the two periods never in step.
		let cx = w * 0.5 + ax * (2.0 * tri(turn(t, (4.0 * ax / v) as f64, self.phase[0]) / TAU) - 1.0);
		let cy = 1.1 * s + ay + ay * (2.0 * tri(turn(t, (4.0 * ay / (0.62 * v)) as f64, self.phase[1]) / TAU) - 1.0);
		let rise_period = if pv { 12.0 } else { 47.0 };
		let rise = 0.68 + 0.32 * sin(turn(t, rise_period, self.phase[2]));
		let breathe = 1.0 + 0.04 * sin(turn(t, 23.0, self.phase[3]));
		let glow = [
			(3.1 * s * breathe, BOOT[1]),
			(2.1 * s * breathe, BOOT[2]),
			(1.45 * s * breathe, BOOT[3]),
		];
		for y in 0..self.h {
			self.fill(out, y, 0, self.w as i32, BOOT[0]);
			for &(r, c) in &glow {
				self.disc_row(out, y, cx, cy, r, 1.0, c);
			}
		}
		let pose = MarkPose {
			cx,
			cy,
			s,
			rise,
			shimmer: turn(t, 3.7, 0.0),
			alpha: 1.0,
		};
		if self.fast {
			self.draw_mark_fast(out, &pose);
		} else {
			self.draw_mark(out, &pose);
		}
	}

	/// The mark at a whole-pixel position: the cached rings and line, then the sun, its cap and the water as row spans.
	fn draw_mark_fast(&mut self, out: &mut Frame, p: &MarkPose) {
		if self.sprite.is_none() {
			self.sprite = Some(Sprite::new(p.s));
		}
		let sp = self.sprite.take().expect("made above");
		let (ox, oy) = (round(p.cx), round(p.cy));
		for sy in 0..sp.h {
			let y = oy - sp.oy + sy as i32;
			if y < 0 || y >= self.h as i32 {
				continue;
			}
			let (r0, r1) = sp.runs[sy];
			for sx in r0 as usize..(r1 as usize).max(r0 as usize) {
				let x = ox - sp.ox + sx as i32;
				if x < 0 || x >= self.w as i32 {
					continue;
				}
				let (c, a) = sp.px[sy * sp.w + sx];
				if a == 0 {
					continue;
				}
				let i = y as usize * self.w + x as usize;
				// Premultiplied over: the sprite's colour plus what is under it, scaled by what the sprite lets through.
				let under = mix(out.px[i], 0, a);
				out.px[i] = (c & 0xFF00FF).wrapping_add(under & 0xFF00FF) & 0xFF00FF | ((c & 0xFF00) + (under & 0xFF00)) & 0xFF00;
				self.writes += 1;
			}
		}
		self.sprite = Some(sp);
		let s = p.s;
		let th = (s * 0.05).max(1.0);
		let r = 0.44 * s;
		let sun_cy = p.cy + (1.0 - p.rise) * r;
		let line_top = p.cy - th * 0.5;
		let cap_cy = sun_cy - 0.30 * r;
		let cap_r = 0.55 * r;
		let y0 = ((sun_cy - r) as i32).max(0);
		let y1 = (line_top as i32).min(self.h as i32);
		for y in y0..y1 {
			let yc = y as f32 + 0.5;
			let q = r * r - (yc - sun_cy) * (yc - sun_cy);
			if q <= 0.0 {
				continue;
			}
			let hw = sqrt(q);
			let (l, rr) = (p.cx - hw, p.cx + hw);
			let (li, ri) = (floor(l) as i32, floor(rr) as i32);
			self.fill(out, y as usize, li + 1, ri, BOOT[13]);
			// The two edge pixels take their share of the sun.
			for (x, a) in [(li, 1.0 - (l - li as f32)), (ri, rr - ri as f32)] {
				if x >= 0 && (x as usize) < self.w {
					let i = y as usize * self.w + x as usize;
					blend(&mut out.px[i], BOOT[13], a);
				}
			}
			let qc = cap_r * cap_r - (yc - cap_cy) * (yc - cap_cy);
			if qc > 0.0 {
				let hc = sqrt(qc).min(hw);
				let (a, b) = (round(p.cx - hc).max(0), round(p.cx + hc).min(self.w as i32));
				for x in a..b {
					let i = y as usize * self.w + x as usize;
					out.px[i] = mix(out.px[i], BOOT[14], 154);
				}
				self.writes += (b - a).max(0) as usize;
			}
		}
		for k in 0..3 {
			let kf = k as f32;
			let ry = p.cy + th + (kf + 1.0) * 0.10 * s;
			let hw = s * (0.34 - 0.09 * kf) * p.rise * (1.0 + 0.18 * sin(p.shimmer + kf * 1.7));
			let off = 0.05 * s * sin(p.shimmer * 0.7 + kf * 2.3);
			let a = ((0.55 - 0.15 * kf) * 256.0) as u32;
			let ya = round(ry - th * 0.5).max(0);
			let yb = round(ry + th * 0.5).max(ya + 1).min(self.h as i32);
			for y in ya..yb {
				let (xa, xb) = (round(p.cx + off - hw).max(0), round(p.cx + off + hw).min(self.w as i32));
				for x in xa..xb {
					let i = y as usize * self.w + x as usize;
					out.px[i] = mix(out.px[i], BOOT[12], a);
				}
				self.writes += (xb - xa).max(0) as usize;
			}
		}
	}

	// B: the arcs as today, with a gold sun that sets and rises in them and the water moving under the line.
	fn concept_b(&mut self, cx: &Ctx, out: &mut Frame) {
		let t = cx.t;
		let mut arcs = self.arcs.take().expect("B has its arcs");
		arcs.render(cx, out);
		self.writes = arcs.pixels_written();
		let l = arcs.layout(t);
		self.arcs = Some(arcs);
		let r = 34.0 * l.k;
		let up = 0.5 + 0.5 * sin(turn(t, 600.0, self.phase[2]));
		let sun_y = l.hy + r * (1.0 - 0.85 * up);
		let th = l.k.max(1.0);
		let x0 = ((l.cx - 1.6 * r) as i32).max(0);
		let x1 = ((l.cx + 1.6 * r) as i32 + 1).min(self.w as i32);
		let y0 = ((l.hy - r * 1.1) as i32).max(0);
		let y1 = ((l.hy + 0.9 * r) as i32 + 1).min(self.h as i32);
		let shimmer = turn(t, 3.7, 0.0);
		for py in y0..y1 {
			let y = py as f32 + 0.5;
			let row = py as usize * self.w;
			for px in x0..x1 {
				let x = px as f32 + 0.5 - l.cx;
				let mut c = out.px[row + px as usize];
				let before = c;
				let band = (y + (t * (0.006 * self.h as f64)) as f32) / (0.022 * self.h as f32).max(3.0);
				let gap = band - floor(band) < 0.28 + 0.30 * ((y - (sun_y - r)) / (l.hy - (sun_y - r))).clamp(0.0, 1.0);
				if y < l.hy && !gap {
					let ds = sqrt(x * x + (y - sun_y) * (y - sun_y)) - r;
					let sun = cov(ds) * cov(y - l.hy + 0.5);
					blend(&mut c, BOOT[13], sun);
					let dc = sqrt(x * x + (y - sun_y + 0.3 * r) * (y - sun_y + 0.3 * r)) - 0.55 * r;
					blend(&mut c, BOOT[14], cov(dc).min(sun) * 0.6);
				} else if y > l.hy + 2.0 * th {
					for k in 0..4 {
						let kf = k as f32;
						let ry = l.hy + 2.0 * th + (kf + 0.6) * 0.2 * r;
						let hw = r * (1.1 - 0.22 * kf) * (0.3 + 0.7 * up) * (1.0 + 0.2 * sin(shimmer + kf * 1.9));
						let off = 0.12 * r * sin(shimmer * 0.6 + kf * 2.1);
						let d = ((y - ry).abs() - th * 0.5).max((x - off).abs() - hw);
						blend(&mut c, BOOT[12], cov(d) * (0.6 - 0.12 * kf));
					}
				}
				if c != before {
					out.px[row + px as usize] = c;
					self.writes += 1;
				}
			}
		}
	}

	// C: a sun sits on a horizon and lets go of a stepped halo every few seconds; the halos rise as rings in the sky and spread as
	// flattened ripples on the water, stepping down the palette as they age.
	fn concept_c(&mut self, t: f64, out: &mut Frame) {
		let (w, h) = (self.w as f32, self.h as f32);
		let pv = self.preview();
		let px = w * 0.5 + 0.28 * w * sin(turn(t, 900.0, self.phase[0]));
		let hy = h * 0.64 + 0.05 * h * sin(turn(t, 380.0, self.phase[1]));
		let every = if pv { 2.5 } else { 6.0 };
		let life = 5.0 * every;
		let speed = 1.25 * h / life as f32;
		let band = 0.035 * h;
		let newest = floor_f64(t / every) as i64;
		// Oldest first, so younger rings draw over older ones.
		let mut rings: [(f32, f32, u32, u32); 6] = [(0.0, 0.0, 0, 0); 6];
		let mut n = 0;
		for k in (newest - 5)..=newest {
			let age = t - k as f64 * every;
			if !(0.0..life).contains(&age) {
				continue;
			}
			let r_out = speed * age as f32 + band;
			let r_in = (r_out - band * (1.0 + age as f32 / life as f32 * 1.5)).max(0.0);
			// Ten steps from rose (entry 10) to night (entry 1) over the life.
			let step = (age / life * 10.0) as usize;
			let sky = BOOT[10 - step.min(9)];
			let water = BOOT[(9usize.saturating_sub(step)).max(1)];
			rings[n] = (r_out, r_in, sky, water);
			n += 1;
		}
		let core_age = t - newest as f64 * every;
		let core = [13usize, 12, 11, 10, 10, 10][((core_age / every * 6.0) as usize).min(5)];
		let core_r = if pv { 0.06 * h } else { 0.022 * h };
		let line_half = 0.32 * w;
		for y in 0..self.h {
			self.fill(out, y, 0, self.w as i32, BOOT[0]);
			let above = (y as f32 + 0.5) < hy;
			let squash = if above { 1.0 } else { 0.28 };
			for &(r_out, r_in, sky, water) in &rings[..n] {
				let c = if above { sky } else { water };
				let dy = (y as f32 + 0.5 - hy) / squash;
				let qo = r_out * r_out - dy * dy;
				if qo <= 0.0 {
					continue;
				}
				let ho = sqrt(qo);
				let qi = r_in * r_in - dy * dy;
				if qi > 0.0 {
					let hi = sqrt(qi);
					self.fill(out, y, round(px - ho), round(px - hi), c);
					self.fill(out, y, round(px + hi), round(px + ho), c);
				} else {
					self.fill(out, y, round(px - ho), round(px + ho), c);
				}
			}
			if above {
				self.disc_row(out, y, px, hy, core_r * 1.7, 1.0, BOOT[9]);
				self.disc_row(out, y, px, hy, core_r, 1.0, BOOT[core]);
			}
			let yi = round(hy) as usize;
			if y == yi {
				// The horizon: pale gold at the sun, fading to the sky a third of the width away.
				let x0 = round(px - line_half).max(0);
				let x1 = round(px + line_half).min(self.w as i32);
				for x in x0..x1 {
					let a = 1.0 - ((x as f32 + 0.5 - px).abs() / line_half);
					let i = y * self.w + x as usize;
					out.px[i] = mix(out.px[i], BOOT[14], (a * a * 200.0) as u32);
					self.writes += 1;
				}
			}
		}
	}

	// D: lanterns rise from behind the hills, sway and fade high in the night.
	fn concept_d(&mut self, t: f64, out: &mut Frame) {
		let (w, h) = (self.w as f32, self.h as f32);
		let pv = self.preview();
		let shift = 0.012 * h * sin(turn(t, 120.0, self.phase[0]));
		let bands = [
			(0.34, BOOT[0]),
			(0.52, BOOT[1]),
			(0.64, BOOT[2]),
			(0.72, BOOT[3]),
			(0.77, BOOT[5]),
			(1.0, BOOT[7]),
		];
		let mut b = 0;
		for y in 0..self.h {
			let yf = y as f32 + 0.5;
			while b + 1 < bands.len() && yf > bands[b].0 * h + shift {
				b += 1;
			}
			self.fill(out, y, 0, self.w as i32, bands[b].1);
		}
		// The far hill.
		for x in 0..self.w {
			let top = self.hills[x].0 as usize;
			for y in top.min(self.h)..self.h {
				out.px[y * self.w + x] = BOOT[2];
			}
			self.writes += self.h.saturating_sub(top);
		}
		let count = if pv { 4 } else { 9 };
		for i in 0..count {
			let fi = i as f32;
			let life = 42.0 + 7.0 * fi as f64 % 29.0;
			let offset = self.phase[(i % 8) as usize] as f64 * life + fi as f64 * 5.3;
			let q = (t + offset) / life;
			let k = floor_f64(q) as i32;
			let u = (q - floor_f64(q)) as f32;
			let hsh = hash2(i, k, self.seed);
			let x_start = w * (0.08 + 0.84 * ((hsh & 0xFFFF) as f32 / 65_535.0));
			let size = (hsh >> 16) as f32 / 65_535.0;
			let r = if pv {
				h * (0.05 + 0.03 * size)
			} else {
				h * (0.018 + 0.014 * size)
			};
			let y0 = h * 0.90;
			let y = y0 - (y0 - h * 0.10) * u;
			let x = x_start + 0.03 * w * sin(turn(t, 9.0 + fi as f64 * 1.3, self.phase[(i as usize + 3) % 8])) * u;
			let env = (u / 0.08).min(1.0) * ((1.0 - u) / 0.35).min(1.0);
			self.lantern(out, x, y, r, env);
		}
		// The near hill, in front of the lanterns.
		for x in 0..self.w {
			let top = self.hills[x].1 as usize;
			for y in top.min(self.h)..self.h {
				out.px[y * self.w + x] = BOOT[0];
			}
			self.writes += self.h.saturating_sub(top);
		}
	}

	fn lantern(&mut self, out: &mut Frame, cx: f32, cy: f32, r: f32, env: f32) {
		if env <= 0.0 {
			return;
		}
		let reach = 2.6 * r;
		let x0 = ((cx - reach) as i32).max(0);
		let x1 = ((cx + reach) as i32 + 1).min(self.w as i32);
		let y0 = ((cy - reach) as i32).max(0);
		let y1 = ((cy + reach) as i32 + 1).min(self.h as i32);
		for py in y0..y1 {
			let row = py as usize * self.w;
			let y = py as f32 + 0.5 - cy;
			for px in x0..x1 {
				let x = px as f32 + 0.5 - cx;
				let d = sqrt(x * x + y * y);
				if d > reach {
					continue;
				}
				let i = row + px as usize;
				let mut c = out.px[i];
				// Stepped glow, outside in, then an anti-aliased core with a pale cap.
				if d < 2.6 * r {
					blend(&mut c, BOOT[8], 0.16 * env);
				}
				if d < 1.7 * r {
					blend(&mut c, BOOT[10], 0.26 * env);
				}
				if d < 1.05 * r {
					blend(&mut c, BOOT[12], 0.40 * env);
				}
				blend(&mut c, BOOT[13], cov(d - 0.55 * r) * env);
				blend(&mut c, BOOT[14], cov(d - 0.28 * r) * 0.7 * env);
				out.px[i] = c;
				self.writes += 1;
			}
		}
	}

	// E: stars twinkle over the hills while a striped half sun slides along the horizon in its own flattened arcs; now and then a
	// shooting star.
	fn concept_e(&mut self, t: f64, out: &mut Frame) {
		let (w, h) = (self.w as f32, self.h as f32);
		let pv = self.preview();
		let hy = h * 0.74;
		let sx = w * 0.5 + 0.36 * w * sin(turn(t, if pv { 60.0 } else { 1500.0 }, self.phase[0]));
		let breathe = 1.0 + 0.03 * sin(turn(t, 50.0, self.phase[1]));
		let arcs = [
			(0.62, BOOT[1]),
			(0.48, BOOT[2]),
			(0.36, BOOT[3]),
			(0.26, BOOT[5]),
			(0.18, BOOT[7]),
			(0.12, BOOT[9]),
		];
		for y in 0..self.h {
			self.fill(out, y, 0, self.w as i32, BOOT[0]);
			if (y as f32 + 0.5) < hy {
				for &(rx, c) in &arcs {
					self.disc_row(out, y, sx, hy, rx * w * breathe, 0.42, c);
				}
			}
		}
		// Stars: each lives one twinkle, then comes back somewhere else.
		let count = ((w * h) / if pv { 900.0 } else { 3500.0 }) as i32;
		let size = ((h / 600.0) as i32).max(1);
		for j in 0..count {
			let period = 10.0 + (hash32(self.seed ^ j as u32) % 8) as f64;
			let offset = (hash32(self.seed.wrapping_add(j as u32 * 7)) % 1000) as f64 / 1000.0 * period;
			let q = (t + offset) / period;
			let k = floor_f64(q) as i32;
			let u = (q - floor_f64(q)) as f32;
			let hsh = hash2(j, k, self.seed ^ 0x5747);
			let x = ((hsh & 0xFFFF) as f32 / 65_535.0 * w) as i32;
			let y = ((hsh >> 16) as f32 / 65_535.0 * hy * 0.8) as i32;
			let peak = 0.30 + 0.25 * ((hsh >> 7) & 0xFF) as f32 / 255.0;
			let a = sin(u * PI) * peak;
			for dy in 0..size {
				for dx in 0..size {
					let (px, py) = (x + dx, y + dy);
					if px >= 0 && py >= 0 && (px as usize) < self.w && (py as usize) < self.h {
						let i = py as usize * self.w + px as usize;
						blend(&mut out.px[i], BOOT[15], a);
						self.writes += 1;
					}
				}
			}
		}
		// A shooting star every 37 seconds, for just over a second.
		let every = 37.0;
		let k = floor_f64(t / every) as i32;
		let into = (t - k as f64 * every) as f32;
		if into < 1.1 && k > 0 {
			let hsh = hash2(k, 99, self.seed);
			let x0 = w * (0.3 + 0.6 * (hsh & 0xFFFF) as f32 / 65_535.0);
			let y0 = hy * (0.05 + 0.3 * (hsh >> 16) as f32 / 65_535.0);
			let head = into / 1.1;
			let (dx, dy) = (-0.35 * w, 0.14 * w);
			let len = 0.12;
			let steps = (0.4 * w) as i32;
			for s in 0..steps {
				let f = s as f32 / steps as f32 * len;
				let p = head - f;
				if p < 0.0 {
					break;
				}
				let (x, y) = (round(x0 + dx * p), round(y0 + dy * p));
				if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
					let a = (1.0 - f / len) * 0.8 * (1.0 - head * 0.6);
					let i = y as usize * self.w + x as usize;
					blend(&mut out.px[i], BOOT[15], a);
					self.writes += 1;
				}
			}
		}
		// The sun: a half disc on the horizon, its rows striped by gaps that slide down into the land.
		let r = if pv { 0.16 * h } else { 0.07 * h };
		let sy = hy + r * (0.02 + 0.2 * (0.5 + 0.5 * sin(turn(t, 240.0, self.phase[2]))));
		let stripe = (0.022 * h).max(3.0);
		let slide = (t * (0.006 * h) as f64) as f32;
		let y0 = ((sy - r) as i32).max(0);
		let y1 = (hy as i32).min(self.h as i32);
		for py in y0..y1 {
			let y = py as f32 + 0.5;
			let dy = y - sy;
			let q = r * r - dy * dy;
			if q <= 0.0 {
				continue;
			}
			// Gaps widen towards the horizon, from none at the top to half the stripe at the line.
			let depth = ((y - (sy - r)) / (hy - (sy - r))).clamp(0.0, 1.0);
			let phase = (y + slide) / stripe;
			let f = phase - floor(phase);
			if f < 0.28 + 0.32 * depth {
				continue;
			}
			let c = if depth < 0.45 { BOOT[13] } else { BOOT[12] };
			let hw = sqrt(q);
			self.fill(out, py as usize, round(sx - hw), round(sx + hw), c);
		}
		// The land: two hills, the far one catching a little of the sun's colour.
		for x in 0..self.w {
			let (far, near) = self.hills[x];
			let far = (far as usize).max(hy as usize);
			let lit = 1.0 - ((x as f32 - sx).abs() / (0.35 * w)).min(1.0);
			let far_c = mix(BOOT[1], BOOT[4], (lit * lit * 160.0) as u32);
			for y in far.min(self.h)..self.h {
				out.px[y * self.w + x] = if y < near as usize { far_c } else { BOOT[0] };
			}
			self.writes += self.h.saturating_sub(far);
		}
	}
}

impl Scene for Logon2 {
	fn render(&mut self, cx: &Ctx, out: &mut Frame) {
		self.writes = 0;
		match self.concept {
			Concept::A => self.concept_a(cx.t, out),
			Concept::B => self.concept_b(cx, out),
			Concept::C => self.concept_c(cx.t, out),
			Concept::D => self.concept_d(cx.t, out),
			Concept::E => self.concept_e(cx.t, out),
		}
	}
}
