import { create } from 'zustand';
import { proxied } from '@/addons/media';
import { addonStreamFor, isAddonKey, streamForKey, type ResolvedAddonStream } from '@/addons/resolve';
import { isLossless } from '@/addons/format';
import { fetchTrackLinks } from '@/data/music/api';
import type { Track } from '@/data/music/types';
import { desktop } from '@/desktop';
import { queryClient } from '@/lib/queryClient';
import { writeLrc } from '@/lyrics/lrc';
import { lookupLyrics, type LyricsResult } from '@/lyrics/repository';
import { useLyricsUi } from '@/lyrics/useLyrics';
import { fetchTrackAudio } from '@/playback/automix/fetchAudio';
import { fetchManifestAudio } from '@/playback/manifestFile';
import { downloadAnimatedSongArt, type DownloadedAnimatedArt } from '@/playback/animatedArtDownload';
import { fetchTrackCover, tagAudioFile } from '@/playback/mediaTagger';
import { premiumRouteActive } from '@/playback/youtube/premium';
import { trackLog } from '@/playback/trackLog';
import {
  hasLocalDownload,
  localDownloadUrlForPath,
  persistDownloaded,
  persistDownloadedMeta,
  resolveLocalDownload,
  setDownloadedEntry,
  useDownloads,
  type CollectionDownload,
  type DownloadedTrackMeta,
  type ResolvedLocalDownload,
} from '@/playback/downloadedStore';
import { usePlayer } from '@/state/player';
import { toast } from '@/state/toast';

export {
  hasLocalDownload,
  localDownloadUrlForPath,
  resolveLocalDownload,
  useDownloads,
  type CollectionDownload,
  type DownloadedTrackMeta,
  type ResolvedLocalDownload,
};

/**
 * Saving a song for offline (the phone's Download row). On the desktop app,
 * songs land in `Music/BitChord/songs` and matching active-provider lyrics
 * land in `Music/BitChord/lyrics` (`.ttml` or `.lrc`); in a browser, the file
 * goes to its downloads.
 *
 * Quality:
 *  - Auto: an addon's copy when a download-allowed addon answers, else YouTube's best M4A.
 *  - Lossless: strictly a lossless addon copy (FLAC/ALAC/WAV), else YouTube's best M4A.
 *  - High: YouTube's highest-bitrate M4A audio (skips addons).
 *  - Standard: YouTube ~128 kbps M4A audio to save storage (skips addons).
 */
export type DownloadQuality = 'auto' | 'high' | 'lossless' | 'standard';

export interface DownloadSettings {
  quality: DownloadQuality;
  downloadLyrics: boolean;
  downloadAnimatedArt: boolean;
}

const PREFS_KEY = 'bitchord:downloads';

function loadSettings(): DownloadSettings {
  try {
    const saved = JSON.parse(localStorage.getItem(PREFS_KEY) ?? '{}') as Partial<DownloadSettings>;
    const quality =
      saved.quality === 'high' || saved.quality === 'lossless' || saved.quality === 'standard'
        ? saved.quality
        : 'auto';
    return {
      quality,
      downloadLyrics: typeof saved.downloadLyrics === 'boolean' ? saved.downloadLyrics : true,
      downloadAnimatedArt: typeof saved.downloadAnimatedArt === 'boolean' ? saved.downloadAnimatedArt : false,
    };
  } catch {
    return { quality: 'auto', downloadLyrics: true, downloadAnimatedArt: false };
  }
}

export const useDownloadSettings = create<DownloadSettings>()(() => loadSettings());

export function setDownloadSettings(change: Partial<DownloadSettings>): void {
  useDownloadSettings.setState(change);
  localStorage.setItem(PREFS_KEY, JSON.stringify(useDownloadSettings.getState()));
}

const controllers = new Map<string, AbortController>();
const collectionControllers = new Map<string, { abort: AbortController; trackIds: string[] }>();

/** Overall fraction `[0, 1]` across all tracks queued in an album batch. */
export function collectionDownloadProgress(
  batch: CollectionDownload | undefined,
  active: Record<string, number>,
): number {
  if (!batch || batch.total <= 0) return 0;
  let inFlight = 0;
  for (const id of batch.trackIds) {
    if (id in active) inFlight += active[id]!;
  }
  return Math.max(0, Math.min(1, (batch.completed + inFlight) / batch.total));
}

