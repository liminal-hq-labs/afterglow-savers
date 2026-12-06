// The logon saver's shell (SAV-D101 to SAV-D104): the full-screen and preview windows and the settings dialog with its live pane, all
// running the one scene at the size of the place it draws in. A frame is drawn into one persistent buffer; inside the rectangles the
// scene reports changed, only the pixels that differ from the memory bitmap (which holds what the window shows) are copied into it
// and on to the window (SAV-D106).
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::boxed::Box;
use core::cell::Cell;
use core::ffi::c_void;

use alloc::vec::Vec;
use savers_core::bands::SERIAL;
use savers_core::colour::scale;
use savers_core::dirty::DirtyRows;
use savers_core::frame::Frame;
use savers_core::palette::{Palette, PaletteId};
use savers_core::scene::{Ctx, Rect, Scene};
use savers_core::scenes::logon::{FADE_IN, Stage};
use savers_core::settings::{Detail, Key, SaverKind, Settings};

use crate::clock::Clock;
use crate::cmdline::{self, Mode};
use crate::dialog;
use crate::registry::RegStore;
use crate::saver::{self, CLASS_NAME, Shared};
use crate::sys::{self, Handle};
use crate::template::{self, DEFAULTS_ID, NOTE_ID, PANE_ID};

/// Makes the logon scene for a size and a stage; `Some(colour)` asks for high contrast in that colour.
pub type LogonMake = fn(&Settings, u32, usize, usize, Stage, Option<u32>) -> Box<dyn Scene>;

const KIND: SaverKind = SaverKind::Logon;
/// How often the preview and the dialog's pane draw, and the frame rate calm motion asks for.
const PREVIEW_FPS: u32 = 15;
const CALM_FPS: u32 = 5;
/// A frame step is never longer than this many seconds, so a stall (a busy machine, a suspended guest) does not jump the scene far.
const LONGEST_STEP: f64 = 0.5;
/// Seconds between copies of the whole frame, which put right anything that damaged the window without painting it (SAV-D102).
const REFRESH: f64 = 30.0;
const PANE_TIMER: usize = 1;

/// What to copy to the window.
#[derive(Clone, Copy)]
pub enum Show<'a> {
	/// The whole frame, whatever the window shows (the start, a repaint, the periodic refresh).
	Whole,
	/// The pixels that differ from what the window shows, looked for inside these rectangles (an empty list is the whole frame).
	Changes(&'a [Rect]),
}

/// Where a frame goes: a memory bitmap that holds what the window shows, into which the changed pixels are copied, and from which
/// rectangles are copied to a window. When the system will not make the bitmap, the whole frame is stretched to the window instead.
pub struct Presenter {
	memory: Handle,
	bitmap: Handle,
	previous: Handle,
	bits: *mut u32,
	width: usize,
	height: usize,
	changes: DirtyRows,
	rects: Vec<Rect>,
	/// The pixels and rectangles the last frame copied to the window.
	copied: (usize, usize),
}

impl Presenter {
	/// # Safety
	///
	/// `window_dc` must be a live device context (or null, which gives a presenter that does nothing).
	pub unsafe fn new(window_dc: Handle, width: usize, height: usize) -> Presenter {
		let mut bits: *mut c_void = core::ptr::null_mut();
		let info = info(width, height);
		// SAFETY: the context is live, the header is complete, and `bits` is a valid out pointer.
		let (memory, bitmap) = unsafe {
			let memory = sys::CreateCompatibleDC(window_dc);
			if memory.is_null() {
				(sys::NULL, sys::NULL)
			} else {
				let bitmap = sys::CreateDIBSection(window_dc, &info, sys::DIB_RGB_COLORS, &mut bits, sys::NULL, 0);
				(memory, bitmap)
			}
		};
		let mut p = Presenter {
			memory,
			bitmap,
			previous: sys::NULL,
			bits: bits.cast(),
			width,
			height,
			changes: DirtyRows::new(width, height),
			rects: Vec::new(),
			copied: (0, 0),
		};
		if memory.is_null() || bitmap.is_null() || bits.is_null() {
			p.release();
			p.bits = core::ptr::null_mut();
		} else {
			// SAFETY: both objects are ours.
			p.previous = unsafe { sys::SelectObject(memory, bitmap) };
		}
		p
	}

