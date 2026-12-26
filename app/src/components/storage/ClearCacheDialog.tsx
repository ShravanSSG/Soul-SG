import { useId } from 'react';
import { createPortal } from 'react-dom';
import { Loader2, Trash2 } from 'lucide-react';
import { formatStorageBytes } from '@/playback/cacheStore';
import { settingsUi } from '@/pages/settingsStyles';

interface ClearCacheDialogProps {
  open: boolean;
  entryCount: number;
  usedBytes: number;
  clearing: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

export function ClearCacheDialog({
  open,
  entryCount,
  usedBytes,
  clearing,
  onCancel,
  onConfirm,
}: ClearCacheDialogProps) {
  const titleId = useId();
  if (!open) return null;

  return createPortal(
    <div
      className="fixed inset-0 z-(--z-modal) flex items-center justify-center bg-black/55 p-4 [backdrop-filter:blur(8px)]"
      onClick={(e) => {
        if (e.target === e.currentTarget && !clearing) onCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="w-full max-w-[420px] animate-zoom overflow-hidden rounded-[18px] bg-[rgba(28,28,32,0.96)] p-5 text-primary shadow-[0_24px_70px_rgb(0_0_0/0.55)] ring-1 ring-white/12 [backdrop-filter:blur(24px)_saturate(180%)]"
      >
        <h2 id={titleId} className="type-title-2-emphasized">
          Clear Playback Cache?
        </h2>
        <p className="mt-2 type-body text-secondary">
          This removes <strong className="text-primary">{entryCount}</strong> cached{' '}
          {entryCount === 1 ? 'song' : 'songs'} and releases{' '}
          <strong className="text-primary">{formatStorageBytes(usedBytes)}</strong> of disk space.
          Cached songs will need to be streamed again next time you play them.
        </p>
        <p className="mt-2 type-caption-1 text-tertiary">
          Your Offline Downloads, imported playlists, and settings will not be affected.
        </p>
        <div className="mt-5 flex items-center justify-end gap-2.5">
          <button
            type="button"
            disabled={clearing}
            onClick={onCancel}
            className={settingsUi.secondaryButton}
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={clearing}
            onClick={onConfirm}
            className="inline-flex items-center gap-1.5 rounded-pill bg-red-600 px-4 py-1.5 type-body-emphasized text-white transition-opacity hover:bg-red-500 disabled:opacity-45"
          >
            {clearing ? <Loader2 size={14} className="animate-spin" /> : <Trash2 size={14} />}
            {clearing ? 'Clearing…' : 'Clear Cache'}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
