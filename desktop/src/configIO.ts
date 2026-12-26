import { mkdirSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';

export interface FallbackState {
  /** Primary file path for which fallback was activated in this session. */
  fallbackForPrimary: string | null;
  /** Whether the last fallback activation warning has already been logged. */
  warned: boolean;
}

export interface ConfigWriteResult {
  ok: boolean;
  path: string | null;
  usedFallback: boolean;
  error?: unknown;
}

/** Reads the newest readable JSON file between [primary] and [fallback]. */
export function readJsonWithFallback<T>(
  primary: string,
  fallback: string | null,
  parse: (raw: unknown) => T | null,
): T | null {
  const candidates: { path: string; mtimeMs: number }[] = [];
  for (const path of fallback && fallback !== primary ? [primary, fallback] : [primary]) {
    try {
      const mtimeMs = statSync(path).mtimeMs;
      candidates.push({ path, mtimeMs });
    } catch {
      // File does not exist or is unreadable.
    }
  }
  candidates.sort((a, b) => b.mtimeMs - a.mtimeMs);
  for (const candidate of candidates) {
    try {
      const parsed = parse(JSON.parse(readFileSync(candidate.path, 'utf8')));
      if (parsed !== null) return parsed;
    } catch {
      // Fall through to older candidate if available.
    }
  }
  return null;
}

/** Ensures parent directory exists and atomically writes [content] via temp + rename. */
export function writeJsonAtomic(file: string, content: string): void {
  mkdirSync(dirname(file), { recursive: true });
  const temp = `${file}.tmp`;
  try {
    writeFileSync(temp, content, 'utf8');
    renameSync(temp, file);
  } catch (error) {
    try {
      unlinkSync(temp);
    } catch {
      // Best-effort cleanup of incomplete temp file.
    }
    throw error;
  }
}

function errorCode(error: unknown): string | undefined {
  return error && typeof error === 'object' && 'code' in error && typeof error.code === 'string'
    ? error.code
    : undefined;
}

/**
 * Writes [content] atomically to [primary], falling back to [fallback] when
 * [primary] cannot be created or written (for example, when Windows Defender
 * Controlled Folder Access blocks writes under %USERPROFILE%\Music).
 */
export function writeConfigJson(
  label: string,
  primary: string,
  fallback: string | null,
  content: string,
  state: FallbackState,
): ConfigWriteResult {
  const canFallback = Boolean(fallback && fallback !== primary);

  // If the primary path changed since last fallback (e.g. dev/test root change), retry primary.
  if (state.fallbackForPrimary !== primary) {
    state.fallbackForPrimary = null;
    state.warned = false;
  }

  if (canFallback && state.fallbackForPrimary === primary) {
    try {
      writeJsonAtomic(fallback!, content);
      return { ok: true, path: fallback, usedFallback: true };
    } catch (error) {
      // Fallback stopped working; reset so we also retry primary on next attempt.
      state.fallbackForPrimary = null;
      state.warned = false;
      console.error(`Soul-SG: failed to write fallback ${label} (${fallback}):`, error);
      return { ok: false, path: null, usedFallback: true, error };
    }
  }

  try {
    writeJsonAtomic(primary, content);
    return { ok: true, path: primary, usedFallback: false };
  } catch (primaryError) {
    const code = errorCode(primaryError);
    if (!canFallback) {
      console.error(`Soul-SG: failed to write ${label} (${primary}):`, primaryError);
      return { ok: false, path: null, usedFallback: false, error: primaryError };
    }

    try {
      writeJsonAtomic(fallback!, content);
      state.fallbackForPrimary = primary;
      if (!state.warned) {
        state.warned = true;
        const cfaHint =
          process.platform === 'win32' && (code === 'ENOENT' || code === 'EACCES' || code === 'EPERM')
            ? ' Windows Defender Controlled Folder Access may be blocking writes to the Music folder.'
            : '';
        console.warn(
          `Soul-SG: could not write ${label} to ${primary} (${code ?? 'error'}); saved to fallback ${fallback}.${cfaHint}`,
        );
      }
      return { ok: true, path: fallback, usedFallback: true };
    } catch (fallbackError) {
      console.error(
        `Soul-SG: failed to write ${label} to both ${primary} and fallback ${fallback}:`,
        primaryError,
        fallbackError,
      );
      return { ok: false, path: null, usedFallback: false, error: fallbackError };
    }
  }
}
