# LightTracker Architecture

LightTracker is built around one `#![no_std]` Rust playback engine (`crates/lighttracker-engine`) that renders bit-identical audio across three end-user frontends and a C99 decoder library:

- **Desktop player (`crates/lighttracker-gtk`)** — the native GTK 4 application users install on Linux and Windows.
- **Web player (`web/`)** — a zero-install live demo and offline-capable PWA published to GitHub Pages, backed by the engine compiled to WebAssembly (`crates/lighttracker-wasm`).
- **Command-line tool (`crates/lighttracker-cli`)** — a scriptable binary for inspecting, validating, rendering, and playing modules in automated workflows.
- **C99 decoder library (`crates/lighttracker-c`)** — static and shared native libraries with a single header for embedding LightTracker in host players and decoder plugins.

## Repository Layout

```text
├── crates/
│   ├── lighttracker-engine/     # Core #![no_std] + alloc tracker parser, replayer, mixer (libm only)
│   ├── lighttracker-wav/        # #![no_std] TPDF PCM16 quantizer and streaming WAV writer
│   ├── lighttracker-encoders/   # #![no_std] FLAC, MP3 (CBR + Info/LAME tag), and optional Ogg Vorbis
│   ├── lighttracker-transport/  # Real-time lock-free audio transport, ring buffers, optional cpal output
│   ├── lighttracker-app/        # Pure Elm-style desktop state machine and JSON session persistence
│   ├── lighttracker-cli-core/   # Pure CLI use cases, output routing, schema, and diagnostics
│   ├── lighttracker-gtk/        # GTK 4 desktop player, pattern grid, MPRIS2, OS file/dialog adapters
│   ├── lighttracker-cli/        # CLI binary (clap, terminal rendering, atomic writes, trash, signals)
│   ├── lighttracker-c/          # C99 ABI (staticlib/cdylib, cbindgen header, sole audited unsafe crate)
│   ├── lighttracker-wasm/       # Zero-import WebAssembly host for engine and WAV/FLAC/MP3 export (wasm-bindgen)
│   ├── lighttracker-fixtures/   # Deterministic module writers, corpus materializer, demo builder, and engine test suites
│   └── lighttracker-checks/     # Workspace CI invariants (#![no_std] purity, lint locks, publish = false)
├── web/                         # Astro static PWA frontend (src/, public/, astro.config.ts, tsconfigs)
├── data/                        # Desktop entry, AppStream metainfo, MIME XML, icons, man pages, completions
├── docs/                        # Architecture and playback compatibility documentation
├── packaging/                   # Arch AUR, Debian, Fedora, Flatpak, Nix, and Windows NSIS recipes
├── scripts/                     # Build, release, asset generation, and verification scripts
└── test/                        # Cross-frontend parity, web host, packaging, and E2E suites
```

## Core Engine (`crates/lighttracker-engine`)

- **Isolation:** `#![no_std]` + `extern crate alloc`, `#![forbid(unsafe_code)]`, depending solely on pinned `libm` (`dependencies.txt`). Compiles cleanly to `wasm32v1-none` to prove OS independence.
- **Formats:** FastTracker 2 (`.xm`), Impulse Tracker (`.it`), Scream Tracker 3 (`.s3m`) and 2 (`.stm`), ProTracker (`.mod`, 4-channel), MultiTracker (`.mtm`), UltraTracker (`.ult`), Composer 669 (`.669`), and Farandole Composer (`.far`).
- **Format-authentic playback & `PlayAs`:** Formats map onto closed `PlaybackRules` axes rather than format-tag branches, with `PlayAs::Tracker` (default) and `PlayAs::Openmpt` modes documented in [playback-decisions.md](playback-decisions.md).
- **Impulse Tracker path:** Impulse Tracker's model (`Module::with_impulse`) and replayer (`playback/impulse/`) run beside the shared tracker engine with 64 preallocated background NNA voices, resonant filter macros, and deterministic RNG.
- **Audio options:** `ModFilter` (`Off`, `A500`, `A1200`, with ProTracker `E0x` LED filter state preserved in seek snapshots), `InterpolationMode` (`None`, `Linear`, `Cubic`), stereo separation (`0..=200%`), and master gain (`-40..=+20 dB`) are applied identically across every frontend. Neutral defaults (`Off`, `Linear`, `100%`, `0 dB`) bypass extra math so default playback stays bit-exact.
- **Real-time safety:** Mixing and seeking allocate nothing after load; every format's text decodes in its tracker's character set (CP437, Windows-1252, or ProTracker ISO 8859-1).

