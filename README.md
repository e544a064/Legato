# Legato

Legato is a cross-platform music player written in Rust, with desktop and Android shells. The engine is UI-agnostic and the interface is a custom widget layer drawn directly with `wgpu`.

The current release is **v0.1.0**, a Windows-first vertical slice that also compiles and is tested on Linux and macOS in CI.

![Legato browsing a local folder and playing a track](docs/screenshot.png)

<p align="center">
  <img src="docs/android-sources.png" alt="Android Sources showing a local folder and a WebDAV connection" width="30%">
  <img src="docs/android-webdav.png" alt="Android WebDAV browser showing remote music tracks" width="30%">
  <img src="docs/android-queue.png" alt="Android Queue playing a WebDAV track with upcoming tracks" width="30%">
</p>
<p align="center"><sub>Android: Sources, WebDAV browsing, and the queue.</sub></p>

## What works in v0.1

- **Local music folders.** Add any number of folders in Settings; they appear under **Local** in the sidebar (or Sources on Android) and open in a folder browser. On desktop, type or paste a path, or click **Browse…** to pick a folder with the system folder dialog. On Android, folders are chosen through the system Storage Access Framework picker, the tree permission is persisted, and audio documents are read through the document provider.
- **Android app.** A touch-first mobile layout with four bottom-navigation tabs (Queue, Library placeholder, Sources, Settings), a now-playing bar with transport and seek, grouped Local/Remote Sources, tap-to-select track actions, long-press context menus, drag scrolling and seeking, and system back hierarchy. Text fields use a transparent native `EditText` overlay, matched to Legato's Inter metrics, so Android supplies autocorrect, password/URI keyboards and IME input while Legato renders the field itself, including a blinking caret and highlighted selection; tapping places the caret and long-press opens a text menu (Paste, Select all, Copy, Cut) backed by the Android clipboard. On Android 14+, system back gestures are predictive: Legato follows Android's animation back callbacks for gesture progress, with raw touch positions as a fallback, so in-app transitions follow the finger in both directions and reverse when cancelled. A back gesture started while an Explorer folder is still loading binds to that pending navigation: the forward animation plays first, then the back preview eases up to the finger's current progress; cancelling lets the navigation continue, and completing before the folder loads cancels it. Views slide and settle with a subtle depth effect; the active menu, dialog, form card or focus fades away; and Queue root leaves back to the system for its default back-to-home animation. Bottom-bar switches between Queue, Sources and Settings use a full-width horizontal page slide in bottom-bar order instead — outgoing left and incoming from the right when moving rightward, reversed when moving left — with no parallax; predictive back from Sources or Settings to Queue uses the same slide. Older Android versions and hardware/3-button back use the same short commit transition without finger tracking. Leaving the app preserves the current screen, form contents, scroll position and focus. Playback continues in the background through a MediaSession foreground service with notification and lock-screen/headset controls, audio focus, and a playback wake lock. A persistent coffee toggle at the top-right of the mobile content area keeps the screen awake while enabled and is available from every screen. Removing the app from recents keeps playback running, and reopening the app later reattaches the UI to the still-running engine. Settings form contents are kept when briefly leaving the app, while closing the task fully starts the UI fresh on the last main screen. WebDAV passwords use Android Keystore-backed encryption, and local folders use persisted SAF tree URIs.
- **WebDAV streaming**, including a **Koofr preset**. Servers are listed under **Remote**; browsing uses `PROPFIND`, playback streams with HTTP range requests, and played tracks are copied into a local cache for fast replay. The current queue item and next three queued tracks are prefetched into the cache within the cache budget, even while stopped; the current track and prefetched lookahead are protected from LRU eviction, and active playback switches seamlessly to the cached file as soon as its download completes.
- **Scoped WebDAV folders.** A connection can specify an optional folder relative to the server URL (for example `Music` or `Music/Legato`). That folder becomes the root of the remote source: the sidebar entry opens directly into it, breadcrumbs stop at the connection name, and the server's parent folders are never exposed. Leave the folder blank to use the whole server/URL as before.
- **Explorer.** Navigate folders with breadcrumbs, back/forward/refresh (including mouse back/forward buttons), keyboard Up/Down/Enter with Page Up/Page Down paging and elastic overscroll at the ends, and single-track actions. The scrollbar widens when the pointer nears it or under touch, and can be dragged directly with mouse or touch; dragging it in Explorer overlays A–Z/# section letters on the bar plus a current-letter bubble to the left of the pointer or finger. On desktop, the Explorer back button, mouse Back and Escape dismissals (menus, the WebDAV form, focused fields and the clear-queue dialog) play the same short slide/fade commit transition as mobile back actions. Opening a folder, using Forward, entering Explorer from Sources, or choosing **Show in explorer** in Queue prepares the target before playing the mirrored forward slide/fade transition on desktop and Android (breadcrumb jumps to an ancestor reverse the direction); if a load takes longer than a brief grace period, a thin indeterminate accent bar appears at the top of the main content until the target is ready, then hides for the slide. Each local folder and WebDAV connection remembers its last visited folder and first visible list item when you switch to Queue, Settings, or another source, while explicit root breadcrumbs still return to the root:
  - double-click or Enter: **Play now** (insert directly after the current track and switch to it)
  - **Play next** (insert after the current track without switching)
  - **Add to queue** (append)
  - the same actions are available from a context menu (right-click or `⋯`) and from buttons that appear when a track row is hovered or selected. Hovering those quick-action buttons shows tooltips with their labels. Triggering any of them briefly shows a green checkmark on that row button and a fading row highlight; actions that grow the queue also pulse the sidebar queue badge.
