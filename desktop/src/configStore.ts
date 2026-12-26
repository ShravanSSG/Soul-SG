import { app } from 'electron';
import { join } from 'node:path';
import { appRoot } from './appPaths';
import { readJsonWithFallback, writeConfigJson, type FallbackState } from './configIO';

let cache: Record<string, unknown> = {};
let loaded = false;
let dirty = false;
let flushing = false;
let writing: ReturnType<typeof setTimeout> | undefined;
const fallbackState: FallbackState = { fallbackForPrimary: null, warned: false };

function configFile(): string {
  return join(appRoot(), 'config', 'settings.json');
}

function fallbackConfigFile(): string | null {
  try {
    return join(app.getPath('userData'), 'config', 'settings.json');
  } catch {
    return null;
  }
}

function load(): void {
  if (loaded) return;
  loaded = true;
  const saved = readJsonWithFallback<Record<string, unknown>>(
    configFile(),
    fallbackConfigFile(),
    (raw) => (raw && typeof raw === 'object' && !Array.isArray(raw) ? (raw as Record<string, unknown>) : null),
  );
  cache = saved ?? {};
}

/** A snapshot of everything saved so far. */
export function configGet(): Record<string, unknown> {
  load();
  return structuredClone(cache);
}

/** Merges [patch] into the saved config and schedules a debounced write. */
export function configSet(patch: Record<string, unknown>): void {
  load();
  for (const [key, value] of Object.entries(patch)) {
    cache[key] = structuredClone(value);
  }
  dirty = true;
  scheduleFlush();
}

/** Writes immediately, for quitting. Never throws uncaught errors into the main process. */
export function configFlush(): boolean {
  if (writing) {
    clearTimeout(writing);
    writing = undefined;
  }
  if (!dirty) return true;
  if (flushing) {
    scheduleFlush();
    return false;
  }
  flushing = true;
  try {
    const content = JSON.stringify(cache, null, 2);
    const result = writeConfigJson('settings.json', configFile(), fallbackConfigFile(), content, fallbackState);
    if (result.ok) {
      dirty = false;
      return true;
    }
    return false;
  } catch (error) {
    console.error('Soul-SG: unexpected error flushing settings.json:', error);
    return false;
  } finally {
    flushing = false;
  }
}

function scheduleFlush(): void {
  if (writing) clearTimeout(writing);
  writing = setTimeout(() => {
    writing = undefined;
    configFlush();
  }, 250);
}