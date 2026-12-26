import { useEffect, useId, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { useNavigate } from 'react-router';
import { AlertCircle, CheckCircle2, Loader2, ListMusic, X } from 'lucide-react';
import {
  cancelPlaylistPreview,
  formatPlaylistImportError,
  formatTrackCount,
  parseYouTubePlaylistUrl,
  previewYouTubePlaylist,
  saveImportedPlaylist,
  useImportedPlaylists,
  type ImportedPlaylistPreviewDto,
} from '@/data/music/importedPlaylists';
import { settingsUi } from '@/pages/settingsStyles';
import { toast } from '@/state/toast';

interface ImportPlaylistModalProps {
  open: boolean;
  onClose: () => void;
}

export function ImportPlaylistModal({ open, onClose }: ImportPlaylistModalProps) {
  const navigate = useNavigate();
  const titleId = useId();
  const inputId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const activeReqIdRef = useRef<string | null>(null);
  const mountedRef = useRef(true);

  const existingPlaylists = useImportedPlaylists((s) => s.playlists);

  const [url, setUrl] = useState('');
  const [preview, setPreview] = useState<ImportedPlaylistPreviewDto | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (activeReqIdRef.current) {
        cancelPlaylistPreview(activeReqIdRef.current);
        activeReqIdRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    if (!open) {
      if (activeReqIdRef.current) {
        cancelPlaylistPreview(activeReqIdRef.current);
        activeReqIdRef.current = null;
      }
      return;
    }
    setUrl('');
    setPreview(null);
    setPreviewing(false);
    setImporting(false);
    setError(null);
    const focusTimer = setTimeout(() => inputRef.current?.focus(), 30);
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !importing) {
        e.preventDefault();
        handleClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      clearTimeout(focusTimer);
      window.removeEventListener('keydown', onKeyDown);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  if (!open) return null;

  const alreadyImported = preview
    ? existingPlaylists.find((p) => p.sourcePlaylistId === preview.sourcePlaylistId) ?? null
    : null;

  function handleClose() {
    if (activeReqIdRef.current) {
      cancelPlaylistPreview(activeReqIdRef.current);
      activeReqIdRef.current = null;
    }
    onClose();
  }

  async function handlePreview(e?: FormEvent) {
    if (e) e.preventDefault();
    if (previewing || importing) return;

    const validated = parseYouTubePlaylistUrl(url);
    if (!validated.ok) {
      setPreview(null);
      setError(validated.error.message);
      return;
    }

    if (activeReqIdRef.current) {
      cancelPlaylistPreview(activeReqIdRef.current);
    }
    const reqId = `pl-import-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
    activeReqIdRef.current = reqId;

    setError(null);
    setPreview(null);
    setPreviewing(true);

    try {
      const result = await previewYouTubePlaylist(validated.value.sourceUrl, reqId);
      if (!mountedRef.current || activeReqIdRef.current !== reqId) return;
      setPreview(result);
    } catch (err) {
      if (!mountedRef.current || activeReqIdRef.current !== reqId) return;
      const formatted = formatPlaylistImportError(err);
      if (formatted.code !== 'cancelled') {
        setError(formatted.message);
      }
    } finally {
      if (activeReqIdRef.current === reqId) {
        activeReqIdRef.current = null;
      }
      if (mountedRef.current) {
        setPreviewing(false);
      }
    }
  }

  async function handleImport() {
    if (!preview || importing || preview.tracks.length === 0 || alreadyImported) return;
    setError(null);
    setImporting(true);
    try {
      const saved = await saveImportedPlaylist(preview);
      toast(`Imported “${saved.title}”`, {
        label: 'Open',
        run: () => navigate(`/imported/${encodeURIComponent(saved.id)}`),
      });
      handleClose();
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatPlaylistImportError(err).message);
    } finally {
      if (mountedRef.current) setImporting(false);
    }
  }

  return createPortal(
    <div
      className="fixed inset-0 z-(--z-modal) flex items-center justify-center bg-black/55 p-4 [backdrop-filter:blur(8px)]"
      onClick={(e) => {
        if (e.target === e.currentTarget && !importing) handleClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="flex max-h-[min(86vh,720px)] w-full max-w-[540px] animate-zoom flex-col overflow-hidden rounded-[18px] bg-[rgba(28,28,32,0.96)] text-primary shadow-[0_24px_70px_rgb(0_0_0/0.55)] ring-1 ring-white/12 [backdrop-filter:blur(24px)_saturate(180%)]"
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-white/10 px-5 py-4">
          <h2 id={titleId} className="type-title-2-emphasized">
            Import Playlist
          </h2>
          <button
            type="button"
            aria-label="Close"
            className="grid size-7 place-items-center rounded-full bg-white/8 text-secondary transition-colors hover:bg-white/16 hover:text-primary disabled:opacity-45"
            disabled={importing}
            onClick={handleClose}
          >
            <X size={15} />
          </button>
        </div>

        {/* Body */}
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-5 py-4">
          <form onSubmit={(e) => void handlePreview(e)} className="flex flex-col gap-2.5">
            <label htmlFor={inputId} className="type-callout-emphasized text-secondary">
              Paste your playlist URL
            </label>
            <div className="flex flex-col gap-2 sm:flex-row">
              <input
                ref={inputRef}
                id={inputId}
                type="url"
                value={url}
                placeholder="https://music.youtube.com/playlist?list=…"
                autoComplete="off"
                spellCheck={false}
                disabled={previewing || importing}
                onChange={(e) => {
                  setUrl(e.currentTarget.value);
                  if (error) setError(null);
                  if (preview) setPreview(null);
                }}
                className={settingsUi.inputWide}
              />
              <button
                type="submit"
                disabled={!url.trim() || previewing || importing}
                className={settingsUi.secondaryButton}
              >
                {previewing ? (
                  <span className="inline-flex items-center gap-1.5">
                    <Loader2 size={14} className="animate-spin" />
                    Previewing…
                  </span>
                ) : (
                  'Preview Playlist'
                )}
              </button>
            </div>
            <p className="type-caption-1 text-tertiary">
              Supports public and link-accessible unlisted YouTube Music playlists. Saved locally as a snapshot — no Google sign-in required.
            </p>
          </form>

          {error && (
            <div
              role="alert"
              className="flex items-start gap-2.5 rounded-[12px] border border-red-400/35 bg-red-500/12 px-3.5 py-2.5 type-callout text-red-100"
            >
              <AlertCircle size={16} className="mt-0.5 shrink-0 text-red-300" />
              <span className="min-w-0 leading-5">{error}</span>
            </div>
          )}

          {previewing && (
            <div className="flex flex-col items-center justify-center gap-2 rounded-[14px] bg-white/4 py-10 text-secondary">
              <Loader2 size={22} className="animate-spin text-key" />
              <p className="type-body-reduced">Fetching playlist details and tracks…</p>
            </div>
          )}

          {preview && !previewing && (
            <div className="flex min-h-0 flex-col overflow-hidden rounded-[14px] bg-white/5 ring-1 ring-white/10">
              {/* Preview header */}
              <div className="flex items-center gap-3.5 p-3.5">
                {preview.thumbnail ? (
                  <img
                    src={preview.thumbnail}
                    alt=""
                    className="size-16 flex-none rounded-[10px] object-cover shadow-[0_4px_14px_rgb(0_0_0/0.3)]"
                  />
                ) : (
                  <div className="grid size-16 flex-none place-items-center rounded-[10px] bg-quaternary text-secondary">
                    <ListMusic size={24} />
                  </div>
                )}
                <div className="min-w-0 flex-1">
                  <h3 className="truncate type-title-3-emphasized text-primary">{preview.title}</h3>
                  {preview.creator && (
                    <p className="truncate type-callout text-secondary">{preview.creator}</p>
                  )}
                  <p className="mt-0.5 type-caption-1 text-tertiary">
                    {formatTrackCount(preview.tracks.length)}
                    {preview.unavailableCount > 0
                      ? ` · ${preview.unavailableCount} unavailable skipped`
                      : ''}
                    {preview.truncated ? ' · snapshot limit reached' : ''}
                  </p>
                </div>
              </div>

              {alreadyImported && (
                <div className="mx-3.5 mb-2.5 flex items-center gap-2 rounded-[10px] bg-white/8 px-3 py-2 type-caption-1 text-secondary">
                  <CheckCircle2 size={14} className="shrink-0 text-green" />
                  <span className="min-w-0 flex-1 truncate">Already in your Soul-SG library.</span>
                  <button
                    type="button"
                    className="shrink-0 font-semibold text-key hover:underline"
                    onClick={() => {
                      navigate(`/imported/${encodeURIComponent(alreadyImported.id)}`);
                      handleClose();
                    }}
                  >
                    Open
                  </button>
                </div>
              )}

              {preview.tracks.length === 0 ? (
                <div className="border-t border-white/8 px-4 py-6 text-center type-callout text-secondary">
                  This playlist is empty or has no playable tracks to import.
                </div>
              ) : (
                <ul className="max-h-[240px] divide-y divide-white/6 overflow-y-auto border-t border-white/8">
                  {preview.tracks.map((track, idx) => (
                    <li
                      key={`${track.videoId}-${idx}`}
                      className="flex items-center gap-3 px-3.5 py-2"
                    >
                      <span className="w-5 flex-none text-right type-caption-1 text-tertiary tabular-nums">
                        {idx + 1}
                      </span>
                      <div className="min-w-0 flex-1">
                        <p className="truncate type-body-reduced text-primary">{track.title}</p>
                        {track.artists.length > 0 && (
                          <p className="truncate type-caption-1 text-secondary">
                            {track.artists.map((a) => a.name).join(', ')}
                          </p>
                        )}
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-end gap-2.5 border-t border-white/10 px-5 py-3.5">
          <button
            type="button"
            className={settingsUi.secondaryButton}
            disabled={importing}
            onClick={handleClose}
          >
            Cancel
          </button>
          <button
            type="button"
            className={settingsUi.primaryButton}
            disabled={!preview || preview.tracks.length === 0 || !!alreadyImported || importing || previewing}
            onClick={() => void handleImport()}
          >
            {importing ? (
              <span className="inline-flex items-center gap-1.5">
                <Loader2 size={14} className="animate-spin" />
                Importing…
              </span>
            ) : (
              'Import to Soul-SG'
            )}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
