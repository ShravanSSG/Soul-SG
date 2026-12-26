import { create } from 'zustand';
import {
  desktop,
  type AddLocalTrackResultDto,
  type LocalPlaylistDto,
  type LocalPlaylistErrorDto,
  type LocalPlaylistTrackDto,
} from '@/desktop';
import type { HeaderInfo, Track } from './types';

export type { AddLocalTrackResultDto, LocalPlaylistDto, LocalPlaylistErrorDto, LocalPlaylistTrackDto };

export const MAX_LOCAL_PLAYLIST_NAME_LEN = 120;

export function formatLocalTrackCount(count: number): string {
  return count === 1 ? '1 song' : `${count} songs`;
}

/** Validates a local playlist name against empty/whitespace, length, and case-insensitive duplicates. */
export function validateLocalPlaylistName(
  raw: string,
  existing: readonly Pick<LocalPlaylistDto, 'name'>[] = [],
): { ok: true; value: string } | { ok: false; error: LocalPlaylistErrorDto } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: { code: 'empty_name', message: 'Enter a playlist name.' } };
  }
  if (trimmed.length > MAX_LOCAL_PLAYLIST_NAME_LEN) {
    return {
      ok: false,
      error: {
        code: 'name_too_long',
        message: `Playlist name must be ${MAX_LOCAL_PLAYLIST_NAME_LEN} characters or fewer.`,
      },
    };
  }
  if (/[\u0000-\u001f\u007f]/.test(trimmed)) {
    return {
      ok: false,
      error: { code: 'invalid_name', message: 'Playlist name contains invalid characters.' },
    };
  }
  const lower = trimmed.toLowerCase();
  if (existing.some((p) => p.name.trim().toLowerCase() === lower)) {
    return {
      ok: false,
      error: { code: 'duplicate_name', message: `A playlist named “${trimmed}” already exists.` },
    };
  }
  return { ok: true, value: trimmed };
}

/** Canonical identity used for duplicate prevention (never title/artist alone). */
export function canonicalTrackKey(videoId: string): { trackKey: string; source: string } {
  const id = videoId.trim();
  if (id.startsWith('disk:')) {
    return { trackKey: id, source: 'local_download' };
  }
  if (id.startsWith('src:')) {
    return { trackKey: id, source: 'addon' };
  }
  return { trackKey: `yt:${id}`, source: 'youtube' };
}

export function isLocalPlaylistId(id: string | null | undefined): boolean {
  return Boolean(id && id.startsWith('local:'));
}

export function trackToLocalTrack(track: Track): LocalPlaylistTrackDto {
  const { trackKey, source } = canonicalTrackKey(track.videoId);
  const rawThumb = track.thumbnail?.trim() || null;
  const thumbnail = rawThumb && !rawThumb.toLowerCase().includes('googlevideo.com') ? rawThumb : null;
  return {
    trackKey,
    source,
    videoId: track.videoId.trim(),
    title: track.title.trim() || 'Unknown Title',
    artists: track.artists.map((a) => ({ name: a.name, id: a.id ?? null })),
    album: track.album ? { name: track.album.name, id: track.album.id ?? null } : null,
    durationSec: typeof track.durationSec === 'number' && Number.isFinite(track.durationSec) ? Math.max(0, Math.round(track.durationSec)) : null,
    explicit: Boolean(track.explicit),
    thumbnail,
    addedAtMs: Date.now(),
  };
}

export function localTracksToMusicTracks(tracks: readonly LocalPlaylistTrackDto[]): Track[] {
  return tracks.map((t, i) => ({
    videoId: t.videoId,
    title: t.title || 'Unknown Title',
    artists: t.artists.map((a) => ({ id: a.id, name: a.name })),
    album: t.album ? { id: t.album.id, name: t.album.name } : null,
    durationSec: t.durationSec,
    explicit: t.explicit,
    thumbnail: t.thumbnail,
    index: i + 1,
    plays: null,
  }));
}

export function toLocalHeaderInfo(playlist: LocalPlaylistDto): HeaderInfo {
  return {
    title: playlist.name,
    subtitle: 'Local playlist',
    meta: formatLocalTrackCount(playlist.tracks.length),
    description: null,
    thumbnail: playlist.tracks.find((t) => t.thumbnail)?.thumbnail ?? null,
    artists: [],
    explicit: false,
    library: null,
  };
}

export function formatLocalPlaylistError(err: unknown): LocalPlaylistErrorDto {
  if (err && typeof err === 'object' && 'code' in err && 'message' in err) {
    const code = String((err as { code: unknown }).code || 'unknown');
    const message = String((err as { message: unknown }).message || '').trim();
    if (message) return { code, message };
  }
  return {
    code: 'unknown',
    message: err instanceof Error && err.message ? err.message : 'Could not update local playlist.',
  };
}

interface CreateDialogState {
  open: boolean;
  /** Optional track captured when "+ Create playlist" was clicked from TrackMenu. */
  pendingTrack: Track | null;
  /** Optional batch of tracks captured when "+ Create playlist" was clicked from bulk actions. */
  pendingTracks?: Track[] | null;
  navigateOnCreate: boolean;
}

interface LocalPlaylistsState {
  playlists: LocalPlaylistDto[];
  loaded: boolean;
  loading: boolean;
  createDialog: CreateDialogState;
}

