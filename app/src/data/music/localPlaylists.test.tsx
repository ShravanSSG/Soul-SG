// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter, Route, Routes } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const mockLocalApi = vi.hoisted(() => ({
  list: vi.fn(),
  get: vi.fn(),
  create: vi.fn(),
  addTrack: vi.fn(),
  removeTrack: vi.fn(),
  delete: vi.fn(),
  onUpdated: vi.fn(() => () => {}),
}));

vi.mock('@/desktop', () => ({
  desktop: {
    localPlaylists: mockLocalApi,
  },
}));

vi.mock('@/config', () => ({
  config: {
    desktop: true,
    chromiumExtensionId: '',
    extensionChromeUrl: '',
    extensionFirefoxUrl: '',
    extensionManifestUrl: '',
    androidAppUrl: '',
    partyServerUrl: '',
  },
}));

const mockPlayList = vi.hoisted(() => vi.fn());
vi.mock('@/components/music/play', () => ({
  playList: mockPlayList,
  shuffleList: vi.fn(),
}));

import {
  addTrackToLocalPlaylist,
  canonicalTrackKey,
  createLocalPlaylist,
  deleteLocalPlaylist,
  openCreatePlaylistDialog,
  playlistHasTrack,
  removeTrackFromLocalPlaylist,
  trackToLocalTrack,
  useLocalPlaylists,
  validateLocalPlaylistName,
} from './localPlaylists';
import LocalPlaylistPage from '@/pages/LocalPlaylistPage';
import { CreatePlaylistDialogHost } from '@/components/music/CreatePlaylistDialog';
import type { Track } from './types';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const trackA: Track = {
  videoId: 'vidA',
  title: 'Night Drive',
  artists: [{ name: 'Artist One', id: null }],
  album: { name: 'Album One', id: null },
  durationSec: 210,
  explicit: false,
  thumbnail: 'https://lh3.googleusercontent.com/art-a',
  index: 1,
  plays: null,
};