	fn release(&mut self) {
		// SAFETY: each object is deleted once, and the bitmap only after it is out of the context.
		unsafe {
			if !self.previous.is_null() {
				sys::SelectObject(self.memory, self.previous);
				self.previous = sys::NULL;
			}
			if !self.bitmap.is_null() {
				sys::DeleteObject(self.bitmap);
				self.bitmap = sys::NULL;
			}
			if !self.memory.is_null() {
				sys::DeleteDC(self.memory);
				self.memory = sys::NULL;
			}
		}
	}

	/// The pixels and rectangles the last `present` copied to the window.
	pub fn copied(&self) -> (usize, usize) {
		self.copied
	}

	/// Copies the frame to the device context, dimmed by `fade` (0 black to 256 as drawn): all of it, or only what changed. A fade is
	/// always the whole frame.
	///
	/// # Safety
	///
	/// `dc` must be a live device context.
	pub unsafe fn present(&mut self, dc: Handle, frame: &Frame, show: Show, fade: u32) {
		if frame.w != self.width || frame.h != self.height {
			return;
		}
		let whole = Rect {
			x0: 0,
			y0: 0,
			x1: frame.w,
			y1: frame.h,
		};
		if self.bits.is_null() {
			saver::stretch(dc, frame.w as i32, frame.h as i32, frame.w, frame.h, &frame.px);
			self.copied = (frame.w * frame.h, 1);
			return;
		}
		let mut rects = core::mem::take(&mut self.rects);
		rects.clear();
		match show {
			Show::Changes(look) if fade >= 256 => {
				// What the window shows is what the bitmap holds, so only the pixels that differ from it go to the screen, where each
				// costs far more than comparing it here.
				let look = if look.is_empty() {
					core::slice::from_ref(&whole)
				} else {
					look
				};
				for r in look {
					for y in r.y0..r.y1.min(frame.h) {
						let row = y * frame.w;
						let x1 = r.x1.min(frame.w);
						// SAFETY: the bitmap holds `width * height` pixels, and the run is inside the frame.
						let shown = unsafe { core::slice::from_raw_parts(self.bits.add(row + r.x0), x1 - r.x0) };
						self.changes.mark_changes(y, r.x0, &frame.px[row + r.x0..row + x1], shown);
					}
				}
				if !self.changes.rects(&mut rects) {
					rects.clear();
					rects.push(whole);
				}
				self.changes.clear();
			}
			_ => rects.push(whole),
		}
		let mut pixels = 0;
		for r in &rects {
			for y in r.y0..r.y1 {
				let row = y * frame.w;
				// SAFETY: the bitmap holds `width * height` pixels, and the rectangle is inside the frame the scene was made for.
				let target = unsafe { core::slice::from_raw_parts_mut(self.bits.add(row + r.x0), r.x1 - r.x0) };
				let source = &frame.px[row + r.x0..row + r.x1];
				if fade >= 256 {
					target.copy_from_slice(source);
				} else {
					for (t, &s) in target.iter_mut().zip(source) {
						*t = scale(s, fade);
					}
				}
			}
			pixels += r.area();
			// SAFETY: both contexts are live and the rectangle is inside the bitmap.
			unsafe {
				sys::BitBlt(
					dc,
					r.x0 as i32,
					r.y0 as i32,
					r.width() as i32,
					r.height() as i32,
					self.memory,
					r.x0 as i32,
					r.y0 as i32,
					sys::SRCCOPY,
				);
			}
		}
		self.copied = (pixels, rects.len());
		self.rects = rects;
	}
}