const setCollectionBatch = (albumId: string, batch: CollectionDownload | null) =>
  useDownloads.setState((s) => {
    const collections = { ...s.collections };
    if (!batch) delete collections[albumId];
    else collections[albumId] = batch;
    return { collections };
  });

const setProgress = (videoId: string, fraction: number | null, track?: Track) =>
  useDownloads.setState((s) => {
    const active = { ...s.active };
    const activeMeta = { ...s.activeMeta };
    if (fraction === null) {
      delete active[videoId];
      delete activeMeta[videoId];
    } else {
      active[videoId] = Math.max(0, Math.min(1, fraction));
      if (track) activeMeta[videoId] = track;
    }
    return { active, activeMeta };
  });

const setFailure = (videoId: string, reason: string | null) =>
  useDownloads.setState((s) => {
    const failed = { ...s.failed };
    if (reason === null) delete failed[videoId];
    else failed[videoId] = reason;
    return { failed };
  });

export function cancelDownload(videoId: string): void {
  controllers.get(videoId)?.abort();
}

export function cancelAlbumDownload(albumId: string): void {
  const entry = collectionControllers.get(albumId);
  if (!entry) return;
  entry.abort.abort();
  for (const id of entry.trackIds) controllers.get(id)?.abort();
  setCollectionBatch(albumId, null);
}

export function clearDownloadFailure(videoId: string): void {
  if (videoId in useDownloads.getState().failed) setFailure(videoId, null);
}

export async function verifyDownloadedTrack(videoId: string): Promise<void> {
  const savedPath = useDownloads.getState().downloaded[videoId];
  if (!savedPath || !desktop?.downloads?.exists) return;
  const stillThere = await desktop.downloads.exists(savedPath).catch(() => true);
  if (!stillThere) setDownloadedEntry(videoId, null);
}

/** Removes multiple downloaded tracks and their lyrics/animated-art sidecars cleanly. */
export async function removeDownloadsByIds(videoIds: string[], toastMessage?: string): Promise<void> {
  const uniqueIds = Array.from(new Set(videoIds.filter(Boolean)));
  const current = useDownloads.getState().downloaded;
  const targets = uniqueIds.filter((id) => id in current).map((id) => ({ id, path: current[id]! }));
  if (!targets.length) return;

  useDownloads.setState((s) => {
    const downloaded = { ...s.downloaded };
    const meta = { ...s.meta };
    for (const { id } of targets) {
      delete downloaded[id];
      delete meta[id];
    }
    persistDownloaded(downloaded);
    persistDownloadedMeta(meta);
    return { downloaded, meta };
  });

  const remove = desktop?.downloads?.remove;
  if (remove) {
    await Promise.all(targets.map(({ path }) => remove(path).catch(() => false)));
  }
  if (toastMessage) toast(toastMessage);
}

export async function removeDownloadedTrack(videoId: string): Promise<void> {
  await removeDownloadsByIds([videoId], 'Removed download');
}

/** Removes all downloaded files belonging to an album without per-track toast spam. */
export async function removeAlbumDownloads(albumTitle: string, tracks: Track[]): Promise<void> {
  await removeDownloadsByIds(
    tracks.map((t) => t.videoId),
    `Removed downloads for “${albumTitle}”`,
  );
}

/** Updates persisted download paths immediately after a verified folder migration. */
export function applyMigratedDownloadPaths(fileMapping: Record<string, string>): void {
  const entries = Object.entries(fileMapping);
  if (!entries.length) return;
  const map = new Map(entries);
  useDownloads.setState((s) => {
    const downloaded: Record<string, string> = {};
    for (const [id, oldPath] of Object.entries(s.downloaded)) {
      downloaded[id] = map.get(oldPath) ?? oldPath;
    }
    persistDownloaded(downloaded);
    return { downloaded };
  });
}

