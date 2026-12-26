import { useMutation, useQuery } from '@tanstack/react-query';
import type { ConnectEvent, ConnectSnapshot, SessionMessage } from '@soulsg/shared/connect';
import type { Track } from '@/data/music/types';
import type { QueueSource } from '@/playback/queue/timeline';
import { queryClient } from '@/lib/queryClient';

/**
 * The desktop app's own API (desktop/src/preload.ts), present only when
 * the site runs there. The bridge itself goes through window messages, as
 * with the extension; this is just the app's window behaviour.
 */
export interface DesktopSettings {
  /** Closing the window keeps BitChord running in the system tray (the menu bar on macOS). */
  closeToTray: boolean;
  /** Experimental Windows WASAPI Exclusive direct pass-through for external DACs / speakers. */
  bitPerfectAudio?: boolean;
  /** Specific WASAPI endpoint id, or null for automatic external output selection. */
  bitPerfectDeviceId?: string | null;
  /** When auto-selecting, only engage exclusive mode if an external DAC / speaker / headphone is active. */
  bitPerfectAutoExternalOnly?: boolean;
}

/** Bit-Perfect is Windows-only (WASAPI Exclusive). */
export type ExclusiveBackend = 'wasapi' | 'none';

export interface ExclusiveCapabilities {
  platform: string;
  osName: string;
  backend: ExclusiveBackend;
  backendLabel: string;
  decoderLabel: string;
  supported: boolean;
  reason?: string;
}

export interface ExclusiveOutputDevice {
  id: string;
  name: string;
  kind: string;
  enumerator: string;
  isDefault: boolean;
  isExternal: boolean;
  isBluetooth?: boolean;
  defaultSampleRateHz: number;
  defaultChannels: number;
  defaultBitDepth: number;
}

/** Returns true for Bluetooth audio endpoints, which always re-encode and cannot carry bit-perfect PCM. */
export function isBluetoothOutputDevice(
  device: Pick<ExclusiveOutputDevice, 'name' | 'enumerator' | 'isBluetooth'>,
): boolean {
  if (device.isBluetooth) return true;
  const enumerator = device.enumerator ?? '';
  const name = device.name ?? '';
  return /^bth/i.test(enumerator) || /bluetooth/i.test(enumerator) || /\bbluetooth\b/i.test(name) || /hands-free ag/i.test(name);
}

/** Excludes built-in/laptop speakers and Bluetooth devices from Bit-Perfect mode. */
export function isBitPerfectEligibleDevice(
  device: Pick<ExclusiveOutputDevice, 'name' | 'enumerator' | 'isExternal' | 'isBluetooth'>,
): boolean {
  return Boolean(device.isExternal) && !isBluetoothOutputDevice(device);
}

export interface ExclusiveAudioState {
  active: boolean;
  paused: boolean;
  ended: boolean;
  deviceLost: boolean;
  clockFlowing?: boolean;
  deviceId: string;
  deviceName: string;
  currentTimeSec: number;
  durationSec: number;
  sourceSampleRateHz: number;
  sourceBitDepth: number;
  sourceChannels: number;
  outputSampleRateHz: number;
  outputBitDepth: number;
  outputContainerBits: number;
  bufferFrames: number;
  latencyMs: number;
  error: string;
}

export interface ExclusiveStartResult {
  ok: boolean;
  error: string;
  fallbackReason?: string;
  state: ExclusiveAudioState;
}

export interface SavedPlayback {
  accountId: string | null;
  track: Track;
  aliasVideoIds?: string[];
  recentVideoIds?: string[];
  positionSec: number;
  durationSec: number;
  source: QueueSource | null;
  lastYtVideoId?: string | null;
  savedAt: number;
}

interface WindowControls {
  minimize(): void;
  maximize(): void;
  close(): void;
}

