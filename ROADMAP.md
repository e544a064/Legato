# Legato roadmap

This roadmap separates what shipped in each `v0.1.x` release from the next planned steps. It is a direction, not a dated commitment; items can move as the player is used and feedback comes in.

## Shipped in v0.1.0

- Custom `wgpu` UI layer with dark theme, vector icons and Inter typography.
- Three-crate workspace: engine, UI, desktop shell. The engine and UI have no desktop-only dependencies.
- GitHub Actions CI compiling and testing on Windows, Linux and macOS.
- Local music folders: add/remove in Settings, listed under **Local**, browsable with breadcrumbs and back/forward/refresh, plus mouse back/forward navigation.
- Per-source explorer memory: each local folder or WebDAV connection remembers its last visited folder and first visible list item, while explicit root breadcrumbs still return to the root.
- WebDAV connections: add/edit/remove/test, Basic auth with app passwords, Koofr preset and editable endpoint, listed under **Remote**.
- Optional WebDAV source folder: a connection can be scoped to a folder inside the server (typed relative path, validated by **Test connection**). Browsing, breadcrumbs, streaming and caching treat that folder as the remote root, with no navigation above it; blank keeps the whole server/URL scope. Existing connections without a folder keep working.
- WebDAV browsing via initial `PROPFIND` listings, audio-file filtering, and clear auth/network/listing errors.
- Streaming playback over HTTP range requests with read-ahead, plus a disk cache for played WebDAV tracks and a configurable cache folder/limit.
- WebDAV cache prefetch: the current queue item and next three queued tracks are cached ahead within the cache budget, protected from LRU eviction, and active playback switches seamlessly to the cached copy when it completes.
- Credentials stored only in the OS credential store.
- Queue: Play now / Play next / Add to queue for single tracks, insertion directly after the current track, double-click/Enter to play now, context menu and hover actions.
- Queue view: current-track highlight, next track in the bottom bar, jump to queue item, remove, clear with a confirmation dialog (retaining and continuing the current track when playing or paused, emptying when stopped), and drag-to-reorder.
- Transport: play/pause, previous (restart after 3 seconds or go to the previous track), next, click/drag seek, volume, mute.
- Playback modes: shuffle (restores insertion order when turned off) and repeat off/all/one.
- Gapless audio pipeline: predecoded and prebuffered next track off the audio thread, one continuous output stream, exact frame boundaries, atomic seek priming of current and next, mixed sample rates resampled without inserted silence, MP3/Ogg encoder delay/padding and boundary-silence trimming, and gapless repeat loops.
- Formats: WAV, FLAC, MP3, Ogg Vorbis.
- Output device selection.
- Persistence of settings, queue, current selection, modes and volume; no autoplay on launch.
- Portable mode via `portable.txt` beside the executable, storing data and the default cache under `<executable folder>/data`, plus `LEGATO_DATA_DIR` / `LEGATO_CACHE_DIR` overrides.
- System tray: left-click restores the window, right-click menu has **Show Legato** and **Quit Legato**, closing the window hides it while playback continues in the background, and Linux AppIndicator support is included.
- App icon and Windows resource/runtime/tray icon assets.
- Disabled **Library** placeholder in the sidebar with a short "SOON" pill.
- Tests and documentation described in [README.md](README.md).

## Shipped in v0.1.1

- Stabilized the paced-callback seek test under slower macOS CI timing.

## Shipped in v0.1.2

- Hardened Linux CI dependency installation against the Ubuntu runner's broken third-party Microsoft apt source.

## Shipped in v0.1.3

- Tagged GitHub Release publishing: versioned Windows portable zip, Linux tarball and universal macOS `Legato.app` bundle with bundled `LICENSE`, `OFL.txt`, README and `SHA256SUMS.txt`.
- Tag-derived SemVer names in release assets, macOS bundle metadata and the About dialog version, independent of `Cargo.toml`.

## Shipped in v0.1.4

- Explorer quick-action feedback: row highlight and button checkmarks for Play now / Play next / Add to queue, plus sidebar queue badge pulse.
- Hover tooltips on explorer track quick-action buttons.

## Shipped in v0.1.5

- EBU R128/BS.1770 track loudness normalization with true-peak detection and a persistent loudness cache: −14 LUFS target, −1 dBTP ceiling and +12 dB boost cap.
- Local files are analyzed when they enter the queue; cached WebDAV files are analyzed when their cache download completes; uncached remote streams start at unity gain and apply analyzed gain with frame-accurate volume-bar compensation once ready.
- **Normalize track loudness** toggle in Settings → Audio, on by default.

## Android mobile shell (next release)

