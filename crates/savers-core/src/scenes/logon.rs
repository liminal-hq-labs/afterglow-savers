// Afterglow Logon: the boot logo's stepped dusk arcs after the sun has set, for an idle logon screen.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! docs/scenes.md, "Logon" (SAV-D85, SAV-D87, SAV-D88). Ten concentric bands about a centre on the horizon, drawn as one flat run
//! per band per row (the span of each circle is a square root), over the boot screen's backdrop, with the logo's two dark sheets
//! and its pale-gold horizon line below them. No sun is drawn. The centre drifts, the horizon rises and falls, the radii breathe,
//! the bands dim and brighten over ten minutes, and a name line ("Afterglow" over "FOR REACTOS") is blended from an alpha mask
//! made once at start and relocated every 90 seconds. A frame is a pure function of the time, so any time can be drawn alone.
//!
//! The colours are the 16 of the boot screen, `desktop/boot/palette.json` in afterglow-themes (the pinned commit named in
//! `logon_wordmark`); the chosen palette and light mode do not apply.

use alloc::vec;
use alloc::vec::Vec;

use super::logon_wordmark as word;
use crate::colour::{mix, mixf};
use crate::frame::Frame;
use crate::math::{TAU, floor, sin, sqrt};
use crate::rng::{Rng, hash32};
use crate::scene::{Ctx, Scene};
use crate::settings::{Key, Settings};

/// The boot screen's 16 colours (`palette.json` of afterglow-themes `desktop/boot`, commit `fcf4a2e6e399e9b38b1c1547ec4607113d7bfb14`,
/// field `rgb`, indices 0 to 15).
pub const BOOT: [u32; 16] = [
	0x090E2A, 0x0D1336, 0x121741, 0x1A2050, 0x1F2554, 0x2A3164, 0x35366A, 0x42396C, 0x523D6C, 0x643F68, 0x7A4562, 0xB8893A,
	0xE89930, 0xFFAA40, 0xFFD08E, 0xFFF3DE,
];
const BACKDROP: u32 = BOOT[0];
const SHEET_FAR: u32 = BOOT[4];
const SHEET_NEAR: u32 = BOOT[2];
const HORIZON: u32 = BOOT[14];
const CREAM: u32 = BOOT[15];

/// The logo's band radii, outermost (palette entry 1) to innermost (entry 10), in pixels of the 414-wide boot bitmap.
const RADII: [f32; 10] = [200.5, 182.5, 164.5, 146.5, 128.5, 110.5, 92.5, 74.5, 58.5, 44.5];
/// The logo's width in bitmap pixels, and the distance from the horizon to the top of its widest band (its outer radius).
const LOGO_W: f32 = 414.0;
/// The horizon line's half-length, and the sheets' (centre below the horizon, half-width, half-height, bottom clip), in bitmap pixels.
const LINE_HALF: f32 = 136.5;
const FAR_SHEET: (f32, f32, f32, f32) = (18.0, 196.5, 16.5, 23.5);
const NEAR_SHEET: (f32, f32, f32, f32) = (25.0, 168.5, 15.5, 24.5);

/// Periods in seconds: the centre's drift across the middle third (half of this), the horizon's rise and fall, its small swell,
/// the bands' breathing, the night cycle and the name line's stay.
const DRIFT: f64 = 1440.0;
const HORIZON_RISE: f64 = 420.0;
const SWELL: f64 = 30.0;
const BREATHE: f64 = 50.0;
const NIGHT: f64 = 600.0;
const NAME_STAY: f64 = 90.0;
/// How long the name line takes to fade out and in.
const NAME_FADE: f64 = 2.0;
/// The name line's strength: cream at this fraction (out of 256) over the sky.
const NAME_GAIN: u32 = 141;
/// The name line is 39% of the width, at most 17% of the height.
const NAME_W: f32 = 0.39;
const NAME_H: f32 = 0.17;

pub struct Logon {
	w: usize,
	h: usize,
	phase: [f32; 5],
	seed: u32,
	name: Option<Mask>,
	writes: usize,
}

/// An 8-bit coverage mask.
struct Mask {
	w: usize,
	h: usize,
	a: Vec<u8>,
}

/// Where everything is at one moment, in render pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
	pub(crate) cx: f32,
	pub(crate) hy: f32,
	pub(crate) k: f32,
	/// The name line's top-left corner and strength (0 to 256).
	name_x: i32,
	name_y: i32,
	name_a: u32,
}

