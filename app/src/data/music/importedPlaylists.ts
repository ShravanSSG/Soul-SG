import { create } from 'zustand';
import {
  desktop,
  type ImportedPlaylistDto,
  type ImportedPlaylistPreviewDto,
  type ImportedTrackDto,
} from '@/desktop';
import type { HeaderInfo, Track } from './types';

export type { ImportedPlaylistDto, ImportedPlaylistPreviewDto, ImportedTrackDto };

const ALLOWED_PLAYLIST_HOSTS = new Set(['music.youtube.com', 'www.youtube.com', 'youtube.com']);
const PERSONAL_PRIVATE_IDS = new Set(['LM', 'LL', 'WL', 'SE', 'SS']);
const PLAYLIST_ID_RE = /^[A-Za-z0-9_-]{2,128}$/;

export interface PlaylistImportErrorShape {
  code: string;
  message: string;
}

export interface ParsedPlaylistUrl {
  playlistId: string;
  sourceUrl: string;
}

export type ParsePlaylistUrlResult =
  | { ok: true; value: ParsedPlaylistUrl }
  | { ok: false; error: PlaylistImportErrorShape };

/** Strictly validates public/unlisted YouTube Music playlist URLs (mirrored in Rust). */
export function parseYouTubePlaylistUrl(raw: string): ParsePlaylistUrlResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return {
      ok: false,
      error: { code: 'invalid_url', message: 'Paste a YouTube Music playlist URL first.' },
    };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return {
      ok: false,
      error: {
        code: 'invalid_url',
        message: 'That doesn’t look like a valid URL. Use https://music.youtube.com/playlist?list=…',
      },
    };
  }
  if (parsed.protocol !== 'https:') {
    return {
      ok: false,
      error: {
        code: 'invalid_scheme',
        message: 'Only HTTPS YouTube Music and YouTube playlist links are supported.',
      },
    };
  }
  if (parsed.username || parsed.password || parsed.port) {
    return {
      ok: false,
      error: {
        code: 'invalid_url',
        message: 'Playlist URLs cannot contain credentials or custom ports.',
      },
    };
  }
  if (!ALLOWED_PLAYLIST_HOSTS.has(parsed.hostname.toLowerCase())) {
    return {
      ok: false,
      error: {
        code: 'unsupported_host',
        message: 'Only music.youtube.com, www.youtube.com, and youtube.com playlist links are supported.',
      },
    };
  }
  if (parsed.pathname !== '/playlist') {
    return {
      ok: false,
      error: {
        code: 'invalid_playlist_path',
        message: 'Use a playlist link ending in /playlist?list=PLAYLIST_ID.',
      },
    };
  }
  const listParams = parsed.searchParams.getAll('list');
  if (listParams.length === 0) {
    return {
      ok: false,
      error: {
        code: 'missing_playlist_id',
        message: 'The link is missing a playlist ID (?list=PLAYLIST_ID).',
      },
    };
  }
  if (listParams.length > 1) {
    return {
      ok: false,
      error: {
        code: 'missing_playlist_id',
        message: 'The playlist URL contains multiple list parameters.',
      },
    };
  }
  const rawId = (listParams[0] ?? '').trim();
  if (!rawId) {
    return {
      ok: false,
      error: {
        code: 'missing_playlist_id',
        message: 'The link is missing a playlist ID (?list=PLAYLIST_ID).',
      },
    };
  }
  const normalized = rawId.startsWith('VL') && rawId.length > 2 ? rawId.slice(2) : rawId;
  if (!PLAYLIST_ID_RE.test(normalized)) {
    return {
      ok: false,
      error: {
        code: 'invalid_playlist_id',
        message: 'The playlist ID contains unexpected characters or has an invalid length.',
      },
    };
  }
  if (PERSONAL_PRIVATE_IDS.has(normalized.toUpperCase())) {
    return {
      ok: false,
      error: {
        code: 'private_playlist',
        message:
          'Personal playlists (such as Liked Music or Watch Later) are private and require Google sign-in, which isn’t supported by anonymous import.',
      },
    };
  }
  return {
    ok: true,
    value: {
      playlistId: normalized,
      sourceUrl: `https://music.youtube.com/playlist?list=${normalized}`,
    },
  };
}

export function formatPlaylistImportError(err: unknown): PlaylistImportErrorShape {
  if (err && typeof err === 'object' && 'code' in err && 'message' in err) {
    const code = String((err as { code: unknown }).code || 'unknown');
    const message = String((err as { message: unknown }).message || '').trim();
    if (message) return { code, message };
  }
  return {
    code: 'unknown',
    message: err instanceof Error && err.message ? err.message : 'Couldn’t import this playlist. Please try again.',
  };
}

