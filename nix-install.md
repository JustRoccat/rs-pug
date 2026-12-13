# Nix install

The flake in this repo is kept up by [PBMINE](https://github.com/PBMINE). I don't run NixOS day to day, so if a NixOS update breaks the build, open an issue and say what you ran.

Tested targets: `x86_64-linux`, `aarch64-linux`, `x86_64-darwin`, `aarch64-darwin`. In practice people use the Linux ones.

mpv, yt-dlp and ffmpeg ship next to the binary through the wrapper in `nix/package.nix`. You don't need to install them by hand.

## Try it, keep it

No system changes, it only runs:

```bash
nix run github:JustRoccat/rs-pug
```

Keep it in your profile:

```bash
nix profile install github:JustRoccat/rs-pug
```

Back it out with `nix profile remove` (check the exact name with `nix profile list` first, it prints whatever name your nix gave it).

## NixOS in a flake setup

Pick method A or method B below. They end in the same binary, just wired up differently.

### 0. Switch on flakes

In `configuration.nix`:

```nix
nix.settings.experimental-features = [ "nix-command" "flakes" ];
```

Rebuild once. Without this every flake command errors out about experimental features.

### 1. Make your system flake if you lack one

A bare one looks like this (`my-host` is your hostname, change it):

```nix
{
  inputs = {
    nixpkgs.url = "nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs, ... }: {
    nixosConfigurations.my-host = nixpkgs.lib.nixosSystem {
      modules = [ ./configuration.nix ];
    };
  };
}
```

PBMINE's note under PR #5 used the tarball URL (`https://channels.nixos.org/nixos-unstable/nixexprs.tar.zst`). That works too. I use `nixpkgs/nixos-unstable` here because it matches this repo's own flake input, so `inputs.nixpkgs.follows` below lines up cleanly.

### 2. Add rs-pug as an input

```nix
rs-pug = {
  url = "github:JustRoccat/rs-pug";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

`follows` pins rs-pug to your nixpkgs instead of fetching a second copy. That keeps the closure smaller and avoids version skew. Leave it in.

### Method A: package straight from the input

No overlay. Your `configuration.nix` refers to the flake input directly.

flake `outputs`:

```nix
outputs = { self, nixpkgs, ... }@inputs: {
  nixosConfigurations.my-host = nixpkgs.lib.nixosSystem {
    specialArgs = { inherit inputs; };
    modules = [ ./configuration.nix ];
  };
};
```

`specialArgs` hands the flake inputs to `configuration.nix`. Skip that line and `inputs` is missing there (the "attribute 'inputs' missing" error).

`configuration.nix`:

```nix
{ pkgs, inputs, ... }:

{
  environment.systemPackages = [
    inputs.rs-pug.packages.${pkgs.stdenv.hostPlatform.system}.default
  ];
}
```

The `${pkgs.stdenv.hostPlatform.system}` part picks the build for your CPU and OS. Copy it as-is.

### Method B: through the overlay

The overlay adds `pkgs.rs-pug`, so every module (and home-manager) can use the plain name.

flake `outputs`:

```nix
outputs = { self, nixpkgs, rs-pug, ... }: {
  nixosConfigurations.my-host = nixpkgs.lib.nixosSystem {
    modules = [
      ./configuration.nix
      {
        nixpkgs.overlays = [
          rs-pug.overlays.default
        ];
      }
    ];
  };
};
```

`configuration.nix`:

```nix
{ pkgs, ... }:

{
  environment.systemPackages = with pkgs; [ rs-pug ];
}
```

There is a second spelling with `... }@inputs:` and `inputs.rs-pug.overlays.default` in the overlay list. Both spellings do the same thing, use the one that fits the rest of your flake.

### 3. Rebuild

```bash
sudo nixos-rebuild switch --flake .#my-host
```

## Swap ffmpeg or yt-dlp

`nix/package.nix` takes two knobs: `decoder` (default `ffmpeg`) and `downloader` (default `yt-dlp`). Set either to `null` to drop it.

With the overlay loaded, override where you install:

```nix
# lighter YouTube backend
(rs-pug.override { downloader = pkgs.yt-dlp-light; })

# no downloader at all (local files, Sonum and SoundCloud keep working)
(rs-pug.override { downloader = null; })

# full ffmpeg instead of the default split
(rs-pug.override { decoder = pkgs.ffmpeg-full; })

# headless box, no display libs
(rs-pug.override { decoder = pkgs.ffmpeg-headless; })
```

Without the overlay, same idea, longer path:

```nix
(inputs.rs-pug.packages.${pkgs.stdenv.hostPlatform.system}.default.override { downloader = pkgs.yt-dlp-light; })
```

## Hack on it

```bash
nix develop github:JustRoccat/rs-pug
```

Drops you in a shell with the build deps plus rust-analyzer and clippy (see `devShells` in `flake.nix`).

## Update

```bash
nix flake update rs-pug
sudo nixos-rebuild switch --flake .#my-host
```

Profile installs: `nix profile upgrade 'github:JustRoccat/rs-pug'` (or whatever name `nix profile list` shows).

## When it breaks

- `experimental feature 'flakes' is disabled`: step 0 did not apply, rebuild config first.
- `attribute 'inputs' missing` in configuration.nix: `specialArgs` missing (method A).
- `attribute 'rs-pug' missing` with `pkgs.rs-pug`: overlay not in `modules` (method B).
- Builds fine but YouTube fails: same as every other install, update yt-dlp and mpv and read "YouTube keeps breaking" in the README. Not a Nix bug.
