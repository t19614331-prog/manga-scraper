# yurigarden-downloader

Windows desktop downloader for yurigarden.moe, rewritten in Rust (`eframe`/`egui`).

Replaces the old Python/Playwright version in `python_legacy/`. Instead of bundling Node.js and Chromium, it talks directly to an already-installed Chrome, Edge, or Brave binary over CDP.

## What it does

- Looks up comic info and chapter list from a URL or comic ID
- Downloads single chapters or the whole series (32 concurrent requests)
- Reassembles scrambled image slices automatically
- Retries failed chapters on full-series downloads
- Updates Discord Rich Presence if Discord is running

## Requirements

- Windows 10/11
- Google Chrome, Microsoft Edge, or Brave installed (falls back to `%LOCALAPPDATA%\ms-playwright` if present)
- To build from source: Rust (`x86_64-pc-windows-msvc`) + Visual Studio Build Tools (C++)

## Build

```powershell
cargo build --release
```

Output: `target/release/yurigarden-downloader.exe`

## Run

Run the `.exe`, paste a comic link (e.g. `https://yurigarden.moe/comic/67`), click **Kiểm tra**, pick a chapter or **Tất cả**, choose an output folder, and click **Tải về**.

## Layout

- `src/` - Rust source
- `Cargo.toml` / `Cargo.lock` - dependencies and release config
- `python_legacy/` - previous Python implementation (kept for reference)