/** Reconciles the Downloads store against actual audio files stored in the active downloads folder. */
export async function syncDownloadsWithDisk(): Promise<void> {
  const list = desktop?.downloads?.list;
  if (!list) return;
  const files = await list().catch(() => null);
  if (!files) return;

  const { downloaded, meta } = useDownloads.getState();
  const byPath = new Map<string, string>();
  const byFileName = new Map<string, string>();
  for (const [id, path] of Object.entries(downloaded)) {
    byPath.set(path, id);
    const name = path.split(/[/\\]/).pop();
    if (name) byFileName.set(name.toLowerCase(), id);
  }

  const nextDownloaded: Record<string, string> = {};
  const nextMeta: Record<string, DownloadedTrackMeta> = {};

  for (const file of files) {
    const knownId = byPath.get(file.path) ?? byFileName.get(file.fileName.toLowerCase()) ?? `disk:${file.fileName}`;
    const existing = meta[knownId];
    const splitAt = file.stem.indexOf(' - ');
    const nameArtist = splitAt > 0 ? file.stem.slice(0, splitAt).trim() : '';
    const nameTitle = splitAt > 0 ? file.stem.slice(splitAt + 3).trim() : file.stem;
    const title = file.title?.trim() || existing?.track?.title || nameTitle || file.stem;
    const artistText = file.artist?.trim() || nameArtist;
    const artists = existing?.track?.artists?.length
      ? existing.track.artists
      : artistText
        ? artistText
            .split(/,\s*/)
            .filter(Boolean)
            .map((name) => ({ id: null, name }))
        : [];
    const albumName = file.album?.trim() || existing?.track?.album?.name || null;
    const album = albumName ? { id: existing?.track?.album?.id ?? null, name: albumName } : null;
    const durationSec =
      (file.durationSec && file.durationSec > 0 ? file.durationSec : 0) || existing?.track?.durationSec || 0;
    const thumbnail = file.coverUrl ?? existing?.track?.thumbnail ?? null;

    const track: Track = {
      videoId: knownId,
      title,
      artists,
      album,
      durationSec,
      explicit: existing?.track?.explicit ?? false,
      thumbnail,
      index: existing?.track?.index ?? null,
      plays: existing?.track?.plays ?? null,
    };
    nextDownloaded[knownId] = file.path;
    nextMeta[knownId] = {
      track,
      ext: file.ext,
      sizeBytes: file.sizeBytes,
      downloadedAt: existing?.downloadedAt ?? file.mtimeMs,
      lyricsExt: file.lyricsExt,
      animatedArtExt: file.animatedArtExt,
    };
  }

  useDownloads.setState({ downloaded: nextDownloaded, meta: nextMeta });
  persistDownloaded(nextDownloaded);
  persistDownloadedMeta(nextMeta);
}

const ADDON_FILE_LIMIT = 1024 * 1024 * 1024;

function extensionFor(mime: string | null, codec: string | null): string {
  switch (codec) {
    case 'flac':
      return 'flac';
    case 'alac':
    case 'aac':
    case 'he-aac':
    case 'm4a':
    case 'mp4':
      return 'm4a';
    case 'mp3':
      return 'mp3';
    case 'opus':
      return mime?.includes('ogg') ? 'opus' : 'webm';
    case 'wav':
      return 'wav';
  }
  if (!mime) return 'm4a';
  if (mime.includes('flac')) return 'flac';
  if (mime.includes('mpeg')) return 'mp3';
  if (mime.includes('webm')) return 'webm';
  if (mime.includes('ogg')) return 'opus';
  if (mime.includes('wav')) return 'wav';
  return 'm4a';
}

import { probeAudioExtension } from '@/playback/audioExt';
export { probeAudioExtension };

/** Fetches an addon stream — assembling DASH/HLS manifests into `.flac`/`.m4a` or reading plain files with progress. */
async function fetchAddonAudio(
  stream: ResolvedAddonStream,
  signal: AbortSignal,
  onProgress: (f: number) => void,
): Promise<{ bytes: Uint8Array; ext: string }> {
  if (stream.transport === 'dash' || stream.transport === 'hls') {
    const assembled = await fetchManifestAudio(stream.url, stream.transport, stream.format.codec, onProgress);
    const ext = probeAudioExtension(assembled.bytes, assembled.ext);
    return { bytes: assembled.bytes, ext };
  }
  const response = await fetch(proxied(stream.url), { signal, credentials: 'omit' });
  if (!response.ok || !response.body) throw new Error(`addon file HTTP ${response.status}`);
  const total = Number(response.headers.get('content-length')) || 0;
  const reader = response.body.getReader();
  const parts: Uint8Array[] = [];
  let read = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    read += value.byteLength;
    if (read > ADDON_FILE_LIMIT) throw new Error('the addon file is too large');
    if (total) onProgress(read / total);
  }
  const bytes = new Uint8Array(read);
  let at = 0;
  for (const part of parts) {
    bytes.set(part, at);
    at += part.byteLength;
  }
  const ext = probeAudioExtension(bytes, extensionFor(response.headers.get('content-type'), stream.format.codec));
  return { bytes, ext };
}

