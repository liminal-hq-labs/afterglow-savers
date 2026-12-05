// A test program for the ReactOS guest: splits the logon saver's frame into its parts and times each at the screen's own size, then
// runs the shell's frame loop at its cap and counts what a second of it costs. Writes `C:\LOGTIME.TXT`. Not a shipped file; it is
// copied into a guest by hand or by `scripts/guest/`. Exit code 0 when the file was written.
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What it writes, one `key value` line each, times in microseconds:
//!
//! - the screen: its size, colour depth and planes;
//! - `render_*`: the scene's own drawing, each style, with the share of the frame its rectangles cover;
//! - `copy_*`: one whole frame copied to the screen by each route (`BitBlt` from a 32-bit DIB section as the shell does, from a 24-bit,
//!   16-bit and 8-bit DIB section, from a bitmap in the screen's own format, `SetDIBitsToDevice` and `StretchDIBits` at one to one),
//!   the cost of filling the DIB section from the frame, and the cost of a `BitBlt` call for a 32 × 32 square;
//! - `loop_*`: the shell's loop, each style, at its 10 frames a second for ten seconds: frames, the time in drawing, copying and
//!   waiting, the longest frame, and the process's CPU time against the wall clock.

#![no_std]
#![no_main]
#![allow(non_snake_case, clippy::upper_case_acronyms)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_void;

use afterglow_win32::{ExitProcess, Presenter, Show};
use savers_core::bands::SERIAL;
use savers_core::frame::Frame;
use savers_core::palette::{Palette, PaletteId};
use savers_core::scene::{Ctx, Scene};
use savers_core::scenes::logon::{BOOT, Logon, Stage};
use savers_core::settings::{Detail, Key, SaverKind, Settings};

type Handle = *mut c_void;

#[repr(C)]
struct Header {
	size: u32,
	width: i32,
	height: i32,
	planes: u16,
	bit_count: u16,
	compression: u32,
	size_image: u32,
	x_pels: i32,
	y_pels: i32,
	used: u32,
	important: u32,
}

/// A header with room for three masks or a 256-entry colour table.
#[repr(C)]
struct Info {
	header: Header,
	colours: [u32; 256],
}

#[repr(C)]
struct FileTime {
	low: u32,
	high: u32,
}

#[cfg_attr(
	target_arch = "x86",
	link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated")
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
	fn CreateFileA(
		name: *const u8,
		access: u32,
		share: u32,
		security: *const c_void,
		disposition: u32,
		flags: u32,
		template: Handle,
	) -> Handle;
	fn WriteFile(file: Handle, data: *const u8, length: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
	fn CloseHandle(handle: Handle) -> i32;
	fn QueryPerformanceCounter(count: *mut i64) -> i32;
	fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
	fn GetTickCount() -> u32;
	fn GetCurrentProcess() -> Handle;
	fn GetCommandLineA() -> *const u8;
	fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
	fn Sleep(ms: u32);
	fn SetFilePointer(file: Handle, distance: i32, high: *mut i32, method: u32) -> u32;
	fn GetProcessTimes(
		process: Handle,
		creation: *mut FileTime,
		exit: *mut FileTime,
		kernel: *mut FileTime,
		user: *mut FileTime,
	) -> i32;
}

#[cfg_attr(
	target_arch = "x86",
	link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
	fn GetDC(window: Handle) -> Handle;
	fn ReleaseDC(window: Handle, dc: Handle) -> i32;
	fn GetSystemMetrics(index: i32) -> i32;
	fn ChangeDisplaySettingsA(mode: *const u8, flags: u32) -> i32;
	fn EnumDisplaySettingsA(device: *const u8, index: u32, mode: *mut u8) -> i32;
	fn MsgWaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, ms: u32, mask: u32) -> u32;
}

