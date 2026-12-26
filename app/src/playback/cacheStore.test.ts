import { beforeEach, describe, expect, it, vi } from 'vitest';

const { mockCacheApi, mockFetchTrackAudio } = vi.hoisted(() => ({
  mockCacheApi: {
    status: vi.fn(),
    listDrives: vi.fn().mockResolvedValue([]),
    pickFolder: vi.fn().mockResolvedValue(null),
    dismissSetup: vi.fn(),
    setDir: vi.fn(),
    setLimitMb: vi.fn(),
    lookup: vi.fn(),
    markActive: vi.fn(),
    save: vi.fn(),
    clear: vi.fn(),
    downloadFromUrl: vi.fn(),
    diag: vi.fn(),
    onUpdated: vi.fn(() => () => {}),
    onMigrationProgress: vi.fn(() => () => {}),
  },
  mockFetchTrackAudio: vi.fn(),
}));

vi.mock('@/desktop', () => ({
  desktop: {
    platform: 'win32',
    playbackCache: mockCacheApi,
  },
}));

vi.mock('./automix/fetchAudio', () => ({
  fetchTrackAudio: (...args: unknown[]) => mockFetchTrackAudio(...args),
}));

import {
  CACHE_DEFAULT_LIMIT_MB,
  CACHE_MAX_LIMIT_MB,
  CACHE_MIN_LIMIT_MB,
  CACHE_STEP_MB,
  clampCacheLimitMb,
  formatCacheLimitMb,
  formatStorageBytes,
  pinCacheTrack,
  resolveCachedTrack,
  scheduleBackgroundCache,
  setCacheActiveTrack,
  setCacheLimitMb,
  unpinCacheTrack,
  usePlaybackCache,
} from './cacheStore';

const baseStatus = {
  setupCompleted: true,
  setupDismissed: false,
  configured: true,
  cacheDir: 'G:\\Soul-SG-Cache',
  driveRoot: 'G:\\',
  driveAvailable: true,
  driveTotalBytes: 270_000_000_000,
  driveFreeBytes: 170_000_000_000,
  usedBytes: 0,
  entryCount: 0,
  limitMb: 1_000,
  minLimitMb: 500,
  maxLimitMb: 5_000,
  stepMb: 100,
  limitBytes: 1_000_000_000,
  lowSpaceWarning: null,
  unavailableWarning: null,
};

beforeEach(() => {
  vi.clearAllMocks();
  usePlaybackCache.setState({
    status: null,
    drives: [],
    loaded: false,
    setupDialogOpen: false,
    migrationProgress: null,
    activeTrackId: null,
  });
});

describe('fixed cache slider limits (500 MB – 5 GB, step 100 MB, default 1 GB)', () => {
  it('enforces exact constants and clamping', () => {
    expect(CACHE_MIN_LIMIT_MB).toBe(500);
    expect(CACHE_MAX_LIMIT_MB).toBe(5_000);
    expect(CACHE_STEP_MB).toBe(100);
    expect(CACHE_DEFAULT_LIMIT_MB).toBe(1_000);

    expect(clampCacheLimitMb(100)).toBe(500);
    expect(clampCacheLimitMb(500)).toBe(500);
    expect(clampCacheLimitMb(1_040)).toBe(1_000);
    expect(clampCacheLimitMb(1_060)).toBe(1_100);
    expect(clampCacheLimitMb(5_000)).toBe(5_000);
    expect(clampCacheLimitMb(12_000)).toBe(5_000);
  });

  it('formats sizes and limits clearly', () => {
    expect(formatCacheLimitMb(500)).toBe('500 MB');
    expect(formatCacheLimitMb(1_000)).toBe('1 GB');
    expect(formatCacheLimitMb(2_400)).toBe('2.4 GB');
    expect(formatCacheLimitMb(5_000)).toBe('5 GB');
    expect(formatStorageBytes(0)).toBe('0 MB');
    expect(formatStorageBytes(450_000_000)).toBe('450 MB');
    expect(formatStorageBytes(4_200_000_000)).toBe('4.2 GB');
  });

  it('sends clamped value to Rust backend when updating cache limit', async () => {
    mockCacheApi.setLimitMb.mockResolvedValueOnce({ ...baseStatus, limitMb: 5_000, limitBytes: 5_000_000_000 });
    await setCacheLimitMb(9_999);
    expect(mockCacheApi.setLimitMb).toHaveBeenCalledWith(5_000);
  });
});