const DOWNLOADABLE_SEGMENTED_CODECS = new Set(['flac', 'alac', 'aac', 'he-aac', 'm4a', 'mp4']);

async function addonCopy(
  track: Track,
  quality: DownloadQuality,
  signal: AbortSignal,
): Promise<ResolvedAddonStream | null> {
  if (isAddonKey(track.videoId)) return streamForKey(track.videoId, { fresh: true, forDownload: true });
  if (quality === 'high' || quality === 'standard') return null;
  const stream = await addonStreamFor(
    {
      title: track.title,
      artist: track.artists.map((a) => a.name).join(', '),
      album: track.album?.name ?? null,
      durationSec: track.durationSec,
    },
    signal,
    { forDownload: true, requireLossless: quality === 'lossless' },
  );
  if (!stream) return null;
  // A segmented (DASH/HLS) copy is only assembled into a file for these codecs: anything else is left to YouTube's copy.
  if (stream.transport && !DOWNLOADABLE_SEGMENTED_CODECS.has(stream.format.codec ?? '')) return null;
  return quality === 'lossless' && isLossless(stream.format) !== true ? null : stream;
}

function baseNameOfPath(path: string, fallback: string): string {
  const file = path.split(/[/\\]/).pop() ?? '';
  const dot = file.lastIndexOf('.');
  return dot > 0 ? file.slice(0, dot) : fallback;
}

const METADATA_TIMEOUT_MS = 4_000;
const LYRICS_DOWNLOAD_TIMEOUT_MS = 12_000;
const inFlightCoverFetches = new Map<string, Promise<Awaited<ReturnType<typeof fetchTrackCover>>>>();
const inFlightLyricsFetches = new Map<string, Promise<LyricsResult | null>>();

function dedupedCoverFetch(thumbnailUrl: string | null | undefined) {
  if (!thumbnailUrl) return Promise.resolve(null);
  let pending = inFlightCoverFetches.get(thumbnailUrl);
  if (!pending) {
    pending = fetchTrackCover(thumbnailUrl)
      .catch(() => null)
      .finally(() => {
        if (inFlightCoverFetches.get(thumbnailUrl) === pending) inFlightCoverFetches.delete(thumbnailUrl);
      });
    inFlightCoverFetches.set(thumbnailUrl, pending);
  }
  return pending;
}

function mergeTrackMeta(base: Track, patch: Partial<Track> | null | undefined): Track {
  if (!patch) return base;
  return {
    ...base,
    artists: base.artists.length ? base.artists : (patch.artists?.length ? patch.artists : base.artists),
    album: base.album?.name ? base.album : (patch.album ?? base.album),
    thumbnail: base.thumbnail ?? patch.thumbnail ?? null,
    durationSec: base.durationSec || patch.durationSec || 0,
    index: base.index ?? patch.index ?? null,
  };
}

function withTimeout<T>(promise: Promise<T>, ms: number, fallback: T): Promise<T> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(fallback), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      () => {
        clearTimeout(timer);
        resolve(fallback);
      },
    );
  });
}

async function enrichTrackMetadata(track: Track): Promise<Track> {
  const np = usePlayer.getState().nowPlaying;
  let resolved =
    np && (np.videoId === track.videoId || np.aliasVideoIds?.includes(track.videoId))
      ? mergeTrackMeta(track, np)
      : track;

  if ((!resolved.album?.name || !resolved.thumbnail || !resolved.artists.length) && !isAddonKey(track.videoId)) {
    const linked = await withTimeout(fetchTrackLinks(track.videoId).catch(() => null), METADATA_TIMEOUT_MS, null);
    resolved = mergeTrackMeta(resolved, linked);
  }
  return resolved;
}

async function resolveActiveLyrics(track: Track): Promise<LyricsResult | null> {
  const key = track.videoId;
  const existing = inFlightLyricsFetches.get(key);
  if (existing) return existing;

  const job = (async () => {
    const np = usePlayer.getState().nowPlaying;
    const pickedMap = useLyricsUi.getState().picked;
    const only =
      pickedMap[track.videoId] ??
      (np && (np.videoId === track.videoId || np.aliasVideoIds?.includes(track.videoId)) ? pickedMap[np.videoId] : undefined);
    const artist = track.artists.map((a) => a.name).join(', ');
    const durationSec = track.durationSec || (np?.videoId === track.videoId ? np.durationSec : 0);

    const attemptLookup = () =>
      withTimeout(
        lookupLyrics(
          {
            videoId: track.videoId,
            title: track.title,
            artist,
            durationMs: Math.round((durationSec || 0) * 1000),
            album: track.album?.name ?? null,
          },
          { ...(only && { only }), ignoreLocal: true },
        ).catch(() => null),
        LYRICS_DOWNLOAD_TIMEOUT_MS,
        null,
      );

    const first = await attemptLookup();
    if (first?.lines.length) return first;
    // One calm retry on transient empty/timeout.
    return attemptLookup();
  })().finally(() => {
    if (inFlightLyricsFetches.get(key) === job) inFlightLyricsFetches.delete(key);
  });

  inFlightLyricsFetches.set(key, job);
  return job;
}

