import { useEffect } from 'react';
import { create } from 'zustand';
import type { Track } from '@/data/music/types';
import {
  desktop,
  type HistoryCursorDto,
  type HistoryEntryDto,
  type HistoryFilterCountsDto,
  type HistoryRecordPayloadDto,
  type HistorySettingsDto,
  type HistoryStatsDto,
} from '@/desktop';
import { getActiveExclusivePlayheadSec } from '@/playback/exclusiveTransport';
import { getAudio, isApplyingPrefetch, isRestoredPlayback, onTrackEnded, usePlayer } from '@/state/player';
import { toast } from '@/state/toast';

export const PLAY_THRESHOLD_MS = 30_000;
export const RESUME_MIN_MS = 10_000;
export const RESUME_END_BUFFER_MS = 10_000;
export const POSITION_SAVE_INTERVAL_MS = 5_000;
export const UNDO_TOAST_MS = 6_000;
export const HISTORY_PAGE_SIZE = 30;

export type HistoryFilter = 'all' | 'songs' | 'albums' | 'artists' | 'playlists';

export interface HistoryGroup {
  key: string;
  label: string;
  items: HistoryEntryDto[];
}

export interface HighlightPart {
  text: string;
  match: boolean;
}

/** Splits `text` into plain / matched segments for safe React highlighting (case-insensitive). */
export function getHighlightParts(text: string, query: string): HighlightPart[] {
  const needle = query.trim();
  if (!needle || !text) return [{ text, match: false }];
  const lowerText = text.toLowerCase();
  const lowerNeedle = needle.toLowerCase();
  const parts: HighlightPart[] = [];
  let cursor = 0;
  while (cursor < text.length) {
    const idx = lowerText.indexOf(lowerNeedle, cursor);
    if (idx === -1) {
      parts.push({ text: text.slice(cursor), match: false });
      break;
    }
    if (idx > cursor) {
      parts.push({ text: text.slice(cursor, idx), match: false });
    }
    parts.push({ text: text.slice(idx, idx + needle.length), match: true });
    cursor = idx + needle.length;
  }
  return parts.length > 0 ? parts : [{ text, match: false }];
}

/** Selects the best unfinished, resumable, available track candidate for Home Continue Listening. */
export function selectContinueListeningCandidate(entries: readonly HistoryEntryDto[]): HistoryEntryDto | null {
  for (const entry of entries) {
    if (entry.unavailable) continue;
    if (shouldResumeFrom(entry.positionMs, entry.durationMs, entry.completed)) {
      return entry;
    }
  }
  return null;
}

/** Computes a contiguous range of IDs between `anchorId` and `targetId` in current visual order. */
export function computeRangeSelection(
  orderedIds: readonly number[],
  anchorId: number,
  targetId: number,
): number[] {
  const a = orderedIds.indexOf(anchorId);
  const b = orderedIds.indexOf(targetId);
  if (a === -1 || b === -1) return [targetId];
  const [start, end] = a <= b ? [a, b] : [b, a];
  return orderedIds.slice(start, end + 1);
}

/**
 * Groups history entries by Album, Artist, or source Playlist without inventing
 * missing metadata, ordered by most recent play inside each group.
 */
export function groupHistoryByEntity(
  entries: readonly HistoryEntryDto[],
  mode: 'albums' | 'artists' | 'playlists',
  playlistNamesById?: ReadonlyMap<string, string>,
): HistoryGroup[] {
  const map = new Map<string, { group: HistoryGroup; latestAt: number }>();

  for (const entry of entries) {
    let key: string | null = null;
    let label: string | null = null;

    if (mode === 'albums') {
      const album = entry.albumName?.trim();
      if (!album) continue;
      key = `album:${entry.albumId?.trim() || album.toLowerCase()}`;
      label = album;
    } else if (mode === 'artists') {
      const artist = entry.artist?.trim();
      if (!artist) continue;
      key = `artist:${artist.toLowerCase()}`;
      label = artist;
    } else {
      if (entry.source !== 'playlist') continue;
      const pid = entry.sourceId?.trim();
      if (!pid) continue;
      const resolved = playlistNamesById?.get(pid)?.trim();
      key = `playlist:${pid}`;
      label = resolved || pid;
    }

    let bucket = map.get(key);
    if (!bucket) {
      bucket = { group: { key, label, items: [] }, latestAt: entry.playedAt };
      map.set(key, bucket);
    }
    bucket.group.items.push(entry);
    if (entry.playedAt > bucket.latestAt) bucket.latestAt = entry.playedAt;
  }

  return Array.from(map.values())
    .sort((a, b) => b.latestAt - a.latestAt)
    .map((b) => b.group);
}

