{
        rustPlatform,
        lib,
        makeBinaryWrapper,
        mpv-unwrapped,
        # User could override this with ffmpeg-full or ffmpeg-headless, this default to ffmpeg
        decoder ? ffmpeg,
        # User could override this with yt-dlp-light for lighter binary, this default to yt-dlp
        downloader ? yt-dlp,
        pkg-config,
        yt-dlp,
        ffmpeg,
        sqlite,
}:
let
        cargo = lib.importTOML ../Cargo.toml;
        chosenDownloader = lib.optional (downloader != null) downloader;
        chosenDecoder = lib.optional (decoder != null) decoder;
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
                --prefix PATH :  ${lib.makeBinPath runtimeDependencies}
        '';

        meta = {
                description = cargo.package.description;
                homepage = cargo.package.repository;
                license = lib.licenses.gpl2Only;
                maintainers = with lib.maintainers; [ pbmine ];
                mainProgram = cargo.package.name;
        };
}
