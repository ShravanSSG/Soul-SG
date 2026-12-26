import { create } from 'zustand';
import {
  desktop,
  type CacheStatusDto,
  type DriveInfoDto,
  type MigrationProgressDto,
  type PlaybackDiagEvent,
} from '@/desktop';
import type { ResolvedLocalDownload } from './downloadedStore';
import { fetchTrackAudio } from './automix/fetchAudio';
import { probeAudioExtension } from './audioExt';
import { trackLog } from './trackLog';

export function emitPlaybackDiag(event: PlaybackDiagEvent, trackId: string, detail?: string): void {
  trackLog.i(`${event}${detail ? ` (${detail})` : ''}`, trackId);
  desktop?.playbackCache?.diag?.(event, trackId, detail ?? null);
}

// Fixed cache-size limits — must stay identical to src-tauri/src/playback_cache.rs.
export const MB_BYTES = 1_000_000;
export const CACHE_MIN_LIMIT_MB = 500;
export const CACHE_MAX_LIMIT_MB = 5_000;
export const CACHE_STEP_MB = 100;
export const CACHE_DEFAULT_LIMIT_MB = 1_000;

export function clampCacheLimitMb(mb: number): number {
  if (!Number.isFinite(mb)) return CACHE_DEFAULT_LIMIT_MB;
  const clamped = Math.min(CACHE_MAX_LIMIT_MB, Math.max(CACHE_MIN_LIMIT_MB, Math.round(mb)));
  return Math.min(
    CACHE_MAX_LIMIT_MB,
    Math.max(CACHE_MIN_LIMIT_MB, Math.round(clamped / CACHE_STEP_MB) * CACHE_STEP_MB),
  );
}

export function formatStorageBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 MB';
  if (bytes >= 1_000_000_000) return `${(bytes / 1_000_000_000).toFixed(1)} GB`;
  if (bytes >= 1_000_000) return `${Math.round(bytes / 1_000_000)} MB`;
  if (bytes >= 1_000) return `${Math.round(bytes / 1_000)} KB`;
  return `${Math.round(bytes)} B`;
}

export function formatCacheLimitMb(mb: number): string {
  const safe = clampCacheLimitMb(mb);
  if (safe >= 1_000) {
    const gb = safe / 1_000;
    return Number.isInteger(gb) ? `${gb} GB` : `${gb.toFixed(1)} GB`;
  }
  return `${safe} MB`;
}

function extFromMime(mime: string): string {
  const lower = mime.toLowerCase();
  if (lower.includes('flac')) return 'flac';
  if (lower.includes('webm')) return 'webm';
  if (lower.includes('opus')) return 'opus';
  if (lower.includes('ogg')) return 'ogg';
  if (lower.includes('mpeg') || lower.includes('mp3')) return 'mp3';
  if (lower.includes('wav')) return 'wav';
  return 'm4a';
}

interface PlaybackCacheState {
  status: CacheStatusDto | null;
  drives: DriveInfoDto[];
  loaded: boolean;
  setupDialogOpen: boolean;
  migrationProgress: MigrationProgressDto | null;
  activeTrackId: string | null;
}

export const usePlaybackCache = create<PlaybackCacheState>()(() => ({
  status: null,
  drives: [],
  loaded: false,
  setupDialogOpen: false,
  migrationProgress: null,
  activeTrackId: null,
}));

let listenersBound = false;
function bindCacheListeners(): void {
  if (listenersBound || !desktop?.playbackCache) return;
  listenersBound = true;
  desktop.playbackCache.onUpdated((next) => {
    if (next) usePlaybackCache.setState({ status: next, loaded: true });
  });
  desktop.playbackCache.onMigrationProgress((progress) => {
    usePlaybackCache.setState({ migrationProgress: progress ?? null });
  });
}

export async function ensureCacheStatusLoaded(force = false): Promise<CacheStatusDto | null> {
  bindCacheListeners();
  const api = desktop?.playbackCache;
  if (!api) {
    usePlaybackCache.setState({ loaded: true });
    return null;
  }
  const current = usePlaybackCache.getState();
  if (current.loaded && current.status && !force) return current.status;
  try {
    const status = await api.status();
    usePlaybackCache.setState({ status, loaded: true });
    return status;
  } catch {
    usePlaybackCache.setState({ loaded: true });
    return usePlaybackCache.getState().status;
  }
}

