import { useVirtualizer } from '@tanstack/react-virtual';
import {
  AlertCircle,
  BarChart3,
  Check,
  EyeOff,
  History,
  ListPlus,
  MoreHorizontal,
  Play,
  Search,
  Settings2,
  SlidersHorizontal,
  Trash2,
  X,
} from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from 'react';
import { ConfirmDialog } from '@/components/ConfirmDialog';
import { PlayLastIcon, PlayNextIcon } from '@/components/icons/MenuIcons';
import { Menu, MenuHeader, MenuItem } from '@/components/Menu';
import { Artwork } from '@/components/music/Artwork';
import { BulkLocalPlaylistChoices, HistoryContextMenu } from '@/components/music/HistoryContextMenu';
import { HistorySettingsPanel } from '@/components/music/HistorySettingsPanel';
import { HistoryStatsView } from '@/components/music/HistoryStatsView';
import { LifetimeListeningCard } from '@/components/music/LifetimeListeningCard';
import { PlayingIndicator } from '@/components/music/PlayingIndicator';
import { useReducedMotion } from '@/data/spotify/canvas';
import { ensureImportedPlaylistsLoaded, useImportedPlaylists } from '@/data/music/importedPlaylists';
import { ensureLocalPlaylistsLoaded, useLocalPlaylists } from '@/data/music/localPlaylists';
import type { HistoryEntryDto } from '@/desktop';
import { useArtworkColor } from '@/lib/artworkColor';
import { usePageTint } from '@/lib/usePageTint';
import {
  clearAllHistory,
  computeRangeSelection,
  formatDurationMs,
  formatPlayCount,
  formatRelativeTime,
  getHighlightParts,
  groupHistoryByEntity,
  groupHistoryEntries,
  historyEntryToTrack,
  loadHistory,
  loadHistorySettings,
  loadLifetimeTotal,
  loadMoreHistory,
  playHistoryEntry,
  removeHistoryItems,
  setHistoryPrivateMode,
  setHistoryReduceAnimations,
  setHistoryScrollTop,
  shouldResumeFrom,
  undoLastRemoval,
  useLocalHistory,
  type HistoryFilter,
} from '@/playback/localHistory';
import { usePlayer } from '@/state/player';
import { toast } from '@/state/toast';

const FILTERS: { id: HistoryFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'songs', label: 'Songs' },
  { id: 'albums', label: 'Albums' },
  { id: 'artists', label: 'Artists' },
  { id: 'playlists', label: 'Playlists' },
];

const MAX_STAGGER_ROWS = 10;
const STAGGER_STEP_MS = 40;
const DELETE_ANIM_MS = 250;
const CLEAR_CASCADE_MS = 380;

type VirtualItemData =
  | { kind: 'header'; key: string; label: string; count: number }
  | { kind: 'row'; key: string; entry: HistoryEntryDto; rowOrder: number };

function HighlightText({ text, query }: { text: string; query: string }) {
  const parts = useMemo(() => getHighlightParts(text, query), [text, query]);
  if (parts.length === 1 && !parts[0]?.match) return <>{text}</>;
  return (
    <>
      {parts.map((part, idx) =>
        part.match ? (
          <mark key={idx} className="rounded-[3px] bg-key/28 px-0.5 text-inherit">
            {part.text}
          </mark>
        ) : (
          <span key={idx}>{part.text}</span>
        ),
      )}
    </>
  );
}

function isTypingTarget(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el) return false;
  return Boolean(
    el.isContentEditable ||
      (typeof el.tagName === 'string' && /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName)),
  );
}

