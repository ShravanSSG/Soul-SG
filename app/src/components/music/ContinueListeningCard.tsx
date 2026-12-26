import { Play } from 'lucide-react';
import { useEffect } from 'react';
import { Artwork } from '@/components/music/Artwork';
import { config } from '@/config';
import { useImportedPlaylists } from '@/data/music/importedPlaylists';
import { useLocalPlaylists } from '@/data/music/localPlaylists';
import {
  formatDurationMs,
  loadContinueListening,
  playHistoryEntry,
  shouldResumeFrom,
  useLocalHistory,
} from '@/playback/localHistory';
import { usePlayer } from '@/state/player';

/**
 * Compact Home card showing the most recently unfinished, resumable track.
 * Hides automatically when there is no valid candidate, when the local file
 * is missing, or when that track is already playing.
 */
export function ContinueListeningCard() {
  const candidate = useLocalHistory((s) => s.continueListening);
  const nowPlaying = usePlayer((s) => s.nowPlaying);
  const localPlaylists = useLocalPlaylists((s) => s.playlists);
  const importedPlaylists = useImportedPlaylists((s) => s.playlists);

  useEffect(() => {
    if (!config.desktop) return;
    void loadContinueListening();
  }, []);

  if (!config.desktop || !candidate || candidate.unavailable) return null;
  if (!shouldResumeFrom(candidate.positionMs, candidate.durationMs, candidate.completed)) return null;

  const isCurrent =
    Boolean(nowPlaying) &&
    (nowPlaying?.videoId === candidate.videoId ||
      (nowPlaying?.aliasVideoIds?.includes(candidate.videoId) ?? false));
  if (isCurrent) return null;

  const progress =
    candidate.durationMs > 0
      ? Math.min(1, Math.max(0, candidate.positionMs / candidate.durationMs))
      : 0;

  let playlistLabel: string | null = null;
  if (candidate.source === 'playlist' && candidate.sourceId) {
    playlistLabel =
      localPlaylists.find((p) => p.id === candidate.sourceId)?.name ??
      importedPlaylists.find((p) => p.id === candidate.sourceId)?.title ??
      null;
  }

  return (
    <section className="mx-(--body-gutter) mt-5 animate-history-enter" aria-label="Continue Listening">
      <div className="glass-material artwork-stroke relative flex flex-wrap items-center gap-4 overflow-hidden rounded-[14px] p-3.5 shadow-[0_8px_28px_var(--glassMaterialShadowColor)] transition-[background-color,transform] duration-150 ease-out hover:bg-quinary/90">
        <div className="size-16 shrink-0 overflow-hidden rounded-[10px]">
          <Artwork src={candidate.thumbnail} displayWidth={64} aspect={1} radius={10} />
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="type-subhead-emphasized tracking-[0.12em] text-secondary uppercase">
              Continue Listening
            </span>
            {playlistLabel && (
              <span className="truncate rounded-pill bg-quaternary px-2 py-0.5 type-caption-2 text-secondary">
                {playlistLabel}
              </span>
            )}
          </div>
          <p className="mt-1 truncate type-title-3-emphasized text-primary">{candidate.title}</p>
          <p className="truncate type-callout text-secondary">{candidate.artist || 'Unknown Artist'}</p>
          <div className="mt-2 flex items-center gap-2.5">
            <div className="h-[3px] w-full max-w-[260px] overflow-hidden rounded-pill bg-quaternary">
              <div
                className="h-full rounded-pill bg-key"
                style={{ width: `${Math.max(4, Math.round(progress * 100))}%` }}
              />
            </div>
            <span className="shrink-0 type-footnote text-secondary tabular-nums">
              {formatDurationMs(candidate.positionMs)}
              {candidate.durationMs > 0 ? ` / ${formatDurationMs(candidate.durationMs)}` : ''}
            </span>
          </div>
        </div>

        <button
          type="button"
          className="inline-flex h-9 shrink-0 items-center gap-2 rounded-pill bg-key px-4 type-callout-emphasized text-white transition-[opacity,transform] duration-120 ease-out hover:opacity-90 active:scale-[0.98]"
          onClick={() => playHistoryEntry(candidate, true)}
        >
          <Play size={14} className="fill-current" />
          <span>Resume</span>
        </button>
      </div>
    </section>
  );
}
