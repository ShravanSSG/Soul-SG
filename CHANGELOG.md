# Changelog

## 1.11.0 (2026-12-24)

### Changed
- Migrated internal workspace package namespace from `@soulsg/*` to `@soulsg/*` (`soulsg-web` root, `@soulsg/app`, `@soulsg/desktop`, `@soulsg/extension`, `@soulsg/shared`).
- Updated visible extension branding (Chrome & Firefox MV3) and README disclaimer references to `Soul-SG`.
- Made `VITE_PARTY_SERVER_URL` optional during `vite build` (warns instead of failing; Listen Together continues supporting user-configured custom servers).
- Replaced the UTF-8 em-dash in `src-tauri/Cargo.toml` `description` with an ASCII hyphen to prevent NSIS PE `FileDescription` mojibake.

### Fixed
- Added missing `playedAt` property in `app/src/playback/localHistory.test.ts` fixture (`tsc` clean across all 4 packages).
- Mocked `'electron'` in `desktop/src/exclusiveAudio.test.ts` to prevent Vitest worker hang during desktop test runs.

### Verified Baseline
- `pnpm -r typecheck`: 4/4 packages passing.
- Unit tests: `@soulsg/shared` 4/4, `@soulsg/desktop` 44/44, `@soulsg/app` 414/414.
- Tauri 2 Windows NSIS build verified with embedded `app-dist` assets (`tray.html`, `models/vocals_umxhq_int8.onnx`, `models/beat_this_final0_q8.onnx`).
