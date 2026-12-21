<p align="center">
  <img src="src/icon.png" alt="Rust Disk Space Analyzer" width="96" height="96" />
</p>

# Rust Disk Space Analyzer

A lightweight, fast, native macOS disk space analyzer built with **Rust** (`axum` + `tao` + `wry`).

![Rust Disk Space Analyzer Demo](docs/demo.gif)

## Features

- **Interactive Donut / Pie Chart** — Visualize folder usage at a glance, with a **Whole Disk** vs **Folder Only** toggle showing free space, other used space, and the current folder.
- **Drill-Down Navigation** — Click any folder slice or row to dig deeper, with clickable breadcrumbs and `↑ Parent` navigation.
- **Real Disk Usage (APFS-accurate)** — Measures actual allocated disk blocks (`blocks * 512`) so sparse VM images and cloud-only files don't inflate sizes.
- **Live Scan Progress & Cancel** — Real-time file/folder/size counters, elapsed timer, current path indicator, and instant cancel.
- **Safe Delete with Confirmation** — Delete files or folders directly from the UI with a confirmation modal showing the exact path and size.
- **📋 Copy for AI** — Copies a structured Markdown summary of the current folder (top 50 items + prompt) so you can paste it into any AI assistant to check what's safe to delete.
- **Native macOS App** — Runs in its own lightweight `WKWebView` window (`~2.8 MB`), with `Cmd+Q` and window-close exit support.

## 🌐 Live Demo (Demo Mode)

Try the interactive UI with sample data right in your browser — no download needed:

**[https://bizzkoot.github.io/rust-disk-space/](https://bizzkoot.github.io/rust-disk-space/)**

> Demo Mode shows dummy data for live preview. To analyze your own Mac, download the app below or build from source.

## Download & Run (macOS)

1. Download **`Rust Disk Space.app`** from [Releases](https://github.com/bizzkoot/rust-disk-space/releases).
2. Double-click **`Rust Disk Space.app`** to launch.

> If macOS shows an unidentified developer warning on first launch, right-click the app → **Open** (or run `xattr -cr "Rust Disk Space.app"`).

## Build from Source (macOS, Linux, Windows)

Requires [Rust](https://rustup.rs/) (`rustc` / `cargo`):

### macOS
```bash
git clone https://github.com/bizzkoot/rust-disk-space.git
cd rust-disk-space
cargo build --release
./target/release/rust-disk-space
```

### Linux (Ubuntu / Debian)
`wry` uses WebKitGTK on Linux, so install the system dependencies first:
```bash
sudo apt update
sudo apt install -y libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev
git clone https://github.com/bizzkoot/rust-disk-space.git
cd rust-disk-space
cargo build --release
./target/release/rust-disk-space
```

### Windows
Requires Microsoft Edge WebView2 (pre-installed on Windows 10/11):
```powershell
git clone https://github.com/bizzkoot/rust-disk-space.git
cd rust-disk-space
cargo build --release
.\target\release\rust-disk-space.exe
```

## License

Free for all — licensed under the [MIT License](LICENSE).
