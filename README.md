# rs-pug

[![dependency status](https://deps.rs/repo/github/JustRoccat/rs-pug/status.svg)](https://deps.rs/repo/github/JustRoccat/rs-pug)
[![License: GPL-2.0](https://img.shields.io/badge/license-GPL--2.0-blue.svg)](LICENSE)
[![GitHub release](https://img.shields.io/github/v/release/JustRoccat/rs-pug)](https://github.com/JustRoccat/rs-pug/releases)
[![crates.io](https://img.shields.io/crates/v/rs-pug)](https://crates.io/crates/rs-pug)

Terminal music player. YouTube, SoundCloud, local files, and your own [Sonum](https://github.com/JustRoccat/Sonum) server. No browser.

![demo](./screenshots/00-image.png)
This screenshot above is using minimal ui lua from all-rspug repo!

## Install

```bash
cargo install rs-pug
```

Needs `mpv`. Streaming and downloads also need `yt-dlp` and `ffmpeg`.

```bash
#or install using AUR
yay -S rs-pug-bin
# or build it yourself
git clone https://github.com/JustRoccat/rs-pug
cd rs-pug
cargo build --release

```

### Nix

With flakes:
```bash
nix run github:JustRoccat/rs-pug
# or install to profile
nix profile install github:JustRoccat/rs-pug
```
The community maintains the nix flake. NixOS with a flake setup: [`nix-install.md`](./nix-install.md).


## What it does

Plays music from a few places in one UI: YouTube, SoundCloud, Sonum, local files. When YouTube breaks (and it does, see below), you just switch source instead of waiting for a fix.

Yes we support podcasts, radio and literally anything u connect, there are premade sources scripts here: [all-rspug](https://github.com/JustRoccat/all-rspug/)

Library and playlists live in SQLite, with search that actually finds things. Queue, track, position, volume all come back after restart.

Sound-wise: 10-band EQ with presets, loudnorm, replaygain, gapless. There is an FFT visualizer and a minimal mode if you want it quiet.

Keys are fully remappable, `:` opens a command palette, and a running instance can be poked over IPC (status bars etc). Discord Rich Presence is built in (`[discord]` in the config). Lua plugins can add pretty much anything: keybinds, panels, whole sources. Stuff like Last.fm lives in [all-rspug](https://github.com/JustRoccat/all-rspug/).

Full key list, EQ, themes, Sonum setup: [`docs-usage.md`](./docs-usage.md). Plugin API: [`docs.md`](./docs.md).

## YouTube keeps breaking

YouTube is moving to SABR-only streaming, which kills direct playback in every third-party player ([yt-dlp#12482](https://github.com/yt-dlp/yt-dlp/issues/12482)). Downloads still work. Until yt-dlp catches up, either force HLS in `~/.config/mpv/mpv.conf`:

```ini
ytdl-format=bestaudio[protocol=m3u8]/bestaudio[protocol^=m3u8]/bestaudio
```

(lower quality), or use SoundCloud, Sonum, or local files. Before opening a bug, update yt-dlp and mpv.

Also i wanted to clarify, youtube could be working for you, this is very random, also sometimes it's really just mpv or ytdlp so keep those updated

## Config

`~/.config/rs-pug/config.toml`. Plugins go in `~/.config/rs-pug/plugins/`. Local music defaults to `~/.config/rs-pug/music-local/`, more dirs can be added in the Options tab. MPRIS works without extra daemons; set `mpris_enabled = false` to stay off the bus.

Linux and Termux tested. WSL2 should work. Anywhere mpv and yt-dlp run.

[Discord](https://discord.gg/6FcBWwRQBX)

![demo](./screenshots/01-image.png)
![demo](./screenshots/02-image.png)
This screenshot above is using minimal ui lua from all-rspug repo!

![demo](./screenshots/03-image.png)
![demo](./screenshots/04-image.png)

Our AMAZING contributors

- [LargeModGames](https://github.com/LargeModGames)

- [PBMINE](https://github.com/PBMINE)