/// `t` in periods, as radians in [0, TAU), with a starting phase in turns; the whole turns are removed in f64 first, so a long run
/// keeps its precision.
fn turn(t: f64, period: f64, start: f32) -> f32 {
	let q = t / period;
	let f = (q - (q as i64) as f64) as f32 + start;
	(f - floor(f)) * TAU
}

/// The triangle wave 0 → 1 → 0 over one turn of `x`.
fn triangle(x: f32) -> f32 {
	let f = x - floor(x);
	1.0 - (2.0 * f - 1.0).abs()
}

/// Which two boot palette entries (1 to 10) band `i` (0 for the outermost) is mixed from when the night cycle has shifted the bands
/// `d` entries darker (0 to 2), and by how much of the second.
fn band_source(i: usize, d: f32) -> (usize, usize, f32) {
	let source = (i as f32 + 1.0 - d).max(1.0);
	let lo = floor(source);
	let lo_i = (lo as usize).clamp(1, 10);
	(lo_i, (lo_i + 1).min(10), source - lo)
}

#[inline]
fn round(x: f32) -> i32 {
	floor(x + 0.5) as i32
}

impl Logon {
	pub fn new(settings: &Settings, seed: u32, w: usize, h: usize) -> Logon {
		let mut rng = Rng::new(seed as u64 ^ 0x106_0000_0000);
		let phase = [rng.f(), rng.f(), rng.f(), rng.f(), rng.f()];
		let name = if settings.get(Key::NameLine) == 1 {
			Some(Mask::wordmark(w, h))
		} else {
			None
		};
		Logon {
			w,
			h,
			phase,
			seed,
			name,
			writes: 0,
		}
	}

	/// How many pixels the last frame wrote, counting a pixel once for each time it was written: the cost proxy the tests bound.
	pub fn pixels_written(&self) -> usize {
		self.writes
	}

	pub(crate) fn layout(&self, t: f64) -> Layout {
		let (w, h) = (self.w as f32, self.h as f32);
		let hy0 = h * 0.58;
		let k = (w / LOGO_W).min(hy0 / RADII[0]);
		let cx = w * 0.5 + w * (1.0 / 6.0) * sin(turn(t, DRIFT, self.phase[0]));
		let hy = hy0 + h * 0.03 * sin(turn(t, HORIZON_RISE, self.phase[1])) + h * 0.01 * sin(turn(t, SWELL, self.phase[2]));
		let mut l = Layout {
			cx,
			hy,
			k,
			name_x: 0,
			name_y: 0,
			name_a: 0,
		};
		if let Some(m) = &self.name {
			// The name line stays 90 seconds at a spot that follows the centre, then fades, and returns at another. At time 0 it is
			// two seconds into its stay, so it is already in.
			let u = t + NAME_FADE;
			let cycle = (u / NAME_STAY) as i64;
			let into = u - cycle as f64 * NAME_STAY;
			let fade = if into < NAME_FADE {
				into / NAME_FADE
			} else if into > NAME_STAY - NAME_FADE {
				(NAME_STAY - into) / NAME_FADE
			} else {
				1.0
			};
			let e = (fade as f32).clamp(0.0, 1.0);
			let smooth = e * e * (3.0 - 2.0 * e);
			l.name_a = (smooth * NAME_GAIN as f32) as u32;
			let r = hash32(self.seed ^ (cycle as u32).wrapping_mul(0x9E37_79B1));
			let off_x = ((r & 0xFFFF) as f32 / 65_535.0 - 0.5) * 0.24 * w;
			let off_y = ((r >> 16) as f32 / 65_535.0) * 0.04 * h;
			let margin = (self.h / 48).max(2) as f32;
			let x = (cx + off_x - m.w as f32 * 0.5).clamp(margin, (w - margin - m.w as f32).max(margin));
			let y = (hy + 0.10 * h + off_y).clamp(margin, (h - margin - m.h as f32).max(margin));
			l.name_x = round(x);
			l.name_y = round(y);
		}
		l
	}

	fn fill(&mut self, out: &mut Frame, y: usize, x0: i32, x1: i32, c: u32) {
		let x0 = x0.clamp(0, self.w as i32) as usize;
		let x1 = x1.clamp(0, self.w as i32) as usize;
		if x1 > x0 {
			out.px[y * self.w + x0..y * self.w + x1].fill(c);
			self.writes += x1 - x0;
		}
	}
}