#[cfg_attr(
	target_arch = "x86",
	link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated")
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
	fn GetDeviceCaps(dc: Handle, index: i32) -> i32;
	fn CreateCompatibleDC(dc: Handle) -> Handle;
	fn CreateCompatibleBitmap(dc: Handle, w: i32, h: i32) -> Handle;
	fn CreateDIBSection(
		dc: Handle,
		info: *const Info,
		usage: u32,
		bits: *mut *mut c_void,
		section: Handle,
		offset: u32,
	) -> Handle;
	fn SelectObject(dc: Handle, object: Handle) -> Handle;
	fn DeleteObject(object: Handle) -> i32;
	fn DeleteDC(dc: Handle) -> i32;
	fn BitBlt(dc: Handle, x: i32, y: i32, w: i32, h: i32, src: Handle, sx: i32, sy: i32, rop: u32) -> i32;
	fn SetDIBitsToDevice(
		dc: Handle,
		x: i32,
		y: i32,
		w: u32,
		h: u32,
		sx: i32,
		sy: i32,
		start: u32,
		lines: u32,
		bits: *const c_void,
		info: *const Info,
		usage: u32,
	) -> i32;
	fn StretchDIBits(
		dc: Handle,
		x: i32,
		y: i32,
		w: i32,
		h: i32,
		sx: i32,
		sy: i32,
		sw: i32,
		sh: i32,
		bits: *const c_void,
		info: *const Info,
		usage: u32,
		rop: u32,
	) -> i32;
	fn GdiFlush() -> i32;
}

const SRCCOPY: u32 = 0x00CC_0020;
const BITSPIXEL: i32 = 12;
const PLANES: i32 = 14;
const RASTERCAPS: i32 = 38;
const QS_ALLINPUT: u32 = 0x04FF;

fn now() -> f64 {
	let (mut count, mut frequency) = (0i64, 0i64);
	// SAFETY: both point to live integers.
	unsafe {
		QueryPerformanceCounter(&mut count);
		QueryPerformanceFrequency(&mut frequency);
	}
	count as f64 / frequency.max(1) as f64
}

/// The process's kernel and user time in seconds.
fn cpu() -> (f64, f64) {
	let mut t = [
		FileTime { low: 0, high: 0 },
		FileTime { low: 0, high: 0 },
		FileTime { low: 0, high: 0 },
		FileTime { low: 0, high: 0 },
	];
	let [a, b, c, d] = &mut t;
	// SAFETY: four live out structures.
	unsafe { GetProcessTimes(GetCurrentProcess(), a, b, c, d) };
	let s = |f: &FileTime| ((u64::from(f.high) << 32) | u64::from(f.low)) as f64 / 1.0e7;
	(s(c), s(d))
}

fn push_number(text: &mut String, value: u64) {
	let mut digits = Vec::new();
	let mut rest = value;
	loop {
		digits.push(b'0' + (rest % 10) as u8);
		rest /= 10;
		if rest == 0 {
			break;
		}
	}
	for digit in digits.iter().rev() {
		text.push(*digit as char);
	}
}

fn line(text: &mut String, key: &str, values: &[u64]) {
	text.push_str(key);
	for &v in values {
		text.push(' ');
		push_number(text, v);
	}
	text.push_str("\r\n");
}

/// Runs `f` for at least `seconds` and at least `least` times, and gives the mean time of one run in microseconds.
fn time(seconds: f64, least: u32, mut f: impl FnMut()) -> u64 {
	f();
	let begin = now();
	let mut runs = 0u32;
	while runs < least || now() - begin < seconds {
		f();
		runs += 1;
	}
	// SAFETY: no arguments.
	unsafe { GdiFlush() };
	((now() - begin) / f64::from(runs) * 1.0e6) as u64
}

fn info(w: usize, h: usize, bits: u16, masks: Option<[u32; 3]>) -> Info {
	let mut i = Info {
		header: Header {
			size: core::mem::size_of::<Header>() as u32,
			width: w as i32,
			height: -(h as i32),
			planes: 1,
			bit_count: bits,
			compression: if masks.is_some() { 3 } else { 0 },
			size_image: 0,
			x_pels: 0,
			y_pels: 0,
			used: if bits == 8 { 16 } else { 0 },
			important: 0,
		},
		colours: [0; 256],
	};
	if let Some(m) = masks {
		i.colours[..3].copy_from_slice(&m);
	}
	if bits == 8 {
		for (k, &c) in BOOT.iter().enumerate() {
			i.colours[k] = c;
		}
	}
	i
}

