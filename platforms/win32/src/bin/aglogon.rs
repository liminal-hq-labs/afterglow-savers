// AGLOGON.SCR: the Afterglow Logon screensaver, the boot logo's dusk arcs for an idle logon screen (SAV-D85).
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;

use savers_core::scenes::logon::{Logon, Stage};
use savers_core::settings::SaverKind;

// Logon's own constructor, so only that scene is linked. It has no score: the saver is silent (SAV-D86), and it may be started by
// Winlogon as SYSTEM, where `HKEY_CURRENT_USER` is `.DEFAULT` and the full-screen run reads from it and writes nothing.
afterglow_win32::screensaver_main!(
	SaverKind::Logon,
	|settings, seed, w, h| Box::new(Logon::new(settings, seed, w, h, Stage::Full)),
	|_, _, _| None
);