impl Mask {
	/// "Afterglow" over "FOR REACTOS", scaled to fit the render size, filled even-odd with 4 sub-scanlines and exact coverage along
	/// each (SAV-D88).
	fn wordmark(w: usize, h: usize) -> Mask {
		let unit = word::UNIT as f32;
		let bw = (word::BOUNDS[2] - word::BOUNDS[0]) as f32 / unit;
		let bh = (word::BOUNDS[3] - word::BOUNDS[1]) as f32 / unit;
		let s = (NAME_W * w as f32 / bw).min(NAME_H * h as f32 / bh);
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
				let p = |q: (i16, i16)| ((q.0 as f32 / unit - ox) * s + 1.0, (q.1 as f32 / unit - oy) * s + 1.0);
				let (a, b) = (p(a), p(b));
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
}

impl Scene for Logon {
	fn render(&mut self, cx: &Ctx, out: &mut Frame) {
		debug_assert_eq!((out.w, out.h), (self.w, self.h));
		self.writes = 0;
		let t = cx.t;
		let l = self.layout(t);
		let (w, h) = (self.w, self.h);
		let k = l.k;

		// The bands: radii breathe a little, each a little behind the one outside it, and never cross.
		let mut r = [0.0f32; 10];
		for (i, ri) in r.iter_mut().enumerate() {
			*ri = RADII[i] * k * (1.0 + 0.04 * sin(turn(t, BREATHE, self.phase[3]) - 0.45 * i as f32));
		}
		for i in (0..9).rev() {
			if r[i] < r[i + 1] {
				r[i] = r[i + 1];
			}
		}
		// The night cycle: the bands step up to two entries darker and back.
		let d = 2.0 * triangle(turn(t, NIGHT, self.phase[4]) / TAU);
		let mut colour = [0u32; 10];
		for (i, c) in colour.iter_mut().enumerate() {
			let (lo, hi, f) = band_source(i, d);
			*c = mixf(BOOT[lo], BOOT[hi], f);
		}

		let cxi = round(l.cx);
		let hy = round(l.hy).clamp(0, h as i32) as usize;
		let line = (round(k)).max(1) as usize;
		let far = (
			l.hy + FAR_SHEET.0 * k,
			FAR_SHEET.1 * k,
			FAR_SHEET.2 * k,
			l.hy + FAR_SHEET.3 * k,
		);
		let near = (
			l.hy + NEAR_SHEET.0 * k,
			NEAR_SHEET.1 * k,
			NEAR_SHEET.2 * k,
			l.hy + NEAR_SHEET.3 * k,
		);

		for y in 0..h {
			if y < hy {
				// The sky: the distance above the horizon gives each band's half-width on this row.
				let dy = l.hy - (y as f32 + 0.5);
				let mut hw = [0i32; 11];
				for i in 0..10 {
					let q = r[i] * r[i] - dy * dy;
					hw[i] = if q > 0.0 { round(sqrt(q)) } else { 0 };
				}
				self.fill(out, y, 0, cxi - hw[0], BACKDROP);
				self.fill(out, y, cxi + hw[0], w as i32, BACKDROP);
				for i in 0..10 {
					self.fill(out, y, cxi - hw[i], cxi - hw[i + 1], colour[i]);
					self.fill(out, y, cxi + hw[i + 1], cxi + hw[i], colour[i]);
				}
				continue;
			}
			self.fill(out, y, 0, w as i32, BACKDROP);
			if y < hy + line {
				let half = round(LINE_HALF * k);
				self.fill(out, y, cxi - half, cxi + half, HORIZON);
				continue;
			}
			let yc = y as f32 + 0.5;
			for (sheet, c) in [(far, SHEET_FAR), (near, SHEET_NEAR)] {
				let (cy, rx, ry, clip) = sheet;
				let q = (yc - cy) / ry;
				if yc < clip && q.abs() < 1.0 {
					let half = round(rx * sqrt(1.0 - q * q));
					self.fill(out, y, cxi - half, cxi + half, c);
				}
			}
		}

		if let Some(m) = &self.name
			&& l.name_a > 0
		{
			for my in 0..m.h {
				let y = l.name_y + my as i32;
				if y < 0 || y >= h as i32 {
					continue;
				}
				for mx in 0..m.w {
					let c = m.a[my * m.w + mx] as u32;
					let x = l.name_x + mx as i32;
					if c == 0 || x < 0 || x >= w as i32 {
						continue;
					}
					let i = y as usize * w + x as usize;
					out.px[i] = mix(out.px[i], CREAM, (c * l.name_a) >> 8);
					self.writes += 1;
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::bands::SERIAL;
	use crate::colour::luma;
	use crate::palette::{Palette, PaletteId};
	use crate::settings::SaverKind;

	fn settings() -> Settings {
		Settings::defaults(SaverKind::Logon)
	}

	fn draw(scene: &mut Logon, t: f64, w: usize, h: usize) -> Frame {
		let pal = Palette::new(PaletteId::Dusk, false);
		let cx = Ctx {
			t,
			dt: 0.1,
			detail: crate::settings::Detail::Low,
			pal: &pal,
			frame_no: 0,
			bands: &SERIAL,
		};
		let mut f = Frame::new(w, h);
		scene.render(&cx, &mut f);
		f
	}

	#[test]
	fn the_same_seed_and_time_give_the_same_frame_in_any_order() {
		let mut a = Logon::new(&settings(), 7, 160, 90);
		let mut b = Logon::new(&settings(), 7, 160, 90);
		let first = draw(&mut a, 123.4, 160, 90);
		draw(&mut b, 5.0, 160, 90);
		assert_eq!(first.px, draw(&mut b, 123.4, 160, 90).px);
		assert_ne!(first.px, draw(&mut a, 300.0, 160, 90).px);
		let mut c = Logon::new(&settings(), 8, 160, 90);
		assert_ne!(first.px, draw(&mut c, 123.4, 160, 90).px);
	}

	#[test]
	fn the_bands_take_colours_from_palette_entries_one_to_ten() {
		for step in 0..=200 {
			let d = 2.0 * step as f32 / 200.0;
			for i in 0..10 {
				let (lo, hi, f) = band_source(i, d);
				assert!((1..=10).contains(&lo) && (1..=10).contains(&hi), "band {i} at {d}: {lo} {hi}");
				assert!((0.0..=1.0).contains(&f));
			}
		}
		// At rest the bands are the logo's: entry 1 outermost to entry 10 innermost.
		for i in 0..10 {
			assert_eq!(band_source(i, 0.0), (i + 1, (i + 2).min(10), 0.0));
		}
		// Whatever the time, a frame holds only colours between the backdrop and cream.
		let mut s = settings();
		s.set(Key::NameLine, 0);
		let mut scene = Logon::new(&s, 3, 96, 54);
		for t in [0.0, 100.0, 301.0, 450.0, 599.0, 1000.0] {
			let f = draw(&mut scene, t, 96, 54);
			assert!(
				f.px.iter()
					.all(|&c| luma(c) >= luma(BOOT[0]) && luma(c) <= luma(BOOT[14]) && c <= 0xFFFFFF),
				"t {t}"
			);
		}
	}

	#[test]
	fn the_name_line_stays_on_screen_at_every_size_and_time() {
		for (w, h) in [(640, 480), (1024, 768), (1920, 1080), (320, 200), (800, 1200)] {
			let scene = Logon::new(&settings(), 11, w, h);
			let m = scene.name.as_ref().expect("the name line is on by default");
			assert!(m.w <= w && m.h <= h, "{w}x{h}: the mask is {}x{}", m.w, m.h);
			let mut t = 0.0;
			while t < 3.0 * 3600.0 {
				let l = scene.layout(t);
				assert!(l.name_x >= 0 && l.name_y >= 0, "{w}x{h} at {t}: ({}, {})", l.name_x, l.name_y);
				assert!(l.name_x as usize + m.w <= w && l.name_y as usize + m.h <= h, "{w}x{h} at {t}");
				assert!(l.name_a <= NAME_GAIN);
				t += 7.0;
			}
		}
	}

	#[test]
	fn the_name_line_is_drawn_fades_out_and_returns_somewhere_else() {
		let mut scene = Logon::new(&settings(), 5, 640, 360);
		let mut off = settings();
		off.set(Key::NameLine, 0);
		let mut bare = Logon::new(&off, 5, 640, 360);
		let differs = |scene: &mut Logon, bare: &mut Logon, t: f64| {
			let (a, b) = (draw(scene, t, 640, 360), draw(bare, t, 640, 360));
			a.px.iter().zip(&b.px).filter(|(x, y)| x != y).count()
		};
		let shown = differs(&mut scene, &mut bare, 30.0);
		assert!(shown > 1000, "the name line should cover a few thousand pixels, not {shown}");
		// At the end of the 90 second stay (88 s in, since time 0 is two seconds into it) it is faded out.
		assert_eq!(differs(&mut scene, &mut bare, 88.0), 0);
		let (before, after) = (scene.layout(30.0), scene.layout(120.0));
		assert_ne!(
			(before.name_x - (before.cx as i32), before.name_y),
			(after.name_x - (after.cx as i32), after.name_y)
		);
		// Within one stay it follows the centre.
		let (a, b) = (scene.layout(30.0), scene.layout(60.0));
		assert_eq!(a.name_y - round(a.hy), b.name_y - round(b.hy));
	}

	#[test]
	fn the_name_line_is_dim_and_the_only_cream_in_the_frame() {
		let mut scene = Logon::new(&settings(), 2, 320, 180);
		let mut brightest = 0;
		for t in [3.0, 20.0, 60.0, 100.0, 400.0] {
			brightest = brightest.max(draw(&mut scene, t, 320, 180).px.iter().map(|&c| luma(c)).max().unwrap_or(0));
		}
		// The horizon line (pale gold) is the brightest at 80% luma; the name line is cream at about 55%, so it never exceeds it.
		assert!(brightest <= luma(HORIZON), "{brightest}");
		let mut dim = Logon::new(&settings(), 2, 320, 180);
		let frame = draw(&mut dim, 3.0, 320, 180);
		let mut off = settings();
		off.set(Key::NameLine, 0);
		let bare = draw(&mut Logon::new(&off, 2, 320, 180), 3.0, 320, 180);
		let strongest = frame
			.px
			.iter()
			.zip(&bare.px)
			.filter(|(a, b)| a != b)
			.map(|(&a, _)| luma(a))
			.max()
			.unwrap_or(0);
		assert!(
			(100..=148).contains(&strongest),
			"the name line's strongest pixel has luma {strongest}"
		);
	}

	#[test]
	fn a_frame_costs_about_one_write_per_pixel() {
		for (w, h) in [(640, 480), (1024, 768), (1920, 1080)] {
			let mut scene = Logon::new(&settings(), 9, w, h);
			let mut worst = 0;
			for t in [0.0, 41.0, 200.0, 299.0, 777.0, 5000.0] {
				draw(&mut scene, t, w, h);
				worst = worst.max(scene.pixels_written());
			}
			// Each pixel is written once, except the sheets (two layers) and the name line's own box; never twice the frame.
			assert!(worst >= w * h, "{w}x{h}: only {worst} pixels written");
			assert!(
				worst <= w * h * 115 / 100,
				"{w}x{h}: {worst} pixels written is more than 115% of the frame"
			);
		}
	}

	#[test]
	fn the_scene_never_leaves_the_screen_untouched() {
		let mut scene = Logon::new(&settings(), 1, 100, 60);
		let f = draw(&mut scene, 12.5, 100, 60);
		assert!(f.px.iter().all(|&c| c != 0), "a pixel was not drawn");
		// The brightest thing in a frame is the cream name line or the pale-gold horizon line, never a sun.
		assert!(f.px.iter().all(|&c| c != BOOT[13] && c != BOOT[12]));
	}

	#[test]
	fn nothing_bright_holds_still_apart_from_the_name_line() {
		// Frames ten seconds apart: where the sky is above 40% luma in both, there must be none (the arcs are all dim), and the
		// horizon line, the one bright thing, has moved.
		let mut s = settings();
		s.set(Key::NameLine, 0);
		let (w, h) = (320, 240);
		let mut scene = Logon::new(&s, 4, w, h);
		let mut held = vec![0u32; w * h];
		let mut previous = draw(&mut scene, 0.0, w, h);
		let mut worst = 0;
		let mut at = (0, 0, 0);
		for step in 1..=60 {
			let f = draw(&mut scene, step as f64, w, h);
			for (i, count) in held.iter_mut().enumerate() {
				if luma(f.px[i]) > 102 && luma(previous.px[i]) > 102 && f.px[i] == previous.px[i] {
					*count += 1;
					if *count > worst {
						worst = *count;
						at = (i % w, i / w, f.px[i]);
					}
				} else {
					*count = 0;
				}
			}
			previous = f;
		}
		assert!(worst < 8, "a bright pixel held for {worst} seconds at {at:?}");
	}

	#[test]
	fn the_settings_have_the_logon_defaults() {
		let s = settings();
		assert_eq!(s.get(Key::MaxFps), 10);
		assert_eq!(s.get(Key::NameLine), 1);
		assert_eq!(s.get(Key::Sound), 0);
	}
}