async function saveResolvedLyrics(
  track: Track,
  lyrics: LyricsResult | null,
  savedPath: string,
  fallbackName: string,
): Promise<'ttml' | 'lrc' | null> {
  const saveLyrics = desktop?.downloads?.saveLyrics;
  if (!saveLyrics || !lyrics || !lyrics.lines.length) return null;
  const baseName = baseNameOfPath(savedPath, fallbackName);
  const useTtml = lyrics.rawFormat === 'ttml' || (!lyrics.lrc && Boolean(lyrics.ttml));
  const primaryExt: 'ttml' | 'lrc' = useTtml ? 'ttml' : 'lrc';
  let savedAny: 'ttml' | 'lrc' | null = null;

  try {
    if (useTtml && lyrics.ttml.trim()) {
      const ttmlPath = await saveLyrics(baseName, 'ttml', lyrics.ttml);
      if (ttmlPath) {
        savedAny = 'ttml';
        trackLog.i(`download: saved lyrics (${lyrics.label}, .ttml)`, track.videoId);
      }
      // Also write standard .lrc sidecar when lines exist so LRC files are always available.
      const lrcText = lyrics.lrc?.trim() || writeLrc(lyrics.lines);
      if (lrcText.trim()) {
        await saveLyrics(baseName, 'lrc', lrcText).catch(() => null);
      }
    } else {
      const content = lyrics.lrc?.trim() || writeLrc(lyrics.lines);
      if (content.trim()) {
        const lyricsPath = await saveLyrics(baseName, 'lrc', content);
        if (lyricsPath) {
          savedAny = 'lrc';
          trackLog.i(`download: saved lyrics (${lyrics.label}, .lrc)`, track.videoId);
        }
      }
    }
  } catch (error) {
    trackLog.w(`download: lyrics sidecar skipped (${primaryExt}): ${String(error)}`, track.videoId);
  }
  return savedAny;
}

async function saveCoverThumbnailSidecar(
  track: Track,
  cover: Awaited<ReturnType<typeof fetchTrackCover>>,
  savedPath: string,
  fallbackName: string,
): Promise<void> {
  const saveThumb = desktop?.downloads?.saveThumbnail;
  if (!saveThumb || !cover?.bytes?.byteLength) return;
  try {
    const baseName = baseNameOfPath(savedPath, fallbackName);
    const ext: 'jpg' | 'png' = cover.isPng ? 'png' : 'jpg';
    const thumbPath = await saveThumb(baseName, ext, cover.bytes);
    if (thumbPath) {
      trackLog.i(`download: saved thumbnail sidecar (.${ext})`, track.videoId);
    }
  } catch (error) {
    trackLog.w(`download: thumbnail sidecar skipped: ${String(error)}`, track.videoId);
  }
}

type ResolvedAnimatedArtSidecar =
  | { kind: 'downloaded'; art: DownloadedAnimatedArt; albumName: string | null }
  | { kind: 'existing'; ext: string };

const inFlightAlbumArt = new Map<string, Promise<DownloadedAnimatedArt | null>>();

function albumArtKey(track: Track): string | null {
  const album = track.album?.name?.trim().toLowerCase().replace(/\s+/g, ' ');
  return album || null;
}