export async function refreshCacheDrives(): Promise<DriveInfoDto[]> {
  const api = desktop?.playbackCache;
  if (!api) return [];
  try {
    const drives = await api.listDrives();
    const list = Array.isArray(drives) ? drives : [];
    usePlaybackCache.setState({ drives: list });
    return list;
  } catch {
    return [];
  }
}

export function openCacheSetupDialog(): void {
  usePlaybackCache.setState({ setupDialogOpen: true });
}

export function closeCacheSetupDialog(): void {
  usePlaybackCache.setState({ setupDialogOpen: false, migrationProgress: null });
}

export async function dismissCacheSetup(): Promise<void> {
  closeCacheSetupDialog();
  const api = desktop?.playbackCache;
  if (!api) return;
  try {
    const status = await api.dismissSetup();
    usePlaybackCache.setState({ status, loaded: true });
  } catch {
    // Non-fatal.
  }
}

export async function setCacheLimitMb(limitMb: number): Promise<CacheStatusDto | null> {
  const api = desktop?.playbackCache;
  if (!api) return null;
  const clamped = clampCacheLimitMb(limitMb);
  const status = await api.setLimitMb(clamped);
  usePlaybackCache.setState({ status, loaded: true });
  return status;
}

const activeTrackPins = new Map<string, number>();

export function pinCacheTrack(trackId: string): void {
  const api = desktop?.playbackCache;
  if (!trackId) return;
  const count = (activeTrackPins.get(trackId) ?? 0) + 1;
  activeTrackPins.set(trackId, count);
  if (count === 1 && api) api.markActive(trackId, true);
  usePlaybackCache.setState({ activeTrackId: trackId });
}

export function unpinCacheTrack(trackId: string): void {
  const api = desktop?.playbackCache;
  if (!trackId) return;
  const count = activeTrackPins.get(trackId) ?? 0;
  if (count <= 1) {
    activeTrackPins.delete(trackId);
    if (api) api.markActive(trackId, false);
    if (usePlaybackCache.getState().activeTrackId === trackId) {
      const next = activeTrackPins.keys().next().value ?? null;
      usePlaybackCache.setState({ activeTrackId: next });
    }
  } else {
    activeTrackPins.set(trackId, count - 1);
  }
}

export function setCacheActiveTrack(trackId: string | null): void {
  const api = desktop?.playbackCache;
  const prev = usePlaybackCache.getState().activeTrackId;
  if (prev === trackId) return;
  if (prev && api) api.markActive(prev, false);
  usePlaybackCache.setState({ activeTrackId: trackId });
  if (trackId && api) api.markActive(trackId, true);
}

/** Checks the Rust playback cache before hitting remote YouTube streams. */
export async function resolveCachedTrack(videoId: string): Promise<ResolvedLocalDownload | null> {
  const api = desktop?.playbackCache;
  if (!api || !videoId || videoId.startsWith('disk:') || videoId.startsWith('src:')) return null;
  try {
    const hit = await api.lookup(videoId);
    if (!hit) return null;
    return {
      videoId: hit.trackId,
      path: hit.path,
      url: hit.url,
      ext: hit.ext,
      meta: {
        track: {
          videoId: hit.trackId,
          title: hit.title,
          artists: hit.artist ? [{ id: null, name: hit.artist }] : [],
          album: null,
          durationSec: 0,
          explicit: false,
          thumbnail: null,
          index: null,
          plays: null,
        },
        ext: hit.ext,
        sizeBytes: hit.fileSize,
        downloadedAt: 0,
      },
    };
  } catch {
    return null;
  }
}

export interface BackgroundCacheSourceHint {
  url?: string;
  ext?: string;
  expectedBytes?: number;
  /** Delay before starting the background write so initial stream buffering finishes first. */
  delayMs?: number;
}

const activeCacheJobs = new Set<string>();
const pendingCacheTimers = new Map<string, ReturnType<typeof setTimeout>>();

export function cancelPendingBackgroundCache(videoId: string): void {
  const timer = pendingCacheTimers.get(videoId);
  if (timer) {
    clearTimeout(timer);
    pendingCacheTimers.delete(videoId);
  }
}

/**
 * Automatically caches a streamed song in the background without ever blocking
 * or slowing down initial playback. When `sourceHint.url` is available, streams
 * directly to disk in Rust (no duplicate `/player` call, no base64 IPC).
 */
