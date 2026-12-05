// Golden frames of the logon saver's two styles and two stages, at the sizes the plan names (SAV-D94, SAV-D98).
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A golden is an FNV-1a 64-bit hash of the frame a scene draws at a time, seed 1. The hashes are for the host build only (SAV-D6).
//! After a deliberate change of look, run with `SAVERS_UPDATE_GOLDEN=1`, look at the frames with `logon frames`, and say so in the
//! commit.

use std::fmt::Write;
use std::path::PathBuf;

use savers_core::bands::SERIAL;
use savers_core::frame::Frame;
use savers_core::palette::{Palette, PaletteId};
use savers_core::scene::{Ctx, Scene};
use savers_core::scenes::logon::{Logon, Stage};
use savers_core::settings::{Detail, Key, SaverKind, Settings};

const TIMES: [f64; 4] = [0.0, 9.5, 300.0, 3600.0];

fn fnv(px: &[u32]) -> u64 {
	let mut h = 0xCBF2_9CE4_8422_2325u64;
	for &p in px {
		for b in p.to_le_bytes() {
			h ^= u64::from(b);
			h = h.wrapping_mul(0x0100_0000_01B3);
		}
	}
	h
}

fn hashes(label: &str, s: &Settings, stage: Stage, w: usize, h: usize, out: &mut String) {
	let mut scene = Logon::new(s, 1, w, h, stage);
	let mut frame = Frame::new(w, h);
	let pal = Palette::new(PaletteId::Dusk, false);
	let mut line = format!("{label} {stage:?} {w}x{h}");
	for t in TIMES {
		let cx = Ctx {
			t: t * f64::from(s.speed()),
			dt: 0.1,
			detail: Detail::Low,
			pal: &pal,
			frame_no: 0,
			bands: &SERIAL,
		};
		scene.render(&cx, &mut frame);
		write!(line, " {:016x}", fnv(&frame.px)).expect("write to a string");
	}
	writeln!(out, "{line}").expect("write to a string");
}

#[test]
fn golden_logon_frames() {
	let base = |style: u32| {
		let mut s = Settings::defaults(SaverKind::Logon);
		s.set(Key::Style, style);
		s
	};
	let mut got = String::new();
	for (name, style) in [("wander", 0), ("ripples", 1)] {
		for (w, h) in [(1024, 768), (1920, 1080)] {
			hashes(name, &base(style), Stage::Full, w, h, &mut got);
		}
		for (w, h) in [(150, 112), (120, 84), (184, 138)] {
			hashes(name, &base(style), Stage::Preview, w, h, &mut got);
		}
		// The options, at the size of the settings dialog's pane and at 1024 x 768.
		for (w, h, stage) in [(1024, 768, Stage::Full), (150, 112, Stage::Preview)] {
			let mut bare = base(style);
			bare.set(Key::Show, 0);
			hashes(&format!("{name}-show0"), &bare, stage, w, h, &mut got);
			let mut stars = base(style);
			stars.set(Key::Stars, 1);
			hashes(&format!("{name}-stars"), &stars, stage, w, h, &mut got);
			let mut calm = base(style);
			calm.set(Key::Calm, 1);
			hashes(&format!("{name}-calm"), &calm, stage, w, h, &mut got);
			let mut named = base(style);
			named.set(Key::NameLine, 1);
			hashes(&format!("{name}-name"), &named, stage, w, h, &mut got);
			let mut slow = base(style);
			slow.set(Key::Speed, 60);
			hashes(&format!("{name}-slow"), &slow, stage, w, h, &mut got);
		}
	}
	let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/logon_v2.txt");
	if std::env::var_os("SAVERS_UPDATE_GOLDEN").is_some() {
		std::fs::write(&path, &got).expect("write the golden file");
	} else {
		let want = std::fs::read_to_string(&path).unwrap_or_default();
		assert_eq!(
			got, want,
			"the logon frames changed; look at them with `logon frames`, then SAVERS_UPDATE_GOLDEN=1"
		);
	}
}
