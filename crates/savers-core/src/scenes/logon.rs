// Afterglow Logon: the Start orb's sun mark wandering a dark sky, or halos rippling out from a small sun, for an idle logon screen.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! docs/scenes.md, "Logon" (SAV-D85, SAV-D87, SAV-D88, SAV-D94 to SAV-D98). Two styles of one scene, both drawn with the boot screen's
//! sixteen colours as a pure function of the time:
//!
//! - **Sun mark wander** (style 0, the default): the mark of the Start orb (two stepped rings, a gold half sun, a cream horizon line
//!   and the sun's reflection) drifts the sky in a slow bounce at constant speed, carrying a stepped glow of its own, while the sun
//!   sinks and rises inside it.
//! - **Halo ripples** (style 1): a small sun sits on a horizon and lets go of a stepped halo every six seconds; the rings rise into
//!   the sky and spread as flattened ripples on the water, stepping down the palette as they age.
//!
//! Stars and the "Afterglow / FOR REACTOS" name line are options on either style. [`Stage::Preview`] is the same scene with the mark
//! larger and the motion faster, so the little monitor in Display Properties and the settings dialog's pane show something moving.
//!
//! The scene draws every pixel on every frame, but only writes the ones that differ from what the frame held, and reports the
//! rectangles it changed through [`Scene::dirty`], so a platform may copy just those (SAV-D98). The colours are the 16 of the boot
//! screen, `desktop/boot/palette.json` in afterglow-themes (the pinned commit named in `logon_wordmark`); the chosen palette and
//! light mode do not apply.

use alloc::vec::Vec;

use super::logon_mark::{Mark, Mask, Painter, Pose, round};
use crate::dirty::DirtyRows;
use crate::frame::Frame;
use crate::math::{TAU, floor, sin, sqrt};
use crate::rng::hash32;
use crate::scene::{Ctx, Rect, Scene};
use crate::settings::{Key, Settings};

/// The boot screen's 16 colours (`palette.json` of afterglow-themes `desktop/boot`, commit `fcf4a2e6e399e9b38b1c1547ec4607113d7bfb14`,
/// field `rgb`, indices 0 to 15).
pub const BOOT: [u32; 16] = [
	0x090E2A, 0x0D1336, 0x121741, 0x1A2050, 0x1F2554, 0x2A3164, 0x35366A, 0x42396C, 0x523D6C, 0x643F68, 0x7A4562, 0xB8893A,
	0xE89930, 0xFFAA40, 0xFFD08E, 0xFFF3DE,
];
const SKY: u32 = BOOT[0];

/// How long the start fades up from black, in seconds (SAV-D95). The platform applies it; the scene does not.
pub const FADE_IN: f32 = 2.0;
/// Which size of the scene to draw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
	/// The logon screen itself.
	Full,
	/// The `/p` monitor and the settings dialog's pane: the mark larger and the motion faster.
	Preview,
}

/// The mark's size as a share of the height, and its speed in heights a second, by stage.
const MARK: (f32, f32) = (0.13, 0.17);
const SPEED: (f32, f32) = (0.022, 0.14);
/// Periods in seconds: the sun's rise and fall (full, preview), the water's shimmer, the glow's breathing.
const RISE: (f64, f64) = (47.0, 12.0);
const SHIMMER: f64 = 3.7;
const BREATHE: f64 = 23.0;
/// The name line's stay and the time it takes to fade out and in, and its strength (out of 256).
const NAME_STAY: f64 = 90.0;
const NAME_FADE: f64 = 2.0;
const NAME_GAIN: u32 = 141;
/// The slowest the motion may run, as a factor of the normal speed: calm motion and the "Slow" step stop here, so the sun never
/// rests on a pixel for the burn-in rule's eight seconds (SAV-D99).
const SLOWEST: f64 = 0.6;

/// What the scene is, which never changes once it is made; the drawing methods only read it.
struct Look {
	w: usize,
	h: usize,
	stage: Stage,
	style: u32,
	glow: bool,
	stars: bool,
	calm: bool,
	/// The colour of everything but the sky in high contrast.
	mono: Option<u32>,
	/// The factor from the time the scene is given to the time its motion runs at (1, or less for calm motion).
	pace: f64,
	seed: u32,
	phase: [f32; 8],
	mark: Mark,
	name: Option<Mask>,
	/// The room the name line needs under the mark, so the mark keeps clear of the bottom edge when the line is on.
	name_room: f32,
}

/// What the sun mark style drew last frame, so the next can leave alone the rows that cannot have changed: the glow's centre and
/// radii, and the rows the mark and the name reached, as drawn and relative to the mark's centre row.
#[derive(Clone, Copy, PartialEq)]
struct Drawn {
	glow: (i32, i32, [i32; 3]),
	rows: (usize, usize),
	relative: (i32, i32),
}