interface DesktopWindow {
  state(): Promise<{ maximized: boolean; fullscreen: boolean }>;
  setFullScreen(on: boolean): Promise<boolean>;
  onStateChange?(callback: (state: { maximized: boolean; fullscreen: boolean }) => void): () => void;
}

export type ThumbarAction = 'toggleShuffle' | 'previous' | 'togglePlay' | 'next' | 'cycleRepeat';
export type TrayAction =
  | 'togglePlay'
  | 'previous'
  | 'next'
  | 'toggleShuffle'
  | 'cycleRepeat'
  | 'repeatOff'
  | 'repeatAll'
  | 'repeatOne'
  | 'toggleMute'
  | 'toggleLike'
  | 'startRadio'
  | 'openArtist'
  | 'openSong';

export interface ThumbarState {
  hasTrack: boolean;
  playing: boolean;
  hasNext: boolean;
  shuffle: boolean;
  repeat: 'off' | 'all' | 'one';
}

export interface TrayState extends ThumbarState {
  muted: boolean;
  canRate: boolean;
  canRadio?: boolean;
  radioActive?: boolean;
  liked: boolean;
  title: string | null;
  artist: string | null;
  artworkUrl: string | null;
}

export interface TrayPlaylistOption {
  playlistId: string;
  title: string;
}

export type TrayRpcRequest =
  | { id: number; type: 'getPlaylists' }
  | { id: number; type: 'addToPlaylist'; playlistId: string };

export type TrayRpcResult = {
  id: number;
  ok: boolean;
  playlists?: TrayPlaylistOption[];
  error?: string;
};

export interface ListedDownloadFile {
  path: string;
  fileName: string;
  stem: string;
  ext: string;
  sizeBytes: number;
  mtimeMs: number;
  lyricsExt: 'ttml' | 'lrc' | null;
  animatedArtExt: string | null;
  title?: string | null;
  artist?: string | null;
  album?: string | null;
  durationSec?: number;
  hasCover?: boolean;
  coverUrl?: string | null;
}

