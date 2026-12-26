import { BarChart3, Flame, Mic2, Music2, Play, Tag } from 'lucide-react';
import { useEffect, useMemo } from 'react';
import { Artwork } from '@/components/music/Artwork';
import { LifetimeListeningCard } from '@/components/music/LifetimeListeningCard';
import {
  formatDurationMs,
  formatLifetimeAccessible,
  formatLifetimeHm,
  loadHistoryStats,
  useLocalHistory,
} from '@/playback/localHistory';
import { usePlayer } from '@/state/player';

const RANGES: { id: '7d' | '30d' | 'all'; label: string }[] = [
  { id: '7d', label: 'Last 7 days' },
  { id: '30d', label: 'Last 30 days' },
  { id: 'all', label: 'All Time' },
];

function shortDayLabel(dayKey: string, totalDays: number): string {
  const parts = dayKey.split('-');
  if (parts.length !== 3) return dayKey;
  const d = new Date(Number(parts[0]), Number(parts[1]) - 1, Number(parts[2]));
  if (totalDays <= 7) {
    return d.toLocaleDateString(undefined, { weekday: 'short' });
  }
  return `${d.getMonth() + 1}/${d.getDate()}`;
}

export function HistoryStatsView({ reducedMotion }: { reducedMotion: boolean }) {
  const stats = useLocalHistory((s) => s.stats);
  const range = useLocalHistory((s) => s.statsRange);
  const loading = useLocalHistory((s) => s.statsLoading);
  const lifetimeMs = useLocalHistory((s) => s.lifetimeListenedMs);

  useEffect(() => {
    void loadHistoryStats(range);
  }, [range]);

  const maxDayMs = useMemo(() => {
    const series = stats?.dailySeries ?? [];
    return Math.max(1, ...series.map((p) => p.listenedMs));
  }, [stats?.dailySeries]);

  const series = stats?.dailySeries ?? [];
  const totalLabel = stats
    ? `Listening chart for ${range === '7d' ? 'last 7 days' : range === '30d' ? 'last 30 days' : 'recent 30 days'}. Total in period: ${formatLifetimeAccessible(stats.periodListenedMs)}.`
    : 'Listening chart loading';

  return (
    <div className={`mx-(--body-gutter) mt-4 flex flex-col gap-5 pb-12 ${reducedMotion ? '' : 'animate-history-enter'}`}>
      {/* Range Selector */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          className="inline-flex items-center gap-1 rounded-pill bg-quinary p-1 ring-1 ring-divider"
          role="tablist"
          aria-label="Statistics range"
        >
          {RANGES.map((r) => {
            const active = range === r.id;
            return (
              <button
                key={r.id}
                type="button"
                role="tab"
                aria-selected={active}
                className={`h-7 rounded-pill px-3 type-callout-emphasized transition-colors duration-150 ${
                  active ? 'bg-key text-white' : 'text-secondary hover:text-primary'
                }`}
                onClick={() => void loadHistoryStats(r.id)}
              >
                {r.label}
              </button>
            );
          })}
        </div>
        {loading && <span className="type-caption-2 text-tertiary">Updating…</span>}
      </div>

      {/* Summary Cards */}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <LifetimeListeningCard
          totalMs={stats?.lifetimeListenedMs ?? lifetimeMs}
          reducedMotion={reducedMotion}
          compact
        />
        <div className="glass-material artwork-stroke rounded-[14px] px-4 py-3 shadow-[0_6px_22px_var(--glassMaterialShadowColor)]">
          <div className="flex items-center gap-1.5 type-caption-2 tracking-[0.12em] text-secondary uppercase">
            <BarChart3 size={12} />
            <span>{range === '7d' ? 'Last 7 Days' : range === '30d' ? 'Last 30 Days' : 'All Time'}</span>
          </div>
          <div className="mt-1 text-[22px] leading-[26px] font-bold text-primary tabular-nums">
            {formatLifetimeHm(stats?.periodListenedMs ?? 0)}
          </div>
          <div className="type-caption-2 text-tertiary">
            {stats?.qualifyingPlays ?? 0} qualifying {(stats?.qualifyingPlays ?? 0) === 1 ? 'play' : 'plays'}
          </div>
        </div>
        <div className="glass-material artwork-stroke rounded-[14px] px-4 py-3 shadow-[0_6px_22px_var(--glassMaterialShadowColor)]">
          <div className="flex items-center gap-1.5 type-caption-2 tracking-[0.12em] text-secondary uppercase">
            <Mic2 size={12} />
            <span>Top Artist</span>
          </div>
          <div className="mt-1 truncate text-[18px] leading-[26px] font-bold text-primary">
            {stats?.mostPlayedArtist || '—'}
          </div>
          <div className="type-caption-2 text-tertiary">
            {stats?.topArtists?.[0]
              ? `${stats.topArtists[0].playCount} ${stats.topArtists[0].playCount === 1 ? 'play' : 'plays'}`
              : 'No plays yet'}
          </div>
        </div>
        <div className="glass-material artwork-stroke rounded-[14px] px-4 py-3 shadow-[0_6px_22px_var(--glassMaterialShadowColor)]">
          <div className="flex items-center gap-1.5 type-caption-2 tracking-[0.12em] text-secondary uppercase">
            <Flame size={12} />
            <span>Daily Streak</span>
          </div>
          <div className="mt-1 text-[22px] leading-[26px] font-bold text-primary tabular-nums">
            {stats?.dailyStreak ?? 0} {(stats?.dailyStreak ?? 0) === 1 ? 'day' : 'days'}
          </div>
          <div className="type-caption-2 text-tertiary">Consecutive local days</div>
        </div>
      </div>

      {/* Lightweight SVG/CSS Bar Chart */}
      <section
        className="glass-material artwork-stroke rounded-[16px] p-4 shadow-[0_8px_28px_var(--glassMaterialShadowColor)]"
        aria-label={totalLabel}
      >
        <div className="mb-4 flex items-baseline justify-between gap-3">
          <h2 className="type-title-3-emphasized text-primary">
            {range === '7d' ? 'Listening per Day (7 days)' : 'Listening per Day (30 days)'}
          </h2>
          <span className="type-caption-2 text-secondary tabular-nums">
            Peak: {formatDurationMs(maxDayMs > 1 ? maxDayMs : 0)}
          </span>
        </div>

        <div className="flex h-[150px] items-end gap-1.5" role="img" aria-label={totalLabel}>
          {series.map((point, idx) => {
            const ratio = point.listenedMs > 0 ? Math.max(0.06, point.listenedMs / maxDayMs) : 0;
            const showLabel = series.length <= 7 || idx % 5 === 0 || idx === series.length - 1;
            const delayMs = reducedMotion ? 0 : Math.min(200, idx * (series.length <= 7 ? 35 : 8));
            return (
              <div
                key={point.dayKey}
                className="group flex h-full min-w-0 flex-1 flex-col items-center justify-end gap-1.5"
                title={`${point.dayKey}: ${formatLifetimeAccessible(point.listenedMs)}`}
              >
                <div className="flex w-full flex-1 items-end">
                  <div
                    className={`w-full origin-bottom rounded-t-[6px] transition-opacity duration-150 ${
                      point.listenedMs > 0
                        ? 'bg-key/85 group-hover:bg-key'
                        : 'bg-quinary'
                    } ${reducedMotion ? '' : 'animate-history-bar-grow'}`}
                    style={{
                      height: point.listenedMs > 0 ? `${Math.round(ratio * 100)}%` : '3px',
                      animationDelay: `${delayMs}ms`,
                    }}
                  />
                </div>
                <span className="h-3.5 truncate type-caption-2 text-tertiary">
                  {showLabel ? shortDayLabel(point.dayKey, series.length) : ''}
                </span>
              </div>
            );
          })}
        </div>
      </section>

      {/* Top Tracks */}
      <section className="glass-material artwork-stroke rounded-[16px] p-4 shadow-[0_8px_28px_var(--glassMaterialShadowColor)]">
        <div className="mb-3 flex items-center gap-2">
          <Music2 size={16} className="text-key" />
          <h2 className="type-title-3-emphasized text-primary">Most Played Tracks</h2>
        </div>
        {!stats || stats.topTracks.length === 0 ? (
          <p className="py-6 text-center type-callout text-secondary">
            No qualifying plays in this period yet.
          </p>
        ) : (
          <div className="flex flex-col gap-1">
            {stats.topTracks.map((t) => (
              <div
                key={t.trackId}
                className="group flex h-[60px] cursor-pointer items-center gap-3 rounded-[10px] px-2 transition-colors duration-150 hover:bg-tracklist-hover"
                onClick={() => {
                  usePlayer.getState().playTrack(
                    {
                      videoId: t.videoId,
                      title: t.title,
                      artists: t.artist ? [{ id: null, name: t.artist }] : [],
                      album: null,
                      durationSec: null,
                      explicit: false,
                      thumbnail: t.thumbnail,
                      index: null,
                      plays: null,
                    },
                    { title: 'Top Tracks', type: 'library' },
                  );
                }}
              >
                <span className="w-5 text-center type-callout-emphasized text-tertiary tabular-nums">
                  {t.rank}
                </span>
                <div className="relative size-10 shrink-0 overflow-hidden rounded-[7px]">
                  <Artwork src={t.thumbnail} displayWidth={40} aspect={1} radius={7} />
                  <div className="absolute inset-0 grid place-items-center bg-black/45 opacity-0 transition-opacity duration-150 group-hover:opacity-100">
                    <Play size={14} className="fill-white text-white" />
                  </div>
                </div>
                <div className="min-w-0 flex-1">
                  <p className="truncate type-body-emphasized text-primary">{t.title}</p>
                  <p className="truncate type-caption-2 text-secondary">{t.artist || 'Unknown Artist'}</p>
                </div>
                <div className="text-right tabular-nums">
                  <p className="type-callout-emphasized text-primary">
                    {t.playCount} {t.playCount === 1 ? 'play' : 'plays'}
                  </p>
                  <p className="type-caption-2 text-tertiary">{formatDurationMs(t.listenedMs)}</p>
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Top Artists & Top Genres */}
      <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
        <section className="glass-material artwork-stroke rounded-[16px] p-4 shadow-[0_8px_28px_var(--glassMaterialShadowColor)]">
          <div className="mb-3 flex items-center gap-2">
            <Mic2 size={16} className="text-key" />
            <h2 className="type-title-3-emphasized text-primary">Top Artists</h2>
          </div>
          {!stats || stats.topArtists.length === 0 ? (
            <p className="py-5 text-center type-callout text-secondary">No artist statistics yet.</p>
          ) : (
            <div className="flex flex-col gap-2">
              {stats.topArtists.slice(0, 6).map((a) => (
                <div key={a.artist} className="flex items-center justify-between gap-2 px-1">
                  <div className="flex min-w-0 items-center gap-2.5">
                    <span className="w-4 type-caption-2 text-tertiary tabular-nums">{a.rank}</span>
                    <span className="truncate type-body text-primary">{a.artist}</span>
                  </div>
                  <span className="shrink-0 type-caption-2 text-secondary tabular-nums">
                    {a.playCount} {a.playCount === 1 ? 'play' : 'plays'} • {formatDurationMs(a.listenedMs)}
                  </span>
                </div>
              ))}
            </div>
          )}
        </section>

        <section className="glass-material artwork-stroke rounded-[16px] p-4 shadow-[0_8px_28px_var(--glassMaterialShadowColor)]">
          <div className="mb-3 flex items-center gap-2">
            <Tag size={16} className="text-key" />
            <h2 className="type-title-3-emphasized text-primary">Top Genres</h2>
          </div>
          {!stats || stats.topGenres.length === 0 ? (
            <p className="py-5 text-center type-callout text-secondary">
              Genre metadata is not available for recorded tracks yet.
            </p>
          ) : (
            <div className="flex flex-col gap-2">
              {stats.topGenres.slice(0, 6).map((g) => (
                <div key={g.genre} className="flex items-center justify-between gap-2 px-1">
                  <div className="flex min-w-0 items-center gap-2.5">
                    <span className="w-4 type-caption-2 text-tertiary tabular-nums">{g.rank}</span>
                    <span className="truncate type-body text-primary">{g.genre}</span>
                  </div>
                  <span className="shrink-0 type-caption-2 text-secondary tabular-nums">
                    {g.playCount} {g.playCount === 1 ? 'play' : 'plays'}
                  </span>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
