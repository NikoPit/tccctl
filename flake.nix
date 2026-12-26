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
          rustPackage =
            package: attrs:

            pkgs.rustPlatform.buildRustPackage (
              {
                pname = package.name;
                inherit (package) version;
                src = lib.fileset.toSource {
                  root = ./.;
                  fileset = lib.fileset.unions [
                    ./Cargo.toml
                    ./Cargo.lock
                    ./src
                    ./vm-tests/Cargo.toml
                    ./vm-tests/src
                    ./vm-tests/tests
                  ];
                };
                cargoLock.lockFile = ./Cargo.lock;
                cargoBuildFlags = [
                  "-p"
                  package.name
                ];
                cargoTestFlags = [
                  "-p"
                  package.name
                ];
                meta = {
                  inherit (package) description;
                  mainProgram = package.name;
                  platforms = lib.platforms.darwin;
                };
              }
              // attrs
            );

          vm = import ./vm-tests {
            inherit pkgs nixpkgs rustPackage;
            cli = self.packages.${system}.default;
          };
        in
        {
          default = rustPackage manifest {
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = [ pkgs.sqlite ];
          };
          inherit (vm) vm-tests vm-test-env tcc-probe;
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