describe('playback cache lifecycle', () => {
  it('opens one-time setup dialog on first play when unconfigured and not dismissed', async () => {
    mockCacheApi.status.mockResolvedValueOnce({
      ...baseStatus,
      setupCompleted: false,
      setupDismissed: false,
      configured: false,
      cacheDir: null,
      driveRoot: null,
      driveAvailable: false,
    });
    await scheduleBackgroundCache('abc123', { title: 'Song', artist: 'Artist' });
    expect(usePlaybackCache.getState().setupDialogOpen).toBe(true);
    expect(mockFetchTrackAudio).not.toHaveBeenCalled();
  });

  it('does not nag after setup was dismissed or when drive is disconnected', async () => {
    usePlaybackCache.setState({
      loaded: true,
      status: {
        ...baseStatus,
        setupCompleted: false,
        setupDismissed: true,
        configured: false,
        cacheDir: null,
        driveAvailable: false,
      },
    });
    await scheduleBackgroundCache('abc123', { title: 'Song', artist: 'Artist' });
    expect(usePlaybackCache.getState().setupDialogOpen).toBe(false);
    expect(mockFetchTrackAudio).not.toHaveBeenCalled();
  });

  it('returns local http://bitchord-cache.localhost URL on cache hit and pins active track', async () => {
    mockCacheApi.lookup.mockResolvedValueOnce({
      trackId: 'vid1',
      fileName: 'vid1.m4a',
      path: 'G:\\Soul-SG-Cache\\vid1.m4a',
      url: 'http://bitchord-cache.localhost/vid1.m4a',
      ext: 'm4a',
      mime: 'audio/mp4',
      fileSize: 4096,
      title: 'Cached Track',
      artist: 'Singer',
    });
    const hit = await resolveCachedTrack('vid1');
    expect(hit?.url).toBe('http://bitchord-cache.localhost/vid1.m4a');

    setCacheActiveTrack('vid1');
    expect(mockCacheApi.markActive).toHaveBeenCalledWith('vid1', true);
    setCacheActiveTrack('vid2');
    expect(mockCacheApi.markActive).toHaveBeenCalledWith('vid1', false);
    expect(mockCacheApi.markActive).toHaveBeenCalledWith('vid2', true);
  });

  it('caches complete audio in background on miss', async () => {
    usePlaybackCache.setState({ loaded: true, status: baseStatus });
    mockCacheApi.lookup.mockResolvedValueOnce(null);
    mockFetchTrackAudio.mockResolvedValueOnce({
      bytes: new ArrayBuffer(1024),
      musicVideo: false,
      mime: 'audio/mp4; codecs="mp4a.40.2"',
    });
    mockCacheApi.save.mockResolvedValueOnce({ trackId: 'newvid' });

    await scheduleBackgroundCache('newvid', { title: 'New Song', artist: 'Band' });
    expect(mockCacheApi.diag).toHaveBeenCalledWith('cache_schedule_requested', 'newvid', expect.any(String));
    expect(mockCacheApi.save).toHaveBeenCalledWith(
      'newvid',
      'm4a',
      'New Song',
      'Band',
      expect.any(ArrayBuffer),
    );
    expect(mockCacheApi.diag).toHaveBeenCalledWith('cache_write_started', 'newvid', expect.any(String));
    expect(mockCacheApi.diag).toHaveBeenCalledWith('cache_write_completed', 'newvid', expect.any(String));
  });

  it('emits cache_schedule_skipped when track is already cached', async () => {
    usePlaybackCache.setState({ loaded: true, status: baseStatus });
    mockCacheApi.lookup.mockResolvedValueOnce({
      trackId: 'cached1',
      fileName: 'cached1.m4a',
      path: 'G:\\Soul-SG-Cache\\cached1.m4a',
      url: 'http://bitchord-cache.localhost/cached1.m4a',
      ext: 'm4a',
      mime: 'audio/mp4',
      fileSize: 2048,
      title: 'Cached',
      artist: 'Artist',
    });
    await scheduleBackgroundCache('cached1', { title: 'Cached', artist: 'Artist' });
    expect(mockCacheApi.diag).toHaveBeenCalledWith(
      'cache_schedule_skipped',
      'cached1',
      'reason=already_cached path=G:\\Soul-SG-Cache\\cached1.m4a',
    );
    expect(mockFetchTrackAudio).not.toHaveBeenCalled();
  });

  it('uses direct URL background caching without calling fetchTrackAudio', async () => {
    usePlaybackCache.setState({ loaded: true, status: baseStatus });
    mockCacheApi.lookup.mockResolvedValueOnce(null);
    mockCacheApi.downloadFromUrl.mockResolvedValueOnce({ trackId: 'direct1', fileSize: 2048, ext: 'm4a' });

    await scheduleBackgroundCache(
      'direct1',
      { title: 'Fast Song', artist: 'Artist' },
      { url: 'https://rr1---sn-abc.googlevideo.com/videoplayback?c=VISIONOS', ext: 'm4a', expectedBytes: 2048 },
    );
    expect(mockCacheApi.downloadFromUrl).toHaveBeenCalledWith(
      'direct1',
      'https://rr1---sn-abc.googlevideo.com/videoplayback?c=VISIONOS',
      'm4a',
      'Fast Song',
      'Artist',
      2048,
    );
    expect(mockFetchTrackAudio).not.toHaveBeenCalled();
    expect(mockCacheApi.diag).toHaveBeenCalledWith('cache_write_completed', 'direct1', '2048B .m4a');
  });

  it('refcounts pinned active tracks across dual decks so stopping old deck keeps new track pinned', () => {
    pinCacheTrack('deck-shared');
    pinCacheTrack('deck-shared');
    unpinCacheTrack('deck-shared');
    expect(mockCacheApi.markActive).toHaveBeenCalledTimes(1);
    expect(mockCacheApi.markActive).toHaveBeenCalledWith('deck-shared', true);
    unpinCacheTrack('deck-shared');
    expect(mockCacheApi.markActive).toHaveBeenCalledWith('deck-shared', false);
  });
});
