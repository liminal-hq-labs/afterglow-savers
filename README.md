# Afterglow Screensavers

<p align="center"><img src="assets/hero.svg" alt="Afterglow Screensavers — four screensavers and a collection for the Afterglow ReactOS" width="100%"></p>

<p align="center">
  <a href="https://github.com/liminal-hq-labs/afterglow-savers/actions/workflows/ci.yml"><img src="https://github.com/liminal-hq-labs/afterglow-savers/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <img src="https://img.shields.io/badge/status-experimental-a3e635" alt="Status: experimental">
  <img src="https://img.shields.io/badge/licence-Apache--2.0%20OR%20MIT-3fb950" alt="Licence: Apache-2.0 OR MIT">
</p>

Four screensavers and a collection in the Afterglow colours, for the Afterglow-themed ReactOS and any Windows that runs `.scr` files.

| Saver | What you see |
| --- | --- |
| **Afterglow Ink** | Marbled ink folding on dark water, now and then rising into aurora curtains |
| **Afterglow Twilight** | A tiny painted planet turning in a glowing atmosphere, with moons and satellites |
| **Afterglow Cracktro** | A demoscene intro: copper bars, plasma, a rotozoomer, a tunnel and a sine scroller |
| **Afterglow Maze** | A walk through dusk architecture with polished floors and glowing sun windows |
| **Afterglow Collection** | All four in turn, with cross-fades |

There is also a fifth, for Quill users to find: **Quill Ghostwriter**, a document that writes itself. It ships with Quill, not here.

Every saver plays a quiet generated soundtrack while it runs (untick "Play sound" in its settings to keep it silent; the preview in Display Properties is always silent). Every saver is drawn by a software renderer on the CPU (no OpenGL), in a tiny `no_std` Rust program with no C runtime that runs on a Pentium. Each has a quality ladder, from a quarter-resolution render for a Pentium III to full resolution with every effect on a modern machine, and the same finishing: glow, light streaks, vignette, film grain, optional letterbox.

> **Status:** experimental, no releases. All four scenes, the Collection and Quill Ghostwriter render on the host and are tested; the Windows `.scr` programs are being built, then run in the ReactOS guest.

## Screenshots

![Four frames from the savers' own renderer on the host: Ink as folded rose, orange and violet bands on dark water, Twilight as a small painted planet with a bright star and moons, Cracktro as copper bars with glowing octagons, and Maze as a walk down a crenellated sandstone wall at dusk](docs/images/savers-ink-twilight-cracktro-maze.png)

*Ink, Twilight, Cracktro and Maze (left to right, top to bottom). Each is one frame from `savers-preview` at 640 × 360, seed 1, default settings, at 20 seconds (30 for Cracktro), set in a grid and reduced to 96 colours. It is the host renderer, which the Windows `.scr` programs share; it is not a capture of the programs running, and the Collection and Ghostwriter are not shown.*

![ReactOS Display Properties on the Screen Saver tab with Afterglow Twilight chosen, its planet shown in the monitor preview, and the Settings and Preview buttons](docs/images/savers-reactos-display-properties-twilight.png)

*Display Properties on ReactOS, Screen Saver tab, with Afterglow Twilight chosen and its preview in the monitor. Captured in QEMU on 27 November 2026 from an earlier build of the saver, and not re-taken. It does not show the settings dialog or a saver running full-screen.*

## Install

Copy the `.scr` files into `C:\ReactOS\system32` (or `C:\Windows\System32`), then pick one under **Display Properties > Screen Saver**, where **Settings** opens its options.

## Linux

Afterglow Twilight also runs on the graphics card on Linux (X11 and Wayland), at 4K, as a fullscreen saver, an xscreensaver hack or in a window, with sound through ALSA (PipeWire and PulseAudio answer to it):

```sh
bash platforms/linux/install.sh                    # builds and installs under ~/.local, no sudo
afterglow-twilight-gpu                             # fullscreen; any key, click or 10 px of movement ends it
afterglow-twilight-gpu --window 1280x720 --palette Aurora --scale 75
afterglow-twilight-gpu --shot twilight.png --size 3840x2160 --at 40
```

Settings live in `~/.config/liminal-hq/afterglow-savers/twilight.toml` (`--write-config` makes it). [docs/linux-edition.md](docs/linux-edition.md) has the modes, the xscreensaver line, GNOME, KDE and swayidle, the tests and the numbers.

## Build and look

With Rust 1.98.0 (`rust-toolchain.toml` pins it):

```sh
make check                                                         # the gate
cargo run -p savers-preview --release -- frames --scene ink --to 20 --out previews/ink
cargo run -p savers-preview --release -- bench --scene ink --size 800x600
```

## Learn more

- [SPEC.md](SPEC.md): what each saver does, its settings and registry values
- [docs/scenes.md](docs/scenes.md): the storyboard
- [docs/art.md](docs/art.md): the look and the palettes
- [docs/reactos-scr.md](docs/reactos-scr.md): how ReactOS runs a screensaver
- [docs/decisions.md](docs/decisions.md): why things are the way they are
- [docs/linux-edition.md](docs/linux-edition.md): the Linux edition on the graphics card
- [docs/testing.md](docs/testing.md): the gate, the preview tool and the guests

## Contributing

Issues and pull requests are welcome. The house rules are in [AGENTS.md](AGENTS.md); run the checks it lists before opening a pull request.

## Part of Liminal HQ Labs

Afterglow Screensavers is a [Liminal HQ Labs](https://github.com/liminal-hq-labs) experiment. Experiments from Liminal HQ — early, rough and open. If it proves itself, it [graduates](https://github.com/liminal-hq-labs/.github/blob/main/docs/labs-charter.md#graduation) to [Liminal HQ](https://github.com/liminal-hq).

## Licence

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.
