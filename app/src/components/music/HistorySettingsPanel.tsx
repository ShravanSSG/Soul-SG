import { Download, EyeOff, Upload } from 'lucide-react';
import { useState } from 'react';
import { Dialog, DialogButton } from '@/components/Dialog';
import { desktop, type HistoryImportPreviewDto } from '@/desktop';
import {
  formatLifetimeAccessible,
  loadHistory,
  loadHistoryStats,
  loadLifetimeTotal,
  setHistoryAutoCleanup,
  setHistoryPrivateMode,
  setHistoryReduceAnimations,
  useLocalHistory,
} from '@/playback/localHistory';
import { toast } from '@/state/toast';

const CLEANUP_OPTIONS = [
  { days: 0, label: 'Off' },
  { days: 30, label: '30 days' },
  { days: 60, label: '60 days' },
  { days: 90, label: '90 days' },
  { days: 365, label: '1 year' },
];

export function HistorySettingsPanel({ reducedMotion }: { reducedMotion: boolean }) {
  const settings = useLocalHistory((s) => s.settings);
  const [busy, setBusy] = useState(false);
  const [importPreview, setImportPreview] = useState<HistoryImportPreviewDto | null>(null);

  const handleExport = async (format: 'json' | 'csv') => {
    const api = desktop?.history;
    if (!api?.exportFile || busy) return;
    setBusy(true);
    try {
      const res = await api.exportFile(format);
      if (res) {
        toast(`Exported ${res.entryCount} entries as ${res.format.toUpperCase()}`);
      }
    } catch (err) {
      const msg = err && typeof err === 'object' && 'message' in err ? String((err as { message: unknown }).message) : 'Export failed.';
      toast(msg);
    } finally {
      setBusy(false);
    }
  };

  const handlePickImport = async () => {
    const api = desktop?.history;
    if (!api?.importPickAndPreview || busy) return;
    setBusy(true);
    try {
      const preview = await api.importPickAndPreview();
      if (preview) {
        setImportPreview(preview);
      }
    } catch (err) {
      const msg = err && typeof err === 'object' && 'message' in err ? String((err as { message: unknown }).message) : 'Could not read import file.';
      toast(msg);
    } finally {
      setBusy(false);
    }
  };

  const handleCommitImport = async (replace: boolean) => {
    const api = desktop?.history;
    if (!api?.importCommit || !importPreview || busy) return;
    setBusy(true);
    const target = importPreview;
    try {
      const res = await api.importCommit(target.path, replace);
      setImportPreview(null);
      toast(
        replace
          ? `Replaced history with ${res.importedEntries} entries`
          : `Imported ${res.importedEntries} new (${res.skippedDuplicates} duplicates skipped)`,
      );
      void loadHistory();
      void loadLifetimeTotal();
      void loadHistoryStats();
    } catch (err) {
      const msg = err && typeof err === 'object' && 'message' in err ? String((err as { message: unknown }).message) : 'Import failed.';
      toast(msg);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`mx-(--body-gutter) mt-4 flex max-w-[760px] flex-col gap-4 pb-12 ${reducedMotion ? '' : 'animate-history-enter'}`}>
      <section className="glass-material artwork-stroke overflow-hidden rounded-[16px] shadow-[0_8px_28px_var(--glassMaterialShadowColor)]">
        {/* Private Mode */}
        <div className="flex items-center justify-between gap-4 px-4 py-3.5">
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <EyeOff size={15} className={settings.privateMode ? 'text-key' : 'text-secondary'} />
              <span className="type-body-emphasized text-primary">Private Mode</span>
            </div>
            <p className="mt-0.5 type-callout text-secondary">
              Pauses History entries, play counts, streaks, resume points, and Total Listening Time.
            </p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={settings.privateMode}
            className={`relative h-7 w-12 shrink-0 rounded-pill transition-colors duration-150 ${
              settings.privateMode ? 'bg-key' : 'bg-quaternary'
            }`}
            onClick={() => void setHistoryPrivateMode(!settings.privateMode)}
          >
            <span
              className={`absolute top-0.5 left-0.5 size-6 rounded-full bg-white shadow transition-transform duration-150 ${
                settings.privateMode ? 'translate-x-5' : 'translate-x-0'
              }`}
            />
          </button>
        </div>

        <div className="mx-4 h-px bg-divider" />

        {/* Automatic Cleanup */}
        <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-3.5">
          <div className="min-w-0">
            <div className="type-body-emphasized text-primary">Automatic Cleanup</div>
            <p className="mt-0.5 type-callout text-secondary">
              Removes old timeline records on startup. Lifetime Total Listening Time is preserved.
            </p>
          </div>
          <div className="inline-flex flex-wrap items-center gap-1 rounded-pill bg-quinary p-1 ring-1 ring-divider">
            {CLEANUP_OPTIONS.map((opt) => {
              const active = settings.autoCleanupDays === opt.days;
              return (
                <button
                  key={opt.days}
                  type="button"
                  className={`h-7 rounded-pill px-2.5 type-caption-2 font-semibold transition-colors duration-150 ${
                    active ? 'bg-key text-white' : 'text-secondary hover:text-primary'
                  }`}
                  onClick={() => void setHistoryAutoCleanup(opt.days)}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="mx-4 h-px bg-divider" />

        {/* Reduce Animations */}
        <div className="flex items-center justify-between gap-4 px-4 py-3.5">
          <div className="min-w-0">
            <div className="type-body-emphasized text-primary">Reduce Animations</div>
            <p className="mt-0.5 type-callout text-secondary">
              Disables count-up, stagger, FLIP, and floating animations across History.
            </p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={settings.reduceAnimations}
            className={`relative h-7 w-12 shrink-0 rounded-pill transition-colors duration-150 ${
              settings.reduceAnimations ? 'bg-key' : 'bg-quaternary'
            }`}
            onClick={() => void setHistoryReduceAnimations(!settings.reduceAnimations)}
          >
            <span
              className={`absolute top-0.5 left-0.5 size-6 rounded-full bg-white shadow transition-transform duration-150 ${
                settings.reduceAnimations ? 'translate-x-5' : 'translate-x-0'
              }`}
            />
          </button>
        </div>
      </section>

      {/* Export / Import */}
      <section className="glass-material artwork-stroke overflow-hidden rounded-[16px] px-4 py-4 shadow-[0_8px_28px_var(--glassMaterialShadowColor)]">
        <div className="type-body-emphasized text-primary">Export &amp; Import</div>
        <p className="mt-0.5 type-callout text-secondary">
          Back up or restore your History, play events, and Lifetime Listening Time locally. No credentials or tokens are ever exported.
        </p>
        <div className="mt-3.5 flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy}
            className="inline-flex h-9 items-center gap-2 rounded-pill bg-quaternary px-4 type-callout-emphasized text-primary transition-colors duration-150 hover:bg-white/20 disabled:opacity-50"
            onClick={() => void handleExport('json')}
          >
            <Download size={14} />
            <span>Export JSON</span>
          </button>
          <button
            type="button"
            disabled={busy}
            className="inline-flex h-9 items-center gap-2 rounded-pill bg-quaternary px-4 type-callout-emphasized text-primary transition-colors duration-150 hover:bg-white/20 disabled:opacity-50"
            onClick={() => void handleExport('csv')}
          >
            <Download size={14} />
            <span>Export CSV</span>
          </button>
          <button
            type="button"
            disabled={busy}
            className="inline-flex h-9 items-center gap-2 rounded-pill bg-key px-4 type-callout-emphasized text-white transition-opacity duration-150 hover:opacity-90 disabled:opacity-50"
            onClick={() => void handlePickImport()}
          >
            <Upload size={14} />
            <span>Import JSON / CSV</span>
          </button>
        </div>
      </section>

      {importPreview && (
        <Dialog
          title="Import listening history"
          description={`Found ${importPreview.entryCount} entries (${importPreview.duplicateEntries} already in history) and ${importPreview.playEventCount} play events. Total listening time in file: ${formatLifetimeAccessible(importPreview.lifetimeListenedMs)}.`}
          onClose={() => setImportPreview(null)}
          actions={
            <>
              <DialogButton tone="secondary" onClick={() => setImportPreview(null)} disabled={busy}>
                Cancel
              </DialogButton>
              <DialogButton tone="secondary" onClick={() => void handleCommitImport(true)} disabled={busy}>
                Replace (backup first)
              </DialogButton>
              <DialogButton tone="primary" onClick={() => void handleCommitImport(false)} disabled={busy}>
                Merge safely
              </DialogButton>
            </>
          }
        >
          <p className="type-callout text-secondary">
            Merging skips duplicate entries and never double-counts Lifetime Listening Time. Replacing backs up your current database to{' '}
            <code className="text-primary">history.db.pre-import.bak</code> first.
          </p>
        </Dialog>
      )}
    </div>
  );
}
