// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const SETTINGS_KEY = 'bitchord:player';

describe('Startup Volume preference & persistence', () => {
  beforeEach(() => {
    localStorage.clear();
    vi.resetModules();
  });

  afterEach(() => {
    localStorage.clear();
    vi.restoreAllMocks();
  });

  it('defaults to 50% on a fresh installation with no saved preference', async () => {
    const { usePlayer, DEFAULT_STARTUP_VOLUME } = await import('./player');
    expect(DEFAULT_STARTUP_VOLUME).toBe(50);
    expect(usePlayer.getState().startupVolume).toBe(50);
    expect(usePlayer.getState().volume).toBeCloseTo(0.5, 5);
    expect(usePlayer.getState().muted).toBe(false);
  });

  it('clamps invalid, negative, and >100 values safely', async () => {
    const { clampStartupVolume } = await import('./player');
    expect(clampStartupVolume(-20)).toBe(0);
    expect(clampStartupVolume(0)).toBe(0);
    expect(clampStartupVolume(37.6)).toBe(38);
    expect(clampStartupVolume(100)).toBe(100);
    expect(clampStartupVolume(150)).toBe(100);
    expect(clampStartupVolume(Number.NaN)).toBe(50);
    expect(clampStartupVolume('bad')).toBe(50);
  });

  it('restores saved Startup Volume after restart and ignores previous session temporary volume', async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ startupVolume: 35, volume: 0.9, muted: false }));
    const { usePlayer } = await import('./player');
    expect(usePlayer.getState().startupVolume).toBe(35);
    expect(usePlayer.getState().volume).toBeCloseTo(0.35, 5);
    expect(usePlayer.getState().muted).toBe(false);
  });

  it('allows manual session volume changes without overwriting Startup Volume', async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ startupVolume: 35 }));
    const { usePlayer } = await import('./player');
    expect(usePlayer.getState().volume).toBeCloseTo(0.35, 5);

    usePlayer.getState().setVolume(0.75);
    expect(usePlayer.getState().volume).toBeCloseTo(0.75, 5);
    expect(usePlayer.getState().startupVolume).toBe(35);

    const saved = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? '{}') as { startupVolume?: number };
    expect(saved.startupVolume).toBe(35);

    // Simulate restart by re-importing player module
    vi.resetModules();
    const restarted = await import('./player');
    expect(restarted.usePlayer.getState().startupVolume).toBe(35);
    expect(restarted.usePlayer.getState().volume).toBeCloseTo(0.35, 5);
  });

  it('persists Startup Volume immediately and handles 0% mute and 100% max correctly', async () => {
    const { usePlayer } = await import('./player');

    usePlayer.getState().setStartupVolume(0);
    expect(usePlayer.getState().startupVolume).toBe(0);
    expect(usePlayer.getState().volume).toBe(0);
    expect(usePlayer.getState().muted).toBe(true);
    expect(JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? '{}').startupVolume).toBe(0);

    usePlayer.getState().setStartupVolume(100);
    expect(usePlayer.getState().startupVolume).toBe(100);
    expect(usePlayer.getState().volume).toBe(1);
    expect(usePlayer.getState().muted).toBe(false);
    expect(JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? '{}').startupVolume).toBe(100);
  });
});
