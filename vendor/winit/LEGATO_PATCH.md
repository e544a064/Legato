# Legato patch for winit 0.30.13

This directory is an unmodified copy of the `winit` 0.30.13 crate from crates.io
(Apache-2.0, see `LICENSE`), except for one change used via `[patch.crates-io]` in
the workspace `Cargo.toml`.

## Change

`src/event_loop.rs`, `EventLoopBuilder::build`: the process-wide
`EVENT_LOOP_CREATED` guard that rejects a second event loop now only rejects it
on non-Android platforms.

On Android, `android-activity` supports a new `android_main(app)` invocation
whenever the Activity is recreated in the same live process (for example after
the task is removed from recents while the background playback service keeps the
process alive). Winit's Android backend has no other process-global event-loop
state, so allowing a fresh event loop per Activity lets Legato reopen its UI
while the engine keeps playing.

## Removal

Drop this directory and the `[patch.crates-io]` entry once upstream winit
supports event loop recreation for recreated Android activities, or after moving
the Android host off winit (see `ROADMAP.md`).
