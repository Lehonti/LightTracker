# LightTracker's command-line tool, desktop player and C library, built with the project's Makefile: the file nixpkgs
# takes as pkgs/by-name/li/lighttracker/package.nix, the release's tag fetched from GitHub with its crates by
# cargoHash. The flake at the repository's root builds this same file from the checkout instead (its own Cargo.lock):
#
#   nix build                    the programs, the library and their data from this checkout
#   nix run                      the desktop player
#   nix run .#cli -- --help      the command-line tool
#
# A release moves `version`, then the two hashes: build once with each set to lib.fakeHash and copy the hash Nix prints.
{
  lib,
  rustPlatform,
  fetchFromGitHub,
  pkg-config,
  wrapGAppsHook4,
  alsa-lib,
  gtk4,
  # Ogg Vorbis export runs libvorbis compiled to WebAssembly (crates/lighttracker-encoders/vendor/ogg.wasm).
  withVorbis ? true,
}:

let
  make = "make CARGO_FLAGS='--offline --frozen'${lib.optionalString (!withVorbis) " VORBIS=0"}";
in
rustPlatform.buildRustPackage (finalAttrs: {
  pname = "lighttracker";
  version = "0.1.0";

  src = fetchFromGitHub {
    owner = "Lehonti";
    repo = "LightTracker";
    tag = "v${finalAttrs.version}";
    hash = lib.fakeHash;
  };
  cargoHash = lib.fakeHash;

  nativeBuildInputs = [
    pkg-config
    wrapGAppsHook4
  ];
  buildInputs = [
    alsa-lib
    gtk4
  ];

  buildPhase = ''
    runHook preBuild
    ${make} cli gtk lib
    runHook postBuild
  '';
  # The engine's, the encoders' and the WAV writer's own tests; the others need the corpus the TypeScript suites write.
  checkPhase = ''
    runHook preCheck
    cargo test --offline --frozen --profile program --lib ${lib.optionalString (!withVorbis) "--no-default-features "}-p lighttracker-engine -p lighttracker-encoders -p lighttracker-wav
    runHook postCheck
  '';
  installPhase = ''
    runHook preInstall
    ${make} install PREFIX=$out
    runHook postInstall
  '';

  meta = {
    description = "Tracker music module player: command-line tool, desktop player and C library";
    homepage = "https://github.com/Lehonti/LightTracker";
    changelog = "https://github.com/Lehonti/LightTracker/blob/v${finalAttrs.version}/CHANGELOG.md";
    license = [ lib.licenses.mit ] ++ lib.optional withVorbis lib.licenses.bsd3;
    sourceProvenance = [ lib.sourceTypes.fromSource ] ++ lib.optional withVorbis lib.sourceTypes.binaryBytecode;
    # nixpkgs takes a new package with its maintainer's handle from maintainers/maintainer-list.nix.
    maintainers = [ ];
    mainProgram = "lighttracker-gtk";
    platforms = lib.platforms.linux;
  };
})
