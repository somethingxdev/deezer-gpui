# Reezer roadmap

The immediate goal is to let people find a song, queue it, save it to a playlist and return to where they were. Checked items are implemented on `master`. See [Releases](https://github.com/somethingxdev/Reezer/releases) for available builds.

## 0.2.0 release checks

- [x] Build Linux, Windows and Apple Silicon packages and check the archives.
- [ ] On an Apple Silicon Mac, install the DMG, sign in, play music, switch outputs and reopen the app.
- [ ] Verify playback with a signed-in account when Deezer offers another edition. Check that the original queue entry stays selected and a successful retry shows no error.

## 0.3.0 — Queue, navigation and playlists

Work in this order so each change can be tried independently.

- [x] **Track menu.** Add a track to the end of the queue, copy its public Deezer link and open the artist or album. Preserve shuffle, repeat and the current song.
- [ ] **Back and Forward.** Return from an artist to the same song in a filtered playlist. Restore the filter, scroll position and search results. Clear saved views on sign-out.
- [ ] **Add to playlist.** Search writable playlists, check for duplicates and confirm the change after Deezer accepts it. Verify the track is still there after refresh. A failed request must leave the list intact.
- [ ] **Manage playlists.** Create and rename a playlist, remove a selected occurrence and reorder tracks. Verify permissions, cancellation and recovery from a failed save before adding bulk edits.
- [ ] **Playback recovery.** Retry brief network interruptions with a limit. Respect pause and skip during a retry. Keep audio paused after an output disconnect.

## After 0.3.0

| Priority | First usable result |
| --- | --- |
| Sound | Show the source format, output rate, resampling and EQ separately. Save named profiles for headphones and speakers. |
| Now Playing | Open a full-screen cover and lyrics view, then switch to a compact player without interrupting playback. |
| Desktop integration | Add tray controls, then optional Last.fm and Discord integrations with explicit opt-in. |
| Search and history | Find tracks and commands from the keyboard. Offer local listening history with controls to disable and erase it. |
| Distribution | Simplify installation, add a release check and provide English and Russian UI translations. |

## Checks for every milestone

- Run formatting, Clippy, tests and platform builds. Exercise changed controls at the minimum window size and check keyboard access.
- Record startup time, memory and CPU with the same library and hardware at idle, during playback and while minimized. Compare against the previous build before making performance claims.
- Keep account changes explicit. Keep credentials and signed media URLs out of shared links, diagnostics and test fixtures.