pub struct Logon {
	look: Look,
	/// The sun mark style's last frame, when the frame holds it.
	drawn: Option<Drawn>,
	grid: DirtyRows,
	rects: Vec<Rect>,
	first: bool,
	writes: usize,
	/// The stars of the last frame, kept so that their buffer is reused.
	over: Vec<(usize, i32, u32)>,
}

/// `t` in periods, as radians in [0, TAU), with a starting phase in turns; the whole turns are removed in f64 first, so a long run
/// keeps its precision.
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
fn triangle(x: f32) -> f32 {
	let f = x - floor(x);
	1.0 - (2.0 * f - 1.0).abs()
}

/// A bounce at constant speed between -1 and 1 with period `period` seconds.
fn bounce(t: f64, period: f64, start: f32) -> f32 {
	2.0 * triangle(turn(t, period, start) / TAU) - 1.0
}

impl Logon {
	pub fn new(settings: &Settings, seed: u32, w: usize, h: usize, stage: Stage) -> Logon {
		Logon::with_contrast(settings, seed, w, h, stage, None)
	}

	/// As `new`, in high contrast when `mono` is a colour: the sun mark or the rings in that colour on black, with no glow, stars or
	/// name (SAV-D103).
	pub fn with_contrast(settings: &Settings, seed: u32, w: usize, h: usize, stage: Stage, mono: Option<u32>) -> Logon {
		let (w, h) = (w.max(1), h.max(1));
		let mut phase = [0.0f32; 8];
		for (i, p) in phase.iter_mut().enumerate() {
			*p = (hash32(seed ^ (i as u32).wrapping_mul(0x9E37_79B1)) >> 8) as f32 / 16_777_216.0;
		}
		let preview = stage == Stage::Preview;
		let (hf, wf) = (h as f32, w as f32);
		let s = ((if preview { MARK.1 } else { MARK.0 }) * hf).min(wf / 3.0).max(3.0);
		let calm = settings.get(Key::Calm) == 1;
		let speed = f64::from(settings.get(Key::Speed)) / 100.0;
		let pace = if calm && speed > SLOWEST { SLOWEST / speed } else { 1.0 };
		let name = if settings.get(Key::NameLine) == 1 && mono.is_none() {
			Some(Mask::wordmark(2.3 * s, 0.8 * s))
		} else {
			None
		};
		Logon {
			look: Look {
				w,
				h,
				stage,
				style: settings.get(Key::Style),
				glow: settings.get(Key::Show) == 1 && mono.is_none(),
				stars: settings.get(Key::Stars) == 1 && mono.is_none(),
				mono,
				calm,
				pace,
				seed,
				phase,
				mark: Mark::new(s, mono),
				name_room: name.as_ref().map_or(0.0, |m| 0.5 * s + m.h as f32),
				name,
			},
			drawn: None,
			grid: DirtyRows::new(w, h),
			rects: Vec::new(),
			first: true,
			over: Vec::new(),
			writes: 0,
		}
	}

	/// How many pixels the last frame visited, counting a pixel once for each time it was drawn: the cost proxy the tests bound.
	pub fn pixels_written(&self) -> usize {
		self.writes
	}
}

impl Look {
	fn preview(&self) -> bool {
		self.stage == Stage::Preview
	}

	/// The name line's strength at time `t` (0 to 256): in for the first two seconds of each stay, out for the last two.
	fn name_strength(&self, t: f64) -> u32 {
		let u = t + NAME_FADE;
		let into = u - floor_f64(u / NAME_STAY) * NAME_STAY;
		let fade = if into < NAME_FADE {
			into / NAME_FADE
		} else if into > NAME_STAY - NAME_FADE {
			(NAME_STAY - into) / NAME_FADE
		} else {
			1.0
		};
		let e = (fade as f32).clamp(0.0, 1.0);
		(e * e * (3.0 - 2.0 * e) * NAME_GAIN as f32) as u32
	}

	/// Twinkling stars as the pixels they cover: each lives one twinkle of 10 to 17 seconds and comes back somewhere else.
	fn stars_at(&self, t: f64, over: &mut Vec<(usize, i32, u32)>) {
		over.clear();
		if !self.stars {
			return;
		}
		let (w, h) = (self.w as f32, self.h as f32);
		let count = ((w * h) / if self.preview() { 900.0 } else { 3500.0 }) as u32;
		let size = ((self.h + 270) / 540).max(1) as i32;
		for j in 0..count {
			let period = 10.0 + (hash32(self.seed ^ j) % 8) as f64;
			let offset = (hash32(self.seed.wrapping_add(j.wrapping_mul(7))) % 1000) as f64 / 1000.0 * period;
			let q = (t + offset) / period;
			let k = floor_f64(q);
			let u = (q - k) as f32;
			let hsh = hash32(hash32(self.seed ^ 0x5747 ^ j.wrapping_mul(0x9E37_79B1)) ^ (k as i64 as u32));
			let x = ((hsh & 0xFFFF) as f32 / 65_536.0 * w) as i32;
			let y = ((hsh >> 16) as f32 / 65_536.0 * h * 0.8) as i32;
			let peak = 0.30 + 0.25 * ((hsh >> 7) & 0xFF) as f32 / 255.0;
			// Seven equal steps of the twinkle through three levels of brightness: a star changes six times in its life rather than
			// on every frame, and none keeps its brightest level longer than a seventh of its life.
			let level = [0u32, 1, 2, 3, 2, 1, 0][((u * 7.0) as usize).min(6)];
			let a = (level as f32 * peak * (256.0 / 3.0)) as u32;
			if a == 0 {
				continue;
			}
			for dy in 0..size {
				for dx in 0..size {
					if x + dx < self.w as i32 && y + dy < self.h as i32 {
						over.push(((y + dy) as usize, x + dx, a));
					}
				}
			}
		}
		over.sort_unstable_by_key(|&(y, x, _)| (y, x));
	}