- `legato-android` cdylib shell and Gradle/Kotlin Android project using the same `legato-engine` and `legato-ui` renderer.
- Four-tab touch layout (Queue, Library placeholder, Sources, Settings), now-playing/next-up bar with transport and draggable seek, safe-area handling and Android back hierarchy.
- Sources page grouping Local and Remote sources; tap-to-select explorer actions, long-press context menus, touch scrolling with inertia, and queue drag reordering.
- Persisted Android Storage Access Framework tree folders, document-provider access for listing, metadata, playback and loudness analysis, plus cache fallback for non-seekable providers.
- Background playback through a MediaSession foreground service with notification and lock-screen/headset controls, audio focus handling, noisy-output pausing and a playback wake lock.
- Android text fields backed by a transparent native `EditText` overlay for autocorrect, password/URI keyboards and IME input, with tap-to-place-caret and a long-press text menu (Paste, Select all, Copy, Cut) using the Android clipboard, plus a desktop `LEGATO_MOBILE_PREVIEW=1` layout preview.
- Android Keystore-backed WebDAV credential storage.
- Task-removal lifecycle recovery: removing the app from recents while background playback continues keeps the engine in the foreground service's process, and reopening the app creates a new Activity whose event loop reattaches to the running engine and restores the last main screen. This currently relies on the vendored patched winit noted under mobile follow-ups.

## v0.1 follow-ups (validation and hardening)

- **Live Koofr verification.** Automated tests cover a local WebDAV server with Koofr-style multistatus responses and range requests. A manual pass against a real Koofr account (including 2FA app passwords and regional endpoints) is still needed before calling Koofr production-verified.
- **Windows DX12 fallback validation.** The desktop shell tries Vulkan first on Windows because wgpu 22's DX12 backend logs an initial swapchain state validation error on the first frame and is only used when Vulkan is unavailable. Revisit when upgrading wgpu; until then, test DX12-only systems.
- **Real-device matrix.** Audition gapless transitions on Windows, Linux and macOS with WASAPI/CoreAudio/ALSA/PulseAudio devices at different mix rates, and with hot-plugged devices.
- **Long-session checks.** Large folders, long queues, many local roots/remotes, multi-hour tracks, very long MP3/FLAC files, and seeking on remote streams under poor networks.
- **Keyboard and focus polish.** Verify tab order, text-editing edge cases, IME composition during credential entry, and screen-reader semantics.
- **Text editing beyond paste.** Add select-all (`Ctrl/Cmd+A`), selection/caret movement, copy/cut, undo/redo, and replace-selection-on-paste so editing an existing URL or folder path is as smooth as pasting into an empty field.

## Next: Library and bulk queue actions

### Library (currently a disabled placeholder)

- Index configured local sources by tags: title, artist, album artist, album, genre, track/disc year, disc/track number, duration, format.
- Library views: **Artists**, **Albums**, **Genres**, plus "recently added" and simple search.
- Drill-down explorer: Artists → artist → albums → tracks; Genres → genre → artists/albums/tracks; Albums → album → tracks.
- Handle compilations via album artist; consistent sorting; missing-tag fallbacks.
- Background scanning with incremental rescans, moved/renamed file handling, and removal of missing files.
- **WebDAV indexing** after local indexing is solid: either opt-in server-side scan with cached metadata, or on-demand metadata from tracks that have been streamed/cached. Tag reading over range requests where the container allows it.
- Library aggregates **all sources** (local and remote), so a track in the Library knows which source it came from.
- Database choice will favour a pure-Rust embedded store; keep metadata derived data rebuildable from sources.

### Multi-select and bulk actions

- Ctrl/Cmd-click to toggle rows, Shift-click to select a range, Ctrl+A to select all visible entries.
- Bulk **Play now**: insert all selected tracks after the current track in visible order and switch to the first inserted track.
- Bulk **Play next**: insert all selected tracks after the current track without switching.
- Bulk **Add to queue**: append all selected tracks in order.
- Folder-level actions from the context menu: Play now / Play next / Add to queue for the folder's audio contents (visible order; later a sensible recursive scope choice).
- Batch queue remove; keep drag reorder working with multi-selection; selection summary in the explorer header.
- Single-track actions remain available exactly as they are now.

### Explorer and queue polish

- Column/row improvements: optional duration and tag columns in Library views; path tooltips for truncated names.
- In-list type-ahead/jump-to-letter and PageUp/PageDown/Home/End scrolling.
- Drag tracks from the explorer into the queue at a position, in addition to the three commands.
- Auto-scroll the queue and explorer lists while dragging near the edges.
- "Now playing" tap/click jumps to the current queue row; clear indication when the current row is scrolled out of view.
- Queue context menu (remove, play now, move to top/next) and undo for Clear queue.
- A **Browse…** button in WebDAV setup that lists server folders so the source folder can be picked instead of typed.

## Next: desktop integration

### Tray

- Tray media controls: play/pause, previous, next.
- Tray tooltip showing current artist/title and playback state.
- Preference for whether closing the window hides to tray or quits Legato (currently always hides while the tray is available).
- Graceful fallback or settings toggle when no AppIndicator or StatusNotifier host is available.

### OS integration