export function qualifiesAsPlay(listenedMs: number, durationMs: number): boolean {
  if (!Number.isFinite(listenedMs) || listenedMs <= 0) return false;
  if (listenedMs >= PLAY_THRESHOLD_MS) return true;
  if (Number.isFinite(durationMs) && durationMs > 0 && listenedMs * 2 >= durationMs) return true;
  return false;
}

export function shouldResumeFrom(positionMs: number, durationMs: number, completed: boolean): boolean {
  if (completed) return false;
  if (!Number.isFinite(positionMs) || positionMs <= RESUME_MIN_MS) return false;
  if (Number.isFinite(durationMs) && durationMs > 0 && positionMs >= durationMs - RESUME_END_BUFFER_MS) {
    return false;
  }
  return true;
}

/** Returns the exact primary playback menu label & mode for a history entry. */
export function getHistoryPrimaryAction(entry: Pick<HistoryEntryDto, 'positionMs' | 'durationMs' | 'completed'>): {
  label: 'Resume' | 'Play';
  resume: boolean;
  positionLabel: string | null;
} {
  const canResume = shouldResumeFrom(entry.positionMs, entry.durationMs, entry.completed);
  return canResume
    ? { label: 'Resume', resume: true, positionLabel: formatDurationMs(entry.positionMs) }
    : { label: 'Play', resume: false, positionLabel: null };
}

export function canonicalHistoryTrackId(videoId: string): string {
  const id = videoId.trim();
  if (id.startsWith('disk:') || id.startsWith('src:')) return id;
  return id;
}

export function mapQueueSourceToHistorySource(
  type: string | null | undefined,
): 'library' | 'playlist' | 'album' | 'artist' | 'search' | 'queue' {
  switch (type) {
    case 'playlist':
      return 'playlist';
    case 'album':
      return 'album';
    case 'artist':
      return 'artist';
    case 'search':
      return 'search';
    case 'queue':
      return 'queue';
    default:
      return 'library';
  }
}

export function formatPlayCount(count: number): string {
  const n = Math.max(1, Math.floor(count));
  return n === 1 ? 'played once' : `played ${n} times`;
}

/**
 * Formats cumulative listening milliseconds as unbounded `H:MM` (never wraps at 24h,
 * never rounds up partial minutes). E.g. 128h 42m -> "128:42", 42m -> "0:42".
 */
export function formatLifetimeHm(ms: number): string {
  const safeMs = Number.isFinite(ms) && ms > 0 ? Math.floor(ms) : 0;
  const totalMinutes = Math.floor(safeMs / 60_000);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return `${hours}:${String(minutes).padStart(2, '0')}`;
}

/** Accessible spoken form for Lifetime Listening Time, e.g. "128 hours 42 minutes". */
export function formatLifetimeAccessible(ms: number): string {
  const safeMs = Number.isFinite(ms) && ms > 0 ? Math.floor(ms) : 0;
  const totalMinutes = Math.floor(safeMs / 60_000);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  const hPart = hours === 1 ? '1 hour' : `${hours} hours`;
  const mPart = minutes === 1 ? '1 minute' : `${minutes} minutes`;
  if (hours === 0) return mPart;
  return `${hPart} ${mPart}`;
}

