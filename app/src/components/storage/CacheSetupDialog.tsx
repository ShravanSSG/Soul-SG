import { useEffect, useId, useState } from 'react';
import { createPortal } from 'react-dom';
import { AlertCircle, FolderOpen, HardDrive, Loader2, X } from 'lucide-react';
import { desktop, type DriveInfoDto } from '@/desktop';
import {
  closeCacheSetupDialog,
  dismissCacheSetup,
  ensureCacheStatusLoaded,
  formatStorageBytes,
  refreshCacheDrives,
  usePlaybackCache,
} from '@/playback/cacheStore';
import { settingsUi } from '@/pages/settingsStyles';
import { toast } from '@/state/toast';

interface CacheSetupDialogProps {
  open: boolean;
  mode: 'first-run' | 'change';
  onClose: () => void;
}

export function CacheSetupDialog({ open, mode, onClose }: CacheSetupDialogProps) {
  const titleId = useId();
  const status = usePlaybackCache((s) => s.status);
  const drives = usePlaybackCache((s) => s.drives);
  const migrationProgress = usePlaybackCache((s) => s.migrationProgress);

  const [selectedPath, setSelectedPath] = useState('');
  const [loadingDrives, setLoadingDrives] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setSaving(false);
    setLoadingDrives(true);
    void refreshCacheDrives().then((list) => {
      setLoadingDrives(false);
      if (mode === 'change' && status?.cacheDir) {
        setSelectedPath(status.cacheDir);
      } else {
        const writable = list.find((d) => d.writable);
        if (writable) setSelectedPath(writable.suggestedPath);
      }
    });
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !saving) {
        e.preventDefault();
        handleCancel();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, mode]);

  if (!open) return null;

  function handleCancel() {
    if (saving) return;
    if (mode === 'first-run') {
      void dismissCacheSetup();
    } else {
      onClose();
    }
  }

  async function handleBrowse() {
    if (!desktop?.playbackCache?.pickFolder || saving) return;
    setError(null);
    try {
      const picked = await desktop.playbackCache.pickFolder(selectedPath || null);
      if (picked) setSelectedPath(picked);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleSave() {
    if (!desktop?.playbackCache?.setDir || saving) return;
    const trimmed = selectedPath.trim();
    if (!trimmed) {
      setError('Select a drive or browse to a folder first.');
      return;
    }
    setError(null);
    setSaving(true);
    try {
      const res = await desktop.playbackCache.setDir(trimmed);
      usePlaybackCache.setState({ status: res.status, loaded: true, migrationProgress: null });
      toast(
        res.migratedCount > 0
          ? `Moved ${res.migratedCount} cached song${res.migratedCount === 1 ? '' : 's'} to ${res.status.cacheDir}`
          : `Playback cache set to ${res.status.cacheDir}`,
      );
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      usePlaybackCache.setState({ migrationProgress: null });
    } finally {
      setSaving(false);
    }
  }

  function selectDrive(drive: DriveInfoDto) {
    if (!drive.writable || saving) return;
    setError(null);
    setSelectedPath(drive.suggestedPath);
  }

  return createPortal(
    <div
      className="fixed inset-0 z-(--z-modal) flex items-center justify-center bg-black/55 p-4 [backdrop-filter:blur(8px)]"
      onClick={(e) => {
        if (e.target === e.currentTarget && !saving) handleCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="flex max-h-[min(86vh,700px)] w-full max-w-[540px] animate-zoom flex-col overflow-hidden rounded-[18px] bg-[rgba(28,28,32,0.96)] text-primary shadow-[0_24px_70px_rgb(0_0_0/0.55)] ring-1 ring-white/12 [backdrop-filter:blur(24px)_saturate(180%)]"
      >
        <div className="flex items-center justify-between border-b border-white/10 px-5 py-4">
          <div>
            <h2 id={titleId} className="type-title-2-emphasized">
              {mode === 'first-run' ? 'Welcome to Soul-SG Cache' : 'Choose Cache Folder'}
            </h2>
            <p className="mt-0.5 type-callout text-secondary">
              {mode === 'first-run'
                ? 'Choose where Soul-SG should store your recently played songs.'
                : 'Select a drive or folder. Existing cached songs will be safely migrated.'}
            </p>
          </div>
          <button
            type="button"
            aria-label="Close"
            disabled={saving}
            onClick={handleCancel}
            className="grid size-7 flex-none place-items-center rounded-full bg-white/8 text-secondary transition-colors hover:bg-white/16 hover:text-primary disabled:opacity-45"
          >
            <X size={15} />
          </button>
        </div>

        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-5 py-4">
          <div>
            <p className="mb-2 type-caption-1 font-semibold uppercase tracking-[0.08em] text-secondary">
              Available Drives
            </p>
            {loadingDrives ? (
              <div className="flex items-center justify-center gap-2 rounded-[12px] bg-white/5 py-6 type-callout text-secondary">
                <Loader2 size={16} className="animate-spin" />
                Scanning drives…
              </div>
            ) : drives.length === 0 ? (
              <p className="rounded-[12px] bg-white/5 px-3.5 py-3 type-callout text-secondary">
                No drives detected. Use Browse Folder to pick a location manually.
              </p>
            ) : (
              <div className="grid gap-2">
                {drives.map((drive) => {
                  const active = selectedPath.toLowerCase().startsWith(drive.root.toLowerCase());
                  return (
                    <button
                      key={drive.root}
                      type="button"
                      disabled={!drive.writable || saving}
                      onClick={() => selectDrive(drive)}
                      className={`flex items-center gap-3 rounded-[12px] border px-3.5 py-2.5 text-left transition-colors disabled:cursor-not-allowed disabled:opacity-45 ${
                        active
                          ? 'border-key/70 bg-key/15 text-primary'
                          : 'border-white/10 bg-white/5 text-primary hover:bg-white/9'
                      }`}
                    >
                      <HardDrive size={18} className={active ? 'text-key' : 'text-secondary'} />
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className="type-body-emphasized">{drive.root}</span>
                          {drive.label && <span className="truncate type-callout text-secondary">{drive.label}</span>}
                          <span className="rounded-full bg-white/10 px-2 py-0.5 type-caption-1 text-secondary">
                            {drive.driveType}
                          </span>
                        </div>
                        <p className="type-caption-1 text-tertiary">
                          {formatStorageBytes(drive.freeBytes)} free of {formatStorageBytes(drive.totalBytes)}
                          {drive.fileSystem ? ` · ${drive.fileSystem}` : ''}
                          {!drive.writable ? ' · Read-only' : ''}
                        </p>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="flex flex-col gap-2">
            <label htmlFor="soulsg-cache-path" className="type-callout-emphasized text-secondary">
              Cache folder path
            </label>
            <div className="flex gap-2">
              <input
                id="soulsg-cache-path"
                type="text"
                value={selectedPath}
                placeholder="G:\Soul-SG-Cache"
                disabled={saving}
                onChange={(e) => {
                  setSelectedPath(e.currentTarget.value);
                  if (error) setError(null);
                }}
                className={settingsUi.inputWide}
              />
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleBrowse()}
                className={settingsUi.secondaryButton}
              >
                <span className="inline-flex items-center gap-1.5">
                  <FolderOpen size={14} />
                  Browse…
                </span>
              </button>
            </div>
            <p className="type-caption-1 text-tertiary">
              Playback cache is kept separate from your Offline Downloads folder.
            </p>
          </div>

          {migrationProgress && (
            <div className="rounded-[12px] bg-white/6 px-3.5 py-3">
              <div className="mb-1.5 flex items-center justify-between type-caption-1 text-secondary">
                <span>Migrating cached songs…</span>
                <span>
                  {migrationProgress.current} / {migrationProgress.total}
                </span>
              </div>
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/12">
                <div
                  className="h-full rounded-full bg-key transition-[width] duration-200"
                  style={{
                    width: `${
                      migrationProgress.total > 0
                        ? Math.round((migrationProgress.current / migrationProgress.total) * 100)
                        : 0
                    }%`,
                  }}
                />
              </div>
            </div>
          )}

          {error && (
            <div
              role="alert"
              className="flex items-start gap-2.5 rounded-[12px] border border-red-400/35 bg-red-500/12 px-3.5 py-2.5 type-callout text-red-100"
            >
              <AlertCircle size={16} className="mt-0.5 shrink-0 text-red-300" />
              <span className="min-w-0 leading-5">{error}</span>
            </div>
          )}
        </div>

        <div className="flex items-center justify-end gap-2.5 border-t border-white/10 px-5 py-3.5">
          <button
            type="button"
            disabled={saving}
            onClick={handleCancel}
            className={settingsUi.secondaryButton}
          >
            {mode === 'first-run' ? 'Not Now' : 'Cancel'}
          </button>
          <button
            type="button"
            disabled={saving || !selectedPath.trim()}
            onClick={() => void handleSave()}
            className={settingsUi.primaryButton}
          >
            {saving ? (
              <span className="inline-flex items-center gap-1.5">
                <Loader2 size={14} className="animate-spin" />
                {mode === 'change' ? 'Migrating…' : 'Saving…'}
              </span>
            ) : mode === 'first-run' ? (
              'Use This Folder'
            ) : (
              'Save & Move Cache'
            )}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

/** Mounted once in AppShell on desktop to display the one-time cache setup modal on first use. */
export function CacheSetupHost() {
  const open = usePlaybackCache((s) => s.setupDialogOpen);
  useEffect(() => {
    void ensureCacheStatusLoaded();
  }, []);
  return <CacheSetupDialog open={open} mode="first-run" onClose={closeCacheSetupDialog} />;
}