interface DesktopApi {
  platform: string;
  settings: {
    get(): Promise<DesktopSettings>;
    set(change: Partial<DesktopSettings>): Promise<DesktopSettings>;
  };
  paths?: {
    root(): Promise<string>;
  };
  downloads?: {
    /** Saves into Music/BitChord/songs; the full path, or null when refused. */
    save(name: string, extension: string, bytes: Uint8Array): Promise<string | null>;
    /** Saves lyrics (`.ttml` or `.lrc`) into `<downloads>/lyrics`; the full path, or null when refused. */
    saveLyrics?(name: string, extension: 'ttml' | 'lrc', content: string): Promise<string | null>;
    /** Saves static cover thumbnail (`.jpg` or `.png`) into `<downloads>/thumbnails`. */
    saveThumbnail?(name: string, extension: 'jpg' | 'png', bytes: Uint8Array): Promise<string | null>;
    /** Fetches high-res artwork via Rust (avoids WebView2 CORS/429 blocks). */
    fetchCover?(url: string): Promise<{ mime: string; bytes: Uint8Array } | null>;
    /** Reads sidecar or embedded lyrics (`.ttml` or `.lrc`) for a downloaded track path. */
    readLyrics?(path: string): Promise<{ ext: 'ttml' | 'lrc'; content: string } | null>;
    /** Saves animated cover art (`.mp4` / `.ts`) into Music/BitChord/thumbnails; the full path, or null when refused. */
    saveAnimatedArt?(name: string, extension: string, bytes: Uint8Array): Promise<string | null>;
    /** Looks up saved animated art in Music/BitChord/thumbnails by song path, album, or title/artist. */
    findAnimatedArt?(query: {
      songPath?: string | null;
      title?: string | null;
      artist?: string | null;
      album?: string | null;
    }): Promise<{ fileName: string; ext: string; url: string } | null>;
    /** Whether a saved song file still exists on disk. */
    exists?(path: string): Promise<boolean>;
    /** Lists saved songs on disk inside Music/BitChord/songs. */
    list?(): Promise<ListedDownloadFile[]>;
    /** Removes a saved song file (and matching sidecar lyrics) from disk. */
    remove?(path: string): Promise<boolean>;
    /** Shows a saved file in the file manager (the songs folder, given null). */
    reveal(path: string | null): Promise<boolean>;
    /** Returns folder path, file count, total bytes, and drive free space for the active downloads folder. */
    stats?(): Promise<DownloadsStatsDto>;
    /** Returns full download location configuration, drive status, and warnings. */
    locationStatus?(): Promise<DownloadsLocationStatusDto>;
    /** Opens native folder picker for selecting a custom downloads directory. */
    pickFolder?(initialDir?: string | null): Promise<string | null>;
    /** Verifies drive availability and sufficient free space before starting a download. */
    checkSpace?(requiredBytes: number): Promise<void>;
    /** Changes the downloads location, optionally migrating existing downloads with SHA-256 verification. */
    setLocation?(dir: string, migrateExisting: boolean): Promise<ChangeDownloadsDirResultDto>;
    onLocationUpdated?(callback: (status: DownloadsLocationStatusDto) => void): () => void;
    onMigrationProgress?(callback: (progress: MigrationProgressDto) => void): () => void;
  };
  config?: {
    get(): Promise<Record<string, unknown>>;
    set(patch: Record<string, unknown>): Promise<Record<string, unknown>>;
  };
  playback?: {
    get(): Promise<SavedPlayback | null>;
    set(state: SavedPlayback): Promise<SavedPlayback | null>;
    saveNow(state: SavedPlayback): void;
    updateThumbar?(state: ThumbarState): void;
    onThumbarAction?(callback: (action: ThumbarAction) => void): () => void;
    updateTray?(state: TrayState): void;
    onTrayAction?(callback: (action: TrayAction) => void): () => void;
    onTrayRpc?(callback: (request: TrayRpcRequest) => void): () => void;
    sendTrayRpcResult?(result: TrayRpcResult): void;
  };
  windowControls?: WindowControls;
  window?: DesktopWindow;
  openExternal?(url: string): void;
  exclusiveAudio?: {
    supported(): Promise<boolean>;
    capabilities?(): Promise<ExclusiveCapabilities | null>;
    listDevices(): Promise<ExclusiveOutputDevice[]>;
    state(): Promise<ExclusiveAudioState | null>;
    start(options: {
      path?: string;
      url?: string;
      bytes?: Uint8Array;
      deviceId?: string | null;
      autoExternalOnly?: boolean;
      startSec?: number;
      paused?: boolean;
    }): Promise<ExclusiveStartResult | null>;
    pause(): Promise<void>;
    resume(): Promise<void>;
    seek(sec: number): Promise<void>;
    stop(): Promise<void>;
    onStateChange(callback: (state: ExclusiveAudioState) => void): () => void;
  };
  /** Software updates from the app's GitHub releases (desktop/src/updates.ts). */
  updates?: {
    snapshot(): Promise<UpdateSnapshot | null>;
    check(): Promise<UpdateSnapshot | null>;
    download(): Promise<void>;
    cancel(): Promise<void>;
    install(): Promise<boolean>;
    openRelease(): Promise<void>;
    onChange(callback: (snapshot: UpdateSnapshot) => void): () => void;
  };
  /** BitChord Connect: phones running BitChord on this network (desktop/src/connect). */
  connect?: {
    snapshot(): Promise<ConnectSnapshot | null>;
    set(change: { enabled?: boolean; name?: string | null; form?: 'laptop' | 'desktop' }): Promise<ConnectSnapshot | null>;
    pair(id: string): Promise<void>;
    cancelPairing(): Promise<void>;
    forget(id: string): Promise<void>;
    rescan(): Promise<void>;
    send(id: string, message: SessionMessage): Promise<boolean>;
    onEvent(callback: (event: ConnectEvent) => void): () => void;
  };
  /** Anonymous YouTube Music public/unlisted playlist snapshot importer (Rust backend). */
  playlistImport?: {
    preview(url: string, requestId?: string | null): Promise<ImportedPlaylistPreviewDto>;
    cancel(requestId: string): Promise<boolean>;
    save(playlist: ImportedPlaylistPreviewDto): Promise<ImportedPlaylistDto>;
    list(): Promise<ImportedPlaylistDto[]>;
    get(id: string): Promise<ImportedPlaylistDto | null>;
    remove(id: string): Promise<boolean>;
  };
  /** Native local user-created playlists (login-free, separate from imported playlists). */
  localPlaylists?: {
    list(): Promise<LocalPlaylistDto[]>;
    get(id: string): Promise<LocalPlaylistDto | null>;
    create(name: string): Promise<LocalPlaylistDto>;
    addTrack(playlistId: string, track: LocalPlaylistTrackDto): Promise<AddLocalTrackResultDto>;
    removeTrack(playlistId: string, trackKey: string): Promise<LocalPlaylistDto>;
    delete(playlistId: string): Promise<boolean>;
    onUpdated(callback: (playlists: LocalPlaylistDto[]) => void): () => void;
  };
  /** Persistent SQLite local listening History (login-free). */
  history?: {
    recordPlay(payload: HistoryRecordPayloadDto): Promise<RecordPlayResultDto>;
    savePosition(
      trackId: string,
      positionMs: number,
      durationMs: number,
      completed: boolean,
      listenedDeltaMs: number,
    ): Promise<boolean>;
    flush(): Promise<void>;
    list(
      cursor?: HistoryCursorDto | null,
      limit?: number | null,
      filter?: string | null,
      searchQuery?: string | null,
    ): Promise<HistoryPageDto>;
    remove(ids: number[]): Promise<number>;
    undoRemove(ids: number[]): Promise<number>;
    clear(resetLifetime?: boolean): Promise<void>;
    getResumePoint(trackId: string): Promise<ResumePointDto | null>;
    getContinueListening(): Promise<HistoryEntryDto | null>;
    getFilterCounts(searchQuery?: string | null): Promise<HistoryFilterCountsDto>;
    getSettings(): Promise<HistorySettingsDto>;
    setPrivateMode(enabled: boolean): Promise<HistorySettingsDto>;
    setAutoCleanup(days: number): Promise<HistorySettingsDto>;
    setReduceAnimations(enabled: boolean): Promise<HistorySettingsDto>;
    getLifetimeTotal(): Promise<number>;
    updateListeningSession(
      sessionId: string,
      trackId: string,
      dayKey: string,
      cumulativeMs: number,
      ended: boolean,
    ): Promise<ListeningSessionResultDto>;
    stats(range: '7d' | '30d' | 'all', todayDayKey: string): Promise<HistoryStatsDto>;
    exportFile(format: 'json' | 'csv'): Promise<HistoryExportResultDto | null>;
    importPickAndPreview(): Promise<HistoryImportPreviewDto | null>;
    importCommit(path: string, replace: boolean): Promise<HistoryImportResultDto>;
    onUpdated(callback: () => void): () => void;
  };
  /** Persistent Rust-managed playback cache (completely separate from Offline Downloads). */
  playbackCache?: {
    status(): Promise<CacheStatusDto>;
    listDrives(): Promise<DriveInfoDto[]>;
    pickFolder(initialDir?: string | null): Promise<string | null>;
    dismissSetup(): Promise<CacheStatusDto>;
    setDir(dir: string): Promise<ChangeCacheDirResultDto>;
    setLimitMb(limitMb: number): Promise<CacheStatusDto>;
    lookup(trackId: string): Promise<CachedTrackHitDto | null>;
    markActive(trackId: string, active: boolean): void;
    save(
      trackId: string,
      ext: string,
      title: string,
      artist: string,
      bytes: ArrayBuffer | Uint8Array,
    ): Promise<CacheEntryDto | null>;
    clear(): Promise<ClearCacheResultDto>;
    downloadFromUrl?(
      trackId: string,
      url: string,
      ext: string,
      title: string,
      artist: string,
      expectedBytes?: number | null,
    ): Promise<CacheEntryDto | null>;
    diag?(event: PlaybackDiagEvent, trackId: string, detail?: string | null): void;
    onUpdated(callback: (status: CacheStatusDto) => void): () => void;
    onMigrationProgress(callback: (progress: MigrationProgressDto) => void): () => void;
  };
}