/** Local calendar date key (`YYYY-MM-DD`). */
export function localDayKey(dateMs = Date.now()): string {
  const d = new Date(dateMs);
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

export function formatDurationMs(ms: number): string {
  const totalSec = Math.max(0, Math.round(ms / 1000));
  if (totalSec <= 0) return '0:00';
  const hours = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  if (hours > 0) return `${hours}:${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
  return `${mins}:${String(secs).padStart(2, '0')}`;
}

export function formatRelativeTime(playedAtMs: number, nowMs = Date.now()): string {
  const diffSec = Math.max(0, Math.floor((nowMs - playedAtMs) / 1000));
  if (diffSec < 60) return 'just now';
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return mins === 1 ? '1 min ago' : `${mins} mins ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return hours === 1 ? '1 hour ago' : `${hours} hours ago`;
  const days = Math.floor(hours / 24);
  if (days === 1) return 'Yesterday';
  if (days < 7) return `${days} days ago`;
  const date = new Date(playedAtMs);
  return date.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
}

function startOfDayMs(ms: number): number {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

export function groupHistoryEntries(entries: readonly HistoryEntryDto[], nowMs = Date.now()): HistoryGroup[] {
  const todayStart = startOfDayMs(nowMs);
  const yesterdayStart = todayStart - 86_400_000;
  const weekStart = todayStart - 6 * 86_400_000;
  const nowDate = new Date(nowMs);
  const thisMonthStart = new Date(nowDate.getFullYear(), nowDate.getMonth(), 1).getTime();

  const map = new Map<string, HistoryGroup>();
  for (const entry of entries) {
    const t = entry.playedAt;
    let key: string;
    let label: string;
    if (t >= todayStart) {
      key = 'today';
      label = 'Today';
    } else if (t >= yesterdayStart) {
      key = 'yesterday';
      label = 'Yesterday';
    } else if (t >= weekStart) {
      key = 'this-week';
      label = 'This Week';
    } else if (t >= thisMonthStart) {
      key = 'this-month';
      label = 'This Month';
    } else {
      const d = new Date(t);
      key = `month-${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`;
      label = d.toLocaleDateString(undefined, { month: 'long', year: 'numeric' });
    }
    let group = map.get(key);
    if (!group) {
      group = { key, label, items: [] };
      map.set(key, group);
    }
    group.items.push(entry);
  }
  return Array.from(map.values());
}

export function historyEntryToTrack(entry: HistoryEntryDto): Track {
  const artists =
    entry.artists.length > 0
      ? entry.artists.map((a) => ({ id: a.id, name: a.name }))
      : entry.artist
        ? [{ id: null, name: entry.artist }]
        : [];
  return {
    videoId: entry.videoId,
    title: entry.title || 'Unknown Title',
    artists,
    album: entry.albumName ? { id: entry.albumId, name: entry.albumName } : null,
    durationSec: entry.durationMs > 0 ? Math.round(entry.durationMs / 1000) : null,
    explicit: false,
    thumbnail: entry.thumbnail,
    index: null,
    plays: null,
  };
}

let cancelPendingResumeSeek: (() => void) | null = null;

/**
 * Starts playing a history entry; if `resume` is true and the saved offset is
 * eligible (`> 10s`, incomplete, not near the end), cancels any prior pending
 * seek, waits until the target track's audio metadata is ready, and seeks
 * safely without disturbing `state/player.ts` or failing playback if seek fails.
 */
export function playHistoryEntry(entry: HistoryEntryDto, resume = true): void {
  if (cancelPendingResumeSeek) {
    cancelPendingResumeSeek();
    cancelPendingResumeSeek = null;
  }
  if (entry.unavailable) {
    toast('This local file was moved or deleted.');
    return;
  }
  const track = historyEntryToTrack(entry);
  const canResume = resume && shouldResumeFrom(entry.positionMs, entry.durationMs, entry.completed);
  const targetSec = canResume ? Math.max(0, entry.positionMs / 1000) : 0;

  usePlayer.getState().playTrack(track, { title: 'History', type: 'library' });

  if (!canResume || targetSec <= 0) return;

  let settled = false;
  let audioEl: HTMLAudioElement | null = null;
  let onMeta: (() => void) | null = null;

  const cleanup = () => {
    settled = true;
    window.clearTimeout(timeout);
    unsub();
    if (audioEl && onMeta) {
      audioEl.removeEventListener('loadedmetadata', onMeta);
      audioEl.removeEventListener('canplay', onMeta);
    }
    if (cancelPendingResumeSeek === cleanup) {
      cancelPendingResumeSeek = null;
    }
  };

  cancelPendingResumeSeek = cleanup;

  const performSeek = (durationHintSec: number) => {
    if (settled) return;
    const dur = durationHintSec > 0 ? durationHintSec : entry.durationMs / 1000;
    const clamped = dur > 0 ? Math.min(targetSec, Math.max(0, dur - 2)) : targetSec;
    if (clamped <= 0.5) {
      cleanup();
      return;
    }
    const el = getAudio();
    if (el && el.readyState < 1) {
      audioEl = el;
      onMeta = () => {
        if (settled) return;
        const liveDur = Number.isFinite(el.duration) && el.duration > 0 ? el.duration : dur;
        const finalSec = liveDur > 0 ? Math.min(targetSec, Math.max(0, liveDur - 2)) : clamped;
        cleanup();
        try {
          usePlayer.getState().seek(finalSec);
        } catch {
          // Keep playback running from current position if seek fails.
        }
      };
      el.addEventListener('loadedmetadata', onMeta, { once: true });
      el.addEventListener('canplay', onMeta, { once: true });
      return;
    }
    cleanup();
    try {
      usePlayer.getState().seek(clamped);
    } catch {
      // Keep playback running from current position if seek fails.
    }
  };

  const timeout = window.setTimeout(cleanup, 25_000);

  const unsub = usePlayer.subscribe((state) => {
    if (settled) return;
    const active = state.nowPlaying;
    if (!active) return;
    const matches =
      active.videoId === track.videoId || (active.aliasVideoIds?.includes(track.videoId) ?? false);
    if (!matches && state.status !== 'loading') {
      cleanup();
      return;
    }
    if (matches && (state.status === 'playing' || state.status === 'paused')) {
      performSeek(active.durationSec);
    }
  });
}

// ---- Zustand Store ----

interface LocalHistoryState {
  items: HistoryEntryDto[];
  nextCursor: HistoryCursorDto | null;
  hasMore: boolean;
  totalCount: number;
  filterCounts: HistoryFilterCountsDto;
  continueListening: HistoryEntryDto | null;
  lifetimeListenedMs: number;
  stats: HistoryStatsDto | null;
  statsRange: '7d' | '30d' | 'all';
  statsLoading: boolean;
  lastRemovedIds: number[];
  scrollTop: number;
  loaded: boolean;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  filter: HistoryFilter;
  searchQuery: string;
  settings: HistorySettingsDto;
}

const DEFAULT_SETTINGS: HistorySettingsDto = {
  privateMode: false,
  autoCleanupDays: 0,
  reduceAnimations: false,
};

const EMPTY_COUNTS: HistoryFilterCountsDto = {
  all: 0,
  songs: 0,
  albums: 0,
  artists: 0,
  playlists: 0,
};

export const useLocalHistory = create<LocalHistoryState>()(() => ({
  items: [],
  nextCursor: null,
  hasMore: false,
  totalCount: 0,
  filterCounts: EMPTY_COUNTS,
  continueListening: null,
  lifetimeListenedMs: 0,
  stats: null,
  statsRange: '7d',
  statsLoading: false,
  lastRemovedIds: [],
  scrollTop: 0,
  loaded: false,
  loading: false,
  loadingMore: false,
  error: null,
  filter: 'all',
  searchQuery: '',
  settings: DEFAULT_SETTINGS,
}));

export async function loadLifetimeTotal(): Promise<number> {
  const api = desktop?.history;
  if (!api?.getLifetimeTotal) return useLocalHistory.getState().lifetimeListenedMs;
  try {
    const total = await api.getLifetimeTotal();
    useLocalHistory.setState({ lifetimeListenedMs: Math.max(0, total) });
    return total;
  } catch {
    return useLocalHistory.getState().lifetimeListenedMs;
  }
}

export async function loadHistoryStats(range?: '7d' | '30d' | 'all'): Promise<HistoryStatsDto | null> {
  const api = desktop?.history;
  if (!api?.stats) return null;
  const targetRange = range ?? useLocalHistory.getState().statsRange;
  useLocalHistory.setState({ statsLoading: true, statsRange: targetRange });
  try {
    const stats = await api.stats(targetRange, localDayKey());
    useLocalHistory.setState({
      stats,
      statsLoading: false,
      lifetimeListenedMs: Math.max(0, stats.lifetimeListenedMs),
    });
    return stats;
  } catch {
    useLocalHistory.setState({ statsLoading: false });
    return useLocalHistory.getState().stats;
  }
}

export function setHistoryScrollTop(scrollTop: number): void {
  useLocalHistory.setState({ scrollTop: Math.max(0, Math.round(scrollTop)) });
}

export async function loadContinueListening(): Promise<HistoryEntryDto | null> {
  const api = desktop?.history;
  if (!api?.getContinueListening) return null;
  try {
    const candidate = await api.getContinueListening();
    useLocalHistory.setState({ continueListening: candidate });
    return candidate;
  } catch {
    return useLocalHistory.getState().continueListening;
  }
}

export async function loadFilterCounts(searchQuery?: string): Promise<HistoryFilterCountsDto> {
  const api = desktop?.history;
  if (!api?.getFilterCounts) return EMPTY_COUNTS;
  try {
    const q = searchQuery ?? useLocalHistory.getState().searchQuery;
    const counts = await api.getFilterCounts(q.trim() || null);
    useLocalHistory.setState({ filterCounts: counts });
    return counts;
  } catch {
    return useLocalHistory.getState().filterCounts;
  }
}

function errorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    const m = String((err as { message: unknown }).message || '').trim();
    if (m) return m;
  }
  return err instanceof Error ? err.message : 'Something went wrong.';
}