## Sub-Songs and Unified Order Numbering

Modules may contain multiple independent tunes after an end code or unreachable from order `0`.

- **Unified order space (`0..module.total_orders()`):** Orders reachable from song `0` keep indices `0..module.orders().len()` so song `0`'s order list, warnings, and load cost never change. Additional pattern-naming entries inside the format's counted or fixed order table live in `Module::extra_orders()` (`crates/lighttracker-engine/src/model/order_list.rs`); padding past counted order-table lengths (MOD, MTM, XM, FAR) is ignored.
- **Lazy discovery (`crates/lighttracker-engine/src/playback/subsongs.rs`):** Sub-song discovery runs only when requested (`Song::song_count`, `measure_subsong_pass`, `engine_for_subsong`). Song `0` walks from `(0, 0)` producing visited rows $V_0$; each later song $k \ge 1$ begins at the earliest file-order entry whose pattern exists and shares no rows with $V_{<k}$.
- **Pass bounds and looping:** Single-pass measurement stops before repeating a visited row or at 3,600 seconds. In `Loop` mode, song `0` wraps seamlessly while incrementing `loop_count`; later songs wrap seamlessly on self-repeats and reset to their start order if execution enters an earlier song's rows or hits the pass cap.

## Frontends and Bindings

### Desktop Player (`lighttracker-app` + `lighttracker-gtk`)
- Pure Elm-style state machine in `lighttracker-app` decoupled from GTK/GLib/filesystem I/O.
- `lighttracker-gtk` drives the state loop on `glib::MainContext::spawn_local`, virtualizes pattern rows with `gtk::SliceListModel`, aligns channel headers and columns structurally via shared `gtk::SizeGroup`s, persists `session.json` under `glib::user_data_dir()`, and integrates MPRIS2 on Linux.
- Real-time audio runs through `lighttracker-transport`'s lock-free `rtrb` command/event rings and `cpal` (ALSA on Linux, WASAPI on Windows).

### Web Player (`lighttracker-wasm` + `web/`)
- `lighttracker-wasm` compiles `lighttracker-engine`, `lighttracker-wav`, and `lighttracker-encoders` (FLAC and MP3) to a single zero-import WebAssembly binary (no `TextDecoder` or host imports required in `AudioWorkletGlobalScope` or dedicated workers).
- All WebAssembly compilation happens off the main thread in dedicated module workers (`wasm-compiler.worker.ts`, `inspector.worker.ts`, `export.worker.ts`), handing a compiled `WebAssembly.Module` to `AudioWorkletNode` via `processorOptions` under a strict `'wasm-unsafe-eval'` Content Security Policy.
- Every song load and export creates a fresh `WebAssembly.Instance` so linear memory is reclaimed between tracks.

### Command-Line Tool (`lighttracker-cli-core` + `lighttracker-cli`)
- Pure, I/O-free use cases (`info`, `check`, `render`, `play`, `help`, `explain`, `describe`) live in `lighttracker-cli-core` behind injectable filesystem, trash, and audio ports.
- `lighttracker-cli` wires `clap` parsing, machine-readable JSON/JSONL output, atomic output writes, cross-platform trash, and terminal escaping.
- Native export encoders (`lighttracker-wav` + `lighttracker-encoders`) share the same Rust implementations compiled into `lighttracker-wasm` (alongside `libvorbis` via `ogg.wasm`), producing byte-identical WAV, FLAC, MP3, and Ogg Vorbis output across web, CLI, and desktop.

### C99 Decoder Library (`lighttracker-c`)
- Exposes an opaque `lt_module *` C99 ABI (`crates/lighttracker-c/include/lighttracker.h`, generated by `cbindgen` and pinned by `abi-pin.txt`).
- `lighttracker-c` is the sole workspace crate permitted audited `unsafe` code (`unsafe_code = "deny"` with `clippy::undocumented_unsafe_blocks = "deny"`).
- Built under `[profile.library]` (`panic = "unwind"` + LTO) so every FFI entry point catches panics, returns `LT_ERR_PANIC`, and poisons the handle rather than aborting the host process.
