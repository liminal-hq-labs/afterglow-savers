#!/usr/bin/env python3
# Measures what the logon saver costs in a ReactOS guest: where a frame's time goes (`logontime.exe`), and the guest's busy share with
# the real `AGLOGON.SCR /s` running in each style, at the screen size asked for.
#
# (c) Copyright 2026 Liminal HQ, Scott Morris
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Usage: python3 -I scripts/guest/logon-cost.py --scr DIR --base IMG --out DIR [--mode 1920x1080] [--work DIR] [--idle-check]
       python3 -I scripts/guest/logon-cost.py --summarize OUT

IMG is a raw disk image of an installed ReactOS (an Afterglow install, for one) with one FAT partition at 1 MiB; it is only read. A
reflinked copy gets DIR's `AGLOGON.SCR` (in `ReactOS/system32`) and `logontime.exe`, and a start-up script that, after the desktop
settles: records the screen-saver values of the signed-in user, of `.DEFAULT` and of the Default User hive; changes the display mode
when asked; takes the guest's idle busy share; runs `logontime.exe`; then runs `AGLOGON.SCR /s` in each style for a minute while
`logontime.exe idle` takes the busy share. The guest runs on a copy-on-write overlay under the shared QEMU lock (at most two runs), with
the CPU time of its QEMU process sampled each second from the host. With `--idle-check` the guest is then left alone past the
signed-in user's screen-saver timeout and screendumps show whether a saver started on that desktop. Results go to OUT: the guest's
files, `host-cpu.json`, screendumps and `summary.json`, the host CPU share of each phase (`--summarize` writes it again)."""

import argparse
import fcntl
import json
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from vm import Vm  # noqa: E402

RL_CHECKOUTS = [
	Path.home() / "source/liminal-hq-labs/reactos-liminal",
	Path.home() / "source/worktrees/reactos-liminal/full-look",
]
LOCK = Path.home() / ".cache/reactos-liminal/qemu.lock"
STARTUP = "Documents and Settings/All Users/Start Menu/Programs/Startup/cost.cmd"
KEY = r"HKU\.DEFAULT\Software\Liminal HQ\Afterglow Screensavers\Logon"
OUTPUTS = ["COST.LOG", "LOGTIME.TXT", "IDLE.TXT", "REG.TXT", "MODES.TXT"]
# Seconds each saver style runs for, and how long `logontime.exe idle` measures inside that.
SAVER_RUN = 60


def script(mode: str | None) -> str:
	lines = [
		"@echo off",
		"echo boot %TIME% > C:\\COST.LOG",
		"whoami > C:\\REG.TXT",
		'reg query "HKCU\\Control Panel\\Desktop" >> C:\\REG.TXT',
		'reg query "HKU\\.DEFAULT\\Control Panel\\Desktop" >> C:\\REG.TXT',
		'reg load HKU\\COSTDU "C:\\Documents and Settings\\Default User\\NTUSER.DAT" >> C:\\REG.TXT',
		'reg query "HKU\\COSTDU\\Control Panel\\Desktop" >> C:\\REG.TXT',
		"reg unload HKU\\COSTDU >> C:\\REG.TXT",
		"ping -n 21 127.0.0.1 > nul",
	]
	if mode:
		w, h = mode.split("x")
		lines += [f"C:\\LOGTIME.EXE mode {w} {h}", "ping -n 11 127.0.0.1 > nul"]
	lines += [
		"echo baseline %TIME% >> C:\\COST.LOG",
		"C:\\LOGTIME.EXE idle 30 baseline",
		"echo logtime %TIME% >> C:\\COST.LOG",
		"C:\\LOGTIME.EXE",
	]
	for style, name in ((0, "wander"), (1, "halos")):
		lines += [
			f'reg add "{KEY}" /v Style /t REG_DWORD /d {style} /f > nul',
			f"echo saver-{name} %TIME% >> C:\\COST.LOG",
			'start "" C:\\ReactOS\\system32\\AGLOGON.SCR /s',
			"ping -n 6 127.0.0.1 > nul",
			f"C:\\LOGTIME.EXE idle {SAVER_RUN - 10} saver-{name}",
			"taskkill /f /im AGLOGON.SCR > nul",
			"ping -n 6 127.0.0.1 > nul",
		]
	lines += [
		'reg add "' + KEY + '" /v Style /t REG_DWORD /d 0 /f > nul',
		"echo done %TIME% >> C:\\COST.LOG",
		":loop",
		"echo T %TIME% >> C:\\COST.LOG",
		'tasklist | find /i ".SCR" >> C:\\COST.LOG',
		"ping -n 16 127.0.0.1 > nul",
		"goto loop",
	]
	return "\r\n".join(lines) + "\r\n"


def fat_image(path: Path):
	for checkout in RL_CHECKOUTS:
		if (checkout / "reactos_liminal" / "mtools.py").is_file():
			sys.path.insert(0, str(checkout))
			from reactos_liminal.mtools import FatImage

			return FatImage(path)
	sys.exit("logon-cost: no reactos-liminal checkout with reactos_liminal/mtools.py")


def take_lock():
	for number in (1, 2):
		slot = LOCK if number == 1 else LOCK.with_name(f"{LOCK.name}.{number}")
		slot.parent.mkdir(parents=True, exist_ok=True)
		handle = open(slot, "a")
		try:
			fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
			return handle
		except BlockingIOError:
			handle.close()
	return None


def cpu_seconds(pid: int) -> float:
	fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
	return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def clock(text: str) -> float:
	h, m, rest = text.strip().split(":")
	return int(h) * 3600 + int(m) * 60 + float(rest)


def summarize(out: Path) -> dict:
	"""The host CPU share of the QEMU process (percent of one core) over each phase. The guest's clock and the host's are lined up on
	the start of `logontime.exe`, which runs flat out for its first 30 seconds right after the 30-second idle baseline."""
	marks = {}
	for line in (out / "COST.LOG").read_text(encoding="latin-1").splitlines():
		parts = line.split()
		if len(parts) == 2 and parts[0] in ("baseline", "logtime", "saver-wander", "saver-halos", "done"):
			marks[parts[0]] = clock(parts[1])
	samples = json.loads((out / "host-cpu.json").read_text())
	rate = [(t0, (c1 - c0) / (t1 - t0) * 100) for (t0, c0), (t1, c1) in zip(samples, samples[1:])]

	def mean(a: float, b: float) -> float:
		values = [r for t, r in rate if a <= t < b]
		return sum(values) / max(len(values), 1)

	def at(offset: float, name: str) -> float:
		return marks[name] - marks["baseline"] + offset

	best = max(
		(o / 2 for o in range(0, 800)),
		key=lambda o: mean(at(o, "logtime") + 1, at(o, "logtime") + 25) - mean(at(o, "baseline") + 3, at(o, "baseline") + 27),
	)
	baseline = mean(at(best, "baseline") + 3, at(best, "baseline") + 27)
	result = {"offset_s": best, "baseline_pct": round(baseline, 2)}
	for name in ("wander", "halos"):
		start = at(best, f"saver-{name}")
		share = mean(start + 10, start + SAVER_RUN - 5)
		result[f"{name}_pct"] = round(share, 2)
		result[f"{name}_net_pct"] = round(share - baseline, 2)
	(out / "summary.json").write_text(json.dumps(result, indent=1) + "\n")
	return result


def main() -> int:
	if len(sys.argv) == 3 and sys.argv[1] == "--summarize":
		print(json.dumps(summarize(Path(sys.argv[2])), indent=1))
		return 0
	parser = argparse.ArgumentParser()
	parser.add_argument("--scr", required=True, type=Path, help="a folder with AGLOGON.SCR and logontime.exe")
	parser.add_argument("--base", required=True, type=Path)
	parser.add_argument("--out", required=True, type=Path)
	parser.add_argument("--work", type=Path, default=Path.home() / ".cache/afterglow-savers/logon-cost")
	parser.add_argument("--mode", help="a display mode to change to first, such as 1920x1080")
	parser.add_argument("--idle-check", action="store_true", help="stay past the signed-in user's timeout (about 13 minutes)")
	parser.add_argument("--wait-lock", type=float, default=1800, help="seconds to wait for a free QEMU slot")
	args = parser.parse_args()

	args.work.mkdir(parents=True, exist_ok=True)
	args.out.mkdir(parents=True, exist_ok=True)
	disk = args.work / "disk.img"
	disk.unlink(missing_ok=True)
	subprocess.run(["cp", "--reflink=auto", "--sparse=always", str(args.base), str(disk)], check=True)
	fat = fat_image(disk)
	fat.copy_in(args.scr / "AGLOGON.SCR", "ReactOS/system32/AGLOGON.SCR")
	fat.copy_in(args.scr / "logontime.exe", "LOGTIME.EXE")
	startup = args.work / "cost.cmd"
	startup.write_bytes(script(args.mode).encode("ascii"))
	fat.copy_in(startup, STARTUP)

	waited = time.monotonic()
	lock = take_lock()
	while lock is None:
		if time.monotonic() - waited > args.wait_lock:
			sys.exit("logon-cost: no free QEMU slot")
		time.sleep(20)
		lock = take_lock()

	vm = Vm(args.work, disk, memory=1024)
	samples = []
	stop = threading.Event()
	vm.start()
	begin = time.monotonic()
	pid = vm.process.pid
	print(f"logon-cost: QEMU pid {pid}", flush=True)

	def sample() -> None:
		while not stop.is_set():
			try:
				samples.append((round(time.monotonic() - begin, 2), cpu_seconds(pid)))
			except OSError:
				return
			stop.wait(1.0)

	sampler = threading.Thread(target=sample, daemon=True)
	sampler.start()
	until = 900 if args.idle_check else 520
	shots = [60, 90, 150, 200, 260, 330, 380, 450] + ([640, 700, 760, 820, 880] if args.idle_check else [])
	try:
		for at in shots:
			if at > until:
				break
			time.sleep(max(0.0, at - (time.monotonic() - begin)))
			vm.shot(args.out / f"t{at:03d}.png")
			print(f"logon-cost: shot at {at} s", flush=True)
		time.sleep(max(0.0, until - (time.monotonic() - begin)))
	finally:
		stop.set()
		vm.stop()
		lock.close()
	(args.out / "host-cpu.json").write_text(json.dumps(samples) + "\n")
	raw = args.work / "after.img"
	raw.unlink(missing_ok=True)
	subprocess.run(["qemu-img", "convert", "-O", "raw", "-S", "4k", str(vm.overlay), str(raw)], check=True)
	after = fat_image(raw)
	for name in OUTPUTS:
		if after.exists(name):
			after.copy_out(name, args.out / name)
	raw.unlink()
	vm.overlay.unlink(missing_ok=True)
	disk.unlink()
	for name in OUTPUTS:
		path = args.out / name
		if path.exists():
			print(f"--- {name}\n" + path.read_bytes().decode("latin-1"), flush=True)
	print(json.dumps(summarize(args.out), indent=1))
	return 0


if __name__ == "__main__":
	sys.exit(main())