let listRequestSeq = 0;

function syncReduceAnimationsAttr(enabled: boolean): void {
  if (typeof document === 'undefined') return;
  if (enabled) {
    document.documentElement.dataset.reduceAnimations = 'true';
  } else {
    delete document.documentElement.dataset.reduceAnimations;
  }
}

export async function loadHistorySettings(): Promise<HistorySettingsDto> {
  const api = desktop?.history;
  if (!api) return DEFAULT_SETTINGS;
  try {
    const settings = await api.getSettings();
    syncReduceAnimationsAttr(Boolean(settings.reduceAnimations));
    useLocalHistory.setState({ settings });
    return settings;
  } catch {
    return useLocalHistory.getState().settings;
  }
}

export async function loadHistory(opts?: { filter?: HistoryFilter; searchQuery?: string }): Promise<void> {
  const api = desktop?.history;
  if (!api) {
    useLocalHistory.setState({ loaded: true, loading: false, items: [], hasMore: false, nextCursor: null });
    return;
  }
  const current = useLocalHistory.getState();
  const filter = opts?.filter ?? current.filter;
  const searchQuery = opts?.searchQuery ?? current.searchQuery;
  const seq = ++listRequestSeq;
  useLocalHistory.setState({ loading: true, error: null, filter, searchQuery });
  try {
    const page = await api.list(null, HISTORY_PAGE_SIZE, filter === 'all' ? null : filter, searchQuery.trim() || null);
    if (seq !== listRequestSeq) return;
    useLocalHistory.setState({
      items: page.items,
      nextCursor: page.nextCursor,
      hasMore: page.hasMore,
      totalCount: page.totalCount,
      loaded: true,
      loading: false,
    });
    void loadFilterCounts(searchQuery);
  } catch (err) {
    if (seq !== listRequestSeq) return;
    useLocalHistory.setState({ loading: false, loaded: true, error: errorMessage(err) });
  }
}