export interface LocalPlaylistErrorDto {
  code: string;
  message: string;
}

export interface LocalPlaylistTrackDto {
  trackKey: string;
  source: string;
  videoId: string;
  title: string;
  artists: { name: string; id: string | null }[];
  album: { name: string; id: string | null } | null;
  durationSec: number | null;
  explicit: boolean;
  thumbnail: string | null;
  addedAtMs: number;
}

export interface LocalPlaylistDto {
  id: string;
  kind: 'local';
  name: string;
  createdAtMs: number;
  updatedAtMs: number;
  tracks: LocalPlaylistTrackDto[];
}

export interface AddLocalTrackResultDto {
  playlist: LocalPlaylistDto;
  added: boolean;
  duplicate: boolean;
}

export interface HistoryArtistRefDto {
  name: string;
  id: string | null;
}

export interface HistoryRecordPayloadDto {
  trackId: string;
  videoId: string;
  title: string;
  artist: string;
  artists: HistoryArtistRefDto[];
  albumName: string | null;
  albumId: string | null;
  thumbnail: string | null;
  itemKind: string;
  positionMs: number;
  durationMs: number;
  listenedMs: number;
  completed: boolean;
  source: string;
  sourceId: string | null;
  genre: string | null;
}

export interface HistoryEntryDto {
  id: number;
  trackId: string;
  videoId: string;
  title: string;
  artist: string;
  artists: HistoryArtistRefDto[];
  albumName: string | null;
  albumId: string | null;
  thumbnail: string | null;
  itemKind: string;
  playedAt: number;
  positionMs: number;
  durationMs: number;
  completed: boolean;
  playCount: number;
  source: string;
  sourceId: string | null;
  listenedMs: number;
  unavailable: boolean;
}

