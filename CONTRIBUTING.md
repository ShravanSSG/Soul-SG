# Contributing to Soul-SG for PC

Thank you for your interest in improving Soul-SG for PC!

## Guidelines

1. Keep changes focused and minimal; avoid unrelated refactoring.
2. Preserve existing GPL-3.0 / AGPL-3.0 license headers, `NOTICE.md`, and upstream attribution (AutoMix).
3. Never commit secrets, `.env.local` files, private keys, or generated build outputs (`node_modules/`, `app-dist/`, `target/`, installers).
4. Use the `@soulsg/*` internal workspace scope for first-party packages.

## Verification Checklist

Before submitting changes, run:

```powershell
pnpm install --frozen-lockfile
pnpm -r typecheck
pnpm --filter @soulsg/shared test
pnpm --filter @soulsg/desktop test
pnpm --filter @soulsg/app test
```
