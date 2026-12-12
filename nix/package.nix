{
        rustPlatform,
        lib,
        makeBinaryWrapper,
        mpv,
        # User could override this with ffmpeg or ffmpeg-full, this default to ffmpeg-headless
        decoder ? ffmpeg-headless,
        # User could override this with yt-dlp-light for lighter binary, this default to yt-dlp
        downloader ? yt-dlp,
        yt-dlp,
        ffmpeg-headless,
        sqlite,
}:
let
        cargo = lib.importTOML ../Cargo.toml;
        choosenDownloader = lib.optional (downloader != null) downloader;
        choosenDecoder = lib.optional (decoder != null) decoder;
        runtimeDependencies = [
                mpv
                sqlite
        ]
        ++ choosenDownloader
        ++ choosenDecoder;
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
        ];

        buildInputs = runtimeDependencies;

        postInstall = ''
                wrapProgram $out/bin/rs-pug \
                --suffix PATH :  ${lib.makeBinPath runtimeDependencies}
        '';

        meta = {
                description = cargo.package.description;
                homepage = cargo.package.repository;
                license = lib.licenses.gpl2Only;
                maintainers = with lib.maintainers; [ pbmine ];
                mainProgram = cargo.package.name;
        };
}