export interface HistoryCursorDto {
  playedAt: number;
  id: number;
}

export interface HistoryPageDto {
  items: HistoryEntryDto[];
  nextCursor: HistoryCursorDto | null;
  hasMore: boolean;
  totalCount: number;
}

export interface HistorySettingsDto {
  privateMode: boolean;
  autoCleanupDays: number;
  reduceAnimations: boolean;
}

export interface ResumePointDto {
  trackId: string;
  positionMs: number;
  durationMs: number;
  completed: boolean;
  shouldResume: boolean;
}

export interface RecordPlayResultDto {
  recorded: boolean;
  reason: string | null;
  entryId: number | null;
}

export interface HistoryFilterCountsDto {
  all: number;
  songs: number;
  albums: number;
  artists: number;
  playlists: number;
}

export interface ListeningSessionResultDto {
  recorded: boolean;
  reason: string | null;
  deltaMs: number;
  totalListenedMs: number;
}

export interface DailyListeningPointDto {
  dayKey: string;
  listenedMs: number;
}

export interface TopTrackStatDto {
  rank: number;
  trackId: string;
  videoId: string;
  title: string;
  artist: string;
  thumbnail: string | null;
  playCount: number;
  listenedMs: number;
}

export interface TopArtistStatDto {
  rank: number;
  artist: string;
  playCount: number;
  listenedMs: number;
}

export interface TopGenreStatDto {
  rank: number;
  genre: string;
  playCount: number;
  listenedMs: number;
}

