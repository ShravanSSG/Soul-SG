// @vitest-environment happy-dom
import { describe, expect, it } from 'vitest';
import type { HistoryEntryDto } from '@/desktop';
import {
  computeRangeSelection,
  formatDurationMs,
  formatLifetimeAccessible,
  formatLifetimeHm,
  formatPlayCount,
  formatRelativeTime,
  getHighlightParts,
  getHistoryPrimaryAction,
  groupHistoryByEntity,
  groupHistoryEntries,
  historyEntryToTrack,
  qualifiesAsPlay,
  selectContinueListeningCandidate,
  shouldResumeFrom,
} from './localHistory';

function entry(overrides: Partial<HistoryEntryDto> & { id: number; playedAt: number }): HistoryEntryDto {
  return {
    trackId: `t-${overrides.id}`,
    videoId: `vid-${overrides.id}`,
    title: `Song ${overrides.id}`,
    artist: 'Artist A',
    artists: [{ name: 'Artist A', id: 'art-1' }],
    albumName: 'Album X',
    albumId: 'alb-1',
    thumbnail: 'https://lh3.googleusercontent.com/cover',
    itemKind: 'song',
    positionMs: 0,
    durationMs: 200_000,
    completed: false,
    playCount: 1,
    source: 'library',
    sourceId: null,
    listenedMs: 45_000,
    unavailable: false,
    ...overrides,
  };
}

