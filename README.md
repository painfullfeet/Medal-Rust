<div align="center">

<img src="assets/icone.png" alt="Medal Rust logo" width="96">

# Medal Rust

**Something great just happened? Press F8, it is saved.**

Free and open-source game clip recorder for Windows 10 and 11, written in Rust.<br>
No account, no ads, no upload: your clips stay on your PC.

[![Version](https://img.shields.io/github/v/release/painfullfeet/Medal-Rust?include_prereleases&label=Version&color=c96a3b)](https://github.com/painfullfeet/Medal-Rust/releases)
![Status: beta](https://img.shields.io/badge/Status-beta-c96a3b)
![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)
[![License GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)

[Download for Windows](https://github.com/painfullfeet/Medal-Rust/releases)

**English** · [Français](README.fr.md)

</div>

<br>

<p align="center">
  <img src="docs/screenshots/bibliotheque.png" alt="Clip library" width="820">
</p>

> [!NOTE]
> **This is a beta.** It works, but it has only been tested on one PC so far, and the interface is in French only.
> Please report what goes wrong in the [Issues](https://github.com/painfullfeet/Medal-Rust/issues).

## What it does

Medal Rust keeps the last moments of your screen in memory. When you press `F8`, it writes them to a video file. Until then, nothing is written to disk.

- **Instant clips**: the last 15 seconds to 5 minutes. Press again and you get another full clip.
- **Long recordings**: a whole screen, a game, or a single window, picked from live previews.
- **Separate sound**: game, microphone and Discord each have their own track, so you can change their volume afterwards.
- **Clearer voice**: noise and headset echo removal, steady volume, game lowered while you talk.
- **Library**: search, favourites, albums, trash, and a storage limit you choose.
- **Player**: lossless trimming, slow motion, frame by frame, full screen.
- **Editor**: put several clips together, add text, zoom and change the speed.
- **Sharing**: 20, 50 or 100 MB files, vertical or square, H.264, H.265 or GIF, copied and ready to paste.
- **Stays on watch**: closing the window keeps recording from the icon near the clock.
- **Your style**: 4 themes and 5 quiet accent colours.

## Screenshots

<p align="center">
  <img src="docs/screenshots/lecteur.png" alt="Player" width="49%">
  <img src="docs/screenshots/montage.png" alt="Editor" width="49%">
</p>
<p align="center">
  <img src="docs/screenshots/partage.png" alt="Sharing" width="49%">
  <img src="docs/screenshots/reglages.png" alt="Settings" width="49%">
</p>

<sub>The games shown are made up for these screenshots.</sub>

## Installation

1. Download `Installer-Medal-Rust-x.y.z.exe` from the [releases page](https://github.com/painfullfeet/Medal-Rust/releases) (about 20 MB). Keep the file name: it is what opens the installer.
2. Run it and follow the steps. No admin rights needed.
3. The app installs for your Windows account only, in `%LOCALAPPDATA%\Programs\Medal Rust`.

If Windows shows "Windows protected your PC", click **More info** then **Run anyway**. This happens with free software that has no paid code-signing certificate. You can compare the file with the SHA-256 published with each release: `Get-FileHash .\Installer-Medal-Rust-x.y.z.exe`.

**Update**: run the installer of the new version. Your clips and settings are kept.<br>
**Uninstall**: Windows Settings, Apps, Medal Rust, Uninstall.

## How to use

| Key | Action |
|---|---|
| `F8` | Save the last moments |
| `Pause` | Start or stop a long recording |
| `Space` | Play or pause, in the player and the editor |
| `S` | Split at the current position, in the editor |

The first two work from inside a game and can be changed in the settings. Clips are saved in `Videos\Clips`, shared files in `Videos\Clips\Partages`.

## Privacy and anti-cheat

- The app makes no network connection: no account, no statistics, no automatic upload.
- It never injects anything into games and never reads their memory. It uses the standard Windows screen capture.
- Games are recognised from the list Windows already keeps, and from the folders of game stores.

## Known limits of the beta

- French interface only.
- Tested on Windows 10 with an NVIDIA card. Other cards should work, or you can pick the processor in the settings.
- Not checked yet: exclusive full-screen games, several screens, and long sessions with real Discord calls.
- On Windows 10, a yellow border can appear around a window while it is recorded. It is not in the video.
- H.265 needs the HEVC extension from the Microsoft Store to play on some PCs. H.264 plays everywhere.

## Build from source

Requires Windows 10/11 and [Rust](https://rustup.rs).

```powershell
git clone https://github.com/painfullfeet/Medal-Rust.git
cd Medal-Rust
cargo test
cargo run --release
```

The installer is the program itself: a copy of `target\release\clip_saver.exe` whose name starts with `Installer` opens the installer.

## Credits and licence

Made by **Painfullfeet**, with the help of [Claude](https://claude.ai), Anthropic's AI assistant.

| Part | Source | Licence |
|---|---|---|
| Interface | [egui](https://github.com/emilk/egui) | MIT or Apache-2.0 |
| Windows API | [windows-rs](https://github.com/microsoft/windows-rs) | MIT or Apache-2.0 |
| Noise removal | [nnnoiseless](https://github.com/jneem/nnnoiseless), based on RNNoise | BSD-3-Clause |
| Images and GIF | [image](https://github.com/image-rs/image) | MIT or Apache-2.0 |
| Clipboard | [arboard](https://github.com/1Password/arboard) | MIT or Apache-2.0 |
| Font | [Outfit](https://github.com/Outfitio/Outfit-Fonts) | [SIL OFL 1.1](assets/licenses/Outfit-OFL.txt) |

Medal Rust is free software released under the [GNU GPL v3](LICENSE).

Medal Rust is an independent personal project. It is not affiliated with, endorsed by or supported by Medal (medal.tv) or Discord, and contains none of their code. Trademarks belong to their respective owners.