export interface HistoryStatsDto {
  range: string;
  lifetimeListenedMs: number;
  periodListenedMs: number;
  qualifyingPlays: number;
  mostPlayedArtist: string | null;
  dailyStreak: number;
  dailySeries: DailyListeningPointDto[];
  topTracks: TopTrackStatDto[];
  topArtists: TopArtistStatDto[];
  topGenres: TopGenreStatDto[];
}

export interface HistoryExportResultDto {
  path: string;
  format: string;
  entryCount: number;
}

export interface HistoryImportPreviewDto {
  path: string;
  format: string;
  entryCount: number;
  playEventCount: number;
  lifetimeListenedMs: number;
  duplicateEntries: number;
}

export interface HistoryImportResultDto {
  importedEntries: number;
  skippedDuplicates: number;
  importedEvents: number;
  lifetimeListenedMs: number;
  backupPath: string | null;
}

export type PlaybackDiagEvent =
  | 'offline_download_hit'
  | 'playback_cache_hit'
  | 'remote_stream'
  | 'remote_stream_selected'
  | 'cache_schedule_requested'
  | 'cache_schedule_skipped'
  | 'cache_write_started'
  | 'cache_write_progress'
  | 'cache_write_completed'
  | 'cache_write_failed'
  | 'cache_manifest_saved'
  | 'cache_manifest_loaded'
  | 'cache_lookup_hit'
  | 'cache_lookup_miss'
  | 'cache_file_opened'
  | 'cache_file_open_failed';

export interface DownloadsLocationStatusDto {
  folderPath: string;
  defaultPath: string;
  isCustom: boolean;
  driveRoot: string | null;
  driveAvailable: boolean;
  driveTotalBytes: number;
  driveFreeBytes: number;
  fileCount: number;
  totalBytes: number;
  unavailableWarning: string | null;
  lowSpaceWarning: string | null;
}

export interface ChangeDownloadsDirResultDto {
  status: DownloadsLocationStatusDto;
  migratedCount: number;
  migratedBytes: number;
  keptInOldLocation: boolean;
  fileMapping: Record<string, string>;
}

export interface DownloadsStatsDto {
  folderPath: string;
  fileCount: number;
  totalBytes: number;
  driveFreeBytes: number;
}

export interface DriveInfoDto {
  root: string;
  label: string;
  fileSystem: string;
  driveType: string;
  totalBytes: number;
  freeBytes: number;
  writable: boolean;
  suggestedPath: string;
}

export interface CacheEntryDto {
  trackId: string;
  fileName: string;
  fileSize: number;
  ext: string;
  mime: string;
  title: string;
  artist: string;
  createdAtMs: number;
  lastAccessedMs: number;
  validated: boolean;
}

export interface CacheStatusDto {
  setupCompleted: boolean;
  setupDismissed: boolean;
  configured: boolean;
  cacheDir: string | null;
  driveRoot: string | null;
  driveAvailable: boolean;
  driveTotalBytes: number;
  driveFreeBytes: number;
  usedBytes: number;
  entryCount: number;
  limitMb: number;
  minLimitMb: number;
  maxLimitMb: number;
  stepMb: number;
  limitBytes: number;
  lowSpaceWarning: string | null;
  unavailableWarning: string | null;
}

export interface CachedTrackHitDto {
  trackId: string;
  fileName: string;
  path: string;
  url: string;
  ext: string;
  mime: string;
  fileSize: number;
  title: string;
  artist: string;
}

export interface ClearCacheResultDto {
  removedCount: number;
  freedBytes: number;
  skippedActive: number;
  failedCount: number;
}

export interface ChangeCacheDirResultDto {
  status: CacheStatusDto;
  migratedCount: number;
  migratedBytes: number;
}

export interface MigrationProgressDto {
  stage: string;
  current: number;
  total: number;
  fileName: string;
}

export interface ImportedArtistDto {
  id: string | null;
  name: string;
}

export interface ImportedAlbumDto {
  id: string | null;
  name: string;
}