export async function loadMoreHistory(): Promise<void> {
  const api = desktop?.history;
  const state = useLocalHistory.getState();
  if (!api || !state.hasMore || !state.nextCursor || state.loadingMore || state.loading) return;
  const seq = listRequestSeq;
  useLocalHistory.setState({ loadingMore: true });
  try {
    const page = await api.list(
      state.nextCursor,
      HISTORY_PAGE_SIZE,
      state.filter === 'all' ? null : state.filter,
      state.searchQuery.trim() || null,
    );
    if (seq !== listRequestSeq) return;
    const seen = new Set(state.items.map((i) => i.id));
    const merged = [...state.items, ...page.items.filter((i) => !seen.has(i.id))];
    useLocalHistory.setState({
      items: merged,
      nextCursor: page.nextCursor,
      hasMore: page.hasMore,
      totalCount: page.totalCount,
      loadingMore: false,
    });
  } catch (err) {
    if (seq !== listRequestSeq) return;
    useLocalHistory.setState({ loadingMore: false });
    toast(errorMessage(err));
  }
}

export async function undoRemoveHistoryItems(ids: readonly number[]): Promise<void> {
  const api = desktop?.history;
  if (!api || ids.length === 0) return;
  try {
    const restored = await api.undoRemove([...ids]);
    useLocalHistory.setState((s) => ({
      lastRemovedIds: s.lastRemovedIds.filter((x) => !ids.includes(x)),
    }));
    if (restored === 0) {
      toast('Undo window expired');
    }
    await loadHistory();
    void loadContinueListening();
  } catch (err) {
    toast(errorMessage(err));
  }
}

export async function undoLastRemoval(): Promise<boolean> {
  const ids = useLocalHistory.getState().lastRemovedIds;
  if (ids.length === 0) return false;
  await undoRemoveHistoryItems(ids);
  return true;
}

export async function removeHistoryItems(ids: readonly number[]): Promise<number> {
  const api = desktop?.history;
  if (!api || ids.length === 0) return 0;
  try {
    const uniqueIds = Array.from(new Set(ids));
    const idSet = new Set(uniqueIds);
    const prev = useLocalHistory.getState();
    // Optimistically remove from view; backend soft-deletes with ~6.5s undo window.
    useLocalHistory.setState({
      items: prev.items.filter((i) => !idSet.has(i.id)),
      totalCount: Math.max(0, prev.totalCount - uniqueIds.length),
      lastRemovedIds: uniqueIds,
      continueListening: prev.continueListening && idSet.has(prev.continueListening.id) ? null : prev.continueListening,
    });
    const removed = await api.remove(uniqueIds);
    if (removed > 0) {
      const label = removed === 1 ? 'Removed from history' : `Removed ${removed} items from history`;
      toast(
        label,
        {
          label: 'Undo',
          run: () => {
            void undoRemoveHistoryItems(uniqueIds);
          },
        },
        UNDO_TOAST_MS,
      );
      void loadFilterCounts();
      void loadContinueListening();
    }
    return removed;
  } catch (err) {
    toast(errorMessage(err));
    await loadHistory();
    return 0;
  }
}

