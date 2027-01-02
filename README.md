![Reezer — Rust + Deezer](assets/reezer.png)

# Reezer

[Releases](https://github.com/somethingxdev/Reezer/releases) · [Build from source](#build-from-source) · [Roadmap](ROADMAP.md) · [Report an issue](https://github.com/somethingxdev/Reezer/issues) · [Русский](README.ru.md)

**Reezer is an independent, open-source desktop player for Deezer on Linux, Windows and macOS (Apple Silicon beta).** Sign in with your Deezer account to listen to Flow, browse your library and pick up an album where you left off.

I built Reezer in Rust with a native [GPUI](https://www.gpui.rs/) interface. You can listen to a live album without gaps between tracks, compare two EQ settings as you listen, and control playback from your desktop.

## What you can do

- **Discover music.** Start Flow, explore mixes by mood or genre, or follow a track credit to an artist’s discography.
- **Manage your library.** Search tracks, artists, albums and playlists. Changes to Favorites sync with Deezer. Reordering the local queue leaves the original playlist untouched.
- **Listen across sessions.** Queue a track to play next, shuffle without losing the current track, and restore your queue and playback position on the next launch.
- **Fine-tune the sound.** Play MP3 or FLAC when available. Adjust ten EQ bands, compare A/B profiles and use automatic headroom to reduce the risk of clipping.
- **Now Playing.** Click the cover in the bottom bar to enlarge it. Open **Lyrics** to follow the song, or go full screen. Click a timed line to jump to it.
- **Mini player.** Open a compact window from the player’s `…` menu. Both windows control the same queue. Closing the mini player keeps the music playing.
- **Use desktop controls.** Reezer supports media keys through MPRIS on Linux and System Media Transport Controls on Windows.

## Deezer accounts and access

Reezer is an unofficial community project, developed independently of Deezer. For help with the player, please contact the [project on GitHub](https://github.com/somethingxdev/Reezer/issues).

**You need your own Deezer account and an internet connection.** Reezer does not unlock paid features or provide a way to change your region. Your plan, location and the rights available for each track determine what Deezer can stream to you. Selecting FLAC sets a preference; it cannot grant access to lossless audio.

Reezer requests playback from Deezer using your signed-in session. If Deezer does not return a full stream, the player tries Deezer’s 30-second preview. If neither is available, playback stops with an error. There is no offline library or audio export feature.

For transparency, Reezer uses public and undocumented Deezer web endpoints. It decrypts and buffers incoming audio locally for playback. Changes to Deezer’s services can affect sign-in or playback. Please review [Deezer’s terms of use](https://www.deezer.com/legal/cgu) before using a third-party client.

## Install

Choose your build from [GitHub Releases](https://github.com/somethingxdev/Reezer/releases). Linux and Windows builds target x86-64. The macOS beta targets Apple Silicon. If a build is unavailable, you can [build from source](#build-from-source).

### Linux

On Ubuntu 24.04 or Linux Mint 22, open a terminal in the folder containing `Reezer-linux-x86_64.tar.gz`:

```sh
sudo apt install libwebkit2gtk-4.1-0 libasound2t64 libxkbcommon-x11-0 libssl3t64 libvulkan1
tar -xzf Reezer-linux-x86_64.tar.gz
./reezer
```

Starting with v0.2.0, run `sh install.sh` from the extracted archive to add Reezer to your application menu with its own icon. This installs or updates `~/.local/bin/reezer` and the launcher for your user only. Restart Reezer from the menu. Running `./reezer` directly also works, but the desktop may show a generic icon without the launcher.

Reezer runs on Wayland and X11. To remember your sign-in, unlock your desktop keyring, such as GNOME Keyring. Media keys require a session D-Bus.

### Windows

On Windows 10 or 11, extract `Reezer-windows-x86_64.zip` and run `reezer.exe`. The sign-in window requires the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/).

### macOS (Apple Silicon beta)

Open `Reezer-macos-arm64.dmg` and drag **Reezer** to **Applications**. This build is for Macs with an M-series chip. It is ad-hoc signed, without an Apple Developer ID or notarization. Gatekeeper may block the first launch. Review [Apple’s guidance on opening apps](https://support.apple.com/en-us/102445) before proceeding.

<details>
<summary>Verify a download</summary>

Download `SHA256SUMS` from the same release. Compare the entry for your archive with the output of `sha256sum Reezer-linux-x86_64.tar.gz` on Linux or `Get-FileHash .\Reezer-windows-x86_64.zip` in PowerShell.

</details>

## Sign in and protect your account

Select **Sign in with Deezer**. A private window opens Deezer’s sign-in page. If your sign-in provider rejects the embedded browser, close the window and select **Open Deezer in browser**. Reezer cannot import a browser session automatically. The alternative **Sign in with token** option accepts your own Deezer session cookie (ARL).

> **Treat your ARL like a password.** Anyone with it may be able to access your account. Never share it in a Reddit post, screenshot, log or issue report.

Reezer uses the system credential store to remember your session. On sign-out, it disables automatic sign-in and requests deletion of the saved credential. If the keyring is unavailable, the credential may remain there. Keep `autologin.json` in place: older installations without this file check the keyring at startup. If sign-out shows a warning, let it finish before closing the app.

Preferences, cached artwork, library pages, logs and any saved queue remain on your device after sign-out. The original directory name is retained for compatibility:

- Linux: `$XDG_DATA_HOME/deezer-gpui` (usually `~/.local/share/deezer-gpui`)
- Windows: `%LOCALAPPDATA%\deezer-gpui`
- macOS: `~/Library/Application Support/deezer-gpui`

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Space | Play, pause or retry after a playback error |
| Ctrl+← / Ctrl+→ | Previous or next track. After four seconds, Ctrl+← restarts the current track. |
| Ctrl+F | Focus search. Use ↑ / ↓ and Enter to play a suggestion, or press Enter directly for all results. |
| Ctrl+P | Switch between Now Playing and the library |
| Ctrl+I | Open or focus the mini player |
| Ctrl+L | Show lyrics or switch back to the cover |
| Esc | Exit full screen, then press again to return to the library |
| Ctrl+E | Open the equalizer |
| Ctrl+M | Mute or restore volume |
| Ctrl+S | Toggle shuffle |
| Ctrl+R | Cycle through repeat off, queue and track |

On macOS, use **⌘** instead of Ctrl, except for **Ctrl+M** (mute). **⌘M** minimizes the window, **⌘H** hides Reezer and **⌘Q** quits.

These shortcuts apply in the main window, except when typing or using a menu. In the mini player, use Space to play or pause, ← / → to change tracks and Esc to return to the main window. Drag the cover or title to move the window. Click the progress bar to seek.

<details>
<summary>Playback tips</summary>

- **Track suggestions:** after two characters and a short pause, Reezer sends the query to Deezer for up to five track matches. Click a suggestion to play it and keep the rest of the queue. Esc dismisses the suggestions.
- **Track radio:** choose **… → Track radio** on a song, in the queue or in the player. Browse Deezer’s mix before pressing **Listen** to replace the queue. Refresh asks Deezer for another selection.
- **History:** open **History** in the sidebar to read up to 100 recent tracks from Deezer. Refresh to check for updates. Deezer decides which plays appear here. Reezer keeps no separate listening log.
- **Queue:** open a track’s `…` menu. **Play next** puts it after the current song. **Add to queue** puts it last, even with shuffle on. Adding to an empty queue leaves playback paused.
- **Player controls:** open `…` on the right of the bottom bar for shuffle, repeat, EQ and quality. The queue opens over the page. Press Esc to close it. Moving bars mark the current track.
- **Playlists:** click `+` beside the current song or choose **Add to playlist…** from `…`. Search your playlists and shared collaborative playlists, or create a private one with the song. Reezer checks for duplicates and reads the playlist back from Deezer after saving.
- **Editing:** use the pencil to rename your playlist. In the track menu, confirm removal or move a track up or down. Clear the filter to reorder. If a song ID appears more than once, Reezer blocks removal to protect the other copies.
- **Navigation:** Back and Forward restore the filter, scroll position and search results. Signing out clears this history.
- **Network interruptions:** Reezer retries temporary failures and can resume a partial download when the server supports byte ranges and the length is known.
- **Track links:** use `…` to open the artist or album, or choose **Copy Deezer link** to share the song.
- **Restoring playback:** the queue opens paused after a restart. You can disable queue restoration in settings. Volume, quality and EQ profiles are saved separately for each account.
- **Quality:** the player menu and Now Playing show the loaded stream format and output sample rate. **Prefer FLAC** applies to the next stream request, so a preloaded track may keep the previous format.
- **Equalizer:** click a frequency to adjust its center and bandwidth. A higher Q narrows the band. Turn off **Auto headroom** to adjust **Preamp** manually. Use **Copy A to B** to compare a new setting with the original.
- **Lyrics:** scrolling pauses automatic tracking. Choose **Back to current line** to resume. Reezer requests lyrics when you open the view and does not save them to disk.

</details>

## Build from source

Install [rustup](https://rustup.rs/). The [toolchain file](rust-toolchain.toml) pins Rust, rustfmt and Clippy.

**Ubuntu 24.04 / Linux Mint 22**

```sh
sudo apt update
sudo apt install build-essential pkg-config cmake libasound2-dev libdbus-1-dev \
  libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libfontconfig-dev \
  libwayland-dev libxcb1-dev libxkbcommon-x11-dev
```

**Windows 10/11 x64:** install Visual Studio Build Tools with **Desktop development with C++**, the Windows SDK and WebView2. Use the MSVC Rust toolchain.

**macOS (Apple Silicon):** install Xcode with the Metal toolchain. Run `export MACOSX_DEPLOYMENT_TARGET=12.0` before building.

From the repository root:

```sh
rustup toolchain install
cargo build --release --locked
```

Run `target/release/reezer` on Linux or macOS, or `target\release\reezer.exe` on Windows. On macOS, run `bash packaging/macos/package.sh` to create the disk image.

<details>
<summary>Run checks without a Deezer account</summary>

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo run --locked -- --smoke-test
cargo run --locked -- --webview-login --smoke-test
```

The last two commands require a graphical session. They check the main window (`SMOKE_TEST_OK`) and load `about:blank` in the sign-in WebView (`WEBVIEW_SMOKE_TEST_OK`).

</details>

## Feedback

I’d especially like to hear from Linux listeners and the Deezer engineering team. If you know of a supported way to integrate desktop playback or see something Reezer should handle differently, please [open an issue](https://github.com/somethingxdev/Reezer/issues).

For bugs, include your Reezer version, OS, steps to reproduce and what you expected. On Linux, mention your desktop environment and whether you use Wayland or X11. Remove account details and session data before posting.

## License

Reezer’s source code is available under the [MIT License](LICENSE). The Deezer name and logo belong to their respective owners. The license does not grant rights to music, artwork or lyrics.