function HistoryRow({
  entry,
  query,
  isCurrent,
  isPlaying,
  selected,
  focused,
  selectionMode,
  deleting,
  clearingDelayMs,
  staggerIndex,
  animateEnter,
  reducedMotion,
  onSelectClick,
  onDoubleClick,
  onContextMenu,
  onOpenOverflow,
  onRemove,
}: {
  entry: HistoryEntryDto;
  query: string;
  isCurrent: boolean;
  isPlaying: boolean;
  selected: boolean;
  focused: boolean;
  selectionMode: boolean;
  deleting: boolean;
  clearingDelayMs: number | null;
  staggerIndex: number;
  animateEnter: boolean;
  reducedMotion: boolean;
  onSelectClick: (e: MouseEvent<HTMLDivElement>) => void;
  onDoubleClick: () => void;
  onContextMenu: (e: MouseEvent<HTMLDivElement>) => void;
  onOpenOverflow: (anchor: HTMLButtonElement) => void;
  onRemove: () => void;
}) {
  const progress =
    entry.durationMs > 0 && !entry.completed && entry.positionMs > 10_000
      ? Math.min(1, Math.max(0, entry.positionMs / entry.durationMs))
      : 0;
  const canResume = shouldResumeFrom(entry.positionMs, entry.durationMs, entry.completed);
  const metaTail = `${formatPlayCount(entry.playCount)} • ${formatRelativeTime(entry.playedAt)}`;
  const shouldStagger = !reducedMotion && animateEnter && staggerIndex < MAX_STAGGER_ROWS;
  const enterStyle =
    !reducedMotion && clearingDelayMs !== null
      ? { animationDelay: `${clearingDelayMs}ms` }
      : shouldStagger
        ? { animationDelay: `${staggerIndex * STAGGER_STEP_MS}ms` }
        : undefined;

  return (
    <div
      role="listitem"
      aria-selected={selected}
      data-history-id={entry.id}
      style={enterStyle}
      className={`group relative flex h-[72px] items-center gap-3.5 rounded-[12px] px-2.5 transition-[background-color,transform,opacity] duration-150 ease-out select-none will-change-transform ${
        entry.unavailable
          ? 'cursor-not-allowed opacity-50'
          : 'cursor-pointer hover:bg-tracklist-hover active:scale-[0.98] active:duration-120'
      } ${selected ? 'bg-key/16 ring-1 ring-key/40' : isCurrent ? 'bg-key/10 ring-1 ring-key/25' : ''} ${
        focused && !selected ? 'ring-1 ring-white/25' : ''
      } ${
        !reducedMotion && deleting
          ? 'animate-history-row-delete pointer-events-none'
          : !reducedMotion && clearingDelayMs !== null
            ? 'animate-history-cascade-out pointer-events-none'
            : shouldStagger
              ? 'animate-history-row-in'
              : ''
      }`}
      title={
        entry.unavailable
          ? 'This local file was moved or deleted'
          : canResume
            ? `Click to resume from ${formatDurationMs(entry.positionMs)} • Double-click to play from start`
            : 'Click to play'
      }
      onClick={onSelectClick}
      onDoubleClick={(e) => {
        e.stopPropagation();
        onDoubleClick();
      }}
      onContextMenu={onContextMenu}
    >
      <div
        className={`grid size-5 shrink-0 place-items-center rounded-[6px] border transition-[opacity,transform,background-color] duration-200 ease-out ${
          selected
            ? 'border-key bg-key text-white opacity-100 animate-history-check-in'
            : selectionMode
              ? 'border-divider bg-quinary opacity-85'
              : 'border-divider bg-quinary opacity-0 scale-90 group-hover:opacity-75 group-hover:scale-100'
        }`}
        aria-hidden="true"
      >
        {selected && <Check size={12} strokeWidth={3} />}
      </div>

      <div className="relative size-14 shrink-0 overflow-hidden rounded-[10px]">
        <Artwork src={entry.thumbnail} displayWidth={56} aspect={1} radius={10} />
        {isCurrent ? (
          <div className="absolute inset-0 grid place-items-center bg-black/45">
            <PlayingIndicator playing={isPlaying} plate={false} className="text-white" />
          </div>
        ) : !entry.unavailable ? (
          <div className="absolute inset-0 grid place-items-center bg-black/45 opacity-0 transition-opacity duration-150 ease-out group-hover:opacity-100">
            <Play
              size={18}
              className="translate-x-[1px] scale-90 fill-white text-white transition-transform duration-150 ease-out group-hover:scale-100"
            />
          </div>
        ) : (
          <div className="absolute inset-0 grid place-items-center bg-black/55 text-white/90">
            <AlertCircle size={18} />
          </div>
        )}
      </div>

      <div className="min-w-0 flex-1">
        <p
          className={`truncate type-body-emphasized ${
            isCurrent ? 'text-key' : entry.unavailable ? 'text-secondary' : 'text-primary'
          }`}
        >
          <HighlightText text={entry.title} query={query} />
        </p>
        <p className="mt-0.5 truncate type-callout text-secondary">
          <HighlightText text={entry.artist || 'Unknown Artist'} query={query} />
          {entry.albumName ? (
            <>
              {' • '}
              <HighlightText text={entry.albumName} query={query} />
            </>
          ) : null}
          {` • ${metaTail}`}
        </p>
        {progress > 0 && (
          <div className="mt-2 h-[2.5px] w-full max-w-[320px] overflow-hidden rounded-pill bg-quaternary">
            <div
              className="h-full origin-left rounded-pill bg-key"
              style={{ width: `${Math.round(progress * 100)}%` }}
            />
          </div>
        )}
      </div>

      <div className="flex shrink-0 items-center gap-1.5">
        <span className="me-1.5 type-callout text-secondary tabular-nums">
          {entry.unavailable ? 'Unavailable' : formatDurationMs(entry.durationMs)}
        </span>
        <button
          type="button"
          className="grid size-8 place-items-center rounded-[8px] text-secondary opacity-0 transition-[opacity,background-color,color] duration-150 ease-out hover:bg-quaternary hover:text-primary focus-visible:opacity-100 group-hover:opacity-100"
          aria-label={`More options for ${entry.title}`}
          title="More options"
          onClick={(e) => {
            e.stopPropagation();
            onOpenOverflow(e.currentTarget);
          }}
        >
          <MoreHorizontal size={16} />
        </button>
        <button
          type="button"
          className="grid size-8 place-items-center rounded-[8px] text-secondary opacity-0 transition-[opacity,background-color,color] duration-150 ease-out hover:bg-quaternary hover:text-primary focus-visible:opacity-100 group-hover:opacity-100"
          aria-label={`Remove ${entry.title} from history`}
          title="Remove from history"
          onClick={(e) => {
            e.stopPropagation();
            onRemove();
          }}
        >
          <Trash2 size={15} />
        </button>
      </div>
    </div>
  );
}

