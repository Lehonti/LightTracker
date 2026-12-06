# Changelog

Notable changes to LightTracker, newest first.

## 0.1.0 — 2026-12-02

The first release: one no_std Rust engine powering the desktop player, the web player, the command-line tool, and
the C99 decoder library, playing nine tracker formats with bit-identical output across all four.

- FastTracker 2, Impulse Tracker, Scream Tracker 3 and 2, ProTracker, MultiTracker, UltraTracker, Composer 669, and
  Farandole Composer modules, each played by its own tracker's rules
- Native GTK 4 desktop player, static offline WASM web player, stateless CLI, and C99 library (liblighttracker_c)
- Playlist of files and folders, live pattern view, order strip, channel mutes, stereo separation, interpolation
  (Nearest, Linear, Cubic), MOD output filters (Off, A500, A1200), and Play as compatibility mode
  (Tracker or OpenMPT)
- Sub-song switching for multi-song files, and song text with messages and instrument/sample names
- Bit-identical export as WAV, FLAC, MP3, or Ogg Vorbis