export interface ImportedTrackDto {
  videoId: string;
  title: string;
  artists: ImportedArtistDto[];
  album: ImportedAlbumDto | null;
  durationSec: number | null;
  explicit: boolean;
  thumbnail: string | null;
}

export interface ImportedPlaylistPreviewDto {
  sourcePlaylistId: string;
  sourceUrl: string;
  title: string;
  creator: string | null;
  description: string | null;
  subtitle: string | null;
  meta: string | null;
  thumbnail: string | null;
  trackCount: number;
  tracks: ImportedTrackDto[];
  unavailableCount: number;
  truncated: boolean;
}

export interface ImportedPlaylistDto extends ImportedPlaylistPreviewDto {
  id: string;
  importedAt: number;
  snapshot: boolean;
}

/** A release of TeamBitChord/BitChord-PC newer than this app (desktop/src/updateRelease.ts). */
export interface AvailableUpdate {
  version: string;
  releaseUrl: string;
  notes: string | null;
  asset: { name: string; url: string; size: number | null; sha256: string | null } | null;
}

export type UpdateDownload =
  | { state: 'idle' }
  | { state: 'downloading'; fraction: number | null }
  | { state: 'ready' }
  | { state: 'failed'; message: string };

/** Where software updates stand (desktop/src/updates.ts). */
export interface UpdateSnapshot {
  currentVersion: string;
  available: AvailableUpdate | null;
  download: UpdateDownload;
  /** How Install works here: nsis (Windows), dmg (macOS), appimage or deb (Linux). */
  installKind: 'nsis' | 'dmg' | 'appimage' | 'deb';
}

export const desktop: DesktopApi | null =
  typeof window !== 'undefined' ? ((window as { bitchordDesktop?: DesktopApi }).bitchordDesktop ?? null) : null;

export const desktopSettingsKey = ['desktop', 'settings'] as const;
const settingsKey = desktopSettingsKey;
const exclusiveSupportedKey = ['desktop', 'exclusiveSupported'] as const;
const exclusiveCapabilitiesKey = ['desktop', 'exclusiveCapabilities'] as const;
export const exclusiveDevicesKey = ['desktop', 'exclusiveDevices'] as const;

/**
 * Bit-Perfect is hidden for now: Settings → Playback leaves out its section,
 * and the app reads the setting as off everywhere, so nobody is left with it
 * switched on and no way to switch it off. The saved choice is kept in the
 * desktop settings file; set this back to false to bring it all back.
 */
export const BIT_PERFECT_HIDDEN = true;

function withHiddenFeatures(settings: DesktopSettings | null): DesktopSettings | null {
  return settings && BIT_PERFECT_HIDDEN ? { ...settings, bitPerfectAudio: false } : settings;
}

const fetchDesktopSettings = async () => withHiddenFeatures(await desktop!.settings.get());

export function useDesktopSettings() {
  return useQuery({ queryKey: settingsKey, queryFn: fetchDesktopSettings, enabled: !!desktop, staleTime: Infinity });
}

export function getCachedDesktopSettings(): DesktopSettings | null {
  return queryClient.getQueryData<DesktopSettings>(settingsKey) ?? null;
}

export async function loadDesktopSettings(): Promise<DesktopSettings | null> {
  if (!desktop?.settings) return null;
  if (desktop.exclusiveAudio?.capabilities) {
    void queryClient
      .ensureQueryData({
        queryKey: exclusiveCapabilitiesKey,
        queryFn: async () => (await desktop!.exclusiveAudio!.capabilities!()) ?? fallbackExclusiveCapabilities(),
        staleTime: Infinity,
      })
      .catch(() => {});
  }
  const cached = getCachedDesktopSettings();
  if (cached) return cached;
  return queryClient.ensureQueryData({ queryKey: settingsKey, queryFn: fetchDesktopSettings, staleTime: Infinity }).catch(() => null);
}