export function toMusicTracks(tracks: readonly ImportedTrackDto[]): Track[] {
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

export function formatTrackCount(count: number): string {
  return count === 1 ? '1 song' : `${count} songs`;
}

export function toImportedHeaderInfo(playlist: ImportedPlaylistDto): HeaderInfo {
  const metaParts = [formatTrackCount(playlist.tracks.length)];
  if (playlist.unavailableCount > 0) {
    metaParts.push(
      playlist.unavailableCount === 1
        ? '1 unavailable skipped'
        : `${playlist.unavailableCount} unavailable skipped`,
    );
  }
  metaParts.push('Local snapshot');
  return {
    title: playlist.title,
    subtitle: playlist.subtitle || 'Imported playlist',
    meta: metaParts.join(' · '),
    description: playlist.description,
    thumbnail: playlist.thumbnail,
    artists: playlist.creator ? [{ id: null, name: playlist.creator }] : [],
    explicit: false,
    library: null,
  };
}

interface ImportedPlaylistsState {
  playlists: ImportedPlaylistDto[];
  loaded: boolean;
  loading: boolean;
}

export const useImportedPlaylists = create<ImportedPlaylistsState>()(() => ({
  playlists: [],
  loaded: false,
  loading: false,
}));

let inflightLoad: Promise<ImportedPlaylistDto[]> | null = null;

export async function ensureImportedPlaylistsLoaded(force = false): Promise<ImportedPlaylistDto[]> {
  const state = useImportedPlaylists.getState();
  if (state.loaded && !force) return state.playlists;
  if (inflightLoad) return inflightLoad;
  const api = desktop?.playlistImport;
  if (!api) {
    useImportedPlaylists.setState({ playlists: [], loaded: true, loading: false });
    return [];
  }
  useImportedPlaylists.setState({ loading: true });
  inflightLoad = api
    .list()
    .then((items) => {
      const list = Array.isArray(items) ? items : [];
      useImportedPlaylists.setState({ playlists: list, loaded: true, loading: false });
      return list;
    })
    .catch(() => {
      useImportedPlaylists.setState({ loaded: true, loading: false });
      return useImportedPlaylists.getState().playlists;
    })
    .finally(() => {
      inflightLoad = null;
    });
  return inflightLoad;
}

export async function previewYouTubePlaylist(
  url: string,
  requestId?: string,
): Promise<ImportedPlaylistPreviewDto> {
  const validated = parseYouTubePlaylistUrl(url);
  if (!validated.ok) throw validated.error;
  const api = desktop?.playlistImport;
  if (!api) {
    throw {
      code: 'unsupported',
      message: 'Playlist import is only available in the Soul-SG desktop app.',
    } satisfies PlaylistImportErrorShape;
  }
  return api.preview(validated.value.sourceUrl, requestId ?? null);
}

export function cancelPlaylistPreview(requestId: string): void {
  const api = desktop?.playlistImport;
  if (!api || !requestId) return;
  void api.cancel(requestId).catch(() => {});
}

export async function saveImportedPlaylist(
  preview: ImportedPlaylistPreviewDto,
): Promise<ImportedPlaylistDto> {
  const api = desktop?.playlistImport;
  if (!api) {
    throw {
      code: 'unsupported',
      message: 'Playlist import is only available in the Soul-SG desktop app.',
    } satisfies PlaylistImportErrorShape;
  }
  const existing = useImportedPlaylists
    .getState()
    .playlists.find((p) => p.sourcePlaylistId === preview.sourcePlaylistId);
  if (existing) {
    throw {
      code: 'duplicate_playlist',
      message: `“${existing.title}” is already imported in your Soul-SG library.`,
    } satisfies PlaylistImportErrorShape;
  }
  const saved = await api.save(preview);
  useImportedPlaylists.setState((s) => ({
    playlists: [saved, ...s.playlists.filter((p) => p.id !== saved.id)],
    loaded: true,
  }));
  return saved;
}

export async function removeImportedPlaylist(id: string): Promise<boolean> {
  const api = desktop?.playlistImport;
  if (!api) return false;
  const removed = await api.remove(id);
  if (removed) {
    useImportedPlaylists.setState((s) => ({
      playlists: s.playlists.filter((p) => p.id !== id),
    }));
  }
  return removed;
}