- Windows SMTC, macOS Now Playing / remote command center, Linux MPRIS: metadata, artwork, transport commands, seek.
- Global media keys where the platform exposes them.
- Single-instance activation: launching again focuses the existing window.
- Native folder picker button in addition to typing a path.
- Full clipboard and text-editing shortcuts (select all, copy, cut, undo/redo, caret movement; paste already works), with IME-aware editing.
- File associations for supported formats, Windows installer/MSIX, macOS notarization and Developer ID signing, Linux `.desktop` file/Flatpak/AppImage, plus an update check.
- Optional "resume where you left off" setting (off by default; v0.1 never autoplays).

## Later: audio depth

- **Formats:** AAC, ALAC and M4A containers, then Opus and other codecs where a pure-Rust decoder is practical; keep the decoder list explicit in Settings/About.
- **Bit-perfect / exclusive output:** WASAPI exclusive, CoreAudio hog mode, ALSA direct/hw devices, integer/DSD-aware paths; device-rate switching for same-rate tracks.
- **Higher-quality resampling:** windowed-sinc/polyphase resampler, selectable quality, noise-shaped dither when reducing bit depth.
- **Gapless refinements:** verify MP3 encoder delay/padding via LAME/Xing tags across real-world files; gapless across device/sample-rate changes where the platform permits; network underrun handling that reports buffering/stalls without breaking the queue.
- **DSP:** ReplayGain tag reading and album loudness, optional crossfade (explicitly separate from gapless), parametric EQ, balance, mono downmix, playback speed/pitch where practical.
- **Audio device resilience:** hot-plug detection, automatic fallback, device-specific buffer sizing, optional per-device remembered volume.
- **Remote gapless under slow networks:** deeper configurable prefetch window, concurrent next-track prefetch, explicit buffering indicator while the next track is still downloading.

## Later: cloud and sources

- Additional source backends behind the same interface: SFTP, SMB, S3-compatible object storage, Jellyfin/Subsonic/Navidrome-style servers.
- WebDAV extensions:
  - Digest authentication where servers require it.
  - Per-server trust for self-signed certificates and custom CA certificates.
  - Explicit offline downloads/pinning, downloaded-only filters, sync of selected folders.
  - Optional remote metadata indexing and remote change detection.
  - Server-side move/copy/delete where safe (management is not planned for v0.1).
- Cache management: clear cache button, remove individual cached tracks, enforce limit across moved cache folders, cache folder migration, optional per-source limits or exclusions.
- Koofr-specific convenience: regional endpoint picker and guidance for app passwords; still using standard WebDAV only.

## Later: discovery and personal libraries

- Search across artists, albums, tracks, genres and folders.
- Playlists: M3U/M3U8 import/export with local and remote entries, plus an internal persistent playlist store and "Add to playlist" actions.
- Favourites/starred tracks and recently played history.
- Cover art: embedded tags, folder images (`cover.jpg`/`folder.png`), and optional remote artwork; placeholder artwork when none exists (the now-playing tile already reserves the space).
- Lyrics (embedded and optional `.lrc` files).
- Tag/property details panel; optional metadata refresh for remote tracks after they are cached.
- Smart views: recently added, most played, lossless-only filters.

## Later: mobile and shared shells

- iOS shell using the same engine and UI, adapting input and audio-session lifecycle to AVAudioSession.
- iPad/tablet and foldable layout refinements beyond the current phone-first mobile presentation.
- Android release hardening: automated emulator smoke tests in CI and a signed release workflow.
- Replace the vendored patched winit. `vendor/winit` is winit 0.30.13 with one change: the process-wide "one event loop" guard is relaxed on Android so a recreated Activity can create a new event loop while the background playback engine keeps the process alive. Alternatives for a future version: upgrade to a winit release that supports event loop recreation for recreated Android activities (or contribute the change upstream), which would remove the patch; host the Android UI directly on `android-activity` with a raw `ANativeWindow` wgpu surface and its own input loop, dropping winit on Android; or move playback into a dedicated `:playback` process with IPC so the UI process can exit on task removal and always start fresh.

## Later: accessibility and internationalization

- Keyboard-complete navigation and visible focus rings.
- Screen-reader bridge for sidebar, explorer, queue and transport (platform accessibility APIs behind a UI-accessibility abstraction).
- High-contrast theme and "reduce motion"/"reduce transparency" options.
- Localization of UI strings, with the bundled font relying on system fallback for non-Latin scripts until dedicated fallback fonts are selected.
- Adjustable UI scale and compact layout for small windows.

## Quality and engineering follow-ups

- Visual regression and offscreen UI snapshot tests (deterministic headless render) alongside the existing engine tests.
- Fuzzing/property tests for WebDAV XML parsing, path normalization and queue edit sequences.
- A WebDAV test suite against multiple real server implementations (Apache mod_dav, nginx, Nextcloud, Koofr, rclone serve webdav).
- Windows CI smoke test that launches the desktop binary long enough to initialize the window/GPU and exits cleanly, once a headless-capable GitHub runner setup is available.
- Dependency refresh to a newer wgpu/winit/glyphon generation, after which Windows can evaluate returning to DX12 as the primary backend and adding Metal-specific polish.
- Code signing/notarization and native installers (Windows installer/MSIX, Linux Flatpak/AppImage) remain future work; tagged releases publish portable archives and a macOS app bundle.