/// A DIB section of the given format in a memory context: (context, bitmap, previous, bits).
unsafe fn section(screen: Handle, i: &Info) -> (Handle, Handle, Handle, *mut u8) {
	let mut bits: *mut c_void = core::ptr::null_mut();
	// SAFETY: the caller's live screen context and a complete header.
	unsafe {
		let memory = CreateCompatibleDC(screen);
		let bitmap = CreateDIBSection(screen, i, 0, &mut bits, core::ptr::null_mut(), 0);
		let previous = SelectObject(memory, bitmap);
		(memory, bitmap, previous, bits.cast())
	}
}

unsafe fn free(memory: Handle, bitmap: Handle, previous: Handle) {
	// SAFETY: the caller's own objects, freed once.
	unsafe {
		SelectObject(memory, previous);
		DeleteObject(bitmap);
		DeleteDC(memory);
	}
}

fn settings(style: u32) -> Settings {
	let mut s = Settings::defaults(SaverKind::Logon);
	s.set(Key::Style, style);
	s
}

fn ctx(palette: &Palette, t: f64) -> Ctx<'_> {
	Ctx {
		t,
		dt: 0.1,
		detail: Detail::Low,
		pal: palette,
		frame_no: 0,
		bands: &SERIAL,
	}
}

/// The scene's own drawing at 10 frames a second of scene time, and the mean share of the frame its rectangles cover (per mille).
fn render(style: u32, w: usize, h: usize, text: &mut String) {
	let palette = Palette::new(PaletteId::Dusk, false);
	let mut scene = Logon::new(&settings(style), 7, w, h, Stage::Full);
	let mut frame = Frame::new(w, h);
	let mut n = 0u32;
	let mut covered = 0u64;
	let mut wholes = 0u64;
	let us = time(3.0, 30, || {
		scene.render(&ctx(&palette, 1000.0 + f64::from(n) * 0.1), &mut frame);
		n += 1;
		let rects = scene.dirty();
		if rects.is_empty() {
			wholes += 1;
			covered += 1000;
		} else {
			covered += rects.iter().map(|r| r.area() as u64).sum::<u64>() * 1000 / (w * h) as u64;
		}
	});
	let key = if style == 1 { "render_halos" } else { "render_wander" };
	line(text, key, &[us, covered / u64::from(n), wholes * 1000 / u64::from(n)]);
}