- **Queue view.** Current track highlight, next-track display, remove, **Show in explorer** (opens the track's containing folder in its configured Local or WebDAV source, selects it, and scrolls it into view; dimmed when the source is no longer configured), clear with a confirmation dialog (clearing while a track is playing or paused keeps that track and continues playback), Page Up/Page Down full-page scrolling on desktop, elastic overscroll with row stretching at both ends, a scrollbar that widens near the pointer or under touch and can be dragged directly with mouse or touch, and drag-to-reorder using the handle on the left of each row. Double-clicking a queue row jumps to that track. On Android, rows are compact: no index column, the current track's playing bars sit in the drag-handle slot, and the duration shares the subtitle line; a thin vertical-ellipsis button (or long-pressing the row) opens a menu with **Show in explorer** and **Remove from queue**, giving long filenames most of the row width.
- **Autoscroll.** On desktop, middle-clicking inside a scrollable Explorer or Queue list places a circular up/down marker above the row text at that point. Moving the pointer vertically beyond a small dead zone scrolls continuously, accelerating with distance up to a speed cap while highlighting the active direction; during Explorer autoscroll the scrollbar stretches into its A–Z/# letter rail, and the current-letter bubble squashes from a flat sliver into a bouncy circle to the left of the rail (never overlapping it) at the active marker; cancelling reverses the squash/stretch. Moving the pointer outside the window keeps autoscroll running at its last pointer offset until the pointer returns; pressing any mouse button, Escape or another key, the mouse wheel, touch, focus loss or changing views cancels it.
- **System tray.** Closing the window hides Legato while playback continues in the background; left-clicking the tray icon or choosing **Show Legato** restores the window, and **Quit Legato** exits the app. On Windows and Linux, only one Legato instance runs per data folder: launching the executable or AppImage again restores the existing window instead of opening a second copy, while different data folders or portable copies can run side by side. On Wayland the compositor may keep the restored window behind another window.
- **Desktop keyboard navigation.** The main views and transport are usable without a mouse using direct playback shortcuts, arrow-driven lists, `Tab` between the sidebar and main content, the Menu key for item actions, and `?`/`F1` for an in-app shortcut overlay. Settings remain mostly mouse-driven. See [Keyboard shortcuts](#keyboard-shortcuts-desktop).
- **Playback.** WAV, FLAC, MP3 and Ogg Vorbis through Symphonia and CPAL; play/pause, previous/next, click-and-drag seeking, volume, mute, shuffle, and repeat off, all, one, or pause after the current track. Pause-after-current lets the track finish, selects the next queued track at position zero in a paused state, and keeps the mode active for subsequent tracks; the end of the queue stops normally.
- **Gapless playback.** The next queued track is prepared off the audio thread while the current one plays and appended to the same continuous output stream at an exact frame marker; seeks prime the current seek position and next track atomically before publishing audio. MP3 and Ogg Vorbis encoder delay/padding and boundary silence are trimmed, same-rate tracks pass through without resampling, mixed sample rates use a streaming cubic resampler, and boundary-silence trimming keeps queued transitions seamless on files with silent intros or tails.
- **Loudness normalization.** Tracks are matched to −14 LUFS with a −1 dBTP true-peak ceiling and a +12 dB maximum boost cap using EBU R128 K-weighted integrated loudness. Local files are analyzed as soon as they enter the queue, cached WebDAV files as soon as their cache download completes, and results are stored in `loudness.json`. Uncached WebDAV streams start immediately at unity gain; once caching and analysis finish while the track is playing, its gain is applied with frame-accurate volume-bar compensation so the audible level does not jump. The **Normalize track loudness** toggle in Settings → Audio is on by default.
- **Text fields** support typing, Backspace/Delete, caret movement with Left/Right/Home/End, Shift-selection, select-all, Enter, Tab, IME commits and clipboard paste (`Ctrl+V` on Windows/Linux, `Cmd+V` on macOS, and `Shift+Insert` on Windows/Linux). Pasted line breaks and control characters are stripped; spaces and Unicode are preserved. On Android, each focused field is backed by a transparent native `EditText` using the same Inter font size, text inset and vertical centring as the Rust-drawn field, for IME input, autocorrect, password/URI keyboards and aligned selection handles; Legato renders the visible field, blinking caret and selection highlight, and selection changes sync immediately from the native view. Tapping a field places the caret at that position, and long-pressing a field opens a text menu with **Paste**, **Select all**, and **Copy**/**Cut** when text is selected, using the Android clipboard. Settings editing works for every textbox: folder path, WebDAV display name/URL/folder/username/password, and cache folder.
- **Settings.** On Android, the Music folders / WebDAV / Audio / Storage tab row centers when it fits and scrolls horizontally when it does not, smoothly easing when a selected tab needs to be revealed.
  - Music folders: add and remove local roots; on desktop, type/paste a path or use **Browse…** to pick one with the system folder dialog; on Android, choose SAF folders with the system picker.
  - WebDAV: add/edit/remove/test connections, optional folder inside the server, Koofr preset, optional "Use Koofr preset" action inside the form. Folder paths accept `/` or `\`, ignore surrounding slashes/spaces, percent-encode spaces and Unicode in requests, and reject `.`/`..` segments.
  - Audio: choose the output device from the system's available devices and toggle **Normalize track loudness**.
  - Storage: cache usage, cache limit (256 MB to 4 GB), and cache folder.
- **Persistence.** Settings, queue, current selection, shuffle/repeat modes, volume and active output device are stored in the platform data directory. Restoring the app does not start playback automatically.
- **Credentials.** WebDAV passwords are stored only in the operating system credential store (Windows Credential Manager, macOS Keychain, Secret Service on Linux, Android Keystore), never in `settings.json` or in UI snapshots. On Android the application context is set before native startup; credential-read failures are distinguished from missing passwords, retried when WebDAV is used, and credential changes are committed synchronously.

### Deliberately not in v0.1

- **Library** (grouping by artist, album, genre and so on) is visible in the sidebar as a disabled "SOON" placeholder. Aggregating local and remote sources into the Library is the headline item in [ROADMAP.md](ROADMAP.md).
- Explorer actions apply to **one track at a time**; multi-select and bulk insertion are on the roadmap.
- No playlist files, tag editing, search, cover art, lyrics, equalizer, or OS media-key integration yet.

## Getting started

Requirements:

- Rust 1.85 or newer (edition 2024).
- Windows 10/11, a recent Linux desktop, or macOS.
- A working audio output device.

Run from the repository root:

```powershell
cargo run --release -p legato-desktop
```

Or build the debug binary while developing (it keeps a console open for logs):

```powershell
cargo run -p legato-desktop
```

On Windows the release binary is `target\release\legato.exe` and opens without a console window. Debug builds keep the console so engine logs are visible.

### Prebuilt releases

Tagged releases are published on the [GitHub Releases page](https://github.com/e544a064/Legato/releases) as versioned archives:

- **Windows:** `legato-<version>-windows-x86_64.zip` contains `legato.exe`, `README.md`, `LICENSE`, and `OFL.txt`. Extract it and run `legato.exe`. The binary is not code-signed, so Windows SmartScreen may show a warning.
- **macOS:** `legato-<version>-macos-universal.zip` contains `Legato.app` (universal Apple Silicon/Intel binary) plus `README.md`, `LICENSE`, and `OFL.txt`. The app is ad-hoc signed but not notarized, so the first launch may require right-clicking the app and choosing **Open**, or running `xattr -dr com.apple.quarantine Legato.app`.
- **Linux:** `legato-<version>-linux-x86_64.AppImage` bundles GTK 3 and AppIndicator, and `legato-<version>-linux-x86_64.tar.gz` contains the bare `legato` executable plus `README.md`, `LICENSE`, and `OFL.txt`. The tarball requires the GTK 3, AppIndicator, ALSA and X11/Wayland runtime libraries. Both are x86-64 builds for glibc 2.35 or newer and need a working audio server and graphics drivers. The AppImage needs FUSE 2 to mount normally; without it, run it with `--appimage-extract-and-run`. A panel or extension that hosts AppIndicator or StatusNotifier items is still needed for the tray icon. Desktop-menu integration is optional and requires an AppImage integration tool.
- **Android:** `legato-<version>-android.apk` is a signed universal APK for `arm64-v8a` and `x86_64` devices running Android 8.0 (API 26) or newer. Enable installation from unknown sources when sideloading it.

Each release also includes `SHA256SUMS.txt`. Release archives and the Android APK are built from the tagged revision; the version in their filenames and in the app's version metadata comes from the release tag.

Android release builds in GitHub Actions require these repository secrets:

- `LEGATO_ANDROID_KEYSTORE_BASE64` — base64-encoded release keystore;
- `LEGATO_ANDROID_KEYSTORE_PASSWORD`;
- `LEGATO_ANDROID_KEY_ALIAS`;
- `LEGATO_ANDROID_KEY_PASSWORD`.

A tagged release fails if these secrets are missing rather than publishing an unsigned APK. `workflow_dispatch` dry runs without them build an unsigned artifact for validation only.

For the first track: open **Settings → Music folders**, enter or paste a folder path and press Enter or click **Add folder** (or click **Browse…** to pick one with the system folder dialog), then click the new folder in the sidebar and hover a track.

### Keyboard shortcuts (desktop)

Press `?` or `F1` in the app to show the shortcut overlay; `Esc`, `?`, `F1`, or a click closes it. The overlay is available from every desktop view.

**Playback** — active unless a text field, menu, dialog, or the help overlay owns the keyboard:

| Key | Action |
| --- | --- |
| `Space` | Play / pause |
| `Ctrl+Left` / `Ctrl+Right` | Previous / next track |
| `Shift+Left` / `Shift+Right` | Seek back / forward 5 seconds |
| `Ctrl+Up` / `Ctrl+Down` | Volume up / down |
| `M` | Toggle mute |
| `S` | Toggle shuffle |
| `R` | Cycle repeat mode |

**Focus and lists**

| Key | Action |
| --- | --- |
| `Tab` | Switch between the sidebar and main content when not editing text |
| `Left` from main content | Move focus to the sidebar |
| `Right` from sidebar | Move focus back to main content |
| `Right` in main content | Select a row if none is selected; otherwise open the selected item's actions menu |
| `Tab` / `Shift+Tab` in a text field | Move between form fields |
| `Esc` in a text field | Leave the field |
| `Up` / `Down` | Select the previous / next item |
| `Page Up` / `Page Down` | Move the selection by one visible page |
| `Home` / `End` | Select the first / last item |
| `Enter` | Open, play, or activate the selected item |
| `Esc` | Close a menu, dialog, or overlay |

Explorer, Queue, Sources, and the sidebar share the same list movement: the keyboard selection always moves and scrolls into view. Activating Queue, a source, or Settings from the sidebar — with `Enter` or a primary click — hands keyboard focus to the main content so the arrow keys immediately control the opened view; press `Tab` to return to the sidebar. Clicking elsewhere in a sidebar or main-content area makes that area the active keyboard zone.

Holding a modifier by itself reveals available actions before the second key is pressed: `Ctrl` highlights the Previous/Next controls and volume area with a shortcut strip, `Shift` highlights the seek bar and, for a selected Queue row in Main content, its reorder target, and `Alt` highlights Explorer history controls when history is available. Hints hide while typing in a text field or while a menu, dialog, or help overlay owns the keyboard.

**Explorer**

| Key | Action |
| --- | --- |
| `Backspace` | Go to the parent folder within the current source |
| `Alt+Left` / `Alt+Right` | History Back / Forward |
| `F5` | Refresh |
| Menu key / `Right` | Open actions for the selected track |

Parent-folder and history navigation are separate. `Backspace` moves one level up and stops at a local, SAF, or scoped WebDAV source root; it never exposes folders above a configured WebDAV root. Parent navigation is added to history, so `Alt+Left` can return to the folder you left. The on-screen Back/Forward buttons and mouse side buttons also perform history navigation.

**Queue**

| Key | Action |
| --- | --- |
| `Delete` | Remove the selected queue item |
| `Shift+Up` / `Shift+Down` | Reorder the selected queue item |
| Menu key / `Right` | Open actions for the selected item |

**Menus and confirmations**

| Key | Action |
| --- | --- |
| Menu key / `Right` in main content | Open a context menu for the selected item |
| `Up` / `Down` | Highlight a menu item |
| `Enter` | Activate the highlighted menu item |
| `Esc` | Close the menu |
| `Left` / `Right` | Move between confirmation buttons |
| `Enter` / `Esc` | Confirm / cancel the focused dialog action |

Key handling is layered: text-field editing takes priority, then an open dialog, menu, or help overlay, then global playback shortcuts, then sidebar/main-view navigation. Settings remain primarily mouse-driven, with the existing `Tab`/`Shift+Tab` text-field behavior.

### Koofr over WebDAV

1. Create a Koofr **app password** in your Koofr account settings. Do not use your main account password.
2. Open **Settings → WebDAV → Set up Koofr**.
3. The display name becomes `Koofr` and the WebDAV URL is set to `https://app.koofr.net/dav/Koofr/` (the URL remains editable for regional endpoints).
4. Optionally enter a **Folder** inside Koofr to expose only that folder (for example `Music`); leave it blank to expose the whole Koofr WebDAV root. Putting the folder in the URL instead (`https://app.koofr.net/dav/Koofr/Music/`) produces the same source root.
5. Enter your Koofr account email as the username and the app password as the password.
6. Use **Test connection** (it validates that the effective folder exists and is a folder), then **Save**.
7. Open **Koofr** under **Remote** in the sidebar and browse like a local folder. The sidebar and breadcrumb use the connection's display name; navigation cannot go above the configured folder.

Streaming/range download, PROPFIND parsing, authentication failures and caching are covered by automated tests against a local WebDAV server. A live check against a real Koofr account is still pending, so treat the preset as ready to test rather than verified against Koofr's production service.

### Linux build dependencies (Ubuntu/Debian)

```bash
sudo apt-get install -y libasound2-dev libgtk-3-dev libayatana-appindicator3-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev \
  libxcursor-dev libxi-dev libxrandr-dev libxfixes-dev pkg-config
```

The CI workflow installs the same packages. WebDAV credential storage links a vendored static `libdbus` on Linux, so `libdbus-1-dev` is not required. Linux tray support uses AppIndicator, so a desktop panel/extension that hosts AppIndicator or StatusNotifier items is needed to display the tray icon.

### Building the Linux AppImage

The release job builds the Linux tarball and AppImage on Ubuntu 22.04 to keep the glibc baseline at 2.35. To build an AppImage locally, install the Linux build packages above plus `curl`, `desktop-file-utils`, `squashfs-tools` and `zsync`, then run:

```bash
cargo build --release --locked -p legato-desktop
packaging/linux/build-appimage.sh \
  0.1.0 target/release/legato dist/legato-0.1.0-linux-x86_64.AppImage
```

The script downloads pinned `linuxdeploy`, `appimagetool` and GTK plugin copies into `target/appimage-tools` and verifies their checksums. Override that location with `LEGATO_APPIMAGE_TOOLS_DIR` if needed.

### PortMaster POC (RG34XX)

The **PortMaster POC** build is an experimental aarch64 package without tray, GTK, or desktop dialog dependencies. The manual workflow (`portmaster-poc.yml`) produces the `legato-portmaster-poc` artifact containing `Legato-portmaster.zip` for testing, and tagged releases publish `Legato-portmaster.zip` as a release asset.

To build the same package locally on Windows without WSL or Docker:

```powershell
.\packaging\portmaster\build-local.ps1
```

This downloads pinned Zig and pkgconf copies plus `cargo-zigbuild`, extracts a cached Debian Bullseye ARM64 sysroot under `target/portmaster-local/`, cross-compiles with a glibc 2.31 target, and writes `dist/Legato-portmaster.zip` with Unix executable permissions preserved. The first run needs network access; later runs reuse the cached tools and sysroot. Python 3 is required.

Install the archive through PortMaster so that `Legato.sh` and `legato/` appear in the ports folder, then launch **Legato** from the Ports menu. The launcher seeds a persistent data folder under `<ports>/legato/data/`, presets `/roms/music` as the Music source on first launch, starts `gptokeyb`, mounts PortMaster’s `weston_pkg_0.2` Westonpack runtime to provide the X11/EGL display on stock-style firmwares, forces wgpu’s GLES backend, and writes logs (including Westonpack output) to `<ports>/legato/data/legato.log`.

Controls: D-pad/left stick = arrows, A = Enter, B = Backspace (parent folder), Y = cycle repeat, Start = play/pause, Select = Tab, Right on a selected item = item actions, L = Ctrl, R = Shift, L+R+B locks input and turns off the backlight, L+R+A unlocks input and restores the backlight, and L+R+Start exits Legato. When the queue is empty on startup, focus starts in the sidebar; plain Left from main content moves focus to the sidebar and plain Right returns and selects a row if needed.

### Android build

The Android project lives in `android/` and builds the `legato-android` Rust library through Gradle. It needs JDK 17, Android SDK 35, NDK 27, Rust Android targets and `cargo-ndk`.

```powershell
$env:JAVA_HOME = '<JDK 17>'
$env:ANDROID_HOME = '<Android SDK>'
$env:ANDROID_NDK_HOME = '<Android SDK>/ndk/27.0.12077973'
cd android
./gradlew.bat :app:assembleDebug
```

The debug APK is written to `android/app/build/outputs/apk/debug/app-debug.apk`. The release shell uses `io.github.e544a064.legato`; debug builds use `io.github.e544a064.legato.debug` with the label `Legato Debug` and an inverted launcher icon, so debug and release can be installed side by side with separate settings, queues, credentials and folder permissions. The shell targets API 35 with a minimum of API 26 and packages `arm64-v8a` and `x86_64` native libraries. Release builds read `LEGATO_VERSION` and `LEGATO_VERSION_CODE` when set, and use the `LEGATO_KEYSTORE_*` / `LEGATO_KEY_*` environment variables for signing when all four are configured. On desktop, `LEGATO_MOBILE_PREVIEW=1` launches the same mobile presentation in a phone-sized window for layout work without an emulator.

## Storage locations

| Platform | Data (settings, queue) | Default cache |
| --- | --- | --- |
| Windows | `%APPDATA%\Legato` | `%LOCALAPPDATA%\Legato\cache` |
| macOS | `~/Library/Application Support/Legato` | `~/Library/Caches/Legato/cache` |
| Linux | `$XDG_DATA_HOME/Legato` (usually `~/.local/share/Legato`) | `$XDG_CACHE_HOME/Legato/cache` (usually `~/.cache/Legato/cache`) |
| Android | app internal files `/legato` | app internal files `/legato-cache` |
| Portable (`portable.txt` next to executable or AppImage) | `<app folder>/data` | `<app folder>/data/cache` |

To enable portable mode, place an empty file named `portable.txt` next to the executable (for example beside `legato.exe`), or beside the outer `.AppImage` file rather than inside its read-only mount. On the next launch, settings, queue, and the default cache are stored under the `data` folder beside the executable or AppImage instead of the platform locations above. The executable or AppImage folder must be writable. Portable mode only changes the default folders: an explicitly chosen cache folder in **Settings → Storage** still takes effect, and WebDAV passwords remain in the operating system credential store. Remove `portable.txt` to return to the platform locations.

The cache folder and size limit can be changed in **Settings → Storage**. Changing the cache folder does not move already cached files; the old folder can be removed manually.

For development or an isolated profile, set `LEGATO_DATA_DIR` and/or `LEGATO_CACHE_DIR` before launching. When only `LEGATO_DATA_DIR` is set, the cache defaults to `<data dir>/cache`. These environment overrides take precedence over portable mode and the platform defaults, and never affect the OS credential store.

## Architecture

```
crates/
  legato-engine/    no wgpu or windowing dependencies
    queue.rs        playback-order queue state and insertion/removal rules
    audio/          Symphonia decoder, HTTP range reader, cubic resampler,
                    CPAL output stream, gapless schedule, prefetch/commit logic
    webdav.rs       PROPFIND + multistatus parsing, URL normalization, auth
    cache.rs        streaming cache download, size accounting, LRU-style pruning
    documents.rs    document-provider abstraction for Android SAF trees
    secrets.rs      OS credential store abstraction (keyring) and memory test store
    engine.rs       command/event coordinator, persistence, explorer navigation
  legato-ui/        custom widgets, desktop and mobile layouts, theme, icons, wgpu renderer
  legato-desktop/   winit application shell, input translation, window and GPU setup
  legato-android/   Android cdylib shell, JNI bridge, SAF and Keystore providers
android/            Gradle/Kotlin Android project, MediaSession foreground service
```

### Engine boundary

`legato-ui` and `legato-desktop` never touch audio, files or the network directly. The UI sends `Command` values through `EngineHandle` and receives immutable `AppSnapshot` values on a callback. The engine runs on its own thread with a Tokio runtime; the desktop shell forwards snapshots to the winit event loop through an `EventLoopProxy`.

The engine does not depend on `wgpu` or `winit`. The UI crate does not depend on `winit`, desktop paths or window handles. It has desktop and mobile presentation modes with safe-area insets and touch input; the Android shell reuses the same engine and renderer while Kotlin owns SAF picking, credential encryption and the foreground media service.

### Gapless pipeline

The CPAL output callback only reads interleaved stereo `f32` frames from a lock-free ring buffer (`ringbuf`) and applies atomic pause/volume state. An audio coordinator thread owns the producer side and the plan of upcoming tracks:

1. Hard changes (play, next, previous, seek, device switch) flush the ring through a generation handshake with the callback, then load the current track at the requested start position.
2. The current track's decoder/resampler fills the ring. Leading and trailing boundary silence or encoder-padding tails lasting at least 2 ms below the silence threshold are trimmed; the following queue item is opened ahead of time.
3. When the current track has been fully pushed, it is marked `pushed_done` with an exact output-frame end boundary, and the pre-opened next track is promoted immediately at the same produced-frame position.
4. Track-started events are tied to absolute consumed-frame positions, so the UI switches to the next track when its first frame becomes audible, not when it was decoded.
5. Queue edits send a new plan in the same audio session; the active track is untouched, and an uncommitted prefetched track is replaced if the upcoming item changed. Repeat-one/all are represented as a cycling plan; pause-after-current keeps the next item available for prefetching but out of the audio plan so playback stops at the current track's boundary.
6. On Windows, the WASAPI shared-mode stream requests a 60 ms endpoint buffer while callbacks continue at the device period, giving scheduling headroom around track boundaries. Other hosts keep the device's default buffer.
7. Loudness-normalization gains are bridged across natural track boundaries without overlapping samples: over the last two seconds of the outgoing track its gain ramps linearly in decibels to the geometric mean of the two gains, then over the first two seconds of the incoming track the gain ramps from that midpoint to the incoming track's gain. The internal producer ring keeps three seconds of lookahead so the outgoing ramp can be scheduled before its first frame plays.
8. The audio coordinator writes `audio-diagnostics.log` in the app data folder (`target\release\data` for portable builds) with the output configuration and buffer, periodic callback frame/gap statistics, long callback stalls, empty-ring underruns, track markers, cache switches, plan updates and gain changes, including gain-bridge ramps.

The callback and worker are tested without audio hardware: the test suite drives a real `HeapRb` consumer, generated WAV files at 44.1/48/96 kHz, injected track plans, and asserts exact output-frame counts, constant-value segments across track boundaries, no inserted silence or overlap, repeat looping, and that changing "up next" replaces the prefetched track without restarting playback.

### Rendering

`legato-ui` owns a small 2D renderer:

- tessellated antialiased shape geometry (rounded rectangles, circles, lines, icon strokes via `lyon`), drawn with 4x MSAA and resolved to the swapchain;
- text shaped by `cosmic-text` and rasterized by `glyphon` in a second pass over the resolved target;
- Inter 400/500/600/700 static instances generated from the OFL variable font and loaded into a font database that also contains system fonts for fallback glyphs.

Because text is rendered in a separate pass after all shapes, overlays (context menus, toasts, and the floating queue-drag row) register their opaque rectangles, including shadow margins, as text occluders. Base-layer text lines are split into the horizontal spans that remain visible around those rectangles, while overlay text is queued on an exempt overlay layer. This keeps popup labels on top of their own opaque panels and prevents explorer or queue labels behind a popup from bleeding through it.

The UI uses a retained interaction model: each paint records clipped hotspots and scroll areas, and input dispatch uses the previous frame's hotspots. Hover styling for rows is based on pointer containment so action buttons revealed on hover stay visible while the pointer is over them. Double-click detection compares semantic targets rather than widget IDs, so it survives layout changes between clicks.

## Testing

```bash
cargo test --workspace --all-targets
```

The suite is headless and hardware-independent; some tests are platform-specific:

- **Queue logic (14 tests):** Play now/Play next/Add to queue insertion rules, removing current/before-current/last-current items, retaining only the current track, reordering, repeat plans including the empty audio plan for pause-after-current, shuffle round-trip, persistence.
- **Resampler (4 tests):** exact output-frame counts at several rate pairs and lengths, chunked vs single-shot equivalence, constant signal preservation, streaming lookahead.
- **Decoder and audio pipeline (8 tests):** WAV decode and sample-accurate seek; mixed-rate gapless transitions with real files and ring-buffer draining, including an exact 192 kHz boundary; boundary-silence trimming between queued tracks; prefetch replacement on plan update; gapless repeat-all wrap; missing-file error signalling.
- **Compressed gapless trimming (3 tests):** MP3 and Ogg Vorbis fixtures decode exact trimmed frame counts from local files and WebDAV range streaming, seek with trimmed durations, and transition between compressed tracks without padding gaps.
- **Live cache source switching (9 tests):** a streaming WebDAV track switches to its completed cache file mid-track with bit-identical decoded output, rejects mismatched cache sizes, updates active and prepared playback sources without reopening, keeps large MP3 gapless transitions intact while caches arrive, avoids duplicating the active track on a late plan refresh, primes current and next tracks atomically across a near-end seek, delivers exact output through a paced callback with no gap when the next WebDAV prefetch is delayed, starts playback without waiting for the next prefetch to open, and reconciles pending WebDAV sources to completed cache files.
- **Explorer scroll memory (2 tests):** first-visible-item anchors are remembered independently per source, restored only for the matching folder, and pruned when a source is removed.
- **Per-source navigation memory (2 tests):** local and WebDAV sources restore their last visited folder when reopened, explicit root navigation updates that memory, and changing a remote configuration resets its remembered path to the new root.
- **WebDAV parsing and folder helpers (6 tests):** namespaced multistatus parsing with failed-propstat handling, URL normalization, percent-decoded names, folder-path normalization (slashes, spaces, Unicode, `.`/`..` rejection), effective root URL composition (including encoded base paths), and legacy settings without a folder field.
- **Engine integration (10 tests):** local folder validation, explorer navigation and go-to-parent history within a source root, the complete queue/transport/settings flow with a fake audio backend, clearing the queue while playing or paused while preserving the current track and keeping playback state, clearing an inactive queue completely, a no-op clear with only the active track, queue/settings persistence without autoplay, injected audio signals exercising progress, auto-advance, ended state, replay and errors, pause-after-current advancing to the next track paused at zero and resuming without a reload, optional WebDAV folder defaults/normalization/persistence, and an end-to-end WebDAV test using a local PROPFIND + range server. That test configures a `Music` folder root and validates the scoped root listing and breadcrumbs, that the server's parent listing is never exposed, missing-folder rejection in **Test connection**, auth failure messages, non-audio filtering, streamed WAV decoding, cache download and cached replay, password storage outside `settings.json`, and remote removal.
- **Clear queue prompt (1 test):** the confirmation message reflects playback state and track count, and the action is unavailable when nothing would be removed.
- **Queue action feedback (4 tests):** queue-count increases trigger pulse feedback, empty counts and removals do not, rapid additions stack up to three pulses, track confirmations and pulses expire after their animations, and the latest track action owns the confirmation.
- **Tooltips (3 tests):** tooltips wait for the hover delay before showing, stay pending through the settle grace window, appear above the hovered button with a below fallback near the top edge, and clamp horizontally inside the window; the repeat button's tooltip names both the current mode and the mode clicking will switch to.
- **Keyboard navigation (3 tests):** sidebar, Sources, Explorer, and Queue share the same list movement rules for arrows, Page Up/Page Down, Home/End, clamping, and first selection; primary sidebar actions hand focus to the opened main view so arrow keys control it immediately; held-modifier hints follow the modifier, focus zone, current view, Queue selection, and history availability.
- **Loudness analysis (5 tests):** K-weighting coefficients match the 48 kHz reference; integrated loudness tracks level and gates silence; true-peak detection finds inter-sample peaks; gain respects target, peak ceiling and boost cap; WAV analysis and cache fingerprints round-trip.
- **Loudness normalization (6 tests):** gain events apply at exact output frames; late gain overrides compensate the volume bar once and expire at the track end; compensation clamps at full volume; the audio runtime schedules overrides and emits applied-volume signals; local queue analysis applies cached gain and persists the settings toggle; late local analysis emits a gain command and compensates the volume bar.
- **Track reveal (6 tests):** local tracks resolve to their containing folder with nested roots preferred; removed or outside roots are unavailable; WebDAV tracks resolve within a scoped root with decoded folder crumbs; missing or outside WebDAV sources are unavailable; reveal matching finds the track row; reveal scroll centers the row and clamps at list bounds.
- **SAF document sources (1 test):** adding a persisted SAF tree, listing folders/tracks through the document provider, resolving SAF explorer locations, playing through a SAF descriptor, caching loudness analysis, and releasing the tree on removal.
- **UI paste sanitisation (2 tests):** pasted text drops line breaks/control characters while preserving spaces, Unicode, quotes and symbols.
- **Text editing offsets (2 tests):** UTF-8/UTF-16 index conversion round-trips through astral characters and accented Latin text, and caret boundary helpers skip multibyte characters.
- **Text field menu (1 test):** the long-press text menu lists Copy and Cut only when the focused field has a selection.
- **UI overlay text clipping (4 tests):** splitting a text line around a covering overlay, fully covered lines producing no spans, multiple overlays preserving each visible segment, and overlays outside the line or clip leaving text untouched.
- **Cache prefetch and budget (3 tests):** queued WebDAV lookahead prefetched while stopped, sliding-window plan refresh after advancing, download budget skipping, and protected lookahead pruning with unprotected eviction.
- **Portable path resolution (6 tests):** `portable.txt` beside the executable selects `<executable folder>/data` and its cache, an AppImage looks for the marker beside its outer `.AppImage` file instead of the transient mount, platform defaults remain when absent, a directory named `portable.txt` is ignored, and environment overrides take precedence.
- **Mouse navigation input (2 tests):** desktop mouse-button mapping for Back/Forward and UI navigation that sends Back/Forward only while Explorer is active.
- **Page scrolling (2 tests):** Page Up/Page Down target only Explorer and Queue, move exactly one viewport height per press, and clamp at the list boundaries.
- **Elastic overscroll (3 tests):** rubber-band resistance and raw round-trip, edge-weighted row separation and stretching, and damped spring return from rest or fling velocity.
- **Bottom-tab transitions (2 tests):** bottom-bar order determines slide direction, and full-width page offsets stay adjacent without parallax or scaling.
- **Scrollbar interaction (5 tests):** thumb sizing and travel bounds, pointer drag mapping and clamping, touch grab-strip bounds, Explorer A–Z/# section grouping and active-letter lookup, and ordered in-track letter-marker layout.
- **Autoscroll (2 tests):** dead-zone, direction symmetry and speed cap; fractional frame accumulation and boundary clamping.
- **Keep-awake toggle (1 test):** toggling requires Android support and flips the enabled state only when supported.
- **Settings tab strip (3 tests):** the row centers when it fits, clamps scroll travel when it overflows, reveals selected tabs with boundary clamping, and eases reveal animation endpoints with deceleration.
- **Predictive back progress (5 tests):** framework progress updates touch-tracked gestures and takes over from raw touch tracking, pending back gestures retain progress across forward resolution, queued commits settle after forward resolution, visual catch-up eases toward live progress, while settling gestures ignore further progress.
- **Index shape animation (3 tests):** Explorer letter-rail easing overshoots slightly on open and shrinks monotonically on close; the bubble starts flat, stretches past its final diameter, stays centred with its right edge fixed, and settles into a circle; the rail capsule stretches from thumb width with a small overshoot.
- **Tray integration (2 tests):** tray clicks open the window only on left click, and tray menu IDs map to Show, Quit, or ignore.
- **Desktop single instance (5 tests):** instance ownership is scoped to the resolved data folder, so the same folder rejects a second owner while a different folder is independent. The Linux tests also cover symlink aliases, activation delivery and replacing a stale socket after the previous owner exits; the Windows test covers named-kernel-object ownership.
- **Desktop paste shortcuts (2 tests):** platform-primary modifier selection (Ctrl+V vs Cmd+V), rejection of Alt-modified chords, and Shift+Insert on Windows/Linux.

The Linux release job also smoke-tests the packaged AppImage under Xvfb: it checks bundled libraries, launches two separate data-folder profiles, confirms a same-folder launch hands off and exits, and confirms different-folder instances stay running. It does not validate a real tray host, audio device or GPU.

What is **not** automated in CI: real audio-device output, actual GPU window presentation, live Koofr access, Android device/emulator runs, and audible inspection of gapless boundaries. The Windows hand-test covered real playback through the selected output device, automatic advance, explorer actions, context menus, queue view and all Settings tabs. An Android API 35 emulator smoke test covered SAF folder selection, browsing, playback through Oboe, foreground MediaSession controls, background playback, touch reveal/back navigation and a desktop mobile-layout preview.

A manual UI checklist for a release candidate:

1. Add a folder, reopen it, hover a track’s quick-action buttons to confirm their tooltips, queue a track with **Add to queue**, confirm the row checkmark and sidebar queue badge pulse, start another with double-click, confirm the inserted track plays directly after the current one.
2. Confirm **Play next** inserts without switching, briefly shows the row checkmark and queue badge pulse, and **Next in queue** updates.
3. Pause/resume, seek by clicking and dragging the progress bar, mute and change volume.
4. Remove the current row in Queue (should advance) via the row's remove control (on Android, the ⋮ or long-press queue menu), drag the handle to reorder, use **Show in explorer** (on Android, the ⋮ or long-press queue menu) on a local and a WebDAV queue row to confirm each opens its containing folder with the track selected and visible, with the Explorer transition sliding the target in from the right once it is ready while the Queue slides out to the left; confirm forward folder/Forward navigation waits for slow remote folders and shows the subtle top loading bar only while pending, then clear the queue while playing (confirm the dialog, the current track remains and playback continues), then clear while stopped (the queue empties).
5. Add a WebDAV server with an optional folder, test, save, browse, stream, then play again to confirm the cached copy is used. Confirm the connection opens directly into that folder and has no breadcrumb above the connection name.
6. Restart the app and confirm settings and queue are restored without playback starting.
7. Toggle **Normalize track loudness** in Settings → Audio, confirm quiet and loud tracks play at matched loudness, and confirm an uncached WebDAV track compensates the volume bar without an audible jump once analysis finishes.
8. On Android, pick a local folder with the SAF picker, browse and play a track, confirm the foreground media notification and lock-screen controls work after going Home, scrub the seek bar and return through Back from a nested folder to Sources and Queue. In a WebDAV form, confirm the keyboard opens, backspace works, tapping places the caret, the caret blinks, selecting text (including backwards and in password fields) highlights exactly the selected characters with aligned selection handles, long-press opens the text menu with Paste/Select all/Copy/Cut, closing the keyboard and then scrolling keeps it closed, and leaving the app for another (e.g. a password manager) and returning preserves the form, scroll position and focus. Confirm the SAF folder and queue survive restarting the app. On Android, also use a partial edge back gesture on Settings or inside an Explorer folder to confirm the incoming/outgoing preview follows the gesture and snaps back when cancelled, then complete it; check back previews for an open queue menu, clear-queue dialog, WebDAV form and focused text field, and confirm back on the Queue root uses the system back-to-home animation. Start playback, remove the app from recents, confirm playback continues, then reopen the app and confirm the UI reattaches to the playing track and its controls work.

## Style

All Rust code follows the hand-maintained conventions in [rust-style-differences.md](rust-style-differences.md), originally recorded for another repository and applied here as a catalog:

- one tab per indentation level;
- space after the dot in multi-line method/field chains (`. method()`), aligned with the receiver;
- grouping parentheses around long expressions and multi-line conditions, with `unused_parens` allowed in the workspace and crate roots;
- manually chosen line wrapping (some signatures and chains exceed 100 columns);
- `cargo fmt` is **not** run and there is no formatting gate in CI, because rustfmt would rewrite this style.

## Roadmap and license

See [ROADMAP.md](ROADMAP.md) for the v0.1 → v1.0 plan, including Library aggregation, bulk queue operations, iOS/mobile follow-ups, and audio/format expansion.

Legato is licensed under GPL-3.0-only. The bundled Inter font is licensed under the SIL Open Font License 1.1; see `crates/legato-ui/assets/fonts/OFL.txt`.
