import { useEffect, useState } from 'react';
import { AlertTriangle, FolderOpen, HardDrive, Trash2 } from 'lucide-react';
import { PageHeader } from '@/components/PageHeader';
import { CacheSetupDialog } from '@/components/storage/CacheSetupDialog';
import { ClearCacheDialog } from '@/components/storage/ClearCacheDialog';
import { DownloadLocationDialog } from '@/components/storage/DownloadLocationDialog';
import { desktop, type DownloadsLocationStatusDto, type DownloadsStatsDto } from '@/desktop';
import {
  CACHE_MAX_LIMIT_MB,
  CACHE_MIN_LIMIT_MB,
  CACHE_STEP_MB,
  clampCacheLimitMb,
  ensureCacheStatusLoaded,
  formatCacheLimitMb,
  formatStorageBytes,
  setCacheLimitMb,
  usePlaybackCache,
} from '@/playback/cacheStore';
import { toast } from '@/state/toast';
import { settingsUi } from './settingsStyles';

export default function StorageSettingsPage() {
  const cacheStatus = usePlaybackCache((s) => s.status);
  const [dlStats, setDlStats] = useState<DownloadsStatsDto | null>(null);
  const [dlLocation, setDlLocation] = useState<DownloadsLocationStatusDto | null>(null);
  const [dlDialogOpen, setDlDialogOpen] = useState(false);
  const [sliderMb, setSliderMb] = useState<number>(1_000);
  const [folderDialogOpen, setFolderDialogOpen] = useState(false);
  const [clearDialogOpen, setClearDialogOpen] = useState(false);
  const [clearing, setClearing] = useState(false);

  async function refreshDownloads() {
    const [stats, loc] = await Promise.all([
      desktop?.downloads?.stats?.().catch(() => null) ?? null,
      desktop?.downloads?.locationStatus?.().catch(() => null) ?? null,
    ]);
    if (stats) setDlStats(stats);
    if (loc) setDlLocation(loc);
  }

  useEffect(() => {
    void refreshDownloads();
    void ensureCacheStatusLoaded(true).then((st) => {
      if (st) setSliderMb(clampCacheLimitMb(st.limitMb));
    });
    const unlistenLoc = desktop?.downloads?.onLocationUpdated?.((next) => {
      if (next) setDlLocation(next);
    });
    return () => unlistenLoc?.();
  }, []);

  useEffect(() => {
    if (cacheStatus) setSliderMb(clampCacheLimitMb(cacheStatus.limitMb));
  }, [cacheStatus?.limitMb]);

  const usedBytes = cacheStatus?.usedBytes ?? 0;
  const limitBytes = cacheStatus?.limitBytes ?? sliderMb * 1_000_000;
  const usagePct = limitBytes > 0 ? Math.min(100, Math.round((usedBytes / limitBytes) * 100)) : 0;

  async function handleCommitLimit(nextMb: number) {
    const clamped = clampCacheLimitMb(nextMb);
    setSliderMb(clamped);
    try {
      const updated = await setCacheLimitMb(clamped);
      if (updated) {
        toast(`Cache limit set to ${formatCacheLimitMb(updated.limitMb)}`);
      }
    } catch (err) {
      toast(err instanceof Error ? err.message : 'Couldn’t update cache limit');
    }
  }

  async function handleClearCache() {
    if (!desktop?.playbackCache?.clear || clearing) return;
    setClearing(true);
    try {
      const res = await desktop.playbackCache.clear();
      setClearDialogOpen(false);
      await ensureCacheStatusLoaded(true);
      if (res.skippedActive > 0) {
        toast(
          `Cleared ${res.removedCount} cached song${res.removedCount === 1 ? '' : 's'} (${formatStorageBytes(res.freedBytes)}). ${res.skippedActive} active track kept.`,
        );
      } else {
        toast(
          `Cleared ${res.removedCount} cached song${res.removedCount === 1 ? '' : 's'} (${formatStorageBytes(res.freedBytes)} freed)`,
        );
      }
    } catch (err) {
      toast(err instanceof Error ? err.message : 'Failed to clear cache');
    } finally {
      setClearing(false);
    }
  }

  return (
    <div className={settingsUi.centered}>
      <PageHeader title="Storage & Cache" back fallback="/settings" />
      <div className={settingsUi.body}>
        {/* A. Offline Downloads */}
        <h2 className={settingsUi.sectionHeaderFirst}>Offline Downloads</h2>
        <section className={`${settingsUi.group} mb-6`}>
          {dlLocation?.unavailableWarning && (
            <div className="mx-4 mt-4 flex items-start gap-2.5 rounded-[12px] border border-amber-400/35 bg-amber-500/12 px-3.5 py-2.5 type-callout text-amber-100">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-amber-300" />
              <span className="min-w-0 leading-5">{dlLocation.unavailableWarning}</span>
            </div>
          )}
          {dlLocation?.lowSpaceWarning && (
            <div className="mx-4 mt-4 flex items-start gap-2.5 rounded-[12px] border border-amber-400/35 bg-amber-500/12 px-3.5 py-2.5 type-callout text-amber-100">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-amber-300" />
              <span className="min-w-0 leading-5">{dlLocation.lowSpaceWarning}</span>
            </div>
          )}
          <div className={settingsUi.row}>
            <div className={settingsUi.rowText}>
              <span>Downloads folder</span>
              <span className={`${settingsUi.rowDetail} break-all`}>
                {dlLocation?.folderPath ?? dlStats?.folderPath ?? 'Downloads\\Soul-SG'}
              </span>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {desktop?.downloads?.setLocation && (
                <button
                  type="button"
                  className={settingsUi.secondaryButton}
                  onClick={() => setDlDialogOpen(true)}
                >
                  Change Folder
                </button>
              )}
              <button
                type="button"
                className={settingsUi.secondaryButton}
                onClick={() => void desktop?.downloads?.reveal?.(null)}
              >
                <span className="inline-flex items-center gap-1.5">
                  <FolderOpen size={14} />
                  Open Folder
                </span>
              </button>
            </div>
          </div>
          {dlLocation && (
            <div className={settingsUi.row}>
              <span className="flex items-center gap-2">
                <HardDrive size={16} className="text-secondary" />
                Selected drive
              </span>
              <span className={settingsUi.value}>
                {dlLocation.driveRoot ?? 'Unknown'}
                {dlLocation.driveAvailable
                  ? ` · ${formatStorageBytes(dlLocation.driveFreeBytes)} free of ${formatStorageBytes(dlLocation.driveTotalBytes)}`
                  : ' · Disconnected'}
              </span>
            </div>
          )}
          <div className={settingsUi.row}>
            <span className={settingsUi.rowLabel}>Downloaded songs</span>
            <span className={settingsUi.value}>{dlLocation?.fileCount ?? dlStats?.fileCount ?? 0}</span>
          </div>
          <div className={settingsUi.row}>
            <span className={settingsUi.rowLabel}>Total storage used</span>
            <span className={settingsUi.value}>{formatStorageBytes(dlLocation?.totalBytes ?? dlStats?.totalBytes ?? 0)}</span>
          </div>
        </section>

        {/* B. Playback Cache */}
        <h2 className={settingsUi.sectionHeader}>Playback Cache</h2>
        <section className={settingsUi.group}>
          {cacheStatus?.unavailableWarning && (
            <div className="mx-4 mt-4 flex items-start gap-2.5 rounded-[12px] border border-amber-400/35 bg-amber-500/12 px-3.5 py-2.5 type-callout text-amber-100">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-amber-300" />
              <span className="min-w-0 leading-5">{cacheStatus.unavailableWarning}</span>
            </div>
          )}

          <div className={settingsUi.row}>
            <div className={settingsUi.rowText}>
              <span>Cache folder</span>
              <span className={`${settingsUi.rowDetail} break-all`}>
                {cacheStatus?.cacheDir ?? 'Not configured yet'}
              </span>
            </div>
            <button
              type="button"
              className={cacheStatus?.configured ? settingsUi.secondaryButton : settingsUi.primaryButton}
              onClick={() => setFolderDialogOpen(true)}
            >
              {cacheStatus?.configured ? 'Change Folder' : 'Setup Cache Location'}
            </button>
          </div>

          {cacheStatus?.configured && (
            <div className={settingsUi.row}>
              <span className="flex items-center gap-2">
                <HardDrive size={16} className="text-secondary" />
                Selected drive
              </span>
              <span className={settingsUi.value}>
                {cacheStatus.driveRoot ?? 'Unknown'}
                {cacheStatus.driveAvailable
                  ? ` · ${formatStorageBytes(cacheStatus.driveFreeBytes)} free`
                  : ' · Disconnected'}
              </span>
            </div>
          )}

          {/* Usage Progress Bar */}
          <div className="px-4 py-[14px] hairline-[16px]">
            <div className="mb-2 flex items-center justify-between gap-3">
              <span className="type-title-3">Cache usage</span>
              <span className="type-body-reduced text-secondary tabular-nums">
                {formatStorageBytes(usedBytes)} / {formatCacheLimitMb(sliderMb)} used
              </span>
            </div>
            <div className="h-2 w-full overflow-hidden rounded-full bg-white/10">
              <div
                className="h-full rounded-full bg-key transition-[width] duration-300"
                style={{ width: `${usagePct}%` }}
                aria-label="Cache usage progress"
              />
            </div>
            <p className="mt-2 type-caption-1 text-tertiary">
              {cacheStatus?.entryCount ?? 0} cached {(cacheStatus?.entryCount ?? 0) === 1 ? 'song' : 'songs'} ·
              Automatically evicts least recently played tracks when full.
            </p>
          </div>

          {/* Fixed Cache Size Slider: 500 MB – 5 GB, step 100 MB */}
          <div className="px-4 py-[14px] hairline-[16px]">
            <div className="mb-2 flex items-center justify-between gap-3">
              <label htmlFor="soulsg-cache-limit-slider" className="type-title-3">
                Maximum cache size
              </label>
              <span className="type-body-emphasized text-primary tabular-nums">
                {formatCacheLimitMb(sliderMb)}
              </span>
            </div>
            <input
              id="soulsg-cache-limit-slider"
              type="range"
              min={CACHE_MIN_LIMIT_MB}
              max={CACHE_MAX_LIMIT_MB}
              step={CACHE_STEP_MB}
              value={sliderMb}
              onChange={(e) => setSliderMb(clampCacheLimitMb(Number(e.currentTarget.value)))}
              onMouseUp={(e) => void handleCommitLimit(Number(e.currentTarget.value))}
              onTouchEnd={(e) => void handleCommitLimit(Number(e.currentTarget.value))}
              onKeyUp={(e) => void handleCommitLimit(Number(e.currentTarget.value))}
              className="w-full cursor-pointer accent-(--keyColor)"
            />
            <div className="mt-1 flex justify-between type-caption-1 text-tertiary tabular-nums">
              <span>500 MB</span>
              <span>1 GB</span>
              <span>3 GB</span>
              <span>5 GB</span>
            </div>
            {cacheStatus?.lowSpaceWarning && (
              <div className="mt-2.5 flex items-start gap-2 rounded-[10px] border border-amber-400/35 bg-amber-500/12 px-3 py-2 type-caption-1 text-amber-100">
                <AlertTriangle size={14} className="mt-0.5 shrink-0 text-amber-300" />
                <span>{cacheStatus.lowSpaceWarning}</span>
              </div>
            )}
          </div>

          {/* Clear Cache */}
          <div className={settingsUi.row}>
            <div className={settingsUi.rowText}>
              <span>Clear Playback Cache</span>
              <span className={settingsUi.rowDetail}>
                Deletes cached audio only. Offline Downloads are never removed.
              </span>
            </div>
            <button
              type="button"
              disabled={!cacheStatus?.configured || (cacheStatus?.entryCount ?? 0) === 0}
              onClick={() => setClearDialogOpen(true)}
              className={settingsUi.secondaryButton}
            >
              <span className="inline-flex items-center gap-1.5">
                <Trash2 size={14} />
                Clear Cache
              </span>
            </button>
          </div>
        </section>

        <p className={settingsUi.footer}>
          Offline Downloads and Playback Cache are completely separate. Clearing the cache never deletes your downloaded songs, imported playlists, or settings.
        </p>
      </div>

      <DownloadLocationDialog
        open={dlDialogOpen}
        currentStatus={dlLocation}
        onClose={(updated) => {
          setDlDialogOpen(false);
          if (updated) setDlLocation(updated);
          void refreshDownloads();
        }}
      />
      <CacheSetupDialog
        open={folderDialogOpen}
        mode={cacheStatus?.configured ? 'change' : 'first-run'}
        onClose={() => {
          setFolderDialogOpen(false);
          void ensureCacheStatusLoaded(true);
        }}
      />
      <ClearCacheDialog
        open={clearDialogOpen}
        entryCount={cacheStatus?.entryCount ?? 0}
        usedBytes={usedBytes}
        clearing={clearing}
        onCancel={() => setClearDialogOpen(false)}
        onConfirm={() => void handleClearCache()}
      />
    </div>
  );
}
