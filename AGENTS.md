# AGENTS.md

Notes for coding agents picking up SDCull with no prior context. Read this file first, then
`README.md` (it covers user-facing features and keys).

## What it is

SDCull is a native macOS app for culling photos on an SD card:

1. Insert a card (or open or drop any folder).
2. Swipe or click Keep or Reject on each shot.
3. Review the grid, then move rejects to the Trash.
4. Upload the keepers to Cloudflare R2 or any S3-compatible bucket.

It's Rust on **Rune**, Anomaly's native UI framework (<https://github.com/anomalyco/rune>). It's
not Swift or SwiftUI. Mac only; there's deliberately no iOS target.

The public repo is `github.com/dannykd/sdcull`, on the `main` branch.

## Toolchain and machine quirks

- Rust is pinned in `rust-toolchain.toml` (1.99.1). On the original dev machine it comes from
  Homebrew's `rustup`, which isn't on PATH by default. Before any cargo command run:
  ```bash
  export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
  ```
- There's **no Xcode**, only the Command Line Tools. Don't add anything that needs `xcodebuild`,
  an `.xcodeproj` or Swift.
- **Rune is pre-release and pinned to one git rev** in `Cargo.toml`. The `[patch.crates-io]` block
  (winit, sctk-adwaita, parley_engine, wgpu-hal, naga) must use the **same URL and rev** as the
  `rune` dependency. If you bump Rune, bump every line together.
- Rune has no docs site. To learn an API, clone the repo at the pinned rev and read the source and
  examples.

## Commands

| Task | Command |
| --- | --- |
| Run the app (debug) | `cargo run` |
| Tests (headless, no window) | `cargo test` |
| Lint, which must stay clean | `cargo clippy --all-targets -- -D warnings` |
| List screens you can render | `cargo run -- --list-scenes` |
| Render a screen to PNG | `cargo run -- --snap out.png --scene cull --size 1200x820 --scale 2 --settle` |
| Build `dist/SDCull.app` | `scripts/bundle.sh` |
| Build and install to /Applications | `scripts/bundle.sh --install` |

- **Snapping.** Headless snapping (`--snap`, `--scene`, `--list-scenes`) is in **debug builds
  only**. `cargo test` doesn't rebuild the main binary, so run `cargo build` before snapping or
  you'll render stale UI. **Look at the PNG** after any UI change. That's how layout bugs have
  been caught here.
- **Ignored tests.** `cargo test` currently gives 35 passed and 2 ignored. The ignored ones are
  `trash_moves_files`, which touches the real Trash, and `bench_preview_24mp`. Run them with
  `cargo test -- --ignored`.
- **Linker warning.** Debug links print `ld: __eh_frame section too large`. It's harmless (a big
  debug binary); ignore it.
- **Two binaries.** `Cargo.toml` sets `default-run = "sdcull"`, so plain `cargo run` launches the
  app. The icon drawer runs with `cargo run --bin make_icon`.
- **Reinstalling.** Before reinstalling, quit the running app with
  `osascript -e 'quit app "SDCull"'`.

## Layout

```
src/
  main.rs            mod declarations; main() → ui::run()
  model.rs           shared types: Photo, Decision, Source, Provider, CloudConfig, ExportProgress
  scan.rs            card discovery, scanning, previews, trash, eject, decision persistence
  scan/exif_time.rs  EXIF DateTimeOriginal + orientation (kamadak-exif)
  scan/jpeg.rs       JPEG sniffing, dimensions, largest embedded JPEG in a RAW
  scan/tests.rs
  export.rs          cloud config, Keychain secret, online check, test_connection, upload()
  export/sigv4.rs    hand-rolled AWS SigV4 (tests use AWS's public example key, which is fine)
  export/client.rs   S3 REST over ureq: HEAD/PUT/multipart/ListObjectsV2, retries, error text
  ui.rs              root view, overlays, key handling, AppSpec, app(), run()
  ui/state.rs        State (the single app model) and all pure state transitions
  ui/work.rs         everything blocking: background threads that report via AppHandle::update
  ui/previews.rs     prioritised preview queue + bounded Pixels caches (3 worker threads)
  ui/look.rs         design tokens + shared widgets. Use these; don't restyle ad hoc
  ui/home.rs         card list (open, eject)
  ui/cull.rs         swipe deck, controls, filmstrip
  ui/review.rs       grid, filters, Move to Trash, Eject, export panel
  ui/settings.rs     Cloud settings sheet
  ui/scenes.rs       fake shots + procedurally painted pictures for --scene and tests
  ui/fmt.rs          bytes and local-time date formatting
  ui/tests.rs        headless UI tests (real layout, input routing, springs on a virtual clock)
  bin/make_icon.rs   draws the app icon with Rune; bundle.sh renders it at 1024px
scripts/bundle.sh    release build → icon → Info.plist → ad-hoc codesign → optional install
```

## Architecture

- **One `State`, a pure view.** `ui::view(&State, &mut Cx) -> El` rebuilds the tree from `State`.
  Handlers (`on_press`, `on_drag`, `on_key_capture`) get `&mut State` and mutate it. Keep the
  transition logic in `State` methods (`decide`, `undo`, `next`, `flip`, `open_review`,
  `close_session`, ...) so tests can call them without a UI.
