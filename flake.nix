{
  description = "LightTracker: a tracker music module player";

  # nixos-26.05 carries rustc 1.95, older than the workspace's 1.97.
  inputs.nixpkgs.url = "https://channels.nixos.org/nixos-26.11/nixexprs.tar.xz";

  outputs =
    { self, nixpkgs }:
    let
      forEachSystem = nixpkgs.lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
      ];
    in
    {
      # nixpkgs' file, from this checkout and its own Cargo.lock in place of the release's tag and cargoHash.
      packages = forEachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = (pkgs.callPackage ./packaging/nix/package.nix { }).overrideAttrs {
            src = self;
            cargoDeps = pkgs.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
          };
        }
      );
      apps = forEachSystem (
        system:
        let
          lighttracker = self.packages.${system}.default;
          app = program: description: {
            type = "app";
            program = "${lighttracker}/bin/${program}";
            meta = { inherit description; };
          };
        in
        {
          default = app "lighttracker-gtk" "The desktop player";
          cli = app "lighttracker" "The command-line tool";
        }
      );
    };
}