async function resolveAnimatedArtSidecar(
  track: Track,
  signal: AbortSignal,
): Promise<ResolvedAnimatedArtSidecar | null> {
  const albumName = track.album?.name?.trim() || null;
  const artist = track.artists.map((a) => a.name).join(', ');

  // Reuse an already-saved album (or single) animated cover on disk before downloading again.
  const existing = await desktop?.downloads
    ?.findAnimatedArt?.({ songPath: null, title: track.title, artist, album: albumName })
    .catch(() => null);
  if (existing) return { kind: 'existing', ext: existing.ext };
  if (signal.aborted) return null;

  const key = albumArtKey(track);
  if (key) {
    let pending = inFlightAlbumArt.get(key);
    if (!pending) {
      pending = downloadAnimatedSongArt(track, signal).finally(() => {
        if (inFlightAlbumArt.get(key) === pending) inFlightAlbumArt.delete(key);
      });
      inFlightAlbumArt.set(key, pending);
    }
    const art = await pending;
    return art ? { kind: 'downloaded', art, albumName } : null;
  }

  const art = await downloadAnimatedSongArt(track, signal);
  return art ? { kind: 'downloaded', art, albumName: null } : null;
}

async function saveAnimatedArtSidecar(
  track: Track,
  resolved: ResolvedAnimatedArtSidecar | null,
  savedPath: string,
  fallbackName: string,
): Promise<string | null> {
  if (!resolved) return null;
  if (resolved.kind === 'existing') return resolved.ext;

  const saveArt = desktop?.downloads?.saveAnimatedArt;
  const { art, albumName } = resolved;
  if (!saveArt || !art.bytes.byteLength) return null;
  try {
    const artist = track.artists.map((a) => a.name).join(', ');
    if (albumName) {
      // Another concurrent download for the same album may have finished writing first.
      const existing = await desktop?.downloads
        ?.findAnimatedArt?.({ songPath: null, title: track.title, artist, album: albumName })
        .catch(() => null);
      if (existing) return existing.ext;
    }

    const baseName = albumName
      ? (artist ? `${artist} - ${albumName}` : albumName)
      : baseNameOfPath(savedPath, fallbackName);
    const bytes = tagAudioFile(art.bytes, art.ext, {
      title: albumName || track.title,
      artist,
      album: albumName,
      albumArtist: artist || null,
    });
    const savedArtPath = await saveArt(baseName, art.ext, bytes);
    if (savedArtPath) {
      trackLog.i(`download: saved animated art (.${art.ext})`, track.videoId);
      void queryClient.invalidateQueries({ queryKey: ['apple', 'motion'] });
      return art.ext;
    }
  } catch (error) {
    trackLog.w(`download: animated art skipped: ${String(error)}`, track.videoId);
  }
  return null;
}

async function save(
  name: string,
  ext: string,
  bytes: Uint8Array,
  track: Track,
  lyrics: LyricsResult | null,
  cover: Awaited<ReturnType<typeof fetchTrackCover>>,
  animatedArt: ResolvedAnimatedArtSidecar | null,
  silent = false,
): Promise<void> {
  const now = Date.now();
  if (desktop?.downloads) {
    // Commit and verify the audio file FIRST before saving any optional sidecar assets.
    const path = await desktop.downloads.save(name, ext, bytes);
    if (!path) throw new Error('the app refused the file');
    const [lyricsExt, animatedArtExt] = await Promise.all([
      saveResolvedLyrics(track, lyrics, path, name),
      saveAnimatedArtSidecar(track, animatedArt, path, name),
      saveCoverThumbnailSidecar(track, cover, path, name),
    ]);
    const fileName = path.split(/[/\\]/).pop() ?? `${name}.${ext}`;
    const localCoverUrl =
      cover?.bytes?.byteLength
        ? `bitchord-cover://track/${encodeURIComponent(fileName)}`
        : track.thumbnail;
    setDownloadedEntry(track.videoId, path, {
      track: { ...track, thumbnail: localCoverUrl },
      ext,
      sizeBytes: bytes.byteLength,
      downloadedAt: now,
      lyricsExt,
      animatedArtExt,
    });
    if (!silent) {
      toast(`Downloaded “${name}”`, { label: 'Show', run: () => void desktop!.downloads!.reveal(path) }, 5000);
    }
    return;
  }
  const url = URL.createObjectURL(new Blob([bytes as BlobPart]));
  const link = document.createElement('a');
  link.href = url;
  link.download = `${name}.${ext}`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
  setDownloadedEntry(track.videoId, link.download, {
    track,
    ext,
    sizeBytes: bytes.byteLength,
    downloadedAt: now,
  });
  if (!silent) toast(`Downloaded “${name}”`);
}

export interface DownloadTrackOptions {
  signal?: AbortSignal;
  silent?: boolean;
}

const STANDARD_MAX_BITRATE = 160_000;
const ANIMATED_ART_TIMEOUT_MS = 35_000;