- **Nothing blocks the UI thread.** Scanning, previews, trash, eject, upload, the Keychain and
  network calls all go through `ui/work.rs`. It spawns a named thread and posts results back with
  `handle.update(|s, tx| ...)` (or `update_if` to skip a redraw).
  - `State.handle` is `None` in tests and scenes, so every `work::*` function is a no-op there.
    Test the state changes, not the threads.
  - `work::start` (run once after the first frame) starts five background jobs:
    - a source watcher that polls `/Volumes` every 3s;
    - an online watcher (every 15s);
    - a debounced decision saver;
    - the preview workers;
    - a config load.
- **The module contract.** `model.rs` is the interface between scan, export and ui. Its doc
  comment says to change it only in a deliberate integration pass. `scan.rs` and `export.rs` keep
  the signatures `ui` calls stable.
- **Photo identity.** A "shot" groups the files that share a base name in one folder (RAW, JPEG,
  XMP). `Photo.id` is the primary path relative to the root, without extension (for example
  `DCIM/100FUJI/DSCF0001`). It's the UI element key and the key for persisted decisions. Trash and
  upload act on **all** of `Photo.files`.
- **Keys matter.** UI elements carry stable `.key(...)` strings: `btn-keep`, `btn-delete`,
  `btn-skip`, `btn-undo`, `open-review`, `source-{i}`, `source-{i}-eject`, `card-{photo.id}`,
  `trash-confirm` and others. Tests find and tap them by key, and animations track identity by
  key. Don't rename them casually.

## Data on disk

| What | Where |
| --- | --- |
| Decisions per card | `~/Library/Application Support/sdcull/decisions/<fnv1a(canonical root + volume name)>.json` |
| Cloud config (no secret) | `~/Library/Application Support/sdcull/cloud.json` |
| Secret access key | macOS Keychain, service `sdcull`, account `r2-s3-secret` (via `rune::credentials`) |
| Preview cache | `~/Library/Caches/sdcull/previews/<hash>-<px>.jpg` (made with `sips`, or a RAW's embedded JPEG) |

Upload keys follow the pattern `<prefix>/<YYYY-MM-DD local date taken>/<camera folder>/<file name>`.
For example: `sdcull/2026-12-12/100FUJI/DSCF0001.RAF`. The camera folder keeps shots apart when
the file counter rolls over within one day. An object that already exists with the same size is
skipped, so re-exporting is safe.

Export details:
- 4 workers.
- Multipart above 100 MB, in 16 MB parts.
- R2 signs with region `auto`.
- Custom endpoints (MinIO, B2) are supported.

## Hard rules

- **The secret key never touches disk or logs.** Only the Keychain. Don't add it to
  `CloudConfig`, the JSON or `eprintln!`.
- **Never hard-delete photos.** Rejects go to the Trash (`trash` crate, recoverable).
  - On FAT or exFAT cards they land in the card's `.Trashes` and keep using space until the Trash
    is emptied while the card is mounted.
  - Any "free up space" feature must be opt-in and confirmed.
- **Eject goes through `diskutil eject`** (`scan::eject`). The UI disables it while
  `State::card_busy()` is true (export, trash or scan running). If the ejected card is the open
  session, the session closes first.
- **Don't push, publish or change repo settings without the user's explicit OK** each time.
  Commits end with the co-author trailer the harness supplies.

## Design language

The user cares a lot about this. Their brief was: classy, minimal, beautiful, no clutter.

- **Dark only.** Colours come from `look.rs`:
  - background `BG` #0a0a0b;
  - text at three strengths, `INK` > `MUTED` > `FAINT`;
  - a 1px `HAIRLINE` for dividers;
  - two accents only: `KEEP` #6fcf97 and `DELETE` #f2777a.
- **Type** uses the `look` styles (`DISPLAY`, `H1`, `H2`, `TITLE`, `BODY`, `LABEL`, `SMALL`,
  `EYEBROW`).
- **Buttons** come from `look::button` (kinds Primary, a white pill; Secondary; Ghost; Delete) and
  `look::round` (circular glyph buttons).
- **No visible keyboard hints.** Shortcuts live in `.help()` tooltips. An earlier version with key
  chips everywhere was rejected as "too many keys".
- **Clear the traffic lights.** Top bars use `look::top_bar`, which offsets by
  `cx.titlebar_inset() + 16` and sets `cx.titlebar_height(look::BAR_H)` (52) so the window
  buttons sit centred. Nothing may crowd them.
- **Keep the motion.** The user likes the transitions: springs on the swipe deck, opacity
  transitions and the flying card. Preserve them when changing the cull view.

## Packaging

`scripts/bundle.sh` builds `dist/SDCull.app` (git-ignored):

- **Plist:** bundle id `dev.sdcull.SDCull`, macOS 14+, arm64,
  `NSRemovableVolumesUsageDescription`.
- **Icon:** rendered by `target/debug/make_icon`, because the headless renderer is debug-only.
  It's then turned into an `.icns` with `sips` and `iconutil`.
- **Signing:** ad-hoc only (`codesign -s -`). There's no Developer ID or notarization, so it works
  on this Mac but Gatekeeper would warn on others.