export async function scheduleBackgroundCache(
  videoId: string,
  meta: { title: string; artist: string },
  sourceHint?: BackgroundCacheSourceHint,
): Promise<void> {
  const api = desktop?.playbackCache;
  if (!api || !videoId || videoId.startsWith('disk:') || videoId.startsWith('src:')) {
    if (videoId) {
      const reason = !api ? 'no_desktop_api' : 'non_cacheable_track_id';
      emitPlaybackDiag('cache_schedule_skipped', videoId, `reason=${reason}`);
    }
    return;
  }
  if (activeCacheJobs.has(videoId)) {
    emitPlaybackDiag('cache_schedule_skipped', videoId, 'reason=already_in_flight');
    return;
  }

  const delayMs = sourceHint?.delayMs ?? 0;
  if (delayMs > 0) {
    emitPlaybackDiag('cache_schedule_requested', videoId, `delay_ms=${delayMs} mode=${sourceHint?.url ? 'direct_url' : 'fallback_fetch'}`);
    cancelPendingBackgroundCache(videoId);
    const timer = setTimeout(() => {
      pendingCacheTimers.delete(videoId);
      void scheduleBackgroundCache(videoId, meta, { ...sourceHint, delayMs: 0 });
    }, delayMs);
    pendingCacheTimers.set(videoId, timer);
    return;
  }

  emitPlaybackDiag('cache_schedule_requested', videoId, `delay_ms=0 mode=${sourceHint?.url ? 'direct_url' : 'fallback_fetch'}`);
  const status = await ensureCacheStatusLoaded();
  if (!status) {
    emitPlaybackDiag('cache_schedule_skipped', videoId, 'reason=status_unavailable');
    return;
  }

  if (!status.configured) {
    emitPlaybackDiag('cache_schedule_skipped', videoId, 'reason=not_configured');
    if (!status.setupDismissed && !usePlaybackCache.getState().setupDialogOpen) {
      openCacheSetupDialog();
    }
    return;
  }
  if (!status.driveAvailable) {
    emitPlaybackDiag('cache_write_failed', videoId, `drive_unavailable path=${status.cacheDir ?? ''}`);
    return;
  }

  // Quick check: already cached?
  const existing = await api.lookup(videoId).catch(() => null);
  if (existing) {
    emitPlaybackDiag('cache_schedule_skipped', videoId, `reason=already_cached path=${existing.path}`);
    return;
  }

  activeCacheJobs.add(videoId);
  try {
    // Fast path: Rust streams directly from the already-resolved googlevideo URL.
    if (sourceHint?.url && api.downloadFromUrl) {
      const extHint = sourceHint.ext || 'm4a';
      emitPlaybackDiag('cache_write_started', videoId, `direct_url ext=${extHint}`);
      try {
        const saved = await api.downloadFromUrl(
          videoId,
          sourceHint.url,
          extHint,
          meta.title,
          meta.artist,
          sourceHint.expectedBytes ?? null,
        );
        if (saved) {
          emitPlaybackDiag('cache_write_completed', videoId, `${saved.fileSize}B .${saved.ext}`);
          return;
        }
      } catch (directErr) {
        emitPlaybackDiag('cache_write_failed', videoId, `direct_url_failed: ${String(directErr)}`);
        // Fall through to single fallback via fetchTrackAudio below.
      }
    }

    // Fallback path (SABR-only or expired direct URL): fetch once via fetchTrackAudio.
    emitPlaybackDiag('cache_write_started', videoId, 'fallback_fetch');
    const audio = await fetchTrackAudio(videoId, undefined, {
      maxBytes: status.limitBytes,
      allowLocal: false,
      preferM4a: true,
    });
    if (!audio?.bytes || audio.bytes.byteLength === 0) {
      emitPlaybackDiag('cache_write_failed', videoId, 'empty_audio');
      return;
    }
    if (audio.bytes.byteLength > status.limitBytes) {
      emitPlaybackDiag('cache_write_failed', videoId, 'exceeds_limit');
      return;
    }
    const view = new Uint8Array(audio.bytes);
    const ext = probeAudioExtension(view, extFromMime(audio.mime));
    const saved = await api.save(videoId, ext, meta.title, meta.artist, audio.bytes);
    if (saved) {
      emitPlaybackDiag('cache_write_completed', videoId, `${audio.bytes.byteLength}B .${ext}`);
    } else {
      emitPlaybackDiag('cache_write_failed', videoId, 'save_returned_null');
    }
  } catch (err) {
    emitPlaybackDiag('cache_write_failed', videoId, String(err));
  } finally {
    activeCacheJobs.delete(videoId);
  }
}
