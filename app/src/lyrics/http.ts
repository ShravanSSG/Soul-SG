import { BridgeCallError } from '@soulsg/shared/bridge';
import { getBridge } from '@/extension/bridge';

/**
 * The providers' one way out (LyricsHttp.kt): a GET that answers with the body
 * or null, never an exception. They're raced against each other, so the
 * deadline is short: a lyric that arrives after the second chorus is no use.
 *
 * - `direct`: from the page, for the hosts that allow cross-site requests;
 *   if the browser blocks it anyway (BetterLyrics allows some origins and
 *   not others), it's retried through the extension.
 * - `extension`: always through the extension's `lyrics.fetch`, for hosts
 *   that send no CORS headers or need headers a page can't set.
 */

/** Hosts the page can't reach itself: KuGou, Genius and Apple's catalogue. */
export const LYRIC_EXTENSION_ORIGINS = [
  'https://mobileservice.kugou.com',
  'https://lyrics.kugou.com',
  'https://genius.com',
  'https://music.apple.com',
  'https://amp-api.music.apple.com',
  'https://lyrics-api.boidu.dev',
  'https://unison.boidu.dev',
];

const DIRECT_TIMEOUT_MS = 6000;
const EXTENSION_TIMEOUT_MS = 15_000;

/** Lyric hosts the extension was refused for: the panel offers to allow them. */
export const ungrantedOrigins = new Set<string>();
const listeners = new Set<() => void>();
export function onUngrantedChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

const grantListeners = new Set<() => void>();
/** Called once a refused host has been allowed, so the lookups it failed can run again. */
export function onGranted(listener: () => void): () => void {
  grantListeners.add(listener);
  return () => grantListeners.delete(listener);
}

/**
 * Asks the extension which refused hosts it may reach now. The grant happens
 * on the extension's own page in another tab, so this runs when BitChord's
 * tab comes back.
 */
export async function recheckGrants(): Promise<void> {
  const bridge = getBridge();
  if (!bridge || !ungrantedOrigins.size) return;
  const { granted } = await bridge.call('lyrics.permissions', { origins: [...ungrantedOrigins] }).catch(() => ({ granted: [] }));
  if (!granted.length) return;
  granted.forEach((o) => ungrantedOrigins.delete(o));
  listeners.forEach((l) => l());
  grantListeners.forEach((l) => l());
}

if (typeof window !== 'undefined') {
  window.addEventListener('focus', () => void recheckGrants());
  document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && void recheckGrants());
}

export interface GetOptions {
  route?: 'direct' | 'extension';
  headers?: Record<string, string>;
  /** Longer deadline for slower upstream lookups. */
  patient?: boolean;
  /** Optional abort signal for immediate cancellation on track switches. */
  signal?: AbortSignal;
}

interface NativeLyricsResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
  bodyEncoding: 'text' | 'base64';
  url: string;
}

interface NativeLyricsBridge {
  fetch?: (
    request: { url: string; method?: string; headers?: Record<string, string> },
    requestId: string,
    timeoutMs?: number,
  ) => Promise<NativeLyricsResponse>;
  cancel?: (requestId: string) => Promise<boolean>;
}

let nextNativeLyricsId = 0;
const makeRequestId = () => `lyrics-${Date.now().toString(36)}-${(nextNativeLyricsId++).toString(36)}`;

function decodeBody(response: { body: string; bodyEncoding: 'text' | 'base64' }): string {
  return response.bodyEncoding === 'base64'
    ? new TextDecoder().decode(Uint8Array.from(atob(response.body), (c) => c.charCodeAt(0)))
    : response.body;
}

function combinedSignal(timeoutMs: number, signal?: AbortSignal): { signal: AbortSignal; cleanup: () => void } {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(new DOMException('Timeout', 'TimeoutError')), timeoutMs);
  const onAbort = () => controller.abort(signal?.reason);
  if (signal?.aborted) {
    clearTimeout(timer);
    controller.abort(signal.reason);
    return { signal: controller.signal, cleanup: () => {} };
  }
  signal?.addEventListener('abort', onAbort, { once: true });
  return {
    signal: controller.signal,
    cleanup: () => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', onAbort);
    },
  };
}

async function viaExtension(url: string, headers: Record<string, string> | undefined, signal?: AbortSignal): Promise<string | null> {
  if (signal?.aborted) return null;

  // Prefer the direct Tauri 2 native lyrics bridge when present so AbortSignal
  // cancels the exact in-flight Rust HTTP request by correlated requestId.
  const nativeLyrics = (typeof window !== 'undefined'
    ? (window as { bitchordDesktop?: { lyrics?: NativeLyricsBridge } }).bitchordDesktop?.lyrics
    : undefined);
  if (nativeLyrics?.fetch) {
    const requestId = makeRequestId();
    const onAbort = () => {
      void nativeLyrics.cancel?.(requestId).catch(() => false);
    };
    signal?.addEventListener('abort', onAbort, { once: true });
    try {
      const response = await nativeLyrics.fetch(
        { url, ...(headers && { headers }) },
        requestId,
        EXTENSION_TIMEOUT_MS,
      );
      if (signal?.aborted) return null;
      if (response.status < 200 || response.status >= 300) return null;
      return decodeBody(response);
    } catch {
      return null;
    } finally {
      signal?.removeEventListener('abort', onAbort);
    }
  }

  const bridge = getBridge();
  if (!bridge) return null;
  try {
    const response = await bridge.call(
      'lyrics.fetch',
      { url, ...(headers && { headers }) },
      { timeoutMs: EXTENSION_TIMEOUT_MS, ...(signal && { signal }) },
    );
    if (signal?.aborted) return null;
    if (response.status < 200 || response.status >= 300) return null;
    return decodeBody(response);
  } catch (error) {
    if (signal?.aborted) return null;
    if (error instanceof BridgeCallError && error.code === 'permission') {
      const origin = new URL(url).origin;
      if (!ungrantedOrigins.has(origin)) {
        ungrantedOrigins.add(origin);
        listeners.forEach((l) => l());
      }
    }
    return null;
  }
}

export async function lyricsGet(url: string, { route = 'direct', headers, patient, signal }: GetOptions = {}): Promise<string | null> {
  if (signal?.aborted) return null;
  if (route === 'extension') return viaExtension(url, headers, signal);
  const timeoutMs = patient ? EXTENSION_TIMEOUT_MS : DIRECT_TIMEOUT_MS;
  const combined = combinedSignal(timeoutMs, signal);
  try {
    const response = await fetch(url, {
      headers: { Accept: 'application/json, text/plain, */*', ...headers },
      signal: combined.signal,
      referrerPolicy: 'no-referrer',
    });
    if (signal?.aborted) return null;
    return response.ok ? await response.text() : null;
  } catch (error) {
    if (signal?.aborted) return null;
    // A CORS refusal looks like a network error from here; the extension/Rust bridge isn't bound by it.
    if (error instanceof TypeError) return viaExtension(url, headers, signal);
    return null;
  } finally {
    combined.cleanup();
  }
}

/** A URL with query parameters, skipping empty ones. */
export function urlWith(base: string, params: Record<string, string | number | null | undefined>): string {
  const url = new URL(base);
  for (const [key, value] of Object.entries(params)) {
    if (value !== null && value !== undefined && value !== '') url.searchParams.set(key, String(value));
  }
  return url.toString();
}