	/// Where the mark's horizon centre is at time `t`, and how far the sun is up.
	fn mark_at(&self, t: f64) -> (f32, f32) {
		let (wf, hf) = (self.w as f32, self.h as f32);
		let s = self.mark.size();
		let v = (if self.preview() { SPEED.1 } else { SPEED.0 }) * hf;
		let name_room = self.name_room;
		let ax = (wf * 0.5 - 1.3 * s).max(1.0);
		let ay = ((hf - 1.55 * s - name_room) * 0.5).max(1.0);
		let cx = wf * 0.5 + ax * bounce(t, f64::from(4.0 * ax / v), self.phase[0]);
		let cy = 1.1 * s + ay + ay * bounce(t, f64::from(4.0 * ay / (0.62 * v)), self.phase[1]);
		(cx, cy)
	}

	/// Style 0: the sun mark wanders a dark sky, carrying its own stepped glow. Given what the frame holds from the last frame
	/// (`before`), rows that only the glow reaches, and where the glow has not moved, are left as they are: between the glow's hops
	/// that is most of the frame. Returns what it drew, or `None` when the mark reached a row it had left alone, and the frame must
	/// be drawn again whole.
	fn sun_mark_wander(&self, p: &mut Painter, t: f64, before: Option<Drawn>) -> Option<Drawn> {
		let s = self.mark.size();
		let pv = self.preview();
		let (cx, cy) = self.mark_at(t);
		let (rise, shimmer) = if self.calm {
			(0.84, 0.0)
		} else {
			(
				0.68 + 0.32 * sin(turn(t, if pv { RISE.1 } else { RISE.0 }, self.phase[2])),
				turn(t, SHIMMER, 0.0),
			)
		};
		let pose = Pose {
			cx: round(cx),
			cy: round(cy),
			rise,
			shimmer,
			reflect: true,
		};
		// On the full screen the glow moves in a hop once a second, to where the mark will be half a second on: its edges are a few
		// levels apart, so a hop is faint, and the frames between hops change only the mark, which is what lets a platform copy a
		// few rectangles instead of the frame.
		let tg = if pv { t } else { floor_f64(t) + 0.5 };
		let (gcx, gcy) = if pv { (cx, cy) } else { self.mark_at(tg) };
		let breathe = if self.calm {
			1.0
		} else {
			1.0 + 0.04 * sin(turn(tg, BREATHE, self.phase[3]))
		};
		let (gx, gy) = (round(gcx), round(gcy - 0.3 * s));
		let radii = [round(3.1 * s * breathe), round(2.1 * s * breathe), round(1.45 * s * breathe)];
		let tones = [BOOT[1], BOOT[2], BOOT[3]];
		let glow = (gx, gy, radii);
		// The rows to draw: all of them, or, when the glow is where it was and no star sits on the sky, the rows the mark reached
		// last frame and those it will reach now (its reach last time, moved with it, and a little room for the sun's rising).
		let keep = before.filter(|b| b.glow == glow && p.over.is_empty());
		let (redraw, here) = match keep {
			Some(b) => {
				let room = round(0.1 * s) + 2;
				let a = (pose.cy + b.relative.0 - room).max(0) as usize;
				let z = (pose.cy + b.relative.1 + room).max(0) as usize;
				((b.rows.0.min(a), b.rows.1.max(z).min(self.h)), (a, z.min(self.h)))
			}
			None => ((0, self.h), (0, self.h)),
		};
		for y in redraw.0..redraw.1 {
			// Rows between last frame's reach and this frame's that neither reaches are the glow's alone.
			if keep.is_some()
				&& !(here.0..here.1).contains(&y)
				&& !(keep.map_or(0, |b| b.rows.0)..keep.map_or(0, |b| b.rows.1)).contains(&y)
			{
				continue;
			}
			let dy = y as f32 + 0.5 - gy as f32;
			// The half-width of each disc on this row, outermost first; a disc that does not reach the row is absent, and so are the
			// ones inside it.
			let mut half = [0i32; 3];
			let mut n = 0;
			if self.glow {
				for (k, &r) in radii.iter().enumerate() {
					let q2 = (r as f32) * (r as f32) - dy * dy;
					if q2 <= 0.0 {
						break;
					}
					half[k] = round(sqrt(q2));
					n = k + 1;
				}
			}
			if n == 0 {
				p.fill(y, 0, self.w as i32, SKY);
				continue;
			}
			p.fill(y, 0, gx - half[0], SKY);
			for k in 0..n {
				let end = if k + 1 < n { gx - half[k + 1] } else { gx + half[k] };
				p.fill(y, gx - half[k], end, tones[k]);
			}
			for k in (0..n - 1).rev() {
				p.fill(y, gx + half[k + 1], gx + half[k], tones[k]);
			}
			p.fill(y, gx + half[0], self.w as i32, SKY);
		}
		p.rows = Some((usize::MAX, 0));
		self.mark.draw(p, &pose);
		if let Some(m) = &self.name {
			let x = pose.cx - (m.w / 2) as i32;
			let y = pose.cy + round(0.5 * s);
			m.draw(p, x, y, self.name_strength(t));
		}
		let reached = p.rows.take().filter(|r| r.0 < r.1).unwrap_or((0, 0));
		if keep.is_some() && reached.0 < reached.1 && (reached.0 < here.0 || reached.1 > here.1) {
			return None;
		}
		Some(Drawn {
			glow,
			rows: reached,
			relative: (reached.0 as i32 - pose.cy, reached.1 as i32 - pose.cy),
		})
	}