export const useLocalPlaylists = create<LocalPlaylistsState>()(() => ({
  playlists: [],
  loaded: false,
  loading: false,
  createDialog: { open: false, pendingTrack: null, pendingTracks: null, navigateOnCreate: true },
}));

let listenersBound = false;
function bindLocalPlaylistListener(): void {
  if (listenersBound || !desktop?.localPlaylists) return;
  listenersBound = true;
  desktop.localPlaylists.onUpdated((items) => {
    if (Array.isArray(items)) {
      useLocalPlaylists.setState({ playlists: items, loaded: true, loading: false });
    }
  });
}

let inflightLoad: Promise<LocalPlaylistDto[]> | null = null;

export async function ensureLocalPlaylistsLoaded(force = false): Promise<LocalPlaylistDto[]> {
  bindLocalPlaylistListener();
  const state = useLocalPlaylists.getState();
  if (state.loaded && !force) return state.playlists;
  if (inflightLoad) return inflightLoad;
  const api = desktop?.localPlaylists;
  if (!api) {
    useLocalPlaylists.setState({ playlists: [], loaded: true, loading: false });
    return [];
  }
  useLocalPlaylists.setState({ loading: true });
  inflightLoad = api
    .list()
    .then((items) => {
      const list = Array.isArray(items) ? items : [];
      useLocalPlaylists.setState({ playlists: list, loaded: true, loading: false });
      return list;
    })
    .catch(() => {
      useLocalPlaylists.setState({ loaded: true, loading: false });
      return useLocalPlaylists.getState().playlists;
    })
    .finally(() => {
      inflightLoad = null;
    });
  return inflightLoad;
}

export function openCreatePlaylistDialog(options?: {
  track?: Track | null;
  tracks?: readonly Track[] | null;
  navigateOnCreate?: boolean;
}): void {
  const pendingTracks = options?.tracks && options.tracks.length > 0 ? [...options.tracks] : null;
  useLocalPlaylists.setState({
    createDialog: {
      open: true,
      pendingTrack: pendingTracks ? null : (options?.track ?? null),
      pendingTracks,
      navigateOnCreate: options?.navigateOnCreate ?? true,
    },
  });
}

export function closeCreatePlaylistDialog(): void {
  useLocalPlaylists.setState({
    createDialog: { open: false, pendingTrack: null, pendingTracks: null, navigateOnCreate: true },
  });
}

export async function createLocalPlaylist(rawName: string): Promise<LocalPlaylistDto> {
  const existing = useLocalPlaylists.getState().playlists;
  const validated = validateLocalPlaylistName(rawName, existing);
  if (!validated.ok) throw validated.error;
  const api = desktop?.localPlaylists;
  if (!api) {
    throw {
      code: 'unsupported',
      message: 'Local playlists are only available in the Soul-SG desktop app.',
    } satisfies LocalPlaylistErrorDto;
  }
  const created = await api.create(validated.value);
  useLocalPlaylists.setState((s) => ({
    playlists: [created, ...s.playlists.filter((p) => p.id !== created.id)],
    loaded: true,
  }));
  return created;
}

export async function addTrackToLocalPlaylist(
  playlistId: string,
  track: Track,
): Promise<AddLocalTrackResultDto> {
  const api = desktop?.localPlaylists;
  if (!api) {
    throw {
      code: 'unsupported',
      message: 'Local playlists are only available in the Soul-SG desktop app.',
    } satisfies LocalPlaylistErrorDto;
  }
  const dto = trackToLocalTrack(track);
  const result = await api.addTrack(playlistId, dto);
  useLocalPlaylists.setState((s) => ({
    playlists: s.playlists.map((p) => (p.id === result.playlist.id ? result.playlist : p)),
    loaded: true,
  }));
  return result;
}

export async function removeTrackFromLocalPlaylist(
  playlistId: string,
  videoIdOrKey: string,
): Promise<LocalPlaylistDto> {
  const api = desktop?.localPlaylists;
  if (!api) {
    throw {
      code: 'unsupported',
      message: 'Local playlists are only available in the Soul-SG desktop app.',
    } satisfies LocalPlaylistErrorDto;
  }
  const { trackKey } = videoIdOrKey.startsWith('yt:') || videoIdOrKey.startsWith('disk:') || videoIdOrKey.startsWith('src:')
    ? { trackKey: videoIdOrKey }
    : canonicalTrackKey(videoIdOrKey);
  const updated = await api.removeTrack(playlistId, trackKey);
  useLocalPlaylists.setState((s) => ({
    playlists: s.playlists.map((p) => (p.id === updated.id ? updated : p)),
  }));
  return updated;
}

export async function deleteLocalPlaylist(playlistId: string): Promise<boolean> {
  const api = desktop?.localPlaylists;
  if (!api) return false;
  const removed = await api.delete(playlistId);
  if (removed) {
    useLocalPlaylists.setState((s) => ({
      playlists: s.playlists.filter((p) => p.id !== playlistId),
    }));
  }
  return removed;
}

export function playlistHasTrack(playlist: LocalPlaylistDto, videoId: string): boolean {
  const { trackKey } = canonicalTrackKey(videoId);
  return playlist.tracks.some((t) => t.trackKey === trackKey);
}
