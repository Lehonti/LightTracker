# The default build's surfaces (man pages, completions, metainfo, the CLI's help) as a build without Ogg Vorbis
# export (make VORBIS=0, cargo --no-default-features) words them. make install applies it to the files it installs;
# crates/lighttracker-cli/tests/golden_and_surfaces.rs, run without the vorbis feature, holds it to what that build
# itself generates.
s/WAV, FLAC, MP3, or Ogg Vorbis/WAV, FLAC, or MP3/g
s/WAV, FLAC, MP3 or Ogg Vorbis/WAV, FLAC or MP3/g
s/wav|flac|mp3|ogg/wav|flac|mp3/g
s/wav flac mp3 ogg/wav flac mp3/g
s|<project_license>MIT AND BSD-3-Clause</project_license>|<project_license>MIT</project_license>|
/^mp3\\t''$/{
N
s/\nogg\\t''"$/"/
}