/// One whole frame to the screen by each route.
unsafe fn copies(screen: Handle, w: usize, h: usize, text: &mut String) {
	let (wi, hi) = (w as i32, h as i32);
	let px: Vec<u32> = (0..w * h).map(|i| BOOT[(i / w * 16 / h) & 15]).collect();
	// SAFETY: every context and bitmap here is made and freed in this function, and every copy is inside both bitmaps.
	unsafe {
		for (key, bits, masks) in [
			("copy_bitblt_dib32", 32u16, None),
			("copy_bitblt_dib32_fields", 32, Some([0xFF_0000, 0xFF00, 0xFF])),
			("copy_bitblt_dib24", 24, None),
			("copy_bitblt_dib16", 16, Some([0xF800, 0x07E0, 0x001F])),
			("copy_bitblt_dib8", 8, None),
		] {
			let i = info(w, h, bits, masks);
			let (memory, bitmap, previous, data) = section(screen, &i);
			if data.is_null() {
				line(text, key, &[0]);
				continue;
			}
			let us = time(2.0, 10, || {
				BitBlt(screen, 0, 0, wi, hi, memory, 0, 0, SRCCOPY);
			});
			if bits == 32 && masks.is_none() {
				let fill = time(1.0, 10, || {
					core::ptr::copy_nonoverlapping(px.as_ptr(), data.cast::<u32>(), w * h);
				});
				line(text, "copy_fill_dib32", &[fill]);
				let squares = time(1.0, 4, || {
					for k in 0..64 {
						let (x, y) = ((k % 8) * 40, (k / 8) * 40);
						BitBlt(screen, x, y, 32, 32, memory, x, y, SRCCOPY);
					}
				});
				line(text, "copy_bitblt_32x32_each", &[squares / 64]);
				let rows = time(1.0, 4, || {
					BitBlt(screen, 0, 0, wi, 64, memory, 0, 0, SRCCOPY);
				});
				line(text, "copy_bitblt_64rows", &[rows]);
				// Memory to memory, with no screen: the cost of GDI's copy itself.
				let i2 = info(w, h, 32, None);
				let (m2, b2, p2, d2) = section(screen, &i2);
				if !d2.is_null() {
					let mm = time(1.0, 10, || {
						BitBlt(m2, 0, 0, wi, hi, memory, 0, 0, SRCCOPY);
					});
					line(text, "copy_bitblt_dib32_to_dib32", &[mm]);
				}
				free(m2, b2, p2);
			}
			line(text, key, &[us]);
			free(memory, bitmap, previous);
		}
		// A bitmap in the screen's own format.
		let memory = CreateCompatibleDC(screen);
		let bitmap = CreateCompatibleBitmap(screen, wi, hi);
		let previous = SelectObject(memory, bitmap);
		let us = time(2.0, 10, || {
			BitBlt(screen, 0, 0, wi, hi, memory, 0, 0, SRCCOPY);
		});
		line(text, "copy_bitblt_ddb", &[us]);
		free(memory, bitmap, previous);
		let i = info(w, h, 32, None);
		let us = time(2.0, 10, || {
			SetDIBitsToDevice(screen, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, px.as_ptr().cast(), &i, 0);
		});
		line(text, "copy_setdibitstodevice32", &[us]);
		let us = time(2.0, 10, || {
			StretchDIBits(screen, 0, 0, wi, hi, 0, 0, wi, hi, px.as_ptr().cast(), &i, 0, SRCCOPY);
		});
		line(text, "copy_stretchdibits32", &[us]);
	}
}

/// The shell's loop at 10 frames a second for ten seconds: frames, time drawing, copying and waiting, the longest frame, CPU time.
unsafe fn run_loop(screen: Handle, style: u32, w: usize, h: usize, text: &mut String) {
	let palette = Palette::new(PaletteId::Dusk, false);
	let mut scene = Logon::new(&settings(style), 7, w, h, Stage::Full);
	let mut frame = Frame::new(w, h);
	// SAFETY: the screen context is live for the whole loop.
	let mut presenter = unsafe { Presenter::new(screen, w, h) };
	let frame_length = 0.1;
	let (k0, u0) = cpu();
	let tick0 = unsafe { GetTickCount() };
	let begin = now();
	let mut last = begin - frame_length;
	let (mut draw, mut copy, mut wait, mut longest) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
	let mut frames = 0u64;
	let mut wakes = 0u64;
	let (mut copied_px, mut copied_rects) = (0u64, 0u64);
	let mut first = true;
	while now() - begin < 10.0 {
		let t = now();
		let elapsed = t - last;
		if elapsed < frame_length {
			let ms = (((frame_length - elapsed) * 1000.0) as u32).max(1);
			// SAFETY: no handles, a plain wait.
			unsafe { MsgWaitForMultipleObjects(0, core::ptr::null(), 0, ms, QS_ALLINPUT) };
			wait += now() - t;
			wakes += 1;
			continue;
		}
		last = t;
		let t0 = now();
		scene.render(&ctx(&palette, 1000.0 + (t - begin)), &mut frame);
		let t1 = now();
		let show = if first { Show::Whole } else { Show::Changes(scene.dirty()) };
		first = false;
		// SAFETY: the live screen context.
		unsafe { presenter.present(screen, &frame, show, 256) };
		let t2 = now();
		let (px, rects) = presenter.copied();
		copied_px += px as u64;
		copied_rects += rects as u64;
		draw += t1 - t0;
		copy += t2 - t1;
		longest = longest.max(t2 - t0);
		frames += 1;
	}
	let wall = now() - begin;
	let ticks = unsafe { GetTickCount() }.wrapping_sub(tick0);
	let (k1, u1) = cpu();
	drop(presenter);
	let key = if style == 1 { "loop_halos" } else { "loop_wander" };
	let per = |s: f64| (s / frames.max(1) as f64 * 1.0e6) as u64;
	// frames, draw us/frame, copy us/frame, wait ms total, wakes, longest us, wall ms, tick ms, kernel ms, user ms, CPU per mille,
	// pixels copied per frame, rectangles per frame
	line(
		text,
		key,
		&[
			frames,
			per(draw),
			per(copy),
			(wait * 1000.0) as u64,
			wakes,
			(longest * 1.0e6) as u64,
			(wall * 1000.0) as u64,
			u64::from(ticks),
			((k1 - k0) * 1000.0) as u64,
			((u1 - u0) * 1000.0) as u64,
			(((k1 - k0) + (u1 - u0)) / wall * 1000.0) as u64,
			copied_px / frames.max(1),
			copied_rects / frames.max(1),
		],
	);
}

