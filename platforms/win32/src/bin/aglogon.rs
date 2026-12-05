// AGLOGON.SCR: the Afterglow Logon screensaver, the Start orb's sun mark wandering a dark sky or halos rippling, for an idle logon screen (SAV-D85, SAV-D94).
//
// (c) Copyright 2026 Liminal HQ, Scott Morris
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;

use savers_core::scenes::logon::Logon;

// Logon's own constructor, so only that scene is linked. It has no score: the saver is silent (SAV-D86), and it may be started by
// Winlogon as SYSTEM, where `HKEY_CURRENT_USER` is `.DEFAULT`; it reads its settings from `HKEY_USERS\.DEFAULT` in every mode and
// writes only from its settings dialog (SAV-D101).
afterglow_win32::logon_main!(|settings, seed, w, h, stage, mono| Box::new(Logon::with_contrast(
	settings, seed, w, h, stage, mono
)));
