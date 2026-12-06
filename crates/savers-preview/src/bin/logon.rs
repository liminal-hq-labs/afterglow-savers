// Renders and measures the logon saver's two styles: PNG frames at chosen times, and the cost of a frame (render time, rectangles
// to copy, burn-in), with an estimate for a KVM guest.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use savers_core::bands::SERIAL;
use savers_core::colour::luma;
use savers_core::dirty::DirtyRows;
use savers_core::frame::Frame;
use savers_core::palette::{Palette, PaletteId};
use savers_core::scene::{Ctx, Rect, Scene};
use savers_core::scenes::logon::{Logon, Stage};
use savers_core::settings::{Detail, SaverKind, Settings, fields};

#[path = "../png.rs"]
mod png;

const USAGE: &str = "\
usage: logon frames|cost [options]

  frames   write PNG frames at --times into --out
  cost     time a frame, count what a platform would copy, and test the burn-in rule

options:
  --style N          0 sun mark wander (default), 1 halo ripples
  --stage S          full (default) or preview
  --size WxH         the frame size (default 1024x768)
  --seed N           the seed (default 1)
  --set NAME=VALUE   any registry value of the saver: Speed, Show, Stars, NameLine, Calm, MaxFps (repeatable)
  --times A,B,C      frames: scene seconds (default 2,9.5,30,300)
  --out DIR          frames: where the files go (default logon-frames)
  --seconds S        cost: how long to step (default 120)
  --fps N            cost: steps a second (default 10)
";

struct Opts {
	command: String,
	settings: Settings,
	stage: Stage,
	size: (usize, usize),
	seed: u32,
	times: Vec<f64>,
	out: PathBuf,
	seconds: f64,
	fps: f64,
}

fn parse() -> Result<Opts, String> {
	let mut args = std::env::args().skip(1);
	let mut o = Opts {
		command: args.next().ok_or("no command")?,
		settings: Settings::defaults(SaverKind::Logon),
		stage: Stage::Full,
		size: (1024, 768),
		seed: 1,
		times: vec![2.0, 9.5, 30.0, 300.0],
		out: PathBuf::from("logon-frames"),
		seconds: 120.0,
		fps: 10.0,
	};
	while let Some(key) = args.next() {
		let value = args.next().ok_or(format!("{key} needs a value"))?;
		let number = |v: &str| v.parse::<f64>().map_err(|_| format!("{key}: {v} is not a number"));
		match key.as_str() {
			"--style" => o.set("Style", number(&value)? as u32)?,
			"--stage" => o.stage = if value == "preview" { Stage::Preview } else { Stage::Full },
			"--size" => {
				let (w, h) = value.split_once('x').ok_or("--size wants WxH")?;
				o.size = (
					w.parse().map_err(|_| "bad width".to_string())?,
					h.parse().map_err(|_| "bad height".to_string())?,
				);
			}
			"--seed" => o.seed = number(&value)? as u32,
			"--set" => {
				let (name, v) = value.split_once('=').ok_or("--set wants NAME=VALUE")?;
				o.set(name, number(v)? as u32)?;
			}
			"--times" => {
				o.times = value
					.split(',')
					.map(|v| v.parse::<f64>().map_err(|_| format!("bad time {v}")))
					.collect::<Result<_, _>>()?;
			}
			"--out" => o.out = PathBuf::from(value),
			"--seconds" => o.seconds = number(&value)?,
			"--fps" => o.fps = number(&value)?,
			_ => return Err(format!("unknown option {key}")),
		}
	}
	Ok(o)
}

impl Opts {
	fn set(&mut self, name: &str, value: u32) -> Result<(), String> {
		let field = fields(SaverKind::Logon)
			.find(|f| f.name.eq_ignore_ascii_case(name))
			.ok_or(format!("the logon saver has no value {name}"))?;
		self.settings.set(field.key, value);
		Ok(())
	}

	fn scene(&self) -> Logon {
		Logon::new(&self.settings, self.seed, self.size.0, self.size.1, self.stage)
	}
}

fn draw(scene: &mut Logon, speed: f32, wall: f64, frame: &mut Frame) {
	let pal = Palette::new(PaletteId::Dusk, false);
	let cx = Ctx {
		t: wall * f64::from(speed),
		dt: 0.1,
		detail: Detail::Low,
		pal: &pal,
		frame_no: 1,
		bands: &SERIAL,
	};
	scene.render(&cx, frame);
}

fn main() -> ExitCode {
	let o = match parse() {
		Ok(o) => o,
		Err(e) => {
			eprintln!("{e}\n{USAGE}");
			return ExitCode::from(2);
		}
	};
	let (w, h) = o.size;
	let speed = o.settings.speed();
	match o.command.as_str() {
		"frames" => {
			std::fs::create_dir_all(&o.out).expect("make the output folder");
			let mut scene = o.scene();
			let mut frame = Frame::new(w, h);
			for &t in &o.times {
				draw(&mut scene, speed, t / f64::from(speed), &mut frame);
				let path = o.out.join(format!("t{t:07.1}-{w}x{h}.png"));
				png::write(&path, w, h, &frame.px).expect("write the frame");
				println!("{}", path.display());
			}
		}
		"cost" => cost(&o),
		_ => {
			eprint!("{USAGE}");
			return ExitCode::from(2);
		}
	}
	ExitCode::SUCCESS
}