export async function downloadTrack(track: Track, options?: DownloadTrackOptions): Promise<boolean> {
  const id = track.videoId;
  const silent = Boolean(options?.silent);
  if (options?.signal?.aborted) return false;
  if (id in useDownloads.getState().active) {
    if (!silent) toast('Already downloading');
    return false;
  }
  // Pre-flight check: verify downloads drive is connected and has enough space (no silent fallback to C:).
  if (desktop?.downloads?.checkSpace) {
    try {
      await desktop.downloads.checkSpace(5 * 1_000_000);
    } catch (spaceErr) {
      const msg = spaceErr instanceof Error ? spaceErr.message : String(spaceErr);
      setFailure(id, msg);
      if (!silent) toast(msg);
      return false;
    }
  }

  const abort = new AbortController();
  const onParentAbort = () => abort.abort();
  options?.signal?.addEventListener('abort', onParentAbort, { once: true });
  controllers.set(id, abort);
  const { quality, downloadLyrics, downloadAnimatedArt } = useDownloadSettings.getState();
  const initialArtists = track.artists.map((a) => a.name).join(', ');
  const fallbackName = initialArtists ? `${initialArtists} - ${track.title}` : track.title;
  setFailure(id, null);
  setProgress(id, 0, track);
  if (!silent) toast(`Downloading “${track.title}”…`);

  // Fetch metadata, cover art, optional lyrics, and optional animated art alongside audio transfer.
  // Start lyrics immediately when title & artist are already known so it never stalls behind fetchTrackLinks().
  const enrichedPromise = enrichTrackMetadata(track).catch(() => track);
  const coverPromise = track.thumbnail
    ? dedupedCoverFetch(track.thumbnail).then((c) => c ?? enrichedPromise.then((t) => dedupedCoverFetch(t.thumbnail)))
    : enrichedPromise.then((t) => dedupedCoverFetch(t.thumbnail));
  const lyricsPromise = downloadLyrics
    ? (track.title && initialArtists
        ? resolveActiveLyrics(track).then((l) => l ?? enrichedPromise.then((t) => (t !== track ? resolveActiveLyrics(t) : null)))
        : enrichedPromise.then((t) => resolveActiveLyrics(t))
      ).catch(() => null)
    : Promise.resolve(null);
  const animatedArtPromise =
    downloadAnimatedArt && desktop?.downloads?.saveAnimatedArt
      ? enrichedPromise.then((t) =>
          withTimeout(
            resolveAnimatedArtSidecar(t, abort.signal).catch((error) => {
              trackLog.w(`download: animated art failed: ${String(error)}`, id);
              return null;
            }),
            ANIMATED_ART_TIMEOUT_MS,
            null,
          ),
        )
      : Promise.resolve(null);

  try {
    let file: { bytes: Uint8Array; ext: string } | null = null;
    const stream = await addonCopy(track, quality, abort.signal).catch((error: unknown) => {
      if (abort.signal.aborted || isAddonKey(id)) throw error;
      trackLog.w(`download: addon lookup failed: ${String(error)}`, id);
      return null;
    });
    if (stream) {
      trackLog.i(`download: from ${stream.sourceName}`, id);
      file = await fetchAddonAudio(stream, abort.signal, (f) => setProgress(id, f)).catch((error: unknown) => {
        if (abort.signal.aborted || isAddonKey(id)) throw error;
        trackLog.w(`download: ${stream.sourceName} transfer failed, falling back to YouTube: ${String(error)}`, id);
        return null;
      });
    }
    if (!file) {
      if (isAddonKey(id)) throw new Error('this addon couldn’t download this track');
      if (quality === 'lossless') trackLog.i('download: no lossless copy; saving YouTube M4A', id);
      const audio = await fetchTrackAudio(id, abort.signal, {
        maxBytes: Number.POSITIVE_INFINITY,
        premium: premiumRouteActive(),
        preferM4a: true,
        allowLocal: false,
        maxBitrate: quality === 'standard' ? STANDARD_MAX_BITRATE : undefined,
        onProgress: (read, total) => total && setProgress(id, read / total),
      });
      const bytes = new Uint8Array(audio.bytes);
      file = { bytes, ext: probeAudioExtension(bytes, extensionFor(audio.mime, null)) };
    }
    setProgress(id, 1);

    const [enriched, cover, resolvedLyrics, animatedArt] = await Promise.all([
      enrichedPromise,
      coverPromise,
      lyricsPromise,
      animatedArtPromise,
    ]);
    if (abort.signal.aborted) return false;

    const artist = enriched.artists.map((a) => a.name).join(', ') || initialArtists;
    const fileName = artist ? `${artist} - ${enriched.title}` : fallbackName;
    const plainLyrics = resolvedLyrics?.lines.length
      ? (resolvedLyrics.lrc ?? writeLrc(resolvedLyrics.lines))
      : null;

    const taggedBytes = tagAudioFile(file.bytes, file.ext, {
      title: enriched.title,
      artist,
      album: enriched.album?.name ?? null,
      albumArtist: artist || null,
      trackNumber: enriched.index,
      lyrics: plainLyrics,
      cover: cover?.bytes ?? null,
      coverIsPng: cover?.isPng ?? false,
    });

    await save(fileName, file.ext, taggedBytes, enriched, resolvedLyrics, cover, animatedArt, silent);
    trackLog.i(`download: saved ${(taggedBytes.byteLength / 1048576).toFixed(1)} MB .${file.ext}`, id);
    return true;
  } catch (error) {
    if (abort.signal.aborted) {
      trackLog.i('download cancelled', id);
      return false;
    }
    const reason = error instanceof Error ? error.message : String(error);
    trackLog.e(`download failed: ${reason}`, id);
    const shortReason = reason.length > 120 ? `${reason.slice(0, 117)}…` : reason;
    setFailure(id, shortReason || 'Download failed');
    if (!silent) toast(reason.includes('does not allow downloads') ? reason : 'Couldn’t download this song');
    return false;
  } finally {
    options?.signal?.removeEventListener('abort', onParentAbort);
    controllers.delete(id);
    setProgress(id, null);
  }
}