export async function clearAllHistory(resetLifetime = false): Promise<void> {
  const api = desktop?.history;
  if (!api) return;
  try {
    await api.clear(resetLifetime);
    useLocalHistory.setState((s) => ({
      items: [],
      nextCursor: null,
      hasMore: false,
      totalCount: 0,
      filterCounts: EMPTY_COUNTS,
      continueListening: null,
      lastRemovedIds: [],
      lifetimeListenedMs: resetLifetime ? 0 : s.lifetimeListenedMs,
      stats: null,
    }));
    toast(resetLifetime ? 'History and total listening time cleared' : 'Listening history cleared');
    void loadLifetimeTotal();
  } catch (err) {
    toast(errorMessage(err));
  }
}

export async function setHistoryPrivateMode(enabled: boolean): Promise<void> {
  const api = desktop?.history;
  if (!api) return;
  try {
    const settings = await api.setPrivateMode(enabled);
    useLocalHistory.setState({ settings });
    toast(enabled ? 'Private Mode is on — history paused' : 'Private Mode is off');
  } catch (err) {
    toast(errorMessage(err));
  }
}

export async function setHistoryAutoCleanup(days: number): Promise<void> {
  const api = desktop?.history;
  if (!api) return;
  try {
    const settings = await api.setAutoCleanup(days);
    useLocalHistory.setState({ settings });
  } catch (err) {
    toast(errorMessage(err));
  }
}

export async function setHistoryReduceAnimations(enabled: boolean): Promise<void> {
  const api = desktop?.history;
  if (!api) return;
  try {
    const settings = await api.setReduceAnimations(enabled);
    syncReduceAnimationsAttr(Boolean(settings.reduceAnimations));
    useLocalHistory.setState({ settings });
    toast(enabled ? 'Animations reduced' : 'Animations enabled');
  } catch (err) {
    toast(errorMessage(err));
  }
}

// ---- Live playback recorder hook (mounted once in AppShell on desktop) ----

interface TrackingSession {
  sessionId: string;
  trackId: string;
  payloadBase: Omit<HistoryRecordPayloadDto, 'positionMs' | 'durationMs' | 'listenedMs' | 'completed'>;
  /** Real-world elapsed listening time (monotonic `performance.now()`), immune to 2x playback speed. */
  listenedMs: number;
  unflushedDeltaMs: number;
  lastPerfMs: number | null;
  lastAudioSec: number | null;
  lastPosMs: number;
  durationMs: number;
  recorded: boolean;
  recordingInFlight: boolean;
  lastSaveMs: number;
  lastSessionFlushMs: number;
}

let sessionSeq = 0;
function newSessionId(): string {
  sessionSeq += 1;
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return `sess-${Date.now()}-${sessionSeq}`;
}

function readPlayheadSec(): number | undefined {
  return getActiveExclusivePlayheadSec() ?? getAudio()?.currentTime;
}