fn cost(o: &Opts) {
	let (w, h) = o.size;
	let speed = o.settings.speed();
	let start = Instant::now();
	let mut scene = o.scene();
	let startup = start.elapsed().as_secs_f64() * 1000.0;
	let mut frame = Frame::new(w, h);
	draw(&mut scene, speed, 1000.0, &mut frame);
	let steps = (o.seconds * o.fps) as usize;
	let mut times = Vec::with_capacity(steps);
	let (mut copied, mut copied_max, mut rect_sum, mut whole) = (0usize, 0usize, 0usize, 0usize);
	let mut previous = frame.px.clone();
	let (mut changed, mut changed_max) = (0usize, 0usize);
	let mut writes_max = 0;
	let mut refine = DirtyRows::new(w, h);
	let mut rects = Vec::new();
	for i in 1..=steps {
		let t = 1000.0 + i as f64 / o.fps;
		let begin = Instant::now();
		draw(&mut scene, speed, t, &mut frame);
		times.push(begin.elapsed().as_secs_f64());
		writes_max = writes_max.max(scene.pixels_written());
		// The platform looks only inside the scene's rectangles (or the whole frame) and copies what differs from what it last showed.
		let whole_rect = [Rect {
			x0: 0,
			y0: 0,
			x1: w,
			y1: h,
		}];
		let look: &[Rect] = if scene.dirty().is_empty() {
			&whole_rect
		} else {
			scene.dirty()
		};
		for r in look {
			for y in r.y0..r.y1 {
				let row = y * w;
				refine.mark_changes(y, r.x0, &frame.px[row + r.x0..row + r.x1], &previous[row + r.x0..row + r.x1]);
			}
		}
		let ok = refine.rects(&mut rects);
		refine.clear();
		let area = if !ok {
			whole += 1;
			w * h
		} else {
			rect_sum += rects.len();
			rects.iter().map(|r| r.area()).sum()
		};
		copied += area;
		copied_max = copied_max.max(area);
		let n = frame.px.iter().zip(&previous).filter(|(a, b)| a != b).count();
		changed += n;
		changed_max = changed_max.max(n);
		previous.copy_from_slice(&frame.px);
	}
	times.sort_by(|a, b| a.partial_cmp(b).expect("times compare"));
	let median = times[times.len() / 2] * 1e6;
	let p95 = times[times.len() * 95 / 100] * 1e6;
	let px = (w * h) as f64;
	// ReactOS writes its frame buffer uncached: in a KVM guest a pixel copied to the screen costs about 88 ns and a rectangle about
	// 1 us more, and the guest draws about as fast as the host (`logontime.exe`, SAV-D106).
	let guest_ms = |area: f64, rects: f64| median / 1000.0 + area * 88e-6 + rects * 1e-3;
	let n = steps as f64;
	let rects_mean = rect_sum as f64 / (steps - whole).max(1) as f64;
	let mean_area = copied as f64 / n;
	let guest = guest_ms(mean_area, rects_mean * (1.0 - whole as f64 / n));
	let full = guest_ms(px, 0.0);
	// Burn-in: one frame a second for 300 s; the longest a pixel keeps the same colour above 40% luma.
	let mut burn = o.scene();
	let mut held = vec![0u32; w * h];
	let mut last = Frame::new(w, h);
	draw(&mut burn, speed, 5000.0, &mut last);
	let mut cur = Frame::new(w, h);
	let (mut worst, mut at) = (0u32, (0usize, 0usize, 0u32));
	let mut lit = 0f64;
	for s in 1..=300 {
		draw(&mut burn, speed, 5000.0 + f64::from(s), &mut cur);
		let mut sum = 0u64;
		for (i, count) in held.iter_mut().enumerate() {
			sum += u64::from(luma(cur.px[i]));
			if luma(cur.px[i]) > 102 && cur.px[i] == last.px[i] {
				*count += 1;
				if *count > worst {
					worst = *count;
					at = (i % w, i / w, cur.px[i]);
				}
			} else {
				*count = 0;
			}
		}
		lit += sum as f64 / px / 255.0;
		std::mem::swap(&mut cur, &mut last);
	}
	let share = |ms: f64| ms * o.fps / 10.0;
	println!(
		"{w}x{h} {:?} style={} start_ms={startup:.2} render_us median={median:.0} p95={p95:.0} writes_max={:.1}% changed_px mean={:.1}% max={:.1}% copied mean={:.1}% max={:.1}% rects_mean={rects_mean:.1} whole_frames={:.0}% guest_ms={guest:.2} (full copy {full:.2}) core_at_{}fps={:.2}% (full {:.2}%) burn_in_hold_s={worst} at {at:?} mean_luma={:.1}%",
		o.stage,
		o.settings.get(savers_core::settings::Key::Style),
		writes_max as f64 / px * 100.0,
		changed as f64 / n / px * 100.0,
		changed_max as f64 / px * 100.0,
		mean_area / px * 100.0,
		copied_max as f64 / px * 100.0,
		whole as f64 / n * 100.0,
		o.fps,
		share(guest),
		share(full),
		lit / 300.0 * 100.0,
	);
}