impl Drop for Presenter {
	fn drop(&mut self) {
		self.release();
	}
}

fn info(width: usize, height: usize) -> sys::BitmapInfoHeader {
	sys::BitmapInfoHeader {
		size: core::mem::size_of::<sys::BitmapInfoHeader>() as u32,
		width: width as i32,
		// A negative height is a top-down bitmap, which is how the core's frames are stored.
		height: -(height as i32),
		planes: 1,
		bit_count: 32,
		compression: sys::BI_RGB,
		size_image: 0,
		x_pels_per_metre: 0,
		y_pels_per_metre: 0,
		colours_used: 0,
		colours_important: 0,
	}
}

/// One scene at one size, with the frame it draws into and the place it is copied from.
struct Player {
	scene: Box<dyn Scene>,
	frame: Frame,
	presenter: Presenter,
	palette: Palette,
	/// The scene's time in seconds, which is the time that has run scaled by the speed.
	time: f64,
	speed: f64,
	/// Whether the next copy is of the whole frame.
	whole: bool,
}

impl Player {
	fn new(make: LogonMake, settings: &Settings, seed: u32, width: usize, height: usize, stage: Stage, window: Handle) -> Player {
		let mono = high_contrast();
		let scene = make(settings, seed, width, height, stage, mono);
		// SAFETY: the window is ours; the context is released at once.
		let presenter = unsafe {
			let dc = sys::GetDC(window);
			let presenter = Presenter::new(dc, width, height);
			if !dc.is_null() {
				sys::ReleaseDC(window, dc);
			}
			presenter
		};
		Player {
			scene,
			frame: Frame::new(width, height),
			presenter,
			palette: Palette::new(PaletteId::Dusk, false),
			time: 0.0,
			speed: f64::from(settings.speed()),
			whole: true,
		}
	}

	/// Moves the scene on by `seconds` of the person's time and draws the frame.
	fn step(&mut self, seconds: f64) {
		self.time += seconds.clamp(0.0, LONGEST_STEP) * self.speed;
		let cx = Ctx {
			t: self.time,
			dt: seconds.clamp(0.0, LONGEST_STEP) as f32,
			detail: Detail::Low,
			pal: &self.palette,
			frame_no: 0,
			bands: &SERIAL,
		};
		self.scene.render(&cx, &mut self.frame);
	}

	/// Copies the frame just drawn to the window: the changed rectangles, or the whole frame when asked, or for a fade.
	fn show(&mut self, window: Handle, fade: u32) {
		// SAFETY: the window is ours; the context is released at once.
		unsafe {
			let dc = sys::GetDC(window);
			if dc.is_null() {
				return;
			}
			let show = if self.whole {
				Show::Whole
			} else {
				Show::Changes(self.scene.dirty())
			};
			self.presenter.present(dc, &self.frame, show, fade);
			sys::ReleaseDC(window, dc);
		}
		self.whole = false;
	}
}