/// Writes `text` to the file, from its start (`append` false) or at its end.
fn write(name: &core::ffi::CStr, text: &str, append: bool) -> bool {
	// SAFETY: the name ends in a NUL and the data is as long as the length says.
	unsafe {
		let file = CreateFileA(
			name.as_ptr().cast(),
			0x4000_0000,
			1,
			core::ptr::null(),
			if append { 4 } else { 2 },
			// Normal, and written through, so the file is on the disk when the guest is stopped.
			0x8000_0080,
			core::ptr::null_mut(),
		);
		if file as isize == -1 {
			return false;
		}
		if append {
			SetFilePointer(file, 0, core::ptr::null_mut(), 2);
		}
		let mut written = 0u32;
		WriteFile(file, text.as_ptr(), text.len() as u32, &mut written, core::ptr::null_mut());
		CloseHandle(file);
		true
	}
}

/// The words of the command line after the program's name.
fn arguments() -> Vec<String> {
	// SAFETY: the command line is a NUL-terminated string the system keeps for the process's life.
	let bytes = unsafe { core::ffi::CStr::from_ptr(GetCommandLineA().cast()) }.to_bytes();
	let mut words: Vec<String> = Vec::new();
	let mut quoted = false;
	let mut word = String::new();
	for &b in bytes {
		if b == b'"' {
			quoted = !quoted;
		} else if b == b' ' && !quoted {
			if !word.is_empty() {
				words.push(core::mem::take(&mut word));
			}
		} else {
			word.push(b as char);
		}
	}
	if !word.is_empty() {
		words.push(word);
	}
	words.into_iter().skip(1).collect()
}

fn number(word: Option<&String>) -> u32 {
	word.map_or(0, |w| {
		w.bytes()
			.filter(u8::is_ascii_digit)
			.fold(0, |n, d| n * 10 + u32::from(d - b'0'))
	})
}

