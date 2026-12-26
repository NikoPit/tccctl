{
  description = "A command-line tool to grant, deny, and reset macOS TCC permissions for individual apps.";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:

    let
      inherit (nixpkgs) lib;
      eachDarwin = lib.genAttrs lib.platforms.darwin;
      manifest = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package;
    in
    {
      packages = eachDarwin (
        system:

        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = manifest.name;
            inherit (manifest) version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./src
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = [ pkgs.sqlite ];
            meta = {
              inherit (manifest) description;
              mainProgram = manifest.name;
              platforms = lib.platforms.darwin;
            };
          };
        }
      );

      apps = eachDarwin (system: {
        default = {
          type = "app";
          program = lib.getExe self.packages.${system}.default;
          meta.description = manifest.description;
        };
      });

      devShells = eachDarwin (
        system:

        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              nixfmt
            ];
          };
        }
      );
    };
}
