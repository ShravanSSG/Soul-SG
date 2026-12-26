import { useEffect, useId, useState } from 'react';
import { createPortal } from 'react-dom';
import { AlertCircle, AlertTriangle, FolderOpen, HardDrive, Loader2, X } from 'lucide-react';
import { desktop, type DownloadsLocationStatusDto, type DriveInfoDto, type MigrationProgressDto } from '@/desktop';
import { formatStorageBytes, refreshCacheDrives, usePlaybackCache } from '@/playback/cacheStore';
import { applyMigratedDownloadPaths, syncDownloadsWithDisk } from '@/playback/download';
import { settingsUi } from '@/pages/settingsStyles';
import { toast } from '@/state/toast';

interface DownloadLocationDialogProps {
  open: boolean;
  currentStatus: DownloadsLocationStatusDto | null;
  onClose: (updated?: DownloadsLocationStatusDto) => void;
}

export function DownloadLocationDialog({ open, currentStatus, onClose }: DownloadLocationDialogProps) {
  const titleId = useId();
  const drives = usePlaybackCache((s) => s.drives);

  const [selectedPath, setSelectedPath] = useState('');
  const [loadingDrives, setLoadingDrives] = useState(false);
  const [migrateExisting, setMigrateExisting] = useState(true);
  const [saving, setSaving] = useState(false);
  const [progress, setProgress] = useState<MigrationProgressDto | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setSaving(false);
    setProgress(null);
    setMigrateExisting((currentStatus?.fileCount ?? 0) > 0);
    setSelectedPath(currentStatus?.folderPath ?? '');
    setLoadingDrives(true);
    void refreshCacheDrives().then(() => setLoadingDrives(false));

    const unlisten = desktop?.downloads?.onMigrationProgress?.((p) => {
      setProgress(p ?? null);
    });
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !saving) {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      unlisten?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  if (!open) return null;

  const currentPath = currentStatus?.folderPath ?? '';
  const hasExistingFiles = (currentStatus?.fileCount ?? 0) > 0;
  const isDifferentPath =
    selectedPath.trim().length > 0 &&
    selectedPath.trim().toLowerCase() !== currentPath.trim().toLowerCase();

  const selectedDrive = drives.find((d) =>
    selectedPath.trim().toLowerCase().startsWith(d.root.toLowerCase()),
  );
  const requiredForMigration = migrateExisting ? (currentStatus?.totalBytes ?? 0) + 50_000_000 : 20_000_000;
  const lowSpaceOnSelected = Boolean(
    selectedDrive && isDifferentPath && selectedDrive.freeBytes < requiredForMigration,
  );

  function suggestDownloadsPath(drive: DriveInfoDto): string {
    return `${drive.root}Soul-SG-Downloads`;
  }

  function selectDrive(drive: DriveInfoDto) {
    if (!drive.writable || saving) return;
    setError(null);
    setSelectedPath(suggestDownloadsPath(drive));
  }

  async function handleBrowse() {
    if (!desktop?.downloads?.pickFolder || saving) return;
    setError(null);
    try {
      const picked = await desktop.downloads.pickFolder(selectedPath || currentPath || null);
      if (picked) setSelectedPath(picked);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleSave() {
    if (!desktop?.downloads?.setLocation || saving) return;
    const trimmed = selectedPath.trim();
    if (!trimmed) {
      setError('Select a drive or browse to a folder first.');
      return;
    }
    if (!isDifferentPath) {
      onClose();
      return;
    }
    setError(null);
    setSaving(true);
    setProgress(null);
    try {
      const shouldMigrate = hasExistingFiles && migrateExisting;
      const res = await desktop.downloads.setLocation(trimmed, shouldMigrate);
      if (shouldMigrate && res.fileMapping && Object.keys(res.fileMapping).length > 0) {
        applyMigratedDownloadPaths(res.fileMapping);
      }
      await syncDownloadsWithDisk().catch(() => {});
      if (shouldMigrate && res.migratedCount > 0) {
        toast(
          `Moved ${res.migratedCount} downloaded ${res.migratedCount === 1 ? 'song' : 'songs'} (SHA-256 verified) to ${res.status.folderPath}`,
        );
      } else {
        toast(`Downloads folder set to ${res.status.folderPath}`);
      }
      onClose(res.status);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setProgress(null);
    } finally {
      setSaving(false);
    }
  }

  return createPortal(
    <div
      className="fixed inset-0 z-(--z-modal) flex items-center justify-center bg-black/55 p-4 [backdrop-filter:blur(8px)]"
      onClick={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="flex max-h-[min(88vh,740px)] w-full max-w-[540px] animate-zoom flex-col overflow-hidden rounded-[18px] bg-[rgba(28,28,32,0.96)] text-primary shadow-[0_24px_70px_rgb(0_0_0/0.55)] ring-1 ring-white/12 [backdrop-filter:blur(24px)_saturate(180%)]"
      >
        <div className="flex items-center justify-between border-b border-white/10 px-5 py-4">
          <div>
            <h2 id={titleId} className="type-title-2-emphasized">
              Choose Downloads Folder
            </h2>
            <p className="mt-0.5 type-callout text-secondary">
              Select where Soul-SG saves offline songs, artwork, and lyrics.
            </p>
          </div>
          <button
            type="button"
            aria-label="Close"
            disabled={saving}
            onClick={() => onClose()}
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
                No drives detected. Use Browse… to pick a folder manually.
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
            <label htmlFor="soulsg-downloads-path" className="type-callout-emphasized text-secondary">
              Downloads folder path
            </label>
            <div className="flex gap-2">
              <input
                id="soulsg-downloads-path"
                type="text"
                value={selectedPath}
                placeholder={currentStatus?.defaultPath ?? 'Downloads\\Soul-SG'}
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
              Kept strictly separate from the Playback Cache folder.
            </p>
          </div>

          {hasExistingFiles && isDifferentPath && (
            <div className="rounded-[12px] border border-white/12 bg-white/5 p-3.5">
              <p className="mb-2 type-callout-emphasized text-primary">
                Existing downloads ({currentStatus!.fileCount} {currentStatus!.fileCount === 1 ? 'song' : 'songs'},{' '}
                {formatStorageBytes(currentStatus!.totalBytes)})
              </p>
              <label className="mb-2 flex cursor-pointer items-start gap-2.5 type-callout text-primary">
                <input
                  type="radio"
                  name="downloads-migrate-mode"
                  checked={migrateExisting}
                  disabled={saving}
                  onChange={() => setMigrateExisting(true)}
                  className="mt-1 accent-(--keyColor)"
                />
                <span>
                  <strong>Move existing downloads</strong>
                  <span className="block type-caption-1 text-secondary">
                    Copies files first, verifies every file with SHA-256, updates metadata, then removes originals.
                  </span>
                </span>
              </label>
              <label className="flex cursor-pointer items-start gap-2.5 type-callout text-primary">
                <input
                  type="radio"
                  name="downloads-migrate-mode"
                  checked={!migrateExisting}
                  disabled={saving}
                  onChange={() => setMigrateExisting(false)}
                  className="mt-1 accent-(--keyColor)"
                />
                <span>
                  <strong>Keep existing files in current location</strong>
                  <span className="block type-caption-1 text-secondary">
                    Only new future downloads will be saved to the selected folder.
                  </span>
                </span>
              </label>
            </div>
          )}

          {lowSpaceOnSelected && (
            <div className="flex items-start gap-2.5 rounded-[12px] border border-amber-400/35 bg-amber-500/12 px-3.5 py-2.5 type-callout text-amber-100">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-amber-300" />
              <span>
                Insufficient free space on {selectedDrive!.root} ({formatStorageBytes(selectedDrive!.freeBytes)} free).
                Choose another drive or keep existing files in their current location.
              </span>
            </div>
          )}

          {progress && (
            <div className="rounded-[12px] bg-white/6 px-3.5 py-3">
              <div className="mb-1.5 flex items-center justify-between type-caption-1 text-secondary">
                <span className="truncate pr-2">Copying &amp; verifying {progress.fileName || 'files'}…</span>
                <span className="shrink-0 tabular-nums">
                  {progress.current} / {progress.total}
                </span>
              </div>
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/12">
                <div
                  className="h-full rounded-full bg-key transition-[width] duration-200"
                  style={{
                    width: `${progress.total > 0 ? Math.round((progress.current / progress.total) * 100) : 0}%`,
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
            onClick={() => onClose()}
            className={settingsUi.secondaryButton}
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={saving || !selectedPath.trim() || lowSpaceOnSelected}
            onClick={() => void handleSave()}
            className={settingsUi.primaryButton}
          >
            {saving ? (
              <span className="inline-flex items-center gap-1.5">
                <Loader2 size={14} className="animate-spin" />
                {hasExistingFiles && migrateExisting ? 'Verifying & Moving…' : 'Saving…'}
              </span>
            ) : hasExistingFiles && isDifferentPath && migrateExisting ? (
              'Move & Save Folder'
            ) : (
              'Use This Folder'
            )}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