const ALBUM_DOWNLOAD_CONCURRENCY = 2;

/**
 * Downloads all missing playable tracks of an album concurrently with batch
 * cancellation and live collection progress tracking.
 */
export async function downloadAlbum(albumId: string, albumTitle: string, tracks: Track[]): Promise<void> {
  if (collectionControllers.has(albumId) || albumId in useDownloads.getState().collections) return;

  const seen = new Set<string>();
  const unique: Track[] = [];
  for (const track of tracks) {
    if (track.unavailable || !track.videoId || seen.has(track.videoId)) continue;
    seen.add(track.videoId);
    unique.push(track);
  }
  if (!unique.length) return;

  await Promise.all(unique.map((t) => verifyDownloadedTrack(t.videoId)));

  const downloadedNow = useDownloads.getState().downloaded;
  const pending = unique.filter((t) => !(t.videoId in downloadedNow));
  if (!pending.length) {
    toast(`“${albumTitle}” is already downloaded`);
    return;
  }

  const batchAbort = new AbortController();
  const trackIds = pending.map((t) => t.videoId);
  collectionControllers.set(albumId, { abort: batchAbort, trackIds });
  setCollectionBatch(albumId, {
    albumId,
    title: albumTitle,
    total: pending.length,
    completed: 0,
    failed: 0,
    trackIds,
  });
  toast(`Downloading “${albumTitle}” (${pending.length} song${pending.length === 1 ? '' : 's'})…`);

  let nextIndex = 0;
  let completed = 0;
  let failed = 0;

  const worker = async () => {
    while (!batchAbort.signal.aborted) {
      const idx = nextIndex++;
      if (idx >= pending.length) return;
      const track = pending[idx]!;
      const alreadyDone = track.videoId in useDownloads.getState().downloaded;
      const ok = alreadyDone ? true : await downloadTrack(track, { signal: batchAbort.signal, silent: true });
      if (batchAbort.signal.aborted) return;
      if (ok) completed++;
      else failed++;
      setCollectionBatch(albumId, {
        albumId,
        title: albumTitle,
        total: pending.length,
        completed,
        failed,
        trackIds,
      });
    }
  };

  try {
    const workerCount = Math.min(ALBUM_DOWNLOAD_CONCURRENCY, pending.length);
    await Promise.all(Array.from({ length: workerCount }, () => worker()));
  } finally {
    collectionControllers.delete(albumId);
    setCollectionBatch(albumId, null);
  }

  if (batchAbort.signal.aborted) {
    toast(`Cancelled download for “${albumTitle}”`);
    return;
  }
  if (failed === 0) {
    toast(`Downloaded “${albumTitle}”`);
    return;
  }
  toast(`Downloaded ${completed} of ${pending.length} songs from “${albumTitle}”`);
}