/// The colour (0xRRGGBB) of window text when high contrast is on, which is when the saver draws in one colour (SAV-D103).
fn high_contrast() -> Option<u32> {
	let mut contrast = sys::HighContrast {
		size: core::mem::size_of::<sys::HighContrast>() as u32,
		flags: 0,
		default_scheme: core::ptr::null_mut(),
	};
	// SAFETY: the structure is as large as its size field says.
	let on = unsafe {
		sys::SystemParametersInfoA(
			sys::SPI_GETHIGHCONTRAST,
			contrast.size,
			&mut contrast as *mut sys::HighContrast as *mut c_void,
			0,
		) != 0 && contrast.flags & sys::HCF_HIGHCONTRASTON != 0
	};
	if !on {
		return None;
	}
	// SAFETY: a plain query; the colour comes back as 0x00BBGGRR.
	let c = unsafe { sys::GetSysColor(sys::COLOR_WINDOWTEXT) };
	Some(((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF))
}

/// Whether the system says client-area animation is off. ReactOS 0.4.16 may not answer, and then nothing is assumed (SAV-D97).
fn animation_off() -> bool {
	let mut on: i32 = 1;
	// SAFETY: a valid out pointer to a BOOL.
	let answered =
		unsafe { sys::SystemParametersInfoA(sys::SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut c_void, 0) };
	answered != 0 && on == 0
}

/// The settings the saver runs with: its key in `HKEY_USERS\.DEFAULT`, and calm motion when the system turned animation off.
fn load_settings() -> Settings {
	let mut settings = Settings::load(KIND, &RegStore::open(KIND));
	if animation_off() {
		settings.set(Key::Calm, 1);
	}
	settings
}

fn client_size(window: Handle) -> (i32, i32) {
	let mut rect = sys::Rect {
		left: 0,
		top: 0,
		right: 0,
		bottom: 0,
	};
	// SAFETY: a valid out pointer.
	unsafe { sys::GetClientRect(window, &mut rect) };
	(rect.right - rect.left, rect.bottom - rect.top)
}

/// Creates the window and runs the frame loop until it is closed. Returns the process exit code.
fn run_window(make: LogonMake, parent: Option<Handle>) -> u32 {
	let settings = load_settings();
	let preview = parent.is_some();
	let stage = if preview { Stage::Preview } else { Stage::Full };
	let (x, y, mut width, mut height) = match parent {
		// A parent with no size yet gets a one-pixel window, and the scene is made when it has one (SAV-D103).
		Some(parent) => {
			let (w, h) = client_size(parent);
			(0, 0, w.max(1), h.max(1))
		}
		None => saver::screen_rect(),
	};
	let seed = saver::seed_for(&settings);
	let calm = settings.get(Key::Calm) == 1;
	let fps = if preview {
		PREVIEW_FPS
	} else if calm {
		CALM_FPS
	} else {
		settings.get(Key::MaxFps).max(1)
	};
	let shared = Shared {
		preview,
		first_move: Cell::new(None),
		was_active: Cell::new(false),
		repaint: Cell::new(false),
	};
	// SAFETY: the class name and title end in NULs; `shared` outlives the window, which is gone before this function returns.
	let window = unsafe {
		let instance = sys::GetModuleHandleA(core::ptr::null());
		saver::register_class(instance);
		let title = crate::ansi::to_ansi(KIND.title());
		let (ex_style, style) = if preview {
			(0, sys::WS_CHILD | sys::WS_VISIBLE | sys::WS_CLIPCHILDREN)
		} else {
			(
				sys::WS_EX_TOOLWINDOW | sys::WS_EX_TOPMOST,
				sys::WS_POPUP | sys::WS_VISIBLE | sys::WS_CLIPSIBLINGS | sys::WS_CLIPCHILDREN,
			)
		};
		sys::CreateWindowExA(
			ex_style,
			CLASS_NAME.as_ptr(),
			title.as_ptr(),
			style,
			x,
			y,
			width,
			height,
			parent.unwrap_or(sys::NULL),
			sys::NULL,
			instance,
			&shared as *const Shared as *mut c_void,
		)
	};
	if window.is_null() {
		return 1;
	}
	if !preview {
		// SAFETY: plain counter calls, undone before the program ends.
		unsafe { sys::ShowCursor(0) };
	}
	// A preview whose parent has no size yet draws nothing until it does.
	let mut player = if parent.is_none() || client_size(parent.unwrap_or(sys::NULL)).0 > 0 {
		Some(Player::new(
			make,
			&settings,
			seed,
			width as usize,
			height as usize,
			stage,
			window,
		))
	} else {
		None
	};
	let clock = Clock::new();
	let start = clock.seconds();
	let mut last = start;
	let mut last_whole = start;
	let frame_length = 1.0 / f64::from(fps);
	let mut message: sys::Msg = sys::Msg {
		window: sys::NULL,
		message: 0,
		wparam: 0,
		lparam: 0,
		time: 0,
		point: sys::Point { x: 0, y: 0 },
	};
	let mut first = true;
	// SAFETY: every call is given the window and message this function owns.
	unsafe {
		loop {
			while sys::PeekMessageA(&mut message, sys::NULL, 0, 0, sys::PM_REMOVE) != 0 {
				if message.message == sys::WM_QUIT {
					if !preview {
						sys::ShowCursor(1);
					}
					return 0;
				}
				sys::TranslateMessage(&message);
				sys::DispatchMessageA(&message);
			}
			if let Some(parent) = parent {
				if sys::IsWindow(parent) == 0 {
					sys::DestroyWindow(window);
					continue;
				}
				// The preview is the size of its parent whenever that changes: the window follows it and the scene is made again for
				// the new size, which costs under a millisecond at this size.
				let (w, h) = client_size(parent);
				if w > 0 && h > 0 && (w, h) != (width, height) || player.is_none() && w > 0 && h > 0 {
					if (w, h) != (width, height) {
						sys::MoveWindow(window, 0, 0, w, h, 0);
					}
					(width, height) = (w, h);
					player = Some(Player::new(make, &settings, seed, w as usize, h as usize, stage, window));
					first = true;
				}
			}
			let now = clock.seconds();
			let elapsed = now - last;
			if elapsed < frame_length {
				// Sleep out the rest of the frame, waking early for input.
				let wait = (((frame_length - elapsed) * 1000.0) as u32).max(1);
				sys::MsgWaitForMultipleObjects(0, core::ptr::null(), 0, wait, sys::QS_ALLINPUT);
				continue;
			}
			last = now;
			let Some(player) = player.as_mut() else { continue };
			player.step(if first { 0.0 } else { elapsed });
			first = false;
			// The two seconds of fade-in are whole-frame copies; after that, the scene's rectangles, with the whole frame again every
			// thirty seconds and whenever the window was painted over.
			let run = now - start;
			let fade = if preview || run >= f64::from(FADE_IN) {
				256
			} else {
				((run / f64::from(FADE_IN)) * 256.0) as u32
			};
			if shared.repaint.replace(false) || now - last_whole >= REFRESH || (fade == 256 && run - elapsed < f64::from(FADE_IN))
			{
				player.whole = true;
				last_whole = now;
			}
			player.show(window, fade);
		}
	}
}

/// What the dialog keeps for its live pane and for its own state.
struct DialogState {
	make: LogonMake,
	settings: Settings,
	player: Option<Player>,
	clock: Clock,
	last: f64,
	seed: u32,
	pane: Handle,
}

/// Starts the pane again from the settings in the controls.
fn restart_pane(dialog: Handle, state: &mut DialogState) {
	state.player = None;
	let (w, h) = client_size(state.pane);
	if w > 0 && h > 0 {
		state.player = Some(Player::new(
			state.make,
			&state.settings,
			state.seed,
			w as usize,
			h as usize,
			Stage::Preview,
			state.pane,
		));
	}
	state.last = state.clock.seconds();
	let _ = dialog;
}

unsafe extern "system" fn dialog_proc(dialog: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
	// SAFETY: the pointer in the user data is the `DialogState` that `show_settings` keeps alive for the whole dialog.
	unsafe {
		if message == sys::WM_INITDIALOG {
			sys::SetWindowLongPtr(dialog, sys::GWL_USERDATA, lparam);
			let icon = sys::LoadIconA(sys::GetModuleHandleA(core::ptr::null()), sys::ICON_ID as *const u8);
			if !icon.is_null() {
				sys::SendMessageA(dialog, sys::WM_SETICON, 1, icon as isize);
				sys::SendMessageA(dialog, sys::WM_SETICON, 0, icon as isize);
			}
			let state = &mut *(lparam as *mut DialogState);
			dialog::prepare(dialog, KIND);
			dialog::show(dialog, &state.settings);
			state.pane = dialog::item(dialog, PANE_ID);
			// Only a person who may write the logon desktop's profile may change the saver; everyone else sees it and may cancel.
			if !RegStore::create(KIND).is_open() {
				sys::EnableWindow(dialog::item(dialog, template::OK_ID), 0);
				sys::SetDlgItemTextA(
					dialog,
					i32::from(NOTE_ID),
					c"Only an administrator can change the logon screen's saver.".as_ptr().cast(),
				);
			}
			restart_pane(dialog, state);
			sys::SetTimer(dialog, PANE_TIMER, 1000 / PREVIEW_FPS, core::ptr::null());
			return 1;
		}
		let state = sys::GetWindowLongPtr(dialog, sys::GWL_USERDATA) as *mut DialogState;
		if state.is_null() {
			return 0;
		}
		let state = &mut *state;
		match message {
			sys::WM_TIMER => {
				let now = state.clock.seconds();
				let elapsed = now - state.last;
				state.last = now;
				if let Some(player) = state.player.as_mut() {
					player.step(elapsed);
					// The pane is small, so every tick copies the whole frame, which also repairs it after another window passed over.
					player.whole = true;
					player.show(state.pane, 256);
				}
				0
			}
			sys::WM_COMMAND => {
				let (id, code) = ((wparam & 0xFFFF) as u16, wparam >> 16);
				match id {
					template::OK_ID => {
						dialog::collect(dialog, &mut state.settings);
						let mut store = RegStore::create(KIND);
						state.settings.save(&mut store);
						sys::EndDialog(dialog, 1);
					}
					template::CANCEL_ID => {
						sys::EndDialog(dialog, 0);
					}
					DEFAULTS_ID => {
						state.settings = Settings::defaults(KIND);
						dialog::show(dialog, &state.settings);
						restart_pane(dialog, state);
					}
					// A check box clicked or a choice changed: the pane follows at once.
					_ if code == sys::BN_CLICKED || code == sys::CBN_SELCHANGE => {
						dialog::collect(dialog, &mut state.settings);
						restart_pane(dialog, state);
					}
					_ => {}
				}
				0
			}
			_ => 0,
		}
	}
}

/// Runs the logon saver's settings dialog to the end, owned by `owner` (which may be null).
fn show_settings(make: LogonMake, owner: Handle) {
	let settings = Settings::load(KIND, &RegStore::open(KIND));
	let seed = saver::seed_for(&Settings::defaults(KIND));
	let mut state = DialogState {
		make,
		settings,
		player: None,
		clock: Clock::new(),
		last: 0.0,
		seed,
		pane: sys::NULL,
	};
	let template = template::build(KIND);
	// SAFETY: the template is a complete `DLGTEMPLATE` that outlives the call, and the state outlives the dialog.
	unsafe {
		sys::InitCommonControls();
		let instance = sys::GetModuleHandleA(core::ptr::null());
		sys::DialogBoxIndirectParamA(
			instance,
			template.bytes.as_ptr(),
			owner,
			Some(dialog_proc),
			&mut state as *mut DialogState as isize,
		);
	}
}

/// The program: reads the command line and runs the mode it names. Returns the exit code.
pub fn run_logon(make: LogonMake) -> u32 {
	match cmdline::parse(saver::command_line()) {
		Mode::Full => run_window(make, None),
		Mode::Preview(handle) => {
			let parent = handle as Handle;
			// SAFETY: any handle value may be asked about.
			if handle == 0 || unsafe { sys::IsWindow(parent) } == 0 {
				return 1;
			}
			run_window(make, Some(parent))
		}
		Mode::Settings(owner) => {
			// SAFETY: any handle value may be asked about.
			let owner = unsafe {
				match owner {
					Some(handle) if sys::IsWindow(handle as Handle) != 0 => handle as Handle,
					_ => sys::GetForegroundWindow(),
				}
			};
			show_settings(make, owner);
			0
		}
		Mode::Plain => {
			show_settings(make, sys::NULL);
			0
		}
		Mode::Password => 0,
	}
}
