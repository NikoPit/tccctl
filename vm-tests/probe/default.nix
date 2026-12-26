{
  lib,
  stdenv,
  swift,
  rcodesign,
}:

stdenv.mkDerivation {
  pname = "tcc-probe";
  version = "1";
  src = ./.;
  strictDeps = true;
  nativeBuildInputs = [ swift ];

  buildPhase = ''
    runHook preBuild
    swiftc -target ${stdenv.hostPlatform.swift.triple} -O main.swift -o TCCProbe
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    contents="$out/TCCProbe.app/Contents"
    install -Dm644 Info.plist "$contents/Info.plist"
    install -Dm755 TCCProbe "$contents/MacOS/TCCProbe"
    runHook postInstall
  '';

  postFixup = ''
    ${lib.getExe rcodesign} sign "$out/TCCProbe.app"
  '';
}
