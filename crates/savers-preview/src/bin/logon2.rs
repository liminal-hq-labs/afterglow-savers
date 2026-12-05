// Design study tool: renders and measures the logon saver concepts A to E (and today's scene, L). Not shipped.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::path::PathBuf;
use std::time::Instant;

use savers_core::bands::SERIAL;
use savers_core::colour::luma;
use savers_core::frame::Frame;
use savers_core::palette::{Palette, PaletteId};
use savers_core::scene::{Ctx, Scene};
use savers_core::scenes::logon::Logon;
use savers_core::scenes::logon2::{Concept, Logon2, Stage};
use savers_core::settings::{Detail, SaverKind, Settings};

#[path = "../png.rs"]
mod png;

struct Opts {
	command: String,
	concept: String,
	stage: Stage,
	size: (usize, usize),
	seed: u32,
	times: Vec<f64>,
	out: PathBuf,
	seconds: f64,
	fps: f64,
	fast: bool,
}

fn parse() -> Opts {
	let mut a = std::env::args().skip(1);
	let mut o = Opts {
		command: a.next().unwrap_or_default(),
		concept: "A".into(),
		stage: Stage::Full,
		size: (1024, 768),
		seed: 1,
		times: vec![2.0, 9.0, 16.0, 23.0, 30.0],
		out: PathBuf::from("out"),
		seconds: 120.0,
		fps: 10.0,
		fast: false,
	};
	while let Some(k) = a.next() {
		let v = a.next().unwrap_or_default();
		match k.as_str() {
			"--concept" => o.concept = v,
			"--stage" => o.stage = if v == "preview" { Stage::Preview } else { Stage::Full },
			"--size" => {
				let (w, h) = v.split_once('x').expect("WxH");
				o.size = (w.parse().unwrap(), h.parse().unwrap());
			}
			"--seed" => o.seed = v.parse().unwrap(),
			"--times" => o.times = v.split(',').map(|x| x.parse().unwrap()).collect(),
			"--out" => o.out = PathBuf::from(v),
			"--seconds" => o.seconds = v.parse().unwrap(),
			"--fps" => o.fps = v.parse().unwrap(),
			"--fast" => o.fast = v == "1",
			_ => panic!("unknown option {k}"),
		}
	}
	o
}

fn make(o: &Opts) -> Box<dyn Scene> {
	let (w, h) = o.size;
	if o.concept == "L" {
		return Box::new(Logon::new(&Settings::defaults(SaverKind::Logon), o.seed, w, h));
	}
	let c = Concept::from_letter(&o.concept).expect("concept A to E or L");
	let mut s = Logon2::new(&Settings::defaults(SaverKind::Logon), c, o.stage, o.seed, w, h);
	s.set_fast(o.fast);
	Box::new(s)
}

fn draw(scene: &mut dyn Scene, t: f64, f: &mut Frame) {
	let pal = Palette::new(PaletteId::Dusk, false);
	let cx = Ctx {
		t,
		dt: 0.1,
		detail: Detail::Low,
		pal: &pal,
		frame_no: 1,
		bands: &SERIAL,
	};
	scene.render(&cx, f);
}

fn main() {
	let o = parse();
	let (w, h) = o.size;
	let mut scene = make(&o);
	let mut f = Frame::new(w, h);
	match o.command.as_str() {
		"frames" => {
			std::fs::create_dir_all(&o.out).unwrap();
			for &t in &o.times {
				draw(scene.as_mut(), t, &mut f);
				let stage = if o.stage == Stage::Preview { "preview" } else { "full" };
				let p = o.out.join(format!("{}-{}-{}x{}-t{:05.1}.png", o.concept, stage, w, h, t));
				png::write(&p, w, h, &f.px).unwrap();
				println!("{}", p.display());
			}
		}
		"bench" => {
			// Frame time, changed pixels and the area of changed 32 x 32 tiles, stepping at --fps for --seconds.
			let n = (o.seconds * o.fps) as usize;
			let mut prev = Frame::new(w, h);
			draw(scene.as_mut(), 0.0, &mut prev);
			let (tw, th) = (w.div_ceil(32), h.div_ceil(32));
			let mut times: Vec<f64> = Vec::with_capacity(n);
			let (mut changed_sum, mut changed_max, mut tiles_sum, mut tiles_max, mut rows_sum) =
				(0usize, 0usize, 0usize, 0usize, 0usize);
			for i in 1..=n {
				let t = i as f64 / o.fps;
				let start = Instant::now();
				draw(scene.as_mut(), t, &mut f);
				times.push(start.elapsed().as_secs_f64());
				let mut changed = 0;
				let mut tiles = vec![false; tw * th];
				let mut rows = 0;
				for y in 0..h {
					let mut row_changed = false;
					for x in 0..w {
						let i = y * w + x;
						if f.px[i] != prev.px[i] {
							changed += 1;
							tiles[(y / 32) * tw + x / 32] = true;
							row_changed = true;
						}
					}
					rows += row_changed as usize;
				}
				let tile_px = tiles.iter().filter(|&&b| b).count() * 1024;
				changed_sum += changed;
				changed_max = changed_max.max(changed);
				tiles_sum += tile_px;
				tiles_max = tiles_max.max(tile_px);
				rows_sum += rows;
				std::mem::swap(&mut f, &mut prev);
			}
			// Burn-in: one frame a second for 300 s; the longest a pixel keeps the same colour above 40% luma.
			let mut held = vec![0u32; w * h];
			let mut last = Frame::new(w, h);
			draw(scene.as_mut(), 1000.0, &mut last);
			let mut worst = 0;
			let mut at = (0, 0, 0u32);
			let mut cur = Frame::new(w, h);
			let mut lit_sum = 0f64;
			for s in 1..=300 {
				draw(scene.as_mut(), 1000.0 + s as f64, &mut cur);
				let mut lsum = 0u64;
				for i in 0..w * h {
					lsum += luma(cur.px[i]) as u64;
					if luma(cur.px[i]) > 102 && cur.px[i] == last.px[i] {
						held[i] += 1;
						if held[i] > worst {
							worst = held[i];
							at = (i % w, i / w, cur.px[i]);
						}
					} else {
						held[i] = 0;
					}
				}
				lit_sum += lsum as f64 / (w * h) as f64 / 255.0;
				std::mem::swap(&mut cur, &mut last);
			}
			let px = (w * h) as f64;
			println!(
				"{} {}x{} render_us={:.0} changed_avg={:.1}% changed_max={:.1}% tiles_avg={:.1}% tiles_max={:.1}% rows_avg={:.1}% burn_in_max_hold_s={} mean_luma={:.1}% worst_at={:?}",
				o.concept,
				w,
				h,
				{
					times.sort_by(|a, b| a.partial_cmp(b).unwrap());
					times[n / 2] * 1e6
				},
				changed_sum as f64 / n as f64 / px * 100.0,
				changed_max as f64 / px * 100.0,
				tiles_sum as f64 / n as f64 / px * 100.0,
				tiles_max as f64 / px * 100.0,
				rows_sum as f64 / n as f64 / h as f64 * 100.0,
				worst,
				lit_sum / 300.0 * 100.0,
				at
			);
		}
		_ => eprintln!(
			"usage: logon2 frames|bench --concept A..E|L [--stage full|preview] [--size WxH] [--seed N] [--times a,b] [--out DIR] [--seconds S] [--fps F]"
		),
	}
}