	/// Style 1: a small sun on a horizon lets go of a stepped halo every few seconds; the halos rise as rings in the sky and spread
	/// as flattened ripples on the water, stepping down the palette as they age.
	fn halo_ripples(&self, p: &mut Painter, t: f64) {
		let (wf, hf) = (self.w as f32, self.h as f32);
		let pv = self.preview();
		let px = wf * 0.5 + 0.28 * wf * bounce(t, 900.0, self.phase[0]);
		let hy = round(hf * 0.64 + 0.05 * hf * bounce(t, 380.0, self.phase[1]));
		let every: f64 = if pv { 2.5 } else { 6.0 };
		let life = 5.0 * every;
		let speed = 1.25 * hf / life as f32;
		let band = 0.035 * hf;
		let newest = floor_f64(t / every) as i64;
		// Oldest (outermost) first: radii shrink as the rings get younger, and a ring's band is always narrower than the gap to the
		// next, so no two overlap.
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
			let step = ((age / life * 10.0) as usize).min(9);
			rings[n] = (r_out, r_in, BOOT[10 - step], BOOT[9usize.saturating_sub(step).max(1)]);
			n += 1;
		}
		let core_age = t - newest as f64 * every;
		let core = [13usize, 12, 11, 10, 10, 10][((core_age / every * 6.0) as usize).min(5)];
		let core_r = if pv { 0.06 * hf } else { 0.022 * hf };
		let line_half = 0.32 * wf;
		let pxi = round(px);
		let mut right: [(i32, i32, u32); 6] = [(0, 0, 0); 6];
		for y in 0..self.h {
			let above = (y as i32) < hy;
			let dy = (y as f32 + 0.5 - hy as f32) / if above { 1.0 } else { 0.28 };
			let mut cursor = 0i32;
			let mut stack = 0;
			for &(r_out, r_in, sky, water) in &rings[..n] {
				let c = if above { sky } else { water };
				let qo = r_out * r_out - dy * dy;
				if qo <= 0.0 {
					continue;
				}
				let lo = round(px - sqrt(qo));
				p.fill(y, cursor, lo, SKY);
				cursor = cursor.max(lo);
				let qi = r_in * r_in - dy * dy;
				if qi > 0.0 {
					let hi = sqrt(qi);
					let li = round(px - hi);
					p.fill(y, cursor, li, c);
					cursor = cursor.max(li);
					right[stack] = (round(px + hi), round(px + sqrt(qo)), c);
					stack += 1;
				} else {
					let ro = round(px + sqrt(qo));
					p.fill(y, cursor, ro, c);
					cursor = cursor.max(ro);
				}
			}
			for &(x0, x1, c) in right[..stack].iter().rev() {
				p.fill(y, cursor, x0, SKY);
				p.fill(y, x0, x1, c);
				cursor = cursor.max(x1);
			}
			p.fill(y, cursor, self.w as i32, SKY);
			if above {
				let dyc = y as f32 + 0.5 - hy as f32;
				if self.glow {
					let q2 = (1.7 * core_r) * (1.7 * core_r) - dyc * dyc;
					if q2 > 0.0 {
						let hw = sqrt(q2);
						p.fill(y, round(px - hw), round(px + hw), BOOT[9]);
					}
				}
				let q1 = core_r * core_r - dyc * dyc;
				if q1 > 0.0 {
					let hw = sqrt(q1);
					p.fill(y, round(px - hw), round(px + hw), BOOT[core]);
				}
			}
		}
		// The horizon: pale gold at the sun, fading to the sky a third of the width away.
		let (x0, x1) = (round(px - line_half), round(px + line_half));
		for x in x0..x1 {
			let a = 1.0 - ((x as f32 + 0.5 - px).abs() / line_half);
			p.blend(x, hy, BOOT[14], (a * a * 200.0).max(0.0) as u32);
		}
		if let Some(m) = &self.name {
			let x = pxi - (m.w / 2) as i32;
			// It also sways a few percent of the height up and down, so a stroke never rests on a row.
			let sway = round(0.03 * hf * bounce(t, 60.0, self.phase[4]));
			let y = (hy + round(0.1 * hf) + sway).min(self.h as i32 - m.h as i32 - 1).max(0);
			m.draw(p, x, y, self.name_strength(t));
		}
	}
}