export function useExclusiveSupported() {
  return useQuery({
    queryKey: exclusiveSupportedKey,
    queryFn: () => desktop!.exclusiveAudio!.supported(),
    enabled: Boolean(desktop?.exclusiveAudio),
    staleTime: Infinity,
  });
}

export function fallbackExclusiveCapabilities(platform = desktop?.platform ?? null): ExclusiveCapabilities {
  switch (platform) {
    case 'win32':
      return {
        platform: 'win32',
        osName: 'Windows',
        backend: 'wasapi',
        backendLabel: 'WASAPI Exclusive',
        decoderLabel: 'Windows Media Foundation (Native)',
        supported: false,
      };
    default:
      return {
        platform: platform ?? 'unknown',
        osName: platform ?? 'Desktop',
        backend: 'none',
        backendLabel: 'Native Exclusive Audio',
        decoderLabel: 'Chromium Media Engine',
        supported: false,
      };
  }
}

export function useExclusiveCapabilities() {
  return useQuery({
    queryKey: exclusiveCapabilitiesKey,
    queryFn: async () => (await desktop!.exclusiveAudio!.capabilities?.()) ?? fallbackExclusiveCapabilities(),
    enabled: Boolean(desktop?.exclusiveAudio),
    staleTime: Infinity,
  });
}

export function getCachedExclusiveCapabilities(): ExclusiveCapabilities {
  return queryClient.getQueryData<ExclusiveCapabilities>(exclusiveCapabilitiesKey) ?? fallbackExclusiveCapabilities();
}

export function useExclusiveDevices(enabled = true) {
  return useQuery({
    queryKey: exclusiveDevicesKey,
    queryFn: () => desktop!.exclusiveAudio!.listDevices(),
    enabled: Boolean(desktop?.exclusiveAudio) && enabled,
    refetchInterval: 4000,
  });
}

/** True when Bit-Perfect is enabled and at least one eligible external DAC/output is active or selected, bypassing OS mixing/Crossfade/Automix. */
export function isBitPerfectBypassActive({
  bitPerfectAudio,
  supported,
  exclusiveActive,
  deviceId,
  devices,
}: {
  bitPerfectAudio: boolean;
  supported: boolean;
  exclusiveActive: boolean;
  deviceId: string | null | undefined;
  devices: readonly ExclusiveOutputDevice[];
}): boolean {
  if (!bitPerfectAudio || !supported) return false;
  if (exclusiveActive) return true;
  const eligible = devices.filter(isBitPerfectEligibleDevice);
  return deviceId ? eligible.some((d) => d.id === deviceId) : eligible.length > 0;
}

export function useBitPerfectBypass(exclusiveActive: boolean): boolean {
  const settings = useDesktopSettings();
  const capabilities = useExclusiveCapabilities();
  const exclusiveSupported = useExclusiveSupported();
  const supported = Boolean(
    desktop?.exclusiveAudio &&
      (capabilities.data?.backend ?? 'none') !== 'none' &&
      exclusiveSupported.data,
  );
  const devices = useExclusiveDevices(supported && Boolean(settings.data?.bitPerfectAudio));
  return isBitPerfectBypassActive({
    bitPerfectAudio: Boolean(settings.data?.bitPerfectAudio),
    supported,
    exclusiveActive,
    deviceId: settings.data?.bitPerfectDeviceId ?? null,
    devices: devices.data ?? [],
  });
}

export function useSetDesktopSettings() {
  return useMutation({
    mutationFn: (change: Partial<DesktopSettings>) => desktop!.settings.set(change),
    onMutate: (change) => {
      const before = queryClient.getQueryData<DesktopSettings>(settingsKey);
      if (before) queryClient.setQueryData(settingsKey, { ...before, ...change });
      return before;
    },
    onSuccess: (settings) => queryClient.setQueryData(settingsKey, withHiddenFeatures(settings)),
    onError: (_error, _change, before) => before && queryClient.setQueryData(settingsKey, before),
  });
}
