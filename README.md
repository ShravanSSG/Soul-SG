<div align="center">

<br/>

<img src="Logo.png" alt="Soul-SG app icon" width="180" />

# Soul-SG for PC

**Version 1.11.0** · Developed by **Shravan Ghogare**

Aesthetic YouTube Music desktop client built with **Tauri 2**, **Rust**, **React 19**, **TypeScript**, and **Vite 8**.

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-red?style=for-the-badge&labelColor=0d1117)](LICENSE)

</div>

> [!IMPORTANT]
> Soul-SG is an independent, third-party audio player and client. It is not affiliated with, endorsed by, or connected to Google LLC, YouTube Music, Spotify, Discord, or Apple.

---

## Features

- **Search, browse & play** YouTube Music (Home, New, artists, albums, playlists, Library).
- **Tauri 2 native desktop shell** with frameless window controls, system tray player popup (`tray.html`), and Windows taskbar thumbnail controls.
- **Bit-Perfect output** (Windows WASAPI Exclusive mode in the desktop package).
- **Equal-power crossfade & AutoMix** DJ transitions using bundled ONNX models (`beat_this_final0_q8.onnx`, `vocals_umxhq_int8.onnx`).
- **Word-synced lyrics** and offline downloads with embedded metadata/artwork.
- **Local playback history** and resume support.
- **Spotify integration, Discord Rich Presence, and Listen Together** *(note: Listen Together requires a user-configured compatible Party Server URL — see below)*.
- **Light & dark themes** (dark by default).

---

## Supported Platform

- **Primary release target:** Windows 10/11 (`x64` / 64-bit) — NSIS installer via Tauri 2.
- Requires **Microsoft Edge WebView2 Runtime** (bootstrapped automatically by the NSIS installer).

---

## Prerequisites

- **Node.js** `>= 22`
- **pnpm** `12.11.2` (matches `packageManager` in `package.json`)
- **Rust** stable toolchain (`rustc` / `cargo`) + **Tauri CLI v2** (`cargo-tauri`)
- **Windows:** Visual Studio Build Tools (C++ workload / Windows SDK) for Rust and native modules

---

## Workspace Layout

| Path | Package | Role |
|---|---|---|
| `app/` | `@soulsg/app` | React 19 + Vite 8 + TypeScript frontend & ONNX models (`app/public/models/`) |
| `shared/` | `@soulsg/shared` | Shared bridge & Connect protocol TypeScript modules |
| `desktop/` | `@soulsg/desktop` | Electron desktop shell & native WASAPI module (legacy/companion) |
| `extension/` | `@soulsg/extension` | WXT browser extension (Chrome & Firefox MV3) |
| `src-tauri/` | `soul-sg` | Tauri 2 + Rust Windows backend, tray popup (`tray.html`), and NSIS config |

---

## Setup, Development & Testing

```powershell
# 1. Install dependencies from the workspace root
pnpm install --frozen-lockfile

# 2. Typecheck all 4 workspace packages
pnpm -r typecheck

# 3. Run unit tests
pnpm --filter @soulsg/shared test
pnpm --filter @soulsg/desktop test
pnpm --filter @soulsg/app test

# 4. Run frontend dev server
pnpm dev
```

*(Note: `@soulsg/extension` currently has no `test` script.)*

---

## Production Build Instructions

### 1. Build the Frontend (`app-dist/`)
```powershell
pnpm --filter @soulsg/app exec vite build --outDir ../app-dist --emptyOutDir
Copy-Item .\src-tauri\tray.html .\app-dist\tray.html -Force
```

### 2. Build the Windows NSIS Installer (Tauri 2)
```powershell
cd src-tauri
cargo tauri build --bundles nsis
```
Outputs are written under `src-tauri/target/release/` (`soul-sg.exe` and `bundle/nsis/Soul-SG_1.11.0_x64-setup.exe`).

### 3. Companion Builds (Optional)
```powershell
pnpm --filter @soulsg/desktop build     # Electron shell + native WASAPI addon
pnpm --filter @soulsg/extension build   # Chrome & Firefox MV3 extensions
```

---

## Environment Configuration

Copy `app/.env.example` to `app/.env.local` if you need custom build-time values (never commit `.env.local`).

- **`VITE_PARTY_SERVER_URL`** *(optional)*: Default HTTPS URL for **Listen Together**. No official default Party Server is bundled in this release. When unset, `vite build` succeeds with a warning, and users can configure a compatible custom server URL directly inside **Listen Together settings** in the app.
- **`BITCHORD_ADDON_AUTH_URL`** *(optional, Electron-only)*: Used only by `desktop/` for addon attestation; unused by the Tauri 2 / Rust application.

---

## Known Limitations

- Release binaries built locally are **unsigned** (`NotSigned`), which may trigger Windows SmartScreen prompts.
- No official default Party Server backend is included in this repository; Listen Together requires a user-supplied compatible server URL.
- The Tauri 2 default NSIS template leaves PE `CompanyName` blank on the setup wrapper (`Publisher: Shravan Ghogare` is written to the Windows Uninstall registry key, and `soul-sg.exe` carries `CompanyName: Shravan Ghogare`).

---

## Attribution & License

Soul-SG for PC is developed by **Shravan Ghogare**, built upon the open-source **BitChord-PC** GPLv3 codebase (`TeamBitChord/BitChord-PC`, originally by Kushagra Singh and contributors).

- Root project license: **GNU General Public License v3.0 (GPL-3.0)** — see [LICENSE](LICENSE).
- `app/src/playback/automix/`: contains **AutoMix** code licensed under **GNU Affero General Public License v3.0 (AGPL-3.0)** — see [app/src/playback/automix/LICENSE](app/src/playback/automix/LICENSE) and [app/src/playback/automix/NOTICE.md](app/src/playback/automix/NOTICE.md).
- See also [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md), and [CHANGELOG.md](CHANGELOG.md).
