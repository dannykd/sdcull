# SDCull

A minimal macOS app for culling photos straight off an SD card. Swipe or click **Keep** / **Reject**
on each shot, move the rejects to the Trash, then export the keepers to Cloudflare R2 or Amazon S3.

Built in Rust on [Rune](https://github.com/anomalyco/rune), Anomaly's native GPU UI framework.

## Features

- Detects camera cards under `/Volumes` (anything with a `DCIM` folder), or open/drop any folder.
- RAW + JPEG (+ XMP) pairs are treated as one shot; EXIF capture dates; fast cached previews.
- Swipe right to keep, left to reject — or use the buttons. Decisions save as you go, so you can
  quit mid-card and resume.
- Review grid to flip decisions; rejects go to the Trash (recoverable), never hard-deleted.
- Eject the card from the home list (⏏) or from Review when you're done.
- One-button export of keepers to R2/S3 (hand-rolled SigV4, multipart for big files, skips
  objects already in the bucket). The secret key lives in the macOS Keychain.

## Keys

| Key | Action |
| --- | --- |
| → or K | Keep |
| ← or D | Reject |
| Space | Skip |
| Z / ⌘Z | Undo |
| ↑ ↓ | Browse without deciding |
| Return | Review & finish |
| ⌘, | Cloud settings |

## Build and run

Needs Rust 1.99.1 (pinned in `rust-toolchain.toml`) and the Xcode command-line tools.

```sh
cargo run
```

### Install as a Mac app

```sh
scripts/bundle.sh --install
```

Builds a release `SDCull.app` (icon included, ad-hoc signed) into `dist/` and copies it to
`/Applications`. Drop it in your Dock from there. Without `--install` it only builds `dist/SDCull.app`.

The icon is drawn with Rune in `src/bin/make_icon.rs` and rendered headless by the script.

Exports land at `<prefix>/<YYYY-MM-DD>/<camera folder>/<file>` in your bucket.

### Headless renders

Debug builds include Rune's headless tooling:

```sh
cargo run -- --list-scenes
cargo run -- --snap cull.png --scene cull --size 1200x820 --settle
```

## Layout

- `src/model.rs` — shared types
- `src/scan.rs` — card discovery, scanning, previews, Trash, saved decisions
- `src/export.rs` — R2/S3 upload, config, Keychain
- `src/ui/` — the Rune views (home, cull, review, settings)