/// `mode W H`: lists the display modes to `C:\MODES.TXT` and changes to W x H at 32 bits, kept in the registry.
fn change_mode(w: u32, h: u32) -> bool {
	let mut text = String::new();
	let mut mode = [0u8; 156];
	let mut i = 0;
	// SAFETY: `mode` is a whole DEVMODEA with its size set.
	unsafe {
		loop {
			mode[36..38].copy_from_slice(&156u16.to_le_bytes());
			if EnumDisplaySettingsA(core::ptr::null(), i, mode.as_mut_ptr()) == 0 {
				break;
			}
			let field = |o: usize| u64::from(u32::from_le_bytes([mode[o], mode[o + 1], mode[o + 2], mode[o + 3]]));
			line(&mut text, "mode", &[field(108), field(112), field(104), field(120)]);
			i += 1;
		}
		let mut want = [0u8; 156];
		want[36..38].copy_from_slice(&156u16.to_le_bytes());
		want[40..44].copy_from_slice(&(0x40000u32 | 0x80000 | 0x100000).to_le_bytes());
		want[104..108].copy_from_slice(&32u32.to_le_bytes());
		want[108..112].copy_from_slice(&w.to_le_bytes());
		want[112..116].copy_from_slice(&h.to_le_bytes());
		let result = ChangeDisplaySettingsA(want.as_ptr(), 1);
		line(&mut text, "change", &[u64::from(w), u64::from(h), result as i64 as u64]);
	}
	write(c"C:\\MODES.TXT", &text, false)
}

/// `idle SECONDS LABEL`: the machine's busy share over that many seconds (per mille), appended to `C:\IDLE.TXT`.
fn busy(seconds: u32, label: &str) -> bool {
	let read = || {
		let mut t = [
			FileTime { low: 0, high: 0 },
			FileTime { low: 0, high: 0 },
			FileTime { low: 0, high: 0 },
		];
		let [a, b, c] = &mut t;
		// SAFETY: three live out structures.
		let ok = unsafe { GetSystemTimes(a, b, c) };
		let s = |f: &FileTime| (u64::from(f.high) << 32) | u64::from(f.low);
		(ok, s(&t[0]), s(&t[1]), s(&t[2]))
	};
	let (ok, i0, k0, u0) = read();
	let begin = now();
	// SAFETY: a plain wait.
	unsafe { Sleep(seconds * 1000) };
	let wall = now() - begin;
	let (_, i1, k1, u1) = read();
	// The kernel time includes the idle time.
	let total = (k1 - k0) + (u1 - u0);
	let idle = i1 - i0;
	let mut text = String::new();
	text.push_str(label);
	text.push(' ');
	line(
		&mut text,
		"busy_per_mille",
		&[
			ok as u64,
			((total - idle.min(total)) * 1000).checked_div(total).unwrap_or(0),
			(wall * 1000.0) as u64,
			total / 10_000,
			idle / 10_000,
		],
	);
	write(c"C:\\IDLE.TXT", &text, true)
}

#[unsafe(no_mangle)]
pub extern "C" fn start() -> ! {
	let words = arguments();
	let ok = match words.first().map(String::as_str) {
		Some("mode") => change_mode(number(words.get(1)), number(words.get(2))),
		Some("idle") => busy(number(words.get(1)), words.get(2).map_or("-", String::as_str)),
		_ => measure_all(),
	};
	// SAFETY: ends the process.
	unsafe { ExitProcess(if ok { 0 } else { 1 }) }
}

/// The parts of a frame and the loop, to `C:\LOGTIME.TXT`.
fn measure_all() -> bool {
	let mut text = String::new();
	// SAFETY: the screen's context is released before the file is written.
	unsafe {
		let screen = GetDC(core::ptr::null_mut());
		let (w, h) = (GetSystemMetrics(0).max(1) as usize, GetSystemMetrics(1).max(1) as usize);
		line(
			&mut text,
			"screen",
			&[
				w as u64,
				h as u64,
				GetDeviceCaps(screen, BITSPIXEL) as u64,
				GetDeviceCaps(screen, PLANES) as u64,
				GetDeviceCaps(screen, RASTERCAPS) as u64,
			],
		);
		let mut frequency = 0i64;
		QueryPerformanceFrequency(&mut frequency);
		line(&mut text, "qpc_hz", &[frequency as u64]);
		render(0, w, h, &mut text);
		render(1, w, h, &mut text);
		copies(screen, w, h, &mut text);
		run_loop(screen, 0, w, h, &mut text);
		run_loop(screen, 1, w, h, &mut text);
		ReleaseDC(core::ptr::null_mut(), screen);
	}
	write(c"C:\\LOGTIME.TXT", &text, false)
}
