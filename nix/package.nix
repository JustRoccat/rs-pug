{
  rustPlatform,
  lib,
  makeBinaryWrapper,
  mpv-unwrapped,
  # User could override this with yt-dlp-light for lighter binary, this default to yt-dlp
  audioDownloader ? yt-dlp,
  # User could override this with ffmpeg-full or ffmpeg-headless, this default to ffmpeg
  audioDecoder ? ffmpeg,
  pkg-config,
  yt-dlp,
  ffmpeg,
  sqlite,
}:
let
  cargo = lib.importTOML ../Cargo.toml;
  chosenDownloader = lib.optional (audioDownloader != null) audioDownloader;
  chosenDecoder = lib.optional (audioDecoder != null) audioDecoder;
  runtimeDependencies = [
    mpv-unwrapped
  ]
  ++ chosenDownloader
  ++ chosenDecoder;
in
rustPlatform.buildRustPackage {
  pname = cargo.package.name;
  version = cargo.package.version;
  src = lib.cleanSource ../.;

  cargoLock = {
    lockFile = ../Cargo.lock;
  };

  nativeBuildInputs = [
    makeBinaryWrapper
    pkg-config
  ];

  buildInputs = [
    sqlite
  ];

  postInstall = ''
    wrapProgram $out/bin/${cargo.package.name} \
    --prefix PATH : ${lib.makeBinPath runtimeDependencies}
  '';

  meta = {
    description = cargo.package.description;
    homepage = cargo.package.repository;
    license = lib.licenses.gpl2Only;
    platforms = lib.platforms.unix;
    maintainers = [
      {
        name = "pbmine";
        github = "pbmine";
        githubId = 93832445;
      }
    ];
    mainProgram = cargo.package.name;
  };
}
