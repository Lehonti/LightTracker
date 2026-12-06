# LightTracker

One `#![no_std]` Rust tracker engine (`crates/lighttracker-engine`) sits at the center of LightTracker, powering
**three offline frontends and a C99 decoder library** with bit-identical audio and no account, telemetry, or network
access. Formats: FastTracker 2 (`.xm`), Impulse Tracker (`.it`), Scream Tracker 3 (`.s3m`) & 2 (`.stm`), ProTracker
(`.mod`, 4ch), MultiTracker (`.mtm`), UltraTracker (`.ult`), Composer 669 (`.669`), Farandole Composer (`.far`).

![LightTracker web player playing the demo song](web/public/screenshots/wide.png)

Try it in your browser at **https://lehonti.github.io/LightTracker/**, or install the native desktop player, CLI, or C
library below.

- **Desktop player (`lighttracker-gtk`)** — the native GTK 4.10+ player to install for daily listening: playlist, live
  patterns, channel mutes, order strip, sub-songs, song text, Linux MPRIS2, and audio export
  ([Desktop player](#desktop-player)).
- **Web player (`web/`)** — zero-install live demo on GitHub Pages and offline-capable static WASM PWA
  ([Build](#build), [Run with Docker](#run-with-docker)).
- **Command-line tool (`lighttracker`)** — stateless CLI for scripting, batch rendering (WAV/FLAC/MP3/Ogg Vorbis),
  validation, inspection, and playback ([Command-line tool](#command-line-tool)).
- **C99 decoder library (`lighttracker-c`)** — `liblighttracker_c.a` / `liblighttracker_c.so` + single header for
  embedding the engine in host players and decoder plugins ([C library](#c-library)).

Architecture and crate layout: [`docs/architecture.md`](docs/architecture.md). Playback rule choices:
[`docs/playback-decisions.md`](docs/playback-decisions.md).

### Web player

Load files/folders or click **Play the demo song** for scrolling pattern lanes. Zero outbound traffic beyond static
assets.

- **Playlist**: persisted; shuffle & repeat.
- **Stereo separation**: 0% (mono) → 100% (native) → 200%, easing hard-panned headphone fatigue; persisted; exports
  lock at 100%.
- **Interpolation**: Nearest (zero-order hold, crisp and aliased), Linear (default), Cubic; persisted; applied to exports.
- **MOD filter & Play as**: `.mod` hardware low-pass + `E0x` LED filter (`Off`, `A500`, `A1200`); `Tracker`
  vs `OpenMPT` rules; both persist and apply to exports.
- **Sub-songs & song text**: multi-song switcher (`Song 2 of 3`, `,`/`.`) persisted per track; song text (`T`) shows
  format, tracker, message, and verbatim instrument/sample names.
- **Channel & order strips**: activity-lit channel strip (scroll, solo, zoom) above; auto-following order strip (arrows,
  wheel, PgUp/PgDn, click-to-seek) below.
- **OS media session**: Android notifications, lock screen, media keys.
- **Export**: 48 kHz stereo WAV, FLAC, MP3 (320 kbit/s), Ogg Vorbis (q10), or batch ZIP.
- **PWA**: service-worker offline cache after first visit, `window-controls-overlay`, **Play the demo song** shortcut,
  Android TWA (`/.well-known/assetlinks.json` at origin root).

**Keys** Space play/pause · S stop · N / P next/prev track · , / . prev/next sub-song · ← / → prev/next order · I interpolation · F MOD filter · C Play as · T song text · L playlist · ? all keys

## Install

- **Web player**: https://lehonti.github.io/LightTracker/
- **Release binaries** (GitHub Releases; provenance verifiable via `gh attestation verify <file> -R Lehonti/LightTracker`):
  - **Linux**: `sudo tar -C / -xJf lighttracker-X.Y.Z-linux-x86_64.tar.xz` → `/usr/local` (CLI, desktop, C lib; glibc
    2.39, GTK 4.10+, ALSA).
  - **Flatpak**: `flatpak install --user lighttracker-X.Y.Z-x86_64.flatpak` (desktop + CLI, `VORBIS=0`; host files:
    `flatpak run --file-forwarding --command=lighttracker io.github.lehonti.LightTracker info @@ song.xm @@`).
  - **Windows**: `lighttracker-X.Y.Z-windows-x86_64-setup.exe` (selectable desktop, CLI, C lib);
    `lighttracker-X.Y.Z-windows-x86_64-cli.zip` (CLI only).
- **Nix**: `nix run github:Lehonti/LightTracker` (desktop) or `nix run github:Lehonti/LightTracker#cli -- --help`
  (CLI); from a local checkout, `nix run` / `nix run .#cli -- --help`.
- **Packaging recipes**: Arch (AUR), Debian, Fedora, Flatpak, and Nix definitions live in `packaging/`.
- **From source**: [Build](#build) → [Install from source](#install-from-source).

### Platforms

The `#![no_std]` engine targets any Rust platform bit-identically; host wrappers determine OS support.

- **Linux (`x86_64`)**: primary target — web player (Chromium, WebKit, Firefox via Playwright), CLI, GTK 4.10+ desktop
  player, and C library verified end-to-end (`npm run gate` on Ubuntu 24.04).
- **Windows (`x86_64`)**: desktop player verified in MSYS2 UCRT64 (GTK 4, WASAPI); CLI, C library, and NSIS installer
  built via MinGW-w64.
- **macOS & BSDs**: portable across Rust 1.97, GTK 4, and `cpal` (Core Audio on macOS), though host builds are not
  currently tested in CI.

Audio (`cpal`): ALSA on Linux, WASAPI on Windows, Core Audio on macOS. MPRIS2, `--install-desktop`, and CLI Ctrl+C
tempfile cleanup are Linux-specific.

## Build

Web player needs Node 22.23.4+, Rust `1.97.0` + `wasm32-unknown-unknown` (`rust-toolchain.toml`), `wasm-bindgen-cli`
(`0.2.130`), Binaryen `wasm-opt` (`132`).

```bash
npm ci
```

```bash
npm run build
```

Builds WASM engine (`target/wasm-shipped/`) and static site (`web/dist/`). `npm run dev` serves
`http://localhost:4321/` after `npm run build` (or `npm run wasm:shipped`). Subpath:
`npm run build -- --base /LightTracker/`.

`npm run gate` runs full verification (Rust, types, unit tests, builds, browser). Extra Linux prereqs: Rust `1.97.0`
(`rustfmt`, `clippy`, `wasm32v1-none`, `wasm32-unknown-unknown`, `x86_64-pc-windows-gnu`), `cargo-deny`, `cbindgen`
(`0.29.4`), `cc`, `c++`, `nm`, `pkg-config`, `libasound2-dev`, `libgtk-4-dev` (4.10+), `Xvfb`, `dbus-x11`,
`at-spi2-core`, `libglib2.0-bin`, `python3`, `make`, `readelf`, `desktop-file-validate`, `appstreamcli`, `ffmpeg`
(`libopenmpt`), Playwright Chromium.

### Install from source

Linux/POSIX: `make` builds CLI, desktop player, and C library; `make install` installs prebuilt files without
recompiling (`sudo` leaves `target/` user-owned). Windows: build via Cargo per
[Building and running on Windows](#building-and-running-on-windows) and [Command-line tool](#command-line-tool).

```bash
make
```

```bash
sudo make install
```

Override `PREFIX` (`/usr/local`), `DESTDIR`, `BINDIR`, `LIBDIR`, `INCLUDEDIR`, `DATADIR`, `MANDIR`, `PKGCONFIGDIR`,
completion dirs, `LICENSEDIR`; `make uninstall` with matching vars removes all installed files. `make VORBIS=0` drops
Ogg Vorbis export (no prebuilt `crates/lighttracker-encoders/vendor/ogg.wasm`). `make dist` builds reproducible source
and `cargo vendor` tarballs of `HEAD` (offline-buildable).

## Command-line tool

Standalone `lighttracker` CLI: inspect, validate, render (WAV/FLAC/MP3/Ogg Vorbis), play all nine formats; zero config,
zero network. Needs Rust `1.97.0` (+ `pkg-config`, `libasound2-dev` on Linux).

```bash
cargo build --locked --profile program -p lighttracker-cli --bin lighttracker
```

Output: `./target/program/lighttracker` (add `target/program` to `PATH`; try `web/public/demo.xm`):

```bash
lighttracker describe
lighttracker info song.xm
lighttracker check songs/
lighttracker render song.xm --output song.wav
lighttracker render song.xm --output song.flac
lighttracker render songs/ --into wavs/
lighttracker render songs/ --into mp3s/ --to mp3
lighttracker render song.xm --stereo-separation 50 --output song-50.wav
lighttracker render song.xm --interpolation cubic --output song-cubic.wav
lighttracker play --help
```

`lighttracker play song.xm` plays once through the default audio device.

- **`render` / `play`:** `--stereo-separation <0..200>` (default `100`), `--interpolation none|linear|cubic` (`none` =
  zero-order hold, `linear` default), `--mod-filter off|a500|a1200` (`.mod` filter, `off` default), `--song <N>` (`info`
  counts sub-songs; `render` names sub-song 2 `song (song 2).wav`).
- **`info` / `check` / `render` / `play`:** `--play-as tracker|openmpt` (default `tracker`).
- **Formats:** `--to wav|flac|mp3|ogg`, else `--output` extension, else WAV — bit-identical to web/desktop (MP3 320
  kbit/s: 32000/44100/48000 Hz; Ogg Vorbis: q10). FLAC/MP3 backpatch headers (need seekable files); WAV/Ogg stream over
  pipes.
- **Machine output & help:** `--format json|jsonl`, `lighttracker <COMMAND> --help`, `lighttracker describe` (schema &
  exit codes).

Workspace crates: `MIT`; `deny.toml` allows `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`,
`BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `Unicode-DFS-2016`. CLI & desktop embed vendored WASM Ogg Vorbis via
`wasmi` (`MIT OR Apache-2.0`;
[`crates/lighttracker-encoders/vendor/LICENSES.txt`](crates/lighttracker-encoders/vendor/LICENSES.txt),
[License](#license)). Linux `ldd target/program/lighttracker`: `libasound.so.2`, `libc.so.6`, `libm.so.6` (`LGPL-2.1+`),
`libgcc_s.so.1` (`GPL-3.0-with-GCC-exception`).

## Desktop player

![LightTracker GTK 4 desktop player](data/screenshots/player.png)

Native GTK 4.10+ player (`lighttracker-gtk`) sharing the web player's engine, controls (keyboard stereo separation, `I`
interpolation, `F` MOD filter, `C` Play as), sub-song switcher (`,`/`.`), song text (`T`), order strip (arrows, wheel,
←/→), and 48 kHz stereo export (WAV/FLAC/MP3/Ogg Vorbis; 100% stereo separation; matches `lighttracker render`). Adds
live pattern view with channel mutes, persisted playlist, and Linux MPRIS2.

Session (`glib::user_data_dir()`): `$XDG_DATA_HOME/lighttracker/session.json` (Linux, default
`~/.local/share/lighttracker/session.json`), `%LOCALAPPDATA%\lighttracker\session.json` (Windows). Linux build needs
Rust `1.97.0`, `pkg-config`, `libgtk-4-dev` (4.10+), `libasound2-dev`.

```bash
cargo build --locked --profile program -p lighttracker-gtk --bin lighttracker-gtk
./target/program/lighttracker-gtk
```

Linux/Freedesktop user-scoped desktop entry, icon, and `audio/x-far` MIME registration (`$XDG_DATA_HOME`):

```bash
./target/program/lighttracker-gtk --install-desktop
```

`--install-desktop` and MPRIS2 are Linux/Freedesktop-only: Windows ignores `.desktop`/`.svg`/MIME `.xml` (NSIS
installer registers Start Menu shortcuts and file associations), and MPRIS2 is a no-op outside Linux.

### Building and running on Windows

Two MSYS2 paths build on Windows `x86_64`:

1. **MSYS2 UCRT64** (MSYS2 default; verified x86_64 with GTK 4.24.1 & WASAPI):

   ```bash
   pacman -S mingw-w64-ucrt-x86_64-gtk4 mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-pkgconf mingw-w64-ucrt-x86_64-rust
   cargo build --locked --profile program -p lighttracker-gtk --bin lighttracker-gtk
   ```

   `mingw-w64-ucrt-x86_64-rust` ignores `rust-toolchain.toml` and builds with MSYS2 Rust (satisfies
   `rust-version = "1.97"`). Run `./target/program/lighttracker-gtk.exe` in UCRT64, or PowerShell/Explorer with
   `C:\msys64\ucrt64\bin` on `PATH`:

   ```powershell
   $env:PATH = "C:\msys64\ucrt64\bin;$env:PATH"
   .\target\program\lighttracker-gtk.exe
   .\target\program\lighttracker-gtk.exe .\web\public\demo.xm
   ```

2. **`rustup` + MSYS2 MINGW64** (used by `.github/workflows/release.yml`):

   In **MSYS2 MINGW64** (not UCRT64):

   ```bash
   pacman -S mingw-w64-x86_64-gtk4 mingw-w64-x86_64-gcc mingw-w64-x86_64-pkgconf
   rustup toolchain install 1.97.0-x86_64-pc-windows-gnu
   cargo build --locked --profile program --target x86_64-pc-windows-gnu -p lighttracker-gtk --bin lighttracker-gtk
   ```

   Run in MINGW64 or with `C:\msys64\mingw64\bin` on `PATH` (`--target` output:
   `target\x86_64-pc-windows-gnu\program\lighttracker-gtk.exe`).

**Toolchain & ABI:**

- Default `rustup` (`x86_64-pc-windows-msvc`) cannot link MSYS2 `.dll.a` libs (MSVC requires a separate
  `gvsbuild`/`vcpkg` GTK 4 build).
- `rustup` `x86_64-pc-windows-gnu` links `msvcrt` (**MINGW64**); **UCRT64** links UCRT — never mix.
- Outside MSYS2, put the matching `bin` dir (`C:\msys64\ucrt64\bin` or `C:\msys64\mingw64\bin`) on `PATH` for
  `libgtk-4-1.dll`, GSettings schemas, pixbuf loaders, and icons.

<details>
<summary><strong>Runtime shared libraries</strong></summary>

Dynamic host linkage only (nothing vendored; no `libadwaita`, no `libdbus-1`). Linux `ldd target/program/lighttracker-gtk`:

- **GTK 4, GLib/GIO/GObject/GModule, Pango, GDK-Pixbuf, ALSA, FriBidi, LibThai, LibDatrie, util-linux (`libmount`/`libblkid`), GNU C/math (`LGPL-2.1+`):**
  `libgtk-4.so.1`, `libglib-2.0.so.0`, `libgio-2.0.so.0`, `libgobject-2.0.so.0`, `libgmodule-2.0.so.0`,
  `libpango-1.0.so.0`, `libpangocairo-1.0.so.0`, `libpangoft2-1.0.so.0`, `libgdk_pixbuf-2.0.so.0`,
  `libasound.so.2`, `libfribidi.so.0`, `libthai.so.0`, `libdatrie.so.1`, `libmount.so.1`, `libblkid.so.1`,
  `libc.so.6`, `libm.so.6`.
- **Cairo & Graphite2 (`LGPL-2.1+` or `MPL-1.1`):** `libcairo.so.2`, `libcairo-gobject.so.2`,
  `libcairo-script-interpreter.so.2`, `libgraphite2.so.3`.
- **Transitive `GPL-2+` (Cairo/TIFF):** `liblzo2.so.2`, `libjbig.so.0`.
- **GNU runtime (`GPL-3.0-with-GCC-exception`):** `libgcc_s.so.1`, `libstdc++.so.6`.
- **Permissive/public-domain (`MIT`, `BSD`, `Apache-2.0`, `ISC`, `Zlib`, `FTL`, `IJG`, `Public-Domain`):**
  `libepoxy.so.0`, `libgraphene-1.0.so.0`, `libharfbuzz.so.0`, `libpixman-1.so.0`, `libpng16.so.16`,
  `libjpeg.so.8`, `libtiff.so.6`, `libwebp.so.7`, `libsharpyuv.so.0`, `libLerc.so.4`, `libdeflate.so.0`,
  `libbrotlidec.so.1`, `libbrotlicommon.so.1`, `libexpat.so.1`, `libfontconfig.so.1`, `libfreetype.so.6`,
  `libvulkan.so.1`, `libwayland-client.so.0`, `libwayland-egl.so.1`, `libX11.so.6`, `libXi.so.6`, `libXext.so.6`,
  `libXcursor.so.1`, `libXdamage.so.1`, `libXfixes.so.3`, `libXrandr.so.2`, `libXinerama.so.1`, `libXrender.so.1`,
  `libxcb.so.1`, `libxcb-render.so.0`, `libxcb-shm.so.0`, `libXau.so.6`, `libXdmcp.so.6`, `libxkbcommon.so.0`,
  `libz.so.1`, `libpcre2-8.so.0`, `libzstd.so.1`, `liblzma.so.5`, `libbz2.so.1.0`, `libbsd.so.0`, `libmd.so.0`,
  `libffi.so.8`, `libselinux.so.1`.

Windows linkage: MSYS2 GTK 4 (`libgtk-4-1.dll` + deps) and WASAPI (`mmdevapi.dll`, `AUDIOSES.DLL`); NSIS installer
bundles the GTK 4 runtime, notices, and `share\licenses\RUNTIME-PACKAGES.txt`.

</details>

## C library

`lighttracker-c` exposes a C99 ABI (C/C++) as `liblighttracker_c.a` / `liblighttracker_c.so`, header
[`crates/lighttracker-c/include/lighttracker.h`](crates/lighttracker-c/include/lighttracker.h), example
[`crates/lighttracker-c/examples/standin.c`](crates/lighttracker-c/examples/standin.c).

### Decoder call sequence

1. **Discovery (stateless):** verify `lt_interface_version() == LT_INTERFACE_VERSION`; query dotless extensions
   (`lt_extension_count`, `lt_extension`), media types (`lt_media_type_count`, `lt_media_type`), format table in
   recognition order (`lt_format_count`, `lt_format_info`, `lt_format_media_type_count`, `lt_format_media_type`),
   settling prefix (`lt_probe_settling_bytes`), bounds (`lt_stereo_separation_bounds`, `lt_gain_db_bounds`), and
   `*_count`/`*_default`/`*_name` for `lt_interpolation_*`, `lt_mod_filter_*`, `lt_play_as_*`.
2. **Probing (stateless):** `lt_probe(bytes, total_len)` → `LT_PROBE_YES` (+ format index), `LT_PROBE_NO`,
   `LT_PROBE_MORE`. Full files or `>= lt_probe_settling_bytes()` always settle (zero false negatives vs `lt_open`).
   Inputs `> 64 MiB` (`67,108,864` bytes, via `total_len` or `has_total_len == 0 && data_len > 67,108,864`) return
   `LT_OK` with `*out_result = LT_PROBE_NO`.
3. **Open & inspect:** `lt_open` (`LT_PLAY_AS_TRACKER`) or `lt_open_with` (`LT_PLAY_AS_TRACKER`/`LT_PLAY_AS_OPENMPT`,
   `libopenmpt` 0.7.3 heuristics; ModPlug XM/IT uses ModPlug mix/pan/IT filters, not ~40 XM / ~55 IT per-effect resets)
   on `<= 64 MiB` bytes (else `LT_ERR_TOO_LARGE`) → `lt_module *` (`Opened`). Metadata: `lt_module_format`,
   `lt_module_counts` (`out_orders` spans all sub-songs), `lt_module_order_rows`, `lt_module_title`,
   `lt_module_tracker`, `lt_module_instrument_name`, `lt_module_message_line_count`, `lt_module_message_line`. Sub-songs
   & length: lazy `lt_module_song_count`, `lt_measure_pass_frames` (sub-song 0), `lt_measure_song_pass_frames`.
4. **Start & audio loop:** `lt_start` (sub-song 0, default interp, `0 dB`) or `lt_start_song` (sub-song,
   `LT_MODE_ONCE`/`LT_MODE_LOOP`, stereo %, `LT_INTERP_*`, gain dB) → `Started` (re-calling restarts at frame 0, clears
   mutes, resets 16-bit quantizer, zeroes `out_loops`; invalid args preserve state). Audio thread:
   `lt_read_f32`/`lt_read_i16` (interleaved stereo), `lt_seek_frame`/`lt_seek_order_row`, controls (`lt_set_mode`,
   `lt_set_muted`, `lt_set_stereo_separation`, `lt_set_interpolation`, `lt_set_mod_filter` [`LT_MOD_FILTER_OFF` default,
   `A500`, `A1200`], `lt_set_gain_db`), `lt_position` (frame, ended, order, pattern, row, speed, tempo, loops).
5. **Close:** `lt_close` frees any handle (`Opened`/`Started`/`Faulted`; `NULL` → `LT_OK`).

### What the library does not do

- **Interleaved stereo only:** `L, R`; no mono downmix or multichannel.
- **No resampling:** caller sets rate in `lt_measure_*_pass_frames` and `lt_start*`.
- **Codes & counts only:** numeric `LT_ERR_*` and warning counts; no diagnostic strings.
- **No OOM recovery:** OOM aborts (Rust allocator default).

### Caller rules: threads, buffers, alignment, and handles

- **Threads & RT-safety:** zero global mutable state; distinct handles run concurrently; one handle migrates with
  external synchronization. Only `lt_open*`, first `lt_module_song_count`, `lt_measure_*_pass_frames`, `lt_start*`,
  and `lt_close` allocate/free; all other calls are lock-free and allocation-free (RT-safe).
- **Ownership & alignment:** caller-borrowed buffers only. Non-null pointers require `alignof(T)` (else `LT_ERR_ALIGN`);
  bounce unaligned `char *`/`void *` audio buffers via stack buffer + `memcpy`. `lt_start*` scratch is fixed-size; cap
  user rates (e.g. `8,000..192,000 Hz`) since unheard-tick buffers and `lt_measure_*_pass_frames` scale with rate.
- **Null & strings:** missing required pointers or `NULL` + non-zero length → `LT_ERR_NULL`. Text getters: `out_len` =
  UTF-8 bytes excluding NUL; `buf == NULL && buf_len == 0` queries length (`LT_OK`); `buf_len < needed + 1` leaves `buf`
  untouched → `LT_ERR_BUFFER_TOO_SMALL` (`*out_len = needed`); `buf_len >= needed + 1` writes NUL-terminated UTF-8
  (`LT_OK`).
- **Handles (`Opened → Started → Faulted`):** only `lt_open*` creates handles; use-after-`lt_close` is UB. Playback in
  `Opened` → `LT_ERR_NOT_STARTED`; non-`lt_close` in `Faulted` → `LT_ERR_FAULTED`.

### Caught faults and standard error

`[profile.library]` (`panic = "unwind"`) catches Rust unwinds at every FFI boundary so panics never abort the host.
Status calls return `LT_ERR_PANIC` and poison the handle (`Faulted`); the eleven infallible `uint32_t` getters
(`lt_interface_version`, `lt_format_count`, `lt_extension_count`, `lt_media_type_count`, `lt_probe_settling_bytes`,
`lt_interpolation_count`, `lt_interpolation_default`, `lt_mod_filter_count`, `lt_mod_filter_default`,
`lt_play_as_count`, `lt_play_as_default`) return constants (`0` if caught). Default panic hook logs to `stderr`
(`RUST_BACKTRACE=1` adds backtrace).

### Interface stability

Pre-1.0 ABI: `LT_INTERFACE_VERSION` bumps on any declaration, constant, or format-order change; check
`lt_interface_version() == LT_INTERFACE_VERSION` on load. Installed `.so` embeds SONAME (`liblighttracker_c.so.1`) for
parallel ABIs: `make lib` stages to `target/install/library/`; `make install` installs `.so` symlink, `.a`,
`lighttracker.h`, `lighttracker-c.pc` (`pkg-config --cflags --libs lighttracker-c`). In-tree build below omits SONAME
(`target/library/liblighttracker_c.so`). Verified on Linux; other OS packaging left downstream.

### Building and linking

Shipped static + shared libs (`[profile.library]`: LTO, overflow checks, unwind catch):

```bash
cargo rustc --locked --profile library -p lighttracker-c --crate-type staticlib,cdylib
```

Regenerate header (`cbindgen 0.29.4`; never hand-edit `lighttracker.h`):

```bash
cbindgen --config crates/lighttracker-c/cbindgen.toml --crate lighttracker-c --output crates/lighttracker-c/include/lighttracker.h
```

Dynamic stand-in (`target/library/liblighttracker_c.so`):

```bash
cc -std=c99 -Wall -Wextra -Wpedantic -Werror -Icrates/lighttracker-c/include crates/lighttracker-c/examples/standin.c -Ltarget/library -llighttracker_c -Wl,-rpath,'$ORIGIN/target/library' -o standin-shared
./standin-shared formats
./standin-shared info web/public/demo.xm
```

Static stand-in (`target/library/liblighttracker_c.a` + Rust `std` Linux libs):

```bash
cc -std=c99 -Wall -Wextra -Wpedantic -Werror -Icrates/lighttracker-c/include crates/lighttracker-c/examples/standin.c target/library/liblighttracker_c.a -lgcc_s -lutil -lrt -lpthread -lm -ldl -lc -o standin-static
./standin-static formats
./standin-static probe web/public/demo.xm
```

Static plugin `.so` hiding `lt_*`/Rust symbols (`-Wl,--exclude-libs,ALL`):

```bash
printf '#include "lighttracker.h"\nuint32_t my_plugin_abi(void) { return lt_interface_version(); }\n' > plugin.c
cc -std=c99 -Wall -Wextra -Wpedantic -Werror -fPIC -shared -Icrates/lighttracker-c/include plugin.c target/library/liblighttracker_c.a -Wl,--exclude-libs,ALL -lgcc_s -lutil -lrt -lpthread -lm -ldl -lc -o libmy_plugin.so
nm -D --defined-only libmy_plugin.so
```

### Licenses carried inside the C library

- **LightTracker (`lighttracker-c`, `lighttracker-engine`, `lighttracker-wav`), `libm`:** `MIT`.
- **Rust `std` (`core`, `alloc`, `std`, runtime):** `MIT OR Apache-2.0` (`Unicode-3.0`,
  `Apache-2.0 WITH LLVM-exception`).
- **Linux runtime deps (`ldd target/library/liblighttracker_c.so`):** `libgcc_s.so.1` (`GPL-3.0-with-GCC-exception`),
  `libc.so.6` / `libm.so.6` (`LGPL-2.1+`).

## Run with Docker

Builds static site and serves via nginx (Docker only):

```bash
docker build -t lighttracker .
```

```bash
docker run --rm -p 8080:80 lighttracker
```

Open http://localhost:8080.

## License

MIT © 2026 Lehonti Ramos. Fonts (VT323, Space Grotesk): SIL OFL 1.1; Ogg Vorbis: libvorbis & libogg (`BSD-3-Clause`)
via `wasm-media-encoders` (`MIT`); WASM crates (`libm`, `wasm-bindgen`, `cfg-if`, proc-macros): MIT, Apache-2.0,
Unicode-3.0. Notices: [`web/public/licenses.txt`](web/public/licenses.txt),
[`crates/lighttracker-encoders/vendor/LICENSES.txt`](crates/lighttracker-encoders/vendor/LICENSES.txt).

Third-party tracker, format, and hardware names mentioned in documentation or metadata are trademarks of their
respective owners and are used solely to identify supported module formats, compatibility modes, and modeled audio
characteristics.