export function useLocalHistoryTracker(): void {
  useEffect(() => {
    const api = desktop?.history;
    if (!api) return;

    void loadHistorySettings();
    void loadLifetimeTotal();

    let session: TrackingSession | null = null;
    let lastLoadedRefreshMs = 0;

    const buildSession = (): TrackingSession | null => {
      const state = usePlayer.getState();
      const np = state.nowPlaying;
      if (!np?.videoId) return null;
      const entry = state.queue[state.index] ?? null;
      const track = entry?.track ?? null;
      const rawThumb = np.artworkUrl || track?.thumbnail || null;
      const thumbnail = rawThumb && !rawThumb.toLowerCase().includes('googlevideo.com') ? rawThumb : null;
      const artists =
        track && track.artists.length > 0
          ? track.artists.map((a) => ({ name: a.name, id: a.id ?? null }))
          : np.artist
            ? [{ name: np.artist, id: null }]
            : [];
      const durSec = np.durationSec > 0 ? np.durationSec : (track?.durationSec ?? 0);
      const sec = readPlayheadSec();
      return {
        sessionId: newSessionId(),
        trackId: canonicalHistoryTrackId(np.videoId),
        payloadBase: {
          trackId: canonicalHistoryTrackId(np.videoId),
          videoId: np.videoId,
          title: np.title || track?.title || 'Unknown Title',
          artist: np.artist || artists.map((a) => a.name).join(', ') || 'Unknown Artist',
          artists,
          albumName: track?.album?.name ?? null,
          albumId: track?.album?.id ?? null,
          thumbnail,
          itemKind: 'song',
          source: mapQueueSourceToHistorySource(entry?.source?.type),
          sourceId: entry?.source?.id ?? null,
          genre: null,
        },
        listenedMs: 0,
        unflushedDeltaMs: 0,
        lastPerfMs: null,
        lastAudioSec: typeof sec === 'number' && Number.isFinite(sec) ? sec : null,
        lastPosMs: Math.max(0, Math.round((sec ?? 0) * 1000)),
        durationMs: Math.max(0, Math.round(durSec * 1000)),
        recorded: false,
        recordingInFlight: false,
        lastSaveMs: 0,
        lastSessionFlushMs: 0,
      };
    };

    const accumulate = (s: TrackingSession, perfNowMs: number, playing: boolean) => {
      const sec = readPlayheadSec();
      const validSec = typeof sec === 'number' && Number.isFinite(sec) && sec >= 0;
      if (validSec) {
        s.lastPosMs = Math.round(sec * 1000);
      }
      const np = usePlayer.getState().nowPlaying;
      if (np && np.durationSec > 0) {
        s.durationMs = Math.round(np.durationSec * 1000);
      }
      if (playing && s.lastPerfMs !== null) {
        const dt = perfNowMs - s.lastPerfMs;
        // Guard against system sleep / tab suspension gaps & confirm audio actually progressed (ignores buffering stalls).
        const progressed =
          !validSec || s.lastAudioSec === null ? true : Math.abs(sec - s.lastAudioSec) > 0.05;
        if (dt > 0 && dt <= 10_000 && progressed) {
          s.listenedMs += dt;
          s.unflushedDeltaMs += dt;
        }
      }
      s.lastPerfMs = playing ? perfNowMs : null;
      s.lastAudioSec = validSec ? sec : null;
    };

    const flushLifetimeSession = (s: TrackingSession, ended: boolean, force = false) => {
      if (!api.updateListeningSession) return;
      if (useLocalHistory.getState().settings.privateMode) return;
      const rounded = Math.round(s.listenedMs);
      if (rounded <= 0 && !ended) return;
      const now = performance.now();
      if (!force && !ended && now - s.lastSessionFlushMs < POSITION_SAVE_INTERVAL_MS) return;
      s.lastSessionFlushMs = now;
      void api
        .updateListeningSession(s.sessionId, s.trackId, localDayKey(), rounded, ended)
        .then((res) => {
          if (res.recorded) {
            useLocalHistory.setState({ lifetimeListenedMs: Math.max(0, res.totalListenedMs) });
          }
        })
        .catch(() => {});
    };

    const tryRecord = (s: TrackingSession, completed: boolean) => {
      if (s.recorded || s.recordingInFlight) return;
      if (useLocalHistory.getState().settings.privateMode) return;
      if (!qualifiesAsPlay(s.listenedMs, s.durationMs)) return;
      s.recordingInFlight = true;
      const deltaAtSend = s.unflushedDeltaMs;
      s.unflushedDeltaMs = 0;
      const payload: HistoryRecordPayloadDto = {
        ...s.payloadBase,
        positionMs: completed && s.durationMs > 0 ? s.durationMs : s.lastPosMs,
        durationMs: s.durationMs,
        listenedMs: Math.round(s.listenedMs),
        completed,
      };
      void api
        .recordPlay(payload)
        .then((res) => {
          s.recordingInFlight = false;
          if (res.recorded) {
            s.recorded = true;
            s.lastSaveMs = Date.now();
          } else {
            s.unflushedDeltaMs += deltaAtSend;
          }
        })
        .catch(() => {
          s.recordingInFlight = false;
          s.unflushedDeltaMs += deltaAtSend;
        });
    };

    const savePos = (s: TrackingSession, completed: boolean, force = false) => {
      if (!s.recorded) return;
      if (useLocalHistory.getState().settings.privateMode) return;
      const now = Date.now();
      if (!force && now - s.lastSaveMs < POSITION_SAVE_INTERVAL_MS) return;
      s.lastSaveMs = now;
      const delta = Math.round(s.unflushedDeltaMs);
      s.unflushedDeltaMs = 0;
      const pos = completed && s.durationMs > 0 ? s.durationMs : s.lastPosMs;
      void api.savePosition(s.trackId, pos, s.durationMs, completed, delta).catch(() => {
        s.unflushedDeltaMs += delta;
      });
    };

    const flushAndClose = (completed: boolean) => {
      if (!session) return;
      const closing = session;
      session = null;
      accumulate(closing, performance.now(), false);
      flushLifetimeSession(closing, true, true);
      if (closing.recorded) {
        savePos(closing, completed, true);
      } else {
        tryRecord(closing, completed);
      }
      void api.flush().catch(() => {});
    };

    const tick = () => {
      if (isApplyingPrefetch()) return;
      // Stop immediately & never accumulate when Private Mode is active.
      if (useLocalHistory.getState().settings.privateMode) {
        if (session) {
          const closing = session;
          session = null;
          accumulate(closing, performance.now(), false);
        }
        return;
      }

      const state = usePlayer.getState();
      const np = state.nowPlaying;
      const status = state.status;
      const perfNow = performance.now();

      if (!np?.videoId) {
        if (session) flushAndClose(false);
        return;
      }

      const activeTrackId = canonicalHistoryTrackId(np.videoId);
      if (session && session.trackId !== activeTrackId) {
        flushAndClose(false);
      }

      if (isRestoredPlayback() && status !== 'playing') return;

      if (!session) {
        if (status !== 'playing') return;
        session = buildSession();
        if (!session) return;
      }

      const isPlaying = status === 'playing' && !isRestoredPlayback() && !(getAudio()?.ended ?? false);
      accumulate(session, perfNow, isPlaying);

      if (isPlaying) {
        flushLifetimeSession(session, false, false);
        if (!session.recorded) {
          tryRecord(session, false);
        } else {
          savePos(session, false, false);
        }
      } else if (status === 'paused') {
        flushLifetimeSession(session, false, true);
        if (session.recorded) {
          savePos(session, false, true);
        } else {
          tryRecord(session, false);
        }
      }
    };

    const offPlayer = usePlayer.subscribe((state, prev) => {
      if (state.nowPlaying?.videoId !== prev.nowPlaying?.videoId || state.status !== prev.status) {
        tick();
      }
    });

    // When Private Mode is toggled ON mid-playback, flush non-private time immediately and drop the session.
    // When toggled OFF, the next tick starts a fresh session (private portion is never counted retroactively).
    const offSettings = useLocalHistory.subscribe((state, prev) => {
      if (state.settings.privateMode && !prev.settings.privateMode && session) {
        const closing = session;
        session = null;
        accumulate(closing, performance.now(), false);
        // Send final non-private cumulative time before backend switches to privateMode=true.
        if (api.updateListeningSession && closing.listenedMs > 0) {
          void api
            .updateListeningSession(closing.sessionId, closing.trackId, localDayKey(), Math.round(closing.listenedMs), true)
            .catch(() => {});
        }
      }
    });

    const offEnded = onTrackEnded(() => {
      if (session) {
        accumulate(session, performance.now(), false);
        flushLifetimeSession(session, true, true);
        if (session.recorded) {
          savePos(session, true, true);
        } else {
          tryRecord(session, true);
        }
        session = null;
      }
    });

    const offUpdated = api.onUpdated(() => {
      const now = Date.now();
      if (now - lastLoadedRefreshMs < 500) return;
      lastLoadedRefreshMs = now;
      void loadContinueListening();
      void loadLifetimeTotal();
      if (useLocalHistory.getState().loaded) {
        void loadHistory();
      }
      if (useLocalHistory.getState().stats) {
        void loadHistoryStats();
      }
    });

    const interval = window.setInterval(tick, 1_000);
    const onHide = () => {
      if (document.visibilityState === 'hidden' && session) {
        accumulate(session, performance.now(), false);
        flushLifetimeSession(session, false, true);
        savePos(session, false, true);
        void api.flush().catch(() => {});
      }
    };
    const onUnload = () => {
      if (session) {
        accumulate(session, performance.now(), false);
        flushLifetimeSession(session, true, true);
        if (session.recorded) savePos(session, false, true);
        else tryRecord(session, false);
      }
      void api.flush().catch(() => {});
    };

    document.addEventListener('visibilitychange', onHide);
    window.addEventListener('pagehide', onUnload);
    window.addEventListener('beforeunload', onUnload);

    return () => {
      offPlayer();
      offSettings();
      offEnded();
      offUpdated();
      window.clearInterval(interval);
      document.removeEventListener('visibilitychange', onHide);
      window.removeEventListener('pagehide', onUnload);
      window.removeEventListener('beforeunload', onUnload);
      if (session) flushAndClose(false);
    };
  }, []);
}
