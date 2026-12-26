import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

let musicDir = '';
let userDataDir = '';
let failWritePaths = new Set<string>();

vi.mock('electron', () => ({
  app: {
    getPath: (name: string) => (name === 'music' ? musicDir : userDataDir),
  },
}));

vi.mock('node:fs', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:fs')>();
  return {
    ...actual,
    writeFileSync: ((path: Parameters<typeof actual.writeFileSync>[0], ...rest: unknown[]) => {
      if (typeof path === 'string' && failWritePaths.has(path)) {
        const err = new Error(`ENOENT: no such file or directory, open '${path}'`) as NodeJS.ErrnoException;
        err.code = 'ENOENT';
        throw err;
      }
      return (actual.writeFileSync as (...args: unknown[]) => unknown)(path, ...rest);
    }) as typeof actual.writeFileSync,
  };
});

async function loadFreshConfigStore() {
  vi.resetModules();
  return import('./configStore');
}

beforeEach(() => {
  musicDir = mkdtempSync(join(tmpdir(), 'soulsg-cfg-music-'));
  userDataDir = mkdtempSync(join(tmpdir(), 'soulsg-cfg-userdata-'));
  failWritePaths = new Set<string>();
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  rmSync(musicDir, { recursive: true, force: true });
  rmSync(userDataDir, { recursive: true, force: true });
});

describe('configStore persistence & atomic writes', () => {
  it('creates missing config directory recursively on first launch and writes atomically', async () => {
    const { configFlush, configGet, configSet } = await loadFreshConfigStore();
    const target = join(musicDir, 'Soul-SG', 'config', 'settings.json');
    expect(existsSync(join(musicDir, 'Soul-SG', 'config'))).toBe(false);
    expect(configGet()).toEqual({});

    configSet({ theme: 'dark', desktop: { closeToTray: true } });
    expect(configFlush()).toBe(true);

    expect(existsSync(target)).toBe(true);
    expect(existsSync(`${target}.tmp`)).toBe(false);
    expect(JSON.parse(readFileSync(target, 'utf8'))).toEqual({
      theme: 'dark',
      desktop: { closeToTray: true },
    });
  });

  it('loads existing settings, merges patches, and persists across restart', async () => {
    const target = join(musicDir, 'Soul-SG', 'config', 'settings.json');
    mkdirSync(join(musicDir, 'Soul-SG', 'config'), { recursive: true });
    writeFileSync(target, JSON.stringify({ existingKey: 'keep', volume: 80 }, null, 2), 'utf8');

    const session1 = await loadFreshConfigStore();
    expect(session1.configGet()).toEqual({ existingKey: 'keep', volume: 80 });
    session1.configSet({ volume: 95, lyrics: { offsetMs: 120 } });
    expect(session1.configFlush()).toBe(true);

    // Simulate process restart by reloading module state from scratch.
    const session2 = await loadFreshConfigStore();
    expect(session2.configGet()).toEqual({
      existingKey: 'keep',
      volume: 95,
      lyrics: { offsetMs: 120 },
    });
  });

  it('handles repeated debounced and immediate flushes cleanly', async () => {
    vi.useFakeTimers();
    const { configFlush, configSet } = await loadFreshConfigStore();
    const target = join(musicDir, 'Soul-SG', 'config', 'settings.json');

    for (let i = 1; i <= 10; i++) {
      configSet({ counter: i });
    }
    vi.advanceTimersByTime(300);
    expect(JSON.parse(readFileSync(target, 'utf8')).counter).toBe(10);

    configSet({ counter: 11 });
    expect(configFlush()).toBe(true);
    expect(configFlush()).toBe(true);
    expect(existsSync(`${target}.tmp`)).toBe(false);
    expect(JSON.parse(readFileSync(target, 'utf8')).counter).toBe(11);
  });

  it('falls back to userData/config/settings.json on ENOENT (e.g. Defender Controlled Folder Access) and persists across restart', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const primary = join(musicDir, 'Soul-SG', 'config', 'settings.json');
    const fallback = join(userDataDir, 'config', 'settings.json');
    failWritePaths.add(`${primary}.tmp`);

    const session1 = await loadFreshConfigStore();
    session1.configSet({ desktop: { closeToTray: false, bitPerfectAudio: true } });
    expect(session1.configFlush()).toBe(true);

    expect(existsSync(primary)).toBe(false);
    expect(existsSync(fallback)).toBe(true);
    expect(existsSync(`${fallback}.tmp`)).toBe(false);
    expect(JSON.parse(readFileSync(fallback, 'utf8'))).toEqual({
      desktop: { closeToTray: false, bitPerfectAudio: true },
    });
    expect(warn).toHaveBeenCalledTimes(1);

    // Second write in same session uses fallback directly without warning spam.
    session1.configSet({ extra: 'persisted' });
    expect(session1.configFlush()).toBe(true);
    expect(warn).toHaveBeenCalledTimes(1);

    // Restart still reads the persisted fallback settings.
    const session2 = await loadFreshConfigStore();
    expect(session2.configGet()).toEqual({
      desktop: { closeToTray: false, bitPerfectAudio: true },
      extra: 'persisted',
    });
  });

  it('prefers newer fallback settings over older primary and resumes primary once writable again', async () => {
    const primary = join(musicDir, 'Soul-SG', 'config', 'settings.json');
    const fallback = join(userDataDir, 'config', 'settings.json');
    mkdirSync(join(musicDir, 'Soul-SG', 'config'), { recursive: true });
    mkdirSync(join(userDataDir, 'config'), { recursive: true });
    writeFileSync(primary, JSON.stringify({ step: 'old-primary' }), 'utf8');
    writeFileSync(fallback, JSON.stringify({ step: 'new-fallback' }), 'utf8');
    const oldTime = new Date('2026-01-01T00:00:00Z');
    const newTime = new Date('2026-06-01T00:00:00Z');
    utimesSync(primary, oldTime, oldTime);
    utimesSync(fallback, newTime, newTime);

    const restarted = await loadFreshConfigStore();
    expect(restarted.configGet()).toEqual({ step: 'new-fallback' });

    // Primary is now writable again; saving writes to primary with newer mtime.
    restarted.configSet({ step: 'recovered-primary' });
    expect(restarted.configFlush()).toBe(true);
    expect(JSON.parse(readFileSync(primary, 'utf8'))).toEqual({ step: 'recovered-primary' });
  });

  it('does not crash or discard unsaved settings when both primary and fallback writes fail', async () => {
    const errSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const primary = join(musicDir, 'Soul-SG', 'config', 'settings.json');
    const fallback = join(userDataDir, 'config', 'settings.json');
    failWritePaths.add(`${primary}.tmp`);
    failWritePaths.add(`${fallback}.tmp`);

    const { configFlush, configGet, configSet } = await loadFreshConfigStore();
    configSet({ unsaved: 'must-retry' });
    expect(() => configFlush()).not.toThrow();
    expect(configFlush()).toBe(false);
    expect(configGet()).toEqual({ unsaved: 'must-retry' });
    expect(errSpy).toHaveBeenCalled();

    // Once write succeeds later, the retained dirty data flushes cleanly.
    failWritePaths.clear();
    expect(configFlush()).toBe(true);
    expect(JSON.parse(readFileSync(primary, 'utf8'))).toEqual({ unsaved: 'must-retry' });
  });
});