describe('localHistory helpers', () => {
  it('enforces 30s OR 50% duration threshold', () => {
    expect(qualifiesAsPlay(0, 200_000)).toBe(false);
    expect(qualifiesAsPlay(29_999, 200_000)).toBe(false);
    expect(qualifiesAsPlay(30_000, 200_000)).toBe(true);
    // Short 40s track: 50% = 20s
    expect(qualifiesAsPlay(19_999, 40_000)).toBe(false);
    expect(qualifiesAsPlay(20_000, 40_000)).toBe(true);
    // Unknown duration: requires 30s
    expect(qualifiesAsPlay(25_000, 0)).toBe(false);
    expect(qualifiesAsPlay(30_000, 0)).toBe(true);
  });

  it('determines resume eligibility correctly', () => {
    expect(shouldResumeFrom(0, 200_000, false)).toBe(false);
    expect(shouldResumeFrom(10_000, 200_000, false)).toBe(false);
    expect(shouldResumeFrom(10_001, 200_000, false)).toBe(true);
    expect(shouldResumeFrom(189_999, 200_000, false)).toBe(true);
    // Near end (<= 10s left)
    expect(shouldResumeFrom(190_000, 200_000, false)).toBe(false);
    // Already completed
    expect(shouldResumeFrom(45_000, 200_000, true)).toBe(false);
  });

  it('groups entries into Today, Yesterday, This Week, This Month, and Month Year', () => {
    const now = new Date(2026, 11, 21, 15, 0, 0).getTime(); // Dec 21, 2026
    const today = new Date(2026, 11, 21, 10, 0, 0).getTime();
    const yesterday = new Date(2026, 11, 20, 12, 0, 0).getTime();
    const thisWeek = new Date(2026, 11, 17, 12, 0, 0).getTime();
    const thisMonth = new Date(2026, 11, 3, 12, 0, 0).getTime();
    const earlier = new Date(2026, 9, 10, 12, 0, 0).getTime(); // Oct 2026

    const groups = groupHistoryEntries(
      [
        entry({ id: 1, playedAt: today }),
        entry({ id: 2, playedAt: yesterday }),
        entry({ id: 3, playedAt: thisWeek }),
        entry({ id: 4, playedAt: thisMonth }),
        entry({ id: 5, playedAt: earlier }),
      ],
      now,
    );

    expect(groups.map((g) => g.label)).toEqual([
      'Today',
      'Yesterday',
      'This Week',
      'This Month',
      'October 2026',
    ]);
  });

  it('formats play counts, durations, relative times, and converts entries to Track', () => {
    expect(formatPlayCount(1)).toBe('played once');
    expect(formatPlayCount(3)).toBe('played 3 times');
    expect(formatDurationMs(125_000)).toBe('2:05');
    expect(formatDurationMs(3_665_000)).toBe('1:01:05');

    const now = 1_700_000_000_000;
    expect(formatRelativeTime(now - 10_000, now)).toBe('just now');
    expect(formatRelativeTime(now - 3 * 60_000, now)).toBe('3 mins ago');
    expect(formatRelativeTime(now - 2 * 3_600_000, now)).toBe('2 hours ago');
    expect(formatRelativeTime(now - 86_400_000, now)).toBe('Yesterday');

    const track = historyEntryToTrack(entry({ id: 7, playedAt: now }));
    expect(track.videoId).toBe('vid-7');
    expect(track.title).toBe('Song 7');
    expect(track.artists).toEqual([{ id: 'art-1', name: 'Artist A' }]);
    expect(track.album).toEqual({ id: 'alb-1', name: 'Album X' });
    expect(track.durationSec).toBe(200);
  });

  it('splits search highlight segments safely (case-insensitive)', () => {
    expect(getHighlightParts('Midnight City', 'night')).toEqual([
      { text: 'Mid', match: false },
      { text: 'night', match: true },
      { text: ' City', match: false },
    ]);
    expect(getHighlightParts('Alpha Alpha', 'alpha')).toEqual([
      { text: 'Alpha', match: true },
      { text: ' ', match: false },
      { text: 'Alpha', match: true },
    ]);
    expect(getHighlightParts('Hello', '')).toEqual([{ text: 'Hello', match: false }]);
  });

  it('groups entries by album, artist, and playlist without inventing metadata', () => {
    const items = [
      entry({ id: 1, playedAt: 500, albumName: 'Late Night', albumId: 'a1', artist: 'Daft', source: 'playlist', sourceId: 'local:1' }),
      entry({ id: 2, playedAt: 400, albumName: 'Late Night', albumId: 'a1', artist: 'Other', source: 'library', sourceId: null }),
      entry({ id: 3, playedAt: 600, albumName: null, albumId: null, artist: 'Solo', source: 'playlist', sourceId: 'local:2' }),
    ];

    const byAlbum = groupHistoryByEntity(items, 'albums');
    expect(byAlbum).toHaveLength(1);
    expect(byAlbum[0]?.label).toBe('Late Night');
    expect(byAlbum[0]?.items.map((i) => i.id)).toEqual([1, 2]);

    const byArtist = groupHistoryByEntity(items, 'artists');
    expect(byArtist.map((g) => g.label)).toEqual(['Solo', 'Daft', 'Other']);

    const names = new Map([
      ['local:1', 'Roadtrip'],
      ['local:2', 'Focus'],
    ]);
    const byPlaylist = groupHistoryByEntity(items, 'playlists', names);
    expect(byPlaylist.map((g) => g.label)).toEqual(['Focus', 'Roadtrip']);
  });

  it('selects Continue Listening candidate skipping completed, near-end, and unavailable items', () => {
    const candidates = [
      entry({ id: 1, playedAt: 900, positionMs: 50_000, durationMs: 200_000, unavailable: true }),
      entry({ id: 2, playedAt: 800, positionMs: 195_000, durationMs: 200_000, completed: false }),
      entry({ id: 3, playedAt: 700, positionMs: 5_000, durationMs: 200_000, completed: false }),
      entry({ id: 4, playedAt: 600, positionMs: 80_000, durationMs: 200_000, completed: true }),
      entry({ id: 5, playedAt: 500, positionMs: 42_000, durationMs: 200_000, completed: false }),
    ];
    expect(selectContinueListeningCandidate(candidates)?.id).toBe(5);
    expect(selectContinueListeningCandidate(candidates.slice(0, 4))).toBeNull();
  });

  it('computes Shift+Click contiguous range selections in either direction', () => {
    const order = [10, 20, 30, 40, 50];
    expect(computeRangeSelection(order, 20, 40)).toEqual([20, 30, 40]);
    expect(computeRangeSelection(order, 40, 20)).toEqual([20, 30, 40]);
    expect(computeRangeSelection(order, 999, 30)).toEqual([30]);
  });

  it('chooses Resume vs Play label accurately for all resume edge cases', () => {
    // Valid resume point (> 10s, incomplete, not near end)
    expect(getHistoryPrimaryAction({ positionMs: 65_000, durationMs: 200_000, completed: false })).toEqual({
      label: 'Resume',
      resume: true,
      positionLabel: '1:05',
    });
    // Completed track
    expect(getHistoryPrimaryAction({ positionMs: 65_000, durationMs: 200_000, completed: true })).toEqual({
      label: 'Play',
      resume: false,
      positionLabel: null,
    });
    // Below 10s threshold
    expect(getHistoryPrimaryAction({ positionMs: 10_000, durationMs: 200_000, completed: false })).toEqual({
      label: 'Play',
      resume: false,
      positionLabel: null,
    });
    // Near track end (within 10s)
    expect(getHistoryPrimaryAction({ positionMs: 192_000, durationMs: 200_000, completed: false })).toEqual({
      label: 'Play',
      resume: false,
      positionLabel: null,
    });
    // Missing duration (> 10s incomplete) -> resumable
    expect(getHistoryPrimaryAction({ positionMs: 42_000, durationMs: 0, completed: false })).toEqual({
      label: 'Resume',
      resume: true,
      positionLabel: '0:42',
    });
  });

  it('formats unbounded lifetime listening time as H:MM without wrapping at 24h or rounding up', () => {
    expect(formatLifetimeHm(0)).toBe('0:00');
    expect(formatLifetimeHm(59_999)).toBe('0:00'); // never rounds up partial minute
    expect(formatLifetimeHm(42 * 60_000)).toBe('0:42');
    expect(formatLifetimeHm((2 * 60 + 5) * 60_000)).toBe('2:05');
    expect(formatLifetimeHm((12 * 60 + 34) * 60_000)).toBe('12:34');
    expect(formatLifetimeHm((128 * 60 + 42) * 60_000)).toBe('128:42');
    expect(formatLifetimeHm((1250 * 60 + 9) * 60_000)).toBe('1250:09');
    expect(formatLifetimeAccessible((128 * 60 + 42) * 60_000)).toBe('128 hours 42 minutes');
    expect(formatLifetimeAccessible(60_000)).toBe('1 minute');
    expect(formatLifetimeAccessible(61 * 60_000)).toBe('1 hour 1 minute');
  });
});
