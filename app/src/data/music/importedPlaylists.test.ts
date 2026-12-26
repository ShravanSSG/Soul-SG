import { beforeEach, describe, expect, it, vi } from 'vitest';

const { mockApi } = vi.hoisted(() => ({
  mockApi: {
    preview: vi.fn(),
    cancel: vi.fn().mockResolvedValue(true),
    save: vi.fn(),
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn().mockResolvedValue(null),
    remove: vi.fn().mockResolvedValue(true),
  },
}));

vi.mock('@/desktop', () => ({
  desktop: {
    platform: 'win32',
    playlistImport: mockApi,
  },
}));

import {
  ensureImportedPlaylistsLoaded,
  parseYouTubePlaylistUrl,
  removeImportedPlaylist,
  saveImportedPlaylist,
  toImportedHeaderInfo,
  toMusicTracks,
  useImportedPlaylists,
  type ImportedPlaylistDto,
  type ImportedPlaylistPreviewDto,
} from './importedPlaylists';

const samplePreview: ImportedPlaylistPreviewDto = {
  sourcePlaylistId: 'PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m',
  sourceUrl: 'https://music.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m',
  title: 'Top 100 Songs South Korea',
  creator: 'YouTube Charts',
  description: null,
  subtitle: 'Chart • 2026',
  meta: '2 songs',
  thumbnail: 'https://yt3.googleusercontent.com/cover',
  trackCount: 2,
  tracks: [
    {
      videoId: 'GxChUrrY4bc',
      title: 'The Adult I Dreamed Of',
      artists: [{ id: 'UC1', name: 'MEOMURU' }],
      album: null,
      durationSec: 205,
      explicit: false,
      thumbnail: 'https://i.ytimg.com/vi/GxChUrrY4bc/hqdefault.jpg',
    },
    {
      videoId: 'V2V9-9VhYJo',
      title: 'You’re Under Arrest',
      artists: [],
      album: null,
      durationSec: null,
      explicit: true,
      thumbnail: null,
    },
  ],
  unavailableCount: 1,
  truncated: false,
};

beforeEach(() => {
  vi.clearAllMocks();
  useImportedPlaylists.setState({ playlists: [], loaded: false, loading: false });
});

describe('parseYouTubePlaylistUrl', () => {
  it('accepts supported YouTube Music and YouTube playlist URLs', () => {
    for (const url of [
      'https://music.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m',
      'https://www.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m&si=share',
      'https://youtube.com/playlist?list=VLPL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m',
    ]) {
      const res = parseYouTubePlaylistUrl(url);
      expect(res.ok).toBe(true);
      if (res.ok) {
        expect(res.value.playlistId).toBe('PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m');
        expect(res.value.sourceUrl).toBe(
          'https://music.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m',
        );
      }
    }
  });

  it('rejects empty, non-HTTPS, unrelated hosts, missing IDs, bad paths, and personal private playlists', () => {
    expect(parseYouTubePlaylistUrl('')).toMatchObject({ ok: false, error: { code: 'invalid_url' } });
    expect(parseYouTubePlaylistUrl('http://music.youtube.com/playlist?list=PL1234')).toMatchObject({
      ok: false,
      error: { code: 'invalid_scheme' },
    });
    expect(parseYouTubePlaylistUrl('javascript:alert(1)')).toMatchObject({
      ok: false,
      error: { code: 'invalid_scheme' },
    });
    expect(parseYouTubePlaylistUrl('https://example.com/playlist?list=PL1234')).toMatchObject({
      ok: false,
      error: { code: 'unsupported_host' },
    });
    expect(parseYouTubePlaylistUrl('https://music.youtube.com/watch?v=abc&list=PL1234')).toMatchObject({
      ok: false,
      error: { code: 'invalid_playlist_path' },
    });
    expect(parseYouTubePlaylistUrl('https://music.youtube.com/playlist')).toMatchObject({
      ok: false,
      error: { code: 'missing_playlist_id' },
    });
    expect(parseYouTubePlaylistUrl('https://music.youtube.com/playlist?list=../../bad')).toMatchObject({
      ok: false,
      error: { code: 'invalid_playlist_id' },
    });
    expect(parseYouTubePlaylistUrl('https://music.youtube.com/playlist?list=LM')).toMatchObject({
      ok: false,
      error: { code: 'private_playlist' },
    });
    expect(parseYouTubePlaylistUrl('https://music.youtube.com/playlist?list=WL')).toMatchObject({
      ok: false,
      error: { code: 'private_playlist' },
    });
  });
});

describe('importedPlaylists store', () => {
  it('saves, converts tracks preserving order, prevents duplicates, and removes', async () => {
    const savedDto: ImportedPlaylistDto = {
      ...samplePreview,
      id: `local-${samplePreview.sourcePlaylistId}`,
      importedAt: 1797750000000,
      snapshot: true,
    };
    mockApi.save.mockResolvedValueOnce(savedDto);
    mockApi.list.mockResolvedValueOnce([savedDto]);

    const saved = await saveImportedPlaylist(samplePreview);
    expect(saved.id).toBe(`local-${samplePreview.sourcePlaylistId}`);
    expect(useImportedPlaylists.getState().playlists).toHaveLength(1);

    await expect(saveImportedPlaylist(samplePreview)).rejects.toMatchObject({
      code: 'duplicate_playlist',
    });

    const musicTracks = toMusicTracks(saved.tracks);
    expect(musicTracks.map((t) => t.videoId)).toEqual(['GxChUrrY4bc', 'V2V9-9VhYJo']);
    expect(musicTracks[0]?.index).toBe(1);
    expect(musicTracks[1]?.index).toBe(2);
    expect(musicTracks[1]?.artists).toEqual([]);

    const header = toImportedHeaderInfo(saved);
    expect(header.meta).toContain('2 songs');
    expect(header.meta).toContain('1 unavailable skipped');
    expect(header.meta).toContain('Local snapshot');

    // Simulate reload from Rust store
    useImportedPlaylists.setState({ playlists: [], loaded: false });
    await ensureImportedPlaylistsLoaded(true);
    expect(useImportedPlaylists.getState().playlists).toHaveLength(1);

    await removeImportedPlaylist(saved.id);
    expect(useImportedPlaylists.getState().playlists).toHaveLength(0);
  });
});