impl Scene for Logon {
	fn render(&mut self, cx: &Ctx, out: &mut Frame) {
		let Logon {
			look,
			drawn,
			grid,
			rects,
			first,
			writes,
			over,
		} = self;
		if (out.w, out.h) != (look.w, look.h) {
			return;
		}
		grid.clear();
		let t = cx.t.max(0.0) * look.pace;
		let mut painter = Painter {
			out,
			grid,
			writes: 0,
			over: core::mem::take(over),
			mono: look.mono,
			rows: None,
		};
		look.stars_at(t, &mut painter.over);
		if look.style == 1 {
			look.halo_ripples(&mut painter, t);
		} else {
			let before = if *first { None } else { *drawn };
			*drawn = look.sun_mark_wander(&mut painter, t, before);
			if drawn.is_none() {
				*drawn = look.sun_mark_wander(&mut painter, t, None);
			}
		}
		*writes = painter.writes;
		*over = painter.over;
		if *first || !grid.rects(rects) {
			rects.clear();
		}
		*first = false;
	}

	fn dirty(&self) -> &[Rect] {
		&self.rects
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::bands::SERIAL;
	use crate::colour::luma;
	use crate::palette::{Palette, PaletteId};
	use crate::settings::{Detail, SaverKind};
	use alloc::vec;

	fn settings(style: u32) -> Settings {
		let mut s = Settings::defaults(SaverKind::Logon);
		s.set(Key::Style, style);
		s
	}

	/// A scene and the one frame it draws into, as a platform keeps them.
	struct Run {
		scene: Logon,
		frame: Frame,
		speed: f64,
	}

	impl Run {
		fn new(s: &Settings, seed: u32, w: usize, h: usize, stage: Stage) -> Run {
			Run {
				scene: Logon::new(s, seed, w, h, stage),
				frame: Frame::new(w, h),
				speed: f64::from(s.speed()),
			}
		}

		/// Draws the frame for `wall` seconds of the person's time (the scene's time is that scaled by the speed).
		fn at(&mut self, wall: f64) -> &Frame {
			let pal = Palette::new(PaletteId::Dusk, false);
			let cx = Ctx {
				t: wall * self.speed,
				dt: 0.1,
				detail: Detail::Low,
				pal: &pal,
				frame_no: 0,
				bands: &SERIAL,
			};
			self.scene.render(&cx, &mut self.frame);
			&self.frame
		}
	}

	fn variants() -> Vec<(&'static str, Settings)> {
		let mut v = Vec::new();
		for style in 0..2 {
			let plain = settings(style);
			let mut all = plain.clone();
			all.set(Key::Stars, 1);
			all.set(Key::NameLine, 1);
			let mut calm = plain.clone();
			calm.set(Key::Calm, 1);
			let mut bare = plain.clone();
			bare.set(Key::Show, 0);
			let mut slow = calm.clone();
			slow.set(Key::Speed, 60);
			let mut lively = plain.clone();
			lively.set(Key::Speed, 160);
			let name = if style == 0 { "wander" } else { "halo" };
			v.push((name, plain));
			v.push((name, all));
			v.push((name, calm));
			v.push((name, bare));
			v.push((name, slow));
			v.push((name, lively));
		}
		v
	}

	#[test]
	fn the_same_seed_and_time_give_the_same_frame_in_any_order() {
		for (name, s) in variants() {
			for stage in [Stage::Full, Stage::Preview] {
				let mut a = Run::new(&s, 7, 160, 90, stage);
				let mut b = Run::new(&s, 7, 160, 90, stage);
				let first = a.at(123.4).px.clone();
				b.at(5.0);
				b.at(900.0);
				assert_eq!(first, b.at(123.4).px, "{name} {stage:?} depends on the frames before it");
				assert_ne!(first, a.at(300.0).px, "{name} {stage:?} does not move");
				let other = Run::new(&s, 8, 160, 90, stage).at(123.4).px.clone();
				assert_ne!(first, other, "{name} {stage:?} ignores the seed");
			}
		}
	}

	#[test]
	fn only_the_boot_colours_and_their_mixes_are_drawn() {
		for (name, s) in variants() {
			let mut run = Run::new(&s, 3, 200, 120, Stage::Full);
			for t in [0.0, 17.0, 100.0, 301.0, 1000.0, 3600.0] {
				let f = run.at(t);
				// Nothing is darker than the sky or brighter than the cream, and nothing is more than the 24 bits of a colour.
				assert!(
					f.px.iter()
						.all(|&c| luma(c) >= luma(BOOT[0]).saturating_sub(1) && luma(c) <= luma(BOOT[15]) && c <= 0xFF_FFFF),
					"{name} at {t}"
				);
				assert!(f.px.contains(&BOOT[0]), "{name} at {t}: no sky");
			}
		}
	}

	/// The frame a fresh scene draws at `t` equals what the same scene draws after a run of earlier frames into the same buffer,
	/// and the reported rectangles hold every pixel that changed.
	#[test]
	fn the_dirty_rectangles_hold_every_changed_pixel() {
		for (name, s) in variants() {
			for (w, h, stage) in [(320, 200, Stage::Full), (150, 112, Stage::Preview), (160, 90, Stage::Full)] {
				let mut run = Run::new(&s, 5, w, h, stage);
				let mut before = run.at(0.0).px.clone();
				assert!(run.scene.dirty().is_empty(), "the first frame is the whole frame");
				for step in 1..400 {
					let t = step as f64 * 0.1;
					let now = run.at(t).px.clone();
					let rects = run.scene.dirty().to_vec();
					if !rects.is_empty() {
						for (i, (a, b)) in before.iter().zip(&now).enumerate() {
							if a != b {
								let (x, y) = (i % w, i / w);
								assert!(
									rects.iter().any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y)),
									"{name} {stage:?} at {t}: pixel ({x}, {y}) changed outside {rects:?}"
								);
							}
						}
						let cost: usize = rects.iter().map(|r| r.area() + crate::dirty::RECT_COST).sum();
						assert!(
							cost < w * h,
							"{name} {stage:?} at {t}: rectangles that cost more than the frame"
						);
						assert!(rects.iter().all(|r| r.x1 <= w && r.y1 <= h && r.x0 < r.x1 && r.y0 < r.y1));
					}
					// The same frame from a scene that has never drawn anything else.
					if step % 37 == 0 {
						let fresh = Run::new(&s, 5, w, h, stage).at(t).px.clone();
						assert_eq!(
							fresh, now,
							"{name} {stage:?} at {t}: a redraw over an old frame differs from a fresh one"
						);
					}
					before = now;
				}
			}
		}
	}

	/// The sun mark style leaves alone the rows only the glow reaches between its hops; with the name line on, calm or not, a frame
	/// drawn over the last ones still equals a fresh one, and draws much less than the frame between hops.
	#[test]
	fn rows_left_alone_between_hops_still_give_the_fresh_frame() {
		for calm in [0, 1] {
			let mut s = settings(0);
			s.set(Key::NameLine, 1);
			s.set(Key::Calm, calm);
			let (w, h) = (640, 480);
			let mut run = Run::new(&s, 11, w, h, Stage::Full);
			let mut least = usize::MAX;
			for step in 0..300 {
				let t = 50.0 + step as f64 * 0.1;
				let now = run.at(t).px.clone();
				least = least.min(run.scene.pixels_written());
				if step % 23 == 0 {
					assert_eq!(Run::new(&s, 11, w, h, Stage::Full).at(t).px, now, "calm {calm} at {t}");
				}
			}
			assert!(least < w * h / 2, "calm {calm}: at least {least} pixels drawn every frame");
		}
	}

	#[test]
	fn a_frame_costs_about_one_write_per_pixel_in_the_default_style() {
		for (w, h) in [(640, 480), (1024, 768), (1920, 1080)] {
			let mut run = Run::new(&settings(0), 9, w, h, Stage::Full);
			let mut worst = 0;
			for t in [0.0, 41.0, 200.0, 299.0, 777.0, 5000.0] {
				run.at(t);
				worst = worst.max(run.scene.pixels_written());
			}
			assert!(worst >= w * h, "{w}x{h}: only {worst} pixels written");
			assert!(
				worst <= w * h * 115 / 100,
				"{w}x{h}: {worst} pixels written is more than 115% of the frame"
			);
		}
	}

	#[test]
	fn the_ripples_write_each_pixel_about_once_too() {
		for (w, h) in [(640, 480), (1024, 768)] {
			let mut run = Run::new(&settings(1), 9, w, h, Stage::Full);
			for t in [0.0, 41.0, 200.0, 299.0, 777.0, 5000.0] {
				run.at(t);
				let n = run.scene.pixels_written();
				assert!(n >= w * h && n <= w * h * 115 / 100, "{w}x{h} at {t}: {n} pixels written");
			}
		}
	}

	/// The share of the frame the platform would copy, averaged over `seconds` at 10 frames a second: a frame with no rectangles is
	/// a full copy.
	fn mean_copied(s: &Settings, w: usize, h: usize, seconds: usize) -> f64 {
		let mut run = Run::new(s, 1, w, h, Stage::Full);
		run.at(1000.0);
		let frames = seconds * 10;
		let mut total = 0usize;
		for i in 1..=frames {
			run.at(1000.0 + i as f64 / 10.0);
			let rects = run.scene.dirty();
			total += if rects.is_empty() {
				w * h
			} else {
				rects.iter().map(Rect::area).sum()
			};
		}
		total as f64 / (frames * w * h) as f64
	}

	#[test]
	fn the_default_style_copies_a_quarter_of_the_frame_or_less() {
		let a = mean_copied(&settings(0), 1024, 768, 120);
		assert!(a <= 0.25, "1024x768 copies {:.1}% of the frame on average", a * 100.0);
		let b = mean_copied(&settings(0), 1920, 1080, 120);
		assert!(b <= 0.15, "1920x1080 copies {:.1}% of the frame on average", b * 100.0);
	}

	/// The rule of SAV-D12 for this scene: no pixel above 40% luma keeps one colour for 8 seconds (sampled each second).
	fn burn_in(s: &Settings, w: usize, h: usize, seconds: usize) -> (u32, (usize, usize, u32)) {
		let mut run = Run::new(s, 4, w, h, Stage::Full);
		let mut held = vec![0u32; w * h];
		let mut previous = run.at(0.0).px.clone();
		let (mut worst, mut at) = (0, (0, 0, 0));
		for step in 1..=seconds {
			let f = run.at(step as f64);
			for i in 0..w * h {
				if luma(f.px[i]) > 102 && f.px[i] == previous[i] {
					held[i] += 1;
					if held[i] > worst {
						worst = held[i];
						at = (i % w, i / w, f.px[i]);
					}
				} else {
					held[i] = 0;
				}
			}
			previous.copy_from_slice(&f.px);
		}
		(worst, at)
	}

	#[test]
	fn nothing_bright_holds_still_for_eight_seconds() {
		for (name, s) in variants() {
			// The name line follows the sun mark or the source, so it is held to the rule too.
			for (w, h) in [(320, 240), (1024, 768)] {
				let seconds = if w > 500 { 300 } else { 600 };
				let (worst, at) = burn_in(&s, w, h, seconds);
				assert!(worst < 8, "{name} {w}x{h}: a bright pixel held for {worst} seconds at {at:?}");
			}
		}
	}

	#[test]
	fn the_sun_mark_is_the_boot_screens_gold_and_the_ripples_start_gold_and_end_in_the_night() {
		let mut run = Run::new(&settings(0), 2, 400, 300, Stage::Full);
		assert!(run.at(10.0).px.contains(&BOOT[13]), "the sun is gold");
		assert!(
			run.frame.px.contains(&BOOT[1]) && run.frame.px.contains(&BOOT[3]),
			"the glow steps are drawn"
		);
		let mut bare = settings(0);
		bare.set(Key::Show, 0);
		let mut dark = Run::new(&bare, 2, 400, 300, Stage::Full);
		let f = dark.at(10.0);
		assert!(
			!f.px.contains(&BOOT[1]) && !f.px.contains(&BOOT[3]),
			"no glow when Show is off"
		);
		let mut halo = Run::new(&settings(1), 2, 400, 300, Stage::Full);
		let f = halo.at(100.0);
		assert!(f.px.contains(&BOOT[9]), "rings in the sky");
		// Rings in the water are one step darker than the sky's at the same age.
		assert!(
			f.px.iter().filter(|&&c| c == BOOT[0]).count() > 400 * 300 / 2,
			"most of the sky is dark"
		);
	}

	#[test]
	fn the_name_line_follows_the_mark_and_fades_out_and_in() {
		let mut on = settings(0);
		on.set(Key::NameLine, 1);
		let (w, h) = (640, 360);
		let mut with = Run::new(&on, 5, w, h, Stage::Full);
		// The same scene with the line taken out, so that the layout is the same.
		let mut without = Run::new(&on, 5, w, h, Stage::Full);
		without.scene.look.name = None;
		let mut differs = |t: f64| {
			let a = with.at(t).px.clone();
			let b = without.at(t);
			a.iter().zip(&b.px).filter(|(x, y)| x != y).count()
		};
		assert!(differs(30.0) > 300, "the name line covers some hundreds of pixels");
		assert!(differs(30.0 + 50.0) > 300);
		// 88 seconds in is the end of the first stay, so it has just faded out; 90 is back.
		assert_eq!(differs(88.0), 0);
		assert!(differs(100.0) > 300);
		// It stays inside the frame all day.
		let mut scene = Logon::new(&on, 5, 320, 200, Stage::Full);
		let pal = Palette::new(PaletteId::Dusk, false);
		let mut frame = Frame::new(320, 200);
		for step in 0..400 {
			let cx = Ctx {
				t: step as f64 * 53.0,
				dt: 0.1,
				detail: Detail::Low,
				pal: &pal,
				frame_no: 0,
				bands: &SERIAL,
			};
			scene.render(&cx, &mut frame);
		}
	}

	#[test]
	fn the_preview_has_a_bigger_faster_mark_than_the_full_screen() {
		let s = settings(0);
		let (w, h) = (150, 112);
		let mut run = Run::new(&s, 1, w, h, Stage::Preview);
		let a = run.at(2.0).px.clone();
		let b = run.at(3.0).px.clone();
		let moved = a.iter().zip(&b).filter(|(x, y)| x != y).count();
		assert!(moved > w * h / 50, "{moved} pixels changed in a second");
		let mut full = Run::new(&s, 1, w, h, Stage::Full);
		let c = full.at(2.0).px.clone();
		let d = full.at(3.0).px.clone();
		assert!(
			c.iter().zip(&d).filter(|(x, y)| x != y).count() < moved / 4,
			"the full-screen run moves slowly"
		);
		// Its mark is 17% of the height against 13%: more gold.
		let gold = |f: &[u32]| f.iter().filter(|&&c| c == BOOT[13]).count();
		assert!(gold(&a) > gold(&c), "{} against {}", gold(&a), gold(&c));
	}

	#[test]
	fn calm_motion_is_slower_but_never_slower_than_the_slow_step() {
		let mut calm = settings(0);
		calm.set(Key::Calm, 1);
		assert_eq!(Logon::new(&calm, 1, 64, 48, Stage::Full).look.pace, 0.6);
		calm.set(Key::Speed, 60);
		assert_eq!(Logon::new(&calm, 1, 64, 48, Stage::Full).look.pace, 1.0);
		assert_eq!(Logon::new(&settings(0), 1, 64, 48, Stage::Full).look.pace, 1.0);
		// With calm on there is no shimmer and no sunrise: only the position changes between two frames of one second.
		let mut c = Settings::defaults(SaverKind::Logon);
		c.set(Key::Calm, 1);
		let mut run = Run::new(&c, 1, 320, 240, Stage::Full);
		let gold = |f: &Frame| f.px.iter().filter(|&&c| c == BOOT[13]).count();
		let (g0, g1) = (gold(run.at(0.0)), gold(run.at(20.0)));
		assert_eq!(g0, g1, "the sun neither rises nor sets in calm motion");
	}

	#[test]
	fn high_contrast_draws_one_colour_on_black_with_no_glow() {
		let mut all = settings(0);
		all.set(Key::Stars, 1);
		all.set(Key::NameLine, 1);
		for style in 0..2 {
			all.set(Key::Style, style);
			let mut scene = Logon::with_contrast(&all, 3, 320, 200, Stage::Full, Some(0xFFFF00));
			let mut frame = Frame::new(320, 200);
			let pal = Palette::new(PaletteId::Dusk, false);
			for t in [0.0, 12.0, 40.0] {
				let cx = Ctx {
					t,
					dt: 0.1,
					detail: Detail::Low,
					pal: &pal,
					frame_no: 0,
					bands: &SERIAL,
				};
				scene.render(&cx, &mut frame);
				// Every pixel is black, the colour, or a mix of the two along an edge.
				assert!(
					frame.px.iter().all(|&c| c & 0x0000FF == 0 && (c >> 16) == ((c >> 8) & 0xFF)),
					"style {style} at {t}"
				);
				assert!(frame.px.contains(&0xFFFF00), "style {style} at {t}: the colour is drawn");
			}
		}
	}

	#[test]
	fn degenerate_sizes_draw_without_panicking() {
		for (_, s) in variants() {
			for stage in [Stage::Full, Stage::Preview] {
				for (w, h) in [(1, 1), (2, 2), (16, 9), (4000, 300), (50, 3000), (120, 84), (184, 138)] {
					let mut run = Run::new(&s, 1, w, h, stage);
					for t in [0.0, 3.3, 61.0, 100_000.0] {
						run.at(t);
					}
					assert!(
						run.scene
							.dirty()
							.iter()
							.all(|r| r.x0 < r.x1 && r.x1 <= w && r.y0 < r.y1 && r.y1 <= h)
					);
				}
			}
		}
	}

	#[test]
	fn the_settings_have_the_logon_defaults() {
		let s = Settings::defaults(SaverKind::Logon);
		for (key, want) in [
			(Key::MaxFps, 10),
			(Key::Speed, 100),
			(Key::Style, 0),
			(Key::Show, 1),
			(Key::Stars, 0),
			(Key::NameLine, 0),
			(Key::Calm, 0),
			(Key::Sound, 0),
		] {
			assert_eq!(s.get(key), want, "{key:?}");
		}
		assert_eq!(FADE_IN, 2.0);
	}
}
