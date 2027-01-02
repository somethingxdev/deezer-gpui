# Reezer roadmap

The immediate goal is to let people find a song, queue it, save it to a playlist and return to where they were. Checked items are implemented on `master`. See [Releases](https://github.com/somethingxdev/Reezer/releases) for available builds.

## 0.2.0 release checks

- [x] Build Linux, Windows and Apple Silicon packages and check the archives.
- [ ] On an Apple Silicon Mac, install the DMG, sign in, play music, switch outputs and reopen the app.
- [ ] Verify playback with a signed-in account when Deezer offers another edition. Check that the original queue entry stays selected and a successful retry shows no error.

## 0.3.0 — Queue, navigation and playlists

- [x] **Track menu.** Add a track to the end of the queue, copy its public Deezer link and open the artist or album. Preserve shuffle, repeat and the current song.
- [x] **Queue and playing indicator.** Open the queue over the page and animate the playing track’s artwork. Respect reduced motion.
- [x] **Back and Forward.** Restore the filter, scroll position and search results. Clear saved views on sign-out.
- [x] **Add to playlist.** Search writable playlists, check duplicates and read back changes from Deezer. Leave the local list intact on failure.
- [x] **Manage playlists.** Create a private playlist, rename it, reorder tracks and confirm removal of a unique track. Check ownership and the current server order.
- [x] **Playback recovery.** Limit retries on temporary network errors and check the returned byte range. Preserve pause, skip and output disconnect behavior.

### Remaining verification

- [ ] Test writes and refresh with a disposable playlist on an authorized Deezer account. Offline tests cover success, cancellation, stale lists, permission errors and failed saves.
- [ ] Verify whether Deezer can address a selected occurrence of a repeated song ID. Removal is blocked in that case to protect the other copies.

## After 0.3.0

- [x] **Now Playing.** Click the cover to open full-size artwork, switch to synced lyrics or go full screen.
- [x] **Mini player.** Control the same playback session from a compact window. Keep secondary controls in the bottom bar’s `…` menu.
- [x] **Search suggestions.** Show Deezer track matches while typing and play a selection with the keyboard.
- [x] **Listening history.** Read recent tracks from Deezer on demand.
- [x] **Track radio.** Open a Deezer mix from a track or the player and preview its contents before changing the queue.
- [x] **Deezer API review.** Reuse the search ranking and playback tokens from album and artist lists. See the [method inventory and verification notes](DEEZER_API.md).
- [ ] Check the history response with a signed-in account, including repeated tracks.

| Priority | First usable result |
| --- | --- |
| Desktop integration | Add tray controls, then optional Last.fm and Discord integrations with explicit opt-in. |
| Distribution | Simplify installation, add a release check and provide English and Russian UI translations. |

### Playback indicator measurements — 2027-01-02

The playing bars now share an animation clock and draw at up to 12 fps (previously 24). Two paired runs compared `69eca56` with this change in release builds. The Linux fixture used Xvfb, Mesa software rendering, a 1360×860 window, 100 synthetic tracks and a fixed playback position. Each CPU sample spans four seconds; 100% is one CPU core.

| Metric | Before | After |
| --- | --- | --- |
| First window mapped | 228–269 ms | 234–250 ms |
| Visible indicator, process CPU | 176–182% | 91% |
| Paused, process CPU | 1% | 1% |
| Window unmapped, process CPU | 0.2–0.5% | 0.2–0.5% |
| Visible window, resident memory | 222 MiB | 223 MiB |

These measurements isolate the UI. Hardware rendering, audio decoding, network activity and long listening sessions still need separate measurements.

## Checks for every milestone

- Run formatting, Clippy, tests and platform builds. Exercise changed controls at the minimum window size and check keyboard access.
- Record startup time, memory and CPU with the same library and hardware at idle, during playback and while minimized. Compare against the previous build before making performance claims.
- Keep account changes explicit. Keep credentials and signed media URLs out of shared links, diagnostics and test fixtures.