/** Phase 3 Smart Listening History screen: native Soul-SG glass UI, synchronized GPU-only motion, virtualization. */
export default function HistoryPage() {
  const items = useLocalHistory((s) => s.items);
  const loaded = useLocalHistory((s) => s.loaded);
  const loading = useLocalHistory((s) => s.loading);
  const loadingMore = useLocalHistory((s) => s.loadingMore);
  const hasMore = useLocalHistory((s) => s.hasMore);
  const error = useLocalHistory((s) => s.error);
  const filter = useLocalHistory((s) => s.filter);
  const searchQuery = useLocalHistory((s) => s.searchQuery);
  const filterCounts = useLocalHistory((s) => s.filterCounts);
  const privateMode = useLocalHistory((s) => s.settings.privateMode);
  const appReduceAnimations = useLocalHistory((s) => s.settings.reduceAnimations);
  const lifetimeListenedMs = useLocalHistory((s) => s.lifetimeListenedMs);
  const savedScrollTop = useLocalHistory((s) => s.scrollTop);
  const systemReducedMotion = useReducedMotion();
  const reducedMotion = systemReducedMotion || appReduceAnimations;

  const localPlaylists = useLocalPlaylists((s) => s.playlists);
  const importedPlaylists = useImportedPlaylists((s) => s.playlists);
  const nowPlaying = usePlayer((s) => s.nowPlaying);
  const status = usePlayer((s) => s.status);

  const [searchDraft, setSearchDraft] = useState(searchQuery);
  const [selectedIds, setSelectedIds] = useState<number[]>([]);
  const [anchorId, setAnchorId] = useState<number | null>(null);
  const [focusedId, setFocusedId] = useState<number | null>(null);
  const [deletingIds, setDeletingIds] = useState<number[]>([]);
  const [clearingAll, setClearingAll] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const [clearResetLifetime, setClearResetLifetime] = useState(false);
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);
  const [activeView, setActiveView] = useState<'timeline' | 'stats' | 'settings'>('timeline');
  const [controlsAnchor, setControlsAnchor] = useState<HTMLButtonElement | null>(null);
  const [isStuck, setIsStuck] = useState(false);
  const [listAnimKey, setListAnimKey] = useState(0);
  const [animateInitialRows, setAnimateInitialRows] = useState(true);
  const [contextMenu, setContextMenu] = useState<{
    entry: HistoryEntryDto;
    x: number;
    y: number;
    anchorEl?: HTMLElement | null;
  } | null>(null);
  const [bulkPlaylistAnchor, setBulkPlaylistAnchor] = useState<HTMLElement | null>(null);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const listContainerRef = useRef<HTMLDivElement>(null);
  const headerBarRef = useRef<HTMLDivElement>(null);
  const largeTitleRef = useRef<HTMLHeadingElement>(null);
  const compactTitleRef = useRef<HTMLSpanElement>(null);
  const chipRefs = useRef<Record<HistoryFilter, HTMLButtonElement | null>>({
    all: null,
    songs: null,
    albums: null,
    artists: null,
    playlists: null,
  });
  const pillRef = useRef<HTMLDivElement>(null);
  const flipRectsRef = useRef<Map<number, number> | null>(null);
  const scrollRestoreDone = useRef(false);

  useEffect(() => {
    void loadHistorySettings();
    void loadLifetimeTotal();
    void ensureLocalPlaylistsLoaded();
    void ensureImportedPlaylistsLoaded();
    void loadHistory();
  }, []);

  // Stop initial stagger animation after first paint cycle so scrolling/pagination rows stay instant.
  useEffect(() => {
    if (!loaded || !animateInitialRows) return;
    const t = window.setTimeout(() => setAnimateInitialRows(false), 650);
    return () => window.clearTimeout(t);
  }, [loaded, animateInitialRows]);

  // Debounced SQLite search (resets cursor pagination automatically in loadHistory).
  useEffect(() => {
    if (searchDraft === searchQuery) return;
    const timer = window.setTimeout(() => {
      setSelectedIds([]);
      setAnchorId(null);
      setFocusedId(null);
      void loadHistory({ searchQuery: searchDraft });
    }, 250);
    return () => window.clearTimeout(timer);
  }, [searchDraft, searchQuery]);

  // Scroll-linked header title collapse + sticky glass shadow (rAF + transform/opacity only, zero re-renders per frame).
  useEffect(() => {
    const scrollEl = document.getElementById('scrollable-page');
    if (!scrollEl) return;
    let raf = 0;
    let lastStuck = false;

    const updateHeader = () => {
      raf = 0;
      const y = scrollEl.scrollTop;
      setHistoryScrollTop(y);
      const t = Math.max(0, Math.min(1, y / 56));
      if (largeTitleRef.current) {
        largeTitleRef.current.style.opacity = reducedMotion ? (t > 0.65 ? '0' : '1') : (1 - t).toFixed(3);
        largeTitleRef.current.style.transform = reducedMotion
          ? 'translate3d(0, 0, 0)'
          : `translate3d(0, ${(-t * 10).toFixed(1)}px, 0) scale(${(1 - t * 0.16).toFixed(3)})`;
      }
      if (compactTitleRef.current) {
        compactTitleRef.current.style.opacity = reducedMotion ? (t > 0.65 ? '1' : '0') : t.toFixed(3);
        compactTitleRef.current.style.transform = reducedMotion
          ? 'translate3d(0, 0, 0)'
          : `translate3d(0, ${((1 - t) * 8).toFixed(1)}px, 0)`;
      }
      const nextStuck = y > 24;
      if (nextStuck !== lastStuck) {
        lastStuck = nextStuck;
        setIsStuck(nextStuck);
      }
    };

    const onScroll = () => {
      if (!raf) raf = requestAnimationFrame(updateHeader);
    };
    updateHeader();
    scrollEl.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      if (raf) cancelAnimationFrame(raf);
      setHistoryScrollTop(scrollEl.scrollTop);
      scrollEl.removeEventListener('scroll', onScroll);
    };
  }, [reducedMotion]);

  useEffect(() => {
    if (!loaded || scrollRestoreDone.current) return;
    scrollRestoreDone.current = true;
    const scrollEl = document.getElementById('scrollable-page');
    if (scrollEl && savedScrollTop > 0) {
      requestAnimationFrame(() => {
        scrollEl.scrollTop = savedScrollTop;
      });
    }
  }, [loaded, savedScrollTop]);

  // Sliding active filter pill using GPU transform only (no width/left animation).
  const positionFilterPill = useCallback(() => {
    const activeBtn = chipRefs.current[filter];
    const pill = pillRef.current;
    if (!activeBtn || !pill) return;
    const x = activeBtn.offsetLeft;
    const w = activeBtn.offsetWidth;
    pill.style.transform = `translate3d(${x}px, 0, 0) scaleX(${Math.max(0.01, w / 100)})`;
    pill.style.opacity = '1';
  }, [filter]);

  useLayoutEffect(() => {
    positionFilterPill();
    window.addEventListener('resize', positionFilterPill);
    return () => window.removeEventListener('resize', positionFilterPill);
  }, [positionFilterPill, filterCounts, loaded]);

  const playlistNamesById = useMemo(() => {
    const m = new Map<string, string>();
    for (const p of localPlaylists) m.set(p.id, p.name);
    for (const p of importedPlaylists) m.set(p.id, p.title);
    return m;
  }, [localPlaylists, importedPlaylists]);

  const groups = useMemo(() => {
    if (filter === 'albums' || filter === 'artists' || filter === 'playlists') {
      return groupHistoryByEntity(items, filter, playlistNamesById);
    }
    return groupHistoryEntries(items);
  }, [items, filter, playlistNamesById]);

  const virtualRows = useMemo<VirtualItemData[]>(() => {
    const out: VirtualItemData[] = [];
    let rowOrder = 0;
    for (const group of groups) {
      out.push({ kind: 'header', key: `h:${group.key}`, label: group.label, count: group.items.length });
      for (const entry of group.items) {
        out.push({ kind: 'row', key: `r:${entry.id}`, entry, rowOrder: rowOrder++ });
      }
    }
    return out;
  }, [groups]);

  const orderedEntries = useMemo(() => groups.flatMap((g) => g.items), [groups]);
  const orderedIds = useMemo(() => orderedEntries.map((e) => e.id), [orderedEntries]);

  const entryById = useMemo(() => {
    const m = new Map<number, HistoryEntryDto>();
    for (const e of orderedEntries) m.set(e.id, e);
    return m;
  }, [orderedEntries]);

  const selectedEntries = useMemo(
    () => orderedEntries.filter((e) => selectedIds.includes(e.id)),
    [orderedEntries, selectedIds],
  );

  // Prune stale IDs if items disappeared via live update or delete.
  useEffect(() => {
    setSelectedIds((prev) => {
      const next = prev.filter((id) => entryById.has(id));
      return next.length === prev.length ? prev : next;
    });
  }, [entryById]);

  // FLIP post-delete vertical glide for surviving rows.
  useLayoutEffect(() => {
    const before = flipRectsRef.current;
    if (!before || reducedMotion || !listContainerRef.current) {
      flipRectsRef.current = null;
      return;
    }
    flipRectsRef.current = null;
    const nodes = listContainerRef.current.querySelectorAll<HTMLElement>('[data-history-id]');
    nodes.forEach((node) => {
      const id = Number(node.dataset.historyId);
      const prevTop = before.get(id);
      if (prevTop === undefined) return;
      const deltaY = prevTop - node.getBoundingClientRect().top;
      if (Math.abs(deltaY) < 1) return;
      node.animate(
        [
          { transform: `translate3d(0, ${deltaY}px, 0)` },
          { transform: 'translate3d(0, 0, 0)' },
        ],
        { duration: 250, easing: 'ease-out' },
      );
    });
  }, [items, reducedMotion]);

  const animatedRemove = useCallback(
    (ids: number[]) => {
      const unique = Array.from(new Set(ids));
      if (unique.length === 0) return;
      if (reducedMotion) {
        void removeHistoryItems(unique);
        return;
      }
      // Capture pre-delete row tops for FLIP glide.
      const before = new Map<number, number>();
      if (listContainerRef.current) {
        listContainerRef.current.querySelectorAll<HTMLElement>('[data-history-id]').forEach((node) => {
          before.set(Number(node.dataset.historyId), node.getBoundingClientRect().top);
        });
      }
      setDeletingIds((prev) => Array.from(new Set([...prev, ...unique])));
      window.setTimeout(() => {
        flipRectsRef.current = before;
        setDeletingIds((prev) => prev.filter((id) => !unique.includes(id)));
        void removeHistoryItems(unique);
      }, DELETE_ANIM_MS);
    },
    [reducedMotion],
  );

  const animatedClearAll = useCallback((resetLifetime: boolean) => {
    if (reducedMotion || orderedIds.length === 0) {
      void clearAllHistory(resetLifetime);
      return;
    }
    setClearingAll(true);
    window.setTimeout(() => {
      setClearingAll(false);
      void clearAllHistory(resetLifetime);
    }, CLEAR_CASCADE_MS);
  }, [orderedIds.length, reducedMotion]);

  const virtualizer = useVirtualizer({
    count: virtualRows.length,
    getScrollElement: () => document.getElementById('scrollable-page'),
    estimateSize: (index) => (virtualRows[index]?.kind === 'header' ? 40 : 74),
    getItemKey: (index) => virtualRows[index]?.key ?? index,
    overscan: 8,
  });

  const vItems = virtualizer.getVirtualItems();

  // Infinite cursor pagination as the user approaches the bottom of the virtual list.
  useEffect(() => {
    const last = vItems[vItems.length - 1];
    if (!last || !hasMore || loadingMore || loading) return;
    if (last.index >= virtualRows.length - 6) {
      void loadMoreHistory();
    }
  }, [vItems, hasMore, loadingMore, loading, virtualRows.length]);

  const handleFilterChange = useCallback(
    (next: HistoryFilter) => {
      if (next === filter) return;
      setSelectedIds([]);
      setAnchorId(null);
      setFocusedId(null);
      setListAnimKey((k) => k + 1);
      const scrollEl = document.getElementById('scrollable-page');
      if (scrollEl) scrollEl.scrollTop = 0;
      void loadHistory({ filter: next });
    },
    [filter],
  );

  const clearSelection = useCallback(() => {
    setSelectedIds([]);
    setAnchorId(null);
  }, []);

  const handleRowClick = useCallback(
    (entry: HistoryEntryDto, e: MouseEvent<HTMLDivElement>) => {
      setFocusedId(entry.id);
      if (e.shiftKey && anchorId !== null) {
        const range = computeRangeSelection(orderedIds, anchorId, entry.id);
        setSelectedIds(range);
        return;
      }
      if (e.ctrlKey || e.metaKey) {
        setAnchorId(entry.id);
        setSelectedIds((prev) =>
          prev.includes(entry.id) ? prev.filter((id) => id !== entry.id) : [...prev, entry.id],
        );
        return;
      }
      if (selectedIds.length > 0) {
        clearSelection();
      }
      playHistoryEntry(entry, true);
    },
    [anchorId, clearSelection, orderedIds, selectedIds.length],
  );

  // Scoped History keyboard shortcuts (cleaned up on unmount; respects inputs, menus, and dialogs).
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest?.('[role="menu"], [role="dialog"], [role="alertdialog"]')) return;

      const cmd = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();
      const inSearch = target === searchInputRef.current;

      if (cmd && key === 'f') {
        event.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }

      if (event.key === 'Escape') {
        if (selectedIds.length > 0) {
          event.preventDefault();
          clearSelection();
          return;
        }
        if (inSearch || searchDraft) {
          event.preventDefault();
          setSearchDraft('');
          searchInputRef.current?.blur();
          void loadHistory({ searchQuery: '' });
          return;
        }
        return;
      }

      if (isTypingTarget(target)) return;

      if (cmd && key === 'a' && orderedIds.length > 0) {
        event.preventDefault();
        setSelectedIds(orderedIds);
        setAnchorId(orderedIds[0] ?? null);
        return;
      }

      if (cmd && key === 'z') {
        if (useLocalHistory.getState().lastRemovedIds.length > 0) {
          event.preventDefault();
          void undoLastRemoval();
        }
        return;
      }

      if (orderedIds.length === 0) return;

      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        if (cmd || event.shiftKey) return;
        event.preventDefault();
        const currentIdx = focusedId !== null ? orderedIds.indexOf(focusedId) : -1;
        const nextIdx =
          event.key === 'ArrowDown'
            ? Math.min(orderedIds.length - 1, currentIdx + 1)
            : Math.max(0, currentIdx <= 0 ? 0 : currentIdx - 1);
        const nextId = orderedIds[nextIdx];
        if (nextId !== undefined) {
          setFocusedId(nextId);
          setAnchorId(nextId);
          const vIdx = virtualRows.findIndex((r) => r.kind === 'row' && r.entry.id === nextId);
          if (vIdx >= 0) virtualizer.scrollToIndex(vIdx, { align: 'auto' });
        }
        return;
      }

      if (event.key === 'Enter') {
        const targetId = focusedId ?? selectedIds[0] ?? null;
        if (targetId === null) return;
        const entry = entryById.get(targetId);
        if (!entry) return;
        event.preventDefault();
        playHistoryEntry(entry, true);
        return;
      }

      if (event.key === 'Delete') {
        const targets = selectedIds.length > 0 ? selectedIds : focusedId !== null ? [focusedId] : [];
        if (targets.length === 0) return;
        event.preventDefault();
        if (targets.length > 1) {
          setConfirmBulkDelete(true);
        } else {
          animatedRemove(targets);
        }
      }
    };

    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [animatedRemove, clearSelection, entryById, focusedId, orderedIds, searchDraft, selectedIds, virtualRows, virtualizer]);

  // Cached dominant artwork color from most recent/playing track (never runs on scroll).
  const tintThumb = nowPlaying?.artworkUrl ?? items.find((i) => i.thumbnail)?.thumbnail ?? null;
  const artworkColor = useArtworkColor(tintThumb);
  usePageTint(artworkColor);

  const isPlaying = status === 'playing' || status === 'buffering';
  const trimmedQuery = searchQuery.trim();
  const isSearchEmpty = Boolean(trimmedQuery) && loaded && items.length === 0;
  const totalVisibleRows = orderedEntries.length;

  return (
    <div className={`min-h-full ${reducedMotion ? '' : 'animate-history-enter'}`}>
      {/* Subtle dominant-artwork top glow behind the header */}
      {artworkColor?.accent && (
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 top-0 h-56 opacity-25"
          style={{
            background: `linear-gradient(180deg, ${artworkColor.accent} 0%, transparent 100%)`,
          }}
        />
      )}

      {/* Sticky Glass Header with Scroll-Linked Collapsing Title (clears 32px frameless window control strip) */}
      <div
        ref={headerBarRef}
        className={`sticky top-0 z-20 px-(--body-gutter) pt-10 pb-3 transition-[background-color,box-shadow] duration-150 ease-out ${
          isStuck
            ? 'bg-header-material shadow-[0_8px_24px_var(--glassMaterialShadowColor)] [backdrop-filter:saturate(180%)_blur(18px)]'
            : 'bg-transparent'
        }`}
      >
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="relative flex min-h-10 min-w-[140px] items-center">
            <h1
              ref={largeTitleRef}
              className="origin-left type-header-emphasized text-primary will-change-[transform,opacity]"
            >
              History
            </h1>
            <span
              ref={compactTitleRef}
              aria-hidden="true"
              className="pointer-events-none absolute left-0 type-title-2-emphasized text-primary opacity-0 will-change-[transform,opacity]"
            >
              History
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <div className="relative flex items-center">
              <Search
                size={14}
                strokeWidth={2.2}
                className="pointer-events-none absolute left-3 text-secondary"
                aria-hidden="true"
              />
              <input
                ref={searchInputRef}
                type="search"
                value={searchDraft}
                onChange={(e) => setSearchDraft(e.target.value)}
                placeholder="Search history"
                aria-label="Search history"
                autoComplete="off"
                spellCheck={false}
                className="h-[34px] w-[min(250px,68vw)] rounded-pill border border-search-border bg-thin-material pt-0.5 pr-8 pl-8 type-callout text-primary placeholder:text-tertiary transition-[background-color,border-color] duration-150 focus:bg-thick-material [&::-webkit-search-cancel-button]:hidden"
              />
              {searchDraft && (
                <button
                  type="button"
                  aria-label="Clear search"
                  className="absolute right-2.5 grid size-4 place-items-center rounded-full bg-tertiary text-page hover:opacity-90"
                  onClick={() => {
                    setSearchDraft('');
                    searchInputRef.current?.focus();
                    void loadHistory({ searchQuery: '' });
                  }}
                >
                  <X size={11} strokeWidth={3} />
                </button>
              )}
            </div>

            {privateMode && (
              <span className="inline-flex h-[34px] items-center gap-1.5 rounded-pill bg-key/18 px-3 type-subhead-emphasized text-key ring-1 ring-key/30">
                <EyeOff size={13} />
                <span>Private Mode On</span>
              </span>
            )}

            <button
              type="button"
              className="grid size-[34px] place-items-center rounded-pill bg-thin-material text-secondary ring-1 ring-divider transition-colors duration-150 hover:bg-quaternary hover:text-primary"
              aria-label="History options"
              aria-haspopup="menu"
              aria-expanded={controlsAnchor !== null}
              title="History options"
              onClick={(e) => setControlsAnchor(controlsAnchor ? null : e.currentTarget)}
            >
              <SlidersHorizontal size={15} strokeWidth={2} />
            </button>

            {filterCounts.all > 0 && activeView === 'timeline' && (
              <button
                type="button"
                className="h-[34px] rounded-pill bg-thin-material px-3.5 type-callout-emphasized text-primary ring-1 ring-divider transition-colors duration-150 hover:bg-quaternary active:scale-[0.98]"
                onClick={() => {
                  setClearResetLifetime(false);
                  setConfirmClear(true);
                }}
              >
                Clear all
              </button>
            )}
          </div>
        </div>

        {/* View Switcher (Timeline / Stats / Settings) + Total Listened Card */}
        <div className="mt-3.5 flex flex-wrap items-center justify-between gap-3">
          <div className="inline-flex items-center gap-1 rounded-pill bg-quinary p-1 ring-1 ring-divider" role="tablist" aria-label="History views">
            <button
              type="button"
              role="tab"
              aria-selected={activeView === 'timeline'}
              className={`inline-flex h-7 items-center gap-1.5 rounded-pill px-3 type-callout-emphasized transition-colors duration-150 ${
                activeView === 'timeline' ? 'bg-quaternary text-primary' : 'text-secondary hover:text-primary'
              }`}
              onClick={() => setActiveView('timeline')}
            >
              <History size={13} />
              <span>Timeline</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeView === 'stats'}
              className={`inline-flex h-7 items-center gap-1.5 rounded-pill px-3 type-callout-emphasized transition-colors duration-150 ${
                activeView === 'stats' ? 'bg-quaternary text-primary' : 'text-secondary hover:text-primary'
              }`}
              onClick={() => setActiveView('stats')}
            >
              <BarChart3 size={13} />
              <span>Stats</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeView === 'settings'}
              className={`inline-flex h-7 items-center gap-1.5 rounded-pill px-3 type-callout-emphasized transition-colors duration-150 ${
                activeView === 'settings' ? 'bg-quaternary text-primary' : 'text-secondary hover:text-primary'
              }`}
              onClick={() => setActiveView('settings')}
            >
              <Settings2 size={13} />
              <span>Settings</span>
            </button>
          </div>

          {activeView === 'timeline' && (
            <LifetimeListeningCard totalMs={lifetimeListenedMs} reducedMotion={reducedMotion} compact />
          )}
        </div>

        {/* Filter Chips with GPU-only Sliding Active Pill (Timeline only) */}
        {activeView === 'timeline' && (
          <div
            className="relative mt-3 inline-flex max-w-full flex-wrap items-center gap-1 rounded-pill bg-quinary p-1 ring-1 ring-divider"
            role="tablist"
            aria-label="Filter history"
          >
            <div
              ref={pillRef}
              aria-hidden="true"
              className={`pointer-events-none absolute top-1 bottom-1 left-0 w-[100px] origin-left rounded-pill bg-key opacity-0 ${
                reducedMotion ? '' : 'transition-[transform,opacity] duration-200 ease-out'
              }`}
            />
            {FILTERS.map((f) => {
              const active = filter === f.id;
              const count = filterCounts[f.id];
              return (
                <button
                  key={f.id}
                  ref={(el) => {
                    chipRefs.current[f.id] = el;
                  }}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  className={`relative z-1 inline-flex h-7 items-center gap-1.5 rounded-pill px-3 type-callout-emphasized transition-colors duration-150 ${
                    active ? 'text-white' : 'text-secondary hover:text-primary'
                  }`}
                  onClick={() => handleFilterChange(f.id)}
                >
                  <span>{f.label}</span>
                  {loaded && count > 0 && (
                    <span className={`tabular-nums ${active ? 'text-white/85' : 'text-tertiary'}`}>{count}</span>
                  )}
                </button>
              );
            })}
          </div>
        )}
      </div>

      {activeView === 'stats' && <HistoryStatsView reducedMotion={reducedMotion} />}
      {activeView === 'settings' && <HistorySettingsPanel reducedMotion={reducedMotion} />}

      {/* Contextual Bulk Action Bar */}
      {activeView === 'timeline' && selectedEntries.length > 0 && (
        <div
          className={`sticky top-[132px] z-20 mx-(--body-gutter) mt-3 flex flex-wrap items-center gap-2 rounded-[14px] bg-thick-material px-3.5 py-2.5 shadow-glass ring-1 ring-divider [backdrop-filter:blur(20px)_saturate(180%)] ${
            reducedMotion ? '' : 'animate-history-bulk-in'
          }`}
          role="toolbar"
          aria-label="Bulk actions"
        >
          <span className="me-1 type-callout-emphasized text-primary tabular-nums">
            {selectedEntries.length} selected
          </span>
          <button
            type="button"
            className="inline-flex h-8 items-center gap-1.5 rounded-pill bg-quaternary px-3 type-callout text-primary transition-colors duration-150 hover:bg-white/20 active:scale-[0.98]"
            onClick={(e) => setBulkPlaylistAnchor(e.currentTarget)}
          >
            <ListPlus size={15} />
            <span>Add to playlist</span>
          </button>
          <button
            type="button"
            className="inline-flex h-8 items-center gap-1.5 rounded-pill bg-quaternary px-3 type-callout text-primary transition-colors duration-150 hover:bg-white/20 active:scale-[0.98]"
            onClick={() => {
              const tracks = selectedEntries.filter((e) => !e.unavailable).map(historyEntryToTrack);
              if (tracks.length === 0) return toast('Selected local files are unavailable');
              usePlayer.getState().playNext(tracks);
              toast(`Playing ${tracks.length} next`);
            }}
          >
            <PlayNextIcon size={15} />
            <span>Play next</span>
          </button>
          <button
            type="button"
            className="inline-flex h-8 items-center gap-1.5 rounded-pill bg-quaternary px-3 type-callout text-primary transition-colors duration-150 hover:bg-white/20 active:scale-[0.98]"
            onClick={() => {
              const tracks = selectedEntries.filter((e) => !e.unavailable).map(historyEntryToTrack);
              if (tracks.length === 0) return toast('Selected local files are unavailable');
              usePlayer.getState().addToQueue(tracks);
              toast(`Added ${tracks.length} to queue`);
            }}
          >
            <PlayLastIcon size={15} />
            <span>Add to queue</span>
          </button>
          <button
            type="button"
            className="inline-flex h-8 items-center gap-1.5 rounded-pill bg-red/20 px-3 type-callout text-red transition-colors duration-150 hover:bg-red/30 active:scale-[0.98]"
            onClick={() => {
              if (selectedEntries.length > 1) {
                setConfirmBulkDelete(true);
              } else {
                const ids = selectedEntries.map((e) => e.id);
                clearSelection();
                animatedRemove(ids);
              }
            }}
          >
            <Trash2 size={14} />
            <span>Remove</span>
          </button>
          <button
            type="button"
            className="ms-auto grid size-7 place-items-center rounded-full text-secondary transition-colors duration-150 hover:bg-quaternary hover:text-primary"
            aria-label="Clear selection"
            onClick={clearSelection}
          >
            <X size={15} />
          </button>
        </div>
      )}

      {activeView === 'timeline' && (
      <div
        key={listAnimKey}
        className={`mx-(--body-gutter) mt-3 pb-10 transition-opacity duration-200 ${
          privateMode ? 'opacity-65' : 'opacity-100'
        } ${reducedMotion ? '' : 'animate-history-list-fade'}`}
        ref={listContainerRef}
      >
        {error && (
          <div className="mb-4 rounded-[12px] bg-quinary px-4 py-3 type-callout text-secondary ring-1 ring-divider">
            Couldn’t load history: {error}
          </div>
        )}

        {!loaded && loading ? (
          <div className="flex flex-col gap-2 py-4">
            {Array.from({ length: 6 }).map((_, i) => (
              <div key={i} className="flex h-[72px] items-center gap-3.5 rounded-[12px] px-2.5">
                <div className="size-14 rounded-[10px] bg-quinary" />
                <div className="flex-1 space-y-2">
                  <div className="h-3.5 w-48 rounded bg-quinary" />
                  <div className="h-3 w-32 rounded bg-quinary" />
                </div>
              </div>
            ))}
          </div>
        ) : virtualRows.length === 0 ? (
          <div className={`mx-auto my-20 flex max-w-[420px] flex-col items-center gap-3 text-center ${reducedMotion ? '' : 'animate-history-list-fade'}`}>
            <div
              className={`grid size-16 place-items-center rounded-[18px] bg-quinary text-secondary ring-1 ring-divider ${
                reducedMotion ? '' : 'animate-history-float'
              }`}
            >
              {isSearchEmpty ? <Search size={28} strokeWidth={1.6} /> : <History size={30} strokeWidth={1.6} />}
            </div>
            <p className="type-title-2-emphasized text-primary">
              {isSearchEmpty
                ? 'No matching results'
                : privateMode && filterCounts.all === 0
                  ? 'Private Mode is on'
                  : filter !== 'all'
                    ? `No ${filter} in history yet`
                    : 'No history yet'}
            </p>
            <p className="type-body-tall text-secondary">
              {isSearchEmpty
                ? `Nothing matched “${trimmedQuery}”. Try a different title, artist, or album.`
                : privateMode && filterCounts.all === 0
                  ? 'Listening activity is paused while Private Mode is enabled.'
                  : filter === 'playlists'
                    ? 'Plays started from a playlist appear here once recorded.'
                    : filter === 'albums'
                      ? 'Tracks with album metadata appear grouped here.'
                      : 'Songs you listen to for at least 30 seconds (or half the track) appear here.'}
            </p>
            {isSearchEmpty && (
              <button
                type="button"
                className="mt-1 rounded-pill bg-thin-material px-4 py-1.5 type-callout-emphasized text-primary ring-1 ring-divider hover:bg-quaternary"
                onClick={() => {
                  setSearchDraft('');
                  void loadHistory({ searchQuery: '' });
                }}
              >
                Clear search
              </button>
            )}
          </div>
        ) : (
          <div
            role="list"
            aria-label="Listening history"
            className="relative w-full"
            style={{ height: `${virtualizer.getTotalSize()}px` }}
          >
            {vItems.map((vItem) => {
              const data = virtualRows[vItem.index];
              if (!data) return null;
              return (
                <div
                  key={vItem.key}
                  data-index={vItem.index}
                  ref={virtualizer.measureElement}
                  className="absolute inset-x-0 top-0"
                  style={{ transform: `translateY(${vItem.start}px)` }}
                >
                  {data.kind === 'header' ? (
                    <h2 className="flex items-center justify-between px-2.5 pt-3 pb-1.5 type-subhead-emphasized tracking-[0.12em] text-secondary uppercase">
                      <span>{data.label}</span>
                      {(filter === 'albums' || filter === 'artists' || filter === 'playlists') && (
                        <span className="font-normal tracking-normal text-tertiary tabular-nums">
                          {data.count} {data.count === 1 ? 'play' : 'plays'}
                        </span>
                      )}
                    </h2>
                  ) : (
                    <HistoryRow
                      entry={data.entry}
                      query={trimmedQuery}
                      isCurrent={
                        Boolean(nowPlaying) &&
                        (nowPlaying?.videoId === data.entry.videoId ||
                          (nowPlaying?.aliasVideoIds?.includes(data.entry.videoId) ?? false))
                      }
                      isPlaying={isPlaying}
                      selected={selectedIds.includes(data.entry.id)}
                      focused={focusedId === data.entry.id}
                      selectionMode={selectedIds.length > 0}
                      deleting={deletingIds.includes(data.entry.id)}
                      clearingDelayMs={
                        clearingAll
                          ? Math.min(180, Math.max(0, (totalVisibleRows - 1 - data.rowOrder) * 18))
                          : null
                      }
                      staggerIndex={data.rowOrder}
                      animateEnter={animateInitialRows}
                      reducedMotion={reducedMotion}
                      onSelectClick={(e) => handleRowClick(data.entry, e)}
                      onDoubleClick={() => playHistoryEntry(data.entry, false)}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        setFocusedId(data.entry.id);
                        setContextMenu({ entry: data.entry, x: e.clientX, y: e.clientY });
                      }}
                      onOpenOverflow={(anchor) => {
                        setFocusedId(data.entry.id);
                        const rect = anchor.getBoundingClientRect();
                        setContextMenu({ entry: data.entry, x: rect.left, y: rect.bottom, anchorEl: anchor });
                      }}
                      onRemove={() => animatedRemove([data.entry.id])}
                    />
                  )}
                </div>
              );
            })}
          </div>
        )}

        {loadingMore && (
          <div className="py-4 text-center type-callout text-secondary">Loading more…</div>
        )}
      </div>
      )}

      {/* Compact History Options Menu */}
      {controlsAnchor && (
        <Menu
          anchor={controlsAnchor}
          placement="below-end"
          onClose={() => setControlsAnchor(null)}
          label="History options"
          panelClassName="w-[236px]"
        >
          <MenuHeader>History Options</MenuHeader>
          <MenuItem
            checked={privateMode}
            description="Pause all history & listening time"
            onSelect={() => {
              void setHistoryPrivateMode(!privateMode);
              setControlsAnchor(null);
            }}
          >
            Private Mode
          </MenuItem>
          <MenuItem
            checked={appReduceAnimations}
            description={systemReducedMotion ? 'System reduced motion is active' : 'Disables decorative motion'}
            onSelect={() => {
              void setHistoryReduceAnimations(!appReduceAnimations);
              setControlsAnchor(null);
            }}
          >
            Reduce animations
          </MenuItem>
        </Menu>
      )}

      {contextMenu && (
        <HistoryContextMenu
          entry={contextMenu.entry}
          x={contextMenu.x}
          y={contextMenu.y}
          anchorEl={contextMenu.anchorEl}
          onClose={() => setContextMenu(null)}
        />
      )}

      {bulkPlaylistAnchor && selectedEntries.length > 0 && (
        <Menu
          anchor={bulkPlaylistAnchor}
          placement="below-start"
          onClose={() => setBulkPlaylistAnchor(null)}
          label="Add selected songs to playlist"
          panelClassName="w-[252px]"
        >
          <BulkLocalPlaylistChoices
            tracks={selectedEntries.map(historyEntryToTrack)}
            onDone={() => {
              setBulkPlaylistAnchor(null);
              clearSelection();
            }}
          />
        </Menu>
      )}

      {confirmBulkDelete && (
        <ConfirmDialog
          title={`Remove ${selectedIds.length} items from history?`}
          confirmLabel="Remove"
          onCancel={() => setConfirmBulkDelete(false)}
          onConfirm={() => {
            const ids = [...selectedIds];
            setConfirmBulkDelete(false);
            clearSelection();
            animatedRemove(ids);
          }}
        >
          You can undo this for a few seconds afterward. Your downloads, playlists, and playback cache won’t be
          affected.
        </ConfirmDialog>
      )}

      {confirmClear && (
        <ConfirmDialog
          title="Clear listening history?"
          confirmLabel={clearResetLifetime ? 'Clear all & reset total' : 'Clear timeline'}
          onCancel={() => setConfirmClear(false)}
          onConfirm={() => {
            const resetTotal = clearResetLifetime;
            setConfirmClear(false);
            clearSelection();
            animatedClearAll(resetTotal);
          }}
        >
          <p>
            This removes all recorded plays and timeline entries from this device. Your downloads, playlists, and
            playback cache won’t be affected.
          </p>
          <label className="mt-3 flex cursor-pointer items-center gap-2.5 type-callout text-primary">
            <input
              type="checkbox"
              className="size-4 accent-key"
              checked={clearResetLifetime}
              onChange={(e) => setClearResetLifetime(e.currentTarget.checked)}
            />
            <span>Also reset Lifetime Total Listening Time</span>
          </label>
        </ConfirmDialog>
      )}
    </div>
  );
}
