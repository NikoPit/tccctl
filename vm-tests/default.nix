{
  pkgs,
  nixpkgs,
  rustPackage,
  cli,
}:

let
  inherit (pkgs) lib;
  # macos-tahoe-base includes auto-login and the Tart Guest Agent.
  image = "ghcr.io/cirruslabs/macos-tahoe-base@sha256:f747a1980f560701c3f91ea5559371df4d12d2ff78a4b0bf34ba2d48135bb51a";
  tart =
    (import nixpkgs {
      inherit (pkgs.stdenv.hostPlatform) system;
      config.allowUnfreePredicate = pkg: lib.getName pkg == "tart";
    }).tart;

  # The guest has no Nix store. Keep the CLI's SQLite dependency static.
  guestCli = cli.overrideAttrs { dontCargoUseSystemLibs = true; };
  probe = pkgs.callPackage ./probe { };
  guest = pkgs.runCommand "tccctl-vm-guest" { } ''
    mkdir "$out"
    echo ${lib.escapeShellArg image} > "$out/image"
    tar -cf "$out/guest.tar" -C ${guestCli}/bin tccctl -C ${probe} TCCProbe.app
  '';
  # sandbox-jail resolves Tart on PATH. Both entry points use this launcher.
  environment = pkgs.writeShellScriptBin "vm-test-env" ''
    export PATH=${lib.makeBinPath [ tart ]}:"$PATH"
    export TART_NO_AUTO_PRUNE=1
    export TCCCTL_VM_ENV=${guest}
    exec "$@"
  '';
  runner = rustPackage (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package { };
in
{
  tcc-probe = probe;
  vm-test-env = environment;
  vm-tests = pkgs.writeShellScriptBin "vm-tests" ''
    exec ${lib.getExe environment} ${lib.getExe runner} "$@"
  '';
}
