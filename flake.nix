{
  description = "tuicr: Review AI-generated diffs like a GitHub pull request, right from your terminal.";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      tuicr-package =
        {
          lib,
          rustPlatform,
          aws-lc,
          libgit2,
          oniguruma,
          pkg-config,
          zlib,
        }:
        rustPlatform.buildRustPackage {
          pname = "tuicr";
          version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;

          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./src
              ./skills/tuicr
              ./tests
              ./Cargo.toml
              ./Cargo.lock
              ./README.md
              ./LICENSE
            ];
          };

          cargoLock = {
            lockFile = ./Cargo.lock;
          };

          strictDeps = true;

          nativeBuildInputs = [ pkg-config ];
          buildInputs = [
            aws-lc
            libgit2
            oniguruma
            zlib
          ];

          # nixpkgs still ships libgit2 1.9. Allow libgit2-sys to build its bundled 2.0.
          preBuild = ''
            unset LIBGIT2_NO_VENDOR
          '';

          # Full test suite runs in CI / nix develop.
          doCheck = false;

          meta = {
            description = "Review AI-generated diffs like a GitHub pull request, right from your terminal";
            homepage = "https://github.com/agavra/tuicr";
            license = lib.licenses.mit;
            mainProgram = "tuicr";
            platforms = lib.platforms.unix;
          };
        };

      inherit (nixpkgs) lib;
      systems = lib.systems.flakeExposed;
      forAllSystems = lib.genAttrs systems;
      nixpkgsFor = forAllSystems (system: nixpkgs.legacyPackages.${system});
    in
    {
      checks = forAllSystems (system: {
        inherit (self.packages.${system}) tuicr tuicr-debug;
      });

      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgsFor.${system};
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.rustc
              pkgs.cargo
              pkgs.clippy
              pkgs.rustfmt
              pkgs.rust-analyzer
              pkgs.pkg-config
              pkgs.aws-lc
              pkgs.libgit2
              pkgs.oniguruma
              pkgs.zlib
              pkgs.git
              pkgs.jujutsu
              pkgs.mercurial
              pkgs.tmux
              pkgs.uv
            ];

            env = {
              RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
            };
          };
        }
      );

      formatter = forAllSystems (system: nixpkgsFor.${system}.nixfmt);

      packages = forAllSystems (
        system:
        let
          tuicr = nixpkgsFor.${system}.callPackage tuicr-package { };
        in
        {
          inherit tuicr;
          tuicr-debug = tuicr.overrideAttrs (
            newAttrs: oldAttrs: {
              pname = oldAttrs.pname + "-debug";
              cargoBuildType = "debug";
              cargoCheckType = newAttrs.cargoBuildType;
              dontStrip = true;
            }
          );
          default = tuicr;
        }
      );

      overlays.default = final: _: {
        tuicr = final.callPackage tuicr-package { };
      };
    };
}