const trackB: Track = {
  ...trackA,
  videoId: 'vidB',
  title: 'Night Drive', // Intentionally identical title & artist, different videoId!
};

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  useLocalPlaylists.setState({
    playlists: [],
    loaded: false,
    loading: false,
    createDialog: { open: false, pendingTrack: null, navigateOnCreate: true },
  });
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe('localPlaylists store & validation', () => {
  it('rejects blank, whitespace, and case-insensitive duplicate playlist names', () => {
    expect(validateLocalPlaylistName('').ok).toBe(false);
    expect(validateLocalPlaylistName('   ').ok).toBe(false);
    const existing = [{ name: 'Chill Vibes' }];
    const dup = validateLocalPlaylistName('chill vibes', existing);
    expect(dup.ok).toBe(false);
    if (!dup.ok) expect(dup.error.code).toBe('duplicate_name');
    expect(validateLocalPlaylistName('  Morning Run  ', existing)).toEqual({
      ok: true,
      value: 'Morning Run',
    });
  });

  it('uses canonical videoId/source identity so same-title songs do not collide', () => {
    expect(canonicalTrackKey('abc123')).toEqual({ trackKey: 'yt:abc123', source: 'youtube' });
    expect(canonicalTrackKey('disk:song.m4a')).toEqual({ trackKey: 'disk:song.m4a', source: 'local_download' });
    expect(canonicalTrackKey('src:addon::t1')).toEqual({ trackKey: 'src:addon::t1', source: 'addon' });

    const playlist = {
      id: 'local:1',
      kind: 'local' as const,
      name: 'Mix',
      createdAtMs: 1,
      updatedAtMs: 1,
      tracks: [trackToLocalTrack(trackA)],
    };
    expect(playlistHasTrack(playlist, 'vidA')).toBe(true);
    expect(playlistHasTrack(playlist, 'vidB')).toBe(false);
  });

  it('strips ephemeral googlevideo URLs from stored thumbnails', () => {
    const dto = trackToLocalTrack({
      ...trackA,
      thumbnail: 'https://rr1---sn-abc.googlevideo.com/videoplayback?expire=1',
    });
    expect(dto.thumbnail).toBeNull();
  });

  it('creates, adds, deduplicates, removes, and deletes local playlists', async () => {
    const emptyPl = { id: 'local:10', kind: 'local' as const, name: 'Shravan', createdAtMs: 1, updatedAtMs: 1, tracks: [] };
    mockLocalApi.create.mockResolvedValueOnce(emptyPl);
    const created = await createLocalPlaylist('Shravan');
    expect(created.id).toBe('local:10');
    expect(useLocalPlaylists.getState().playlists).toHaveLength(1);

    const withA = { ...emptyPl, tracks: [trackToLocalTrack(trackA)] };
    mockLocalApi.addTrack.mockResolvedValueOnce({ playlist: withA, added: true, duplicate: false });
    const res1 = await addTrackToLocalPlaylist('local:10', trackA);
    expect(res1.added).toBe(true);

    mockLocalApi.addTrack.mockResolvedValueOnce({ playlist: withA, added: false, duplicate: true });
    const dup = await addTrackToLocalPlaylist('local:10', trackA);
    expect(dup.duplicate).toBe(true);

    const withB = { ...emptyPl, tracks: [trackToLocalTrack(trackA), trackToLocalTrack(trackB)] };
    mockLocalApi.addTrack.mockResolvedValueOnce({ playlist: withB, added: true, duplicate: false });
    const res2 = await addTrackToLocalPlaylist('local:10', trackB);
    expect(res2.playlist.tracks).toHaveLength(2);

    mockLocalApi.removeTrack.mockResolvedValueOnce(withA);
    const afterRm = await removeTrackFromLocalPlaylist('local:10', 'vidB');
    expect(afterRm.tracks).toHaveLength(1);

    mockLocalApi.delete.mockResolvedValueOnce(true);
    expect(await deleteLocalPlaylist('local:10')).toBe(true);
    expect(useLocalPlaylists.getState().playlists).toHaveLength(0);
  });

  it('renders empty state cleanly for a newly created playlist with 0 songs', async () => {
    const emptyPl = { id: 'local:empty', kind: 'local' as const, name: 'Quiet', createdAtMs: 1, updatedAtMs: 1, tracks: [] };
    mockLocalApi.list.mockResolvedValueOnce([emptyPl]);
    useLocalPlaylists.setState({ playlists: [emptyPl], loaded: true });

    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter initialEntries={['/local-playlist/local%3Aempty']}>
            <Routes>
              <Route path="/local-playlist/:id" element={<LocalPlaylistPage />} />
            </Routes>
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });

    expect(host.textContent).toContain('Quiet');
    expect(host.textContent).toContain('0 songs');
    expect(host.textContent).toContain('No songs yet');
    expect(host.textContent).toContain('Add songs using the Add to playlist option.');
  });

  it('auto-adds pending track when creating a playlist from TrackMenu dialog', async () => {
    const created = { id: 'local:99', kind: 'local' as const, name: 'Road Trip', createdAtMs: 1, updatedAtMs: 1, tracks: [] };
    const withTrack = { ...created, tracks: [trackToLocalTrack(trackA)] };
    mockLocalApi.create.mockResolvedValueOnce(created);
    mockLocalApi.addTrack.mockResolvedValueOnce({ playlist: withTrack, added: true, duplicate: false });

    await act(async () => {
      root.render(
        <MemoryRouter>
          <CreatePlaylistDialogHost />
        </MemoryRouter>,
      );
    });
    act(() => openCreatePlaylistDialog({ track: trackA, navigateOnCreate: false }));

    const input = document.body.querySelector('input[aria-label="Playlist name"]') as HTMLInputElement;
    expect(input).toBeTruthy();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      setter.call(input, 'Road Trip');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const form = input.closest('form')!;
    await act(async () => {
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mockLocalApi.create).toHaveBeenCalledWith('Road Trip');
    expect(mockLocalApi.addTrack).toHaveBeenCalledWith('local:99', expect.objectContaining({ videoId: 'vidA', trackKey: 'yt:vidA' }));
    expect(useLocalPlaylists.getState().playlists[0]?.tracks).toHaveLength(1);
  });
});
