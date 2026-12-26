// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { HistoryEntryDto } from '@/desktop';

const mockHistoryApi = vi.hoisted(() => ({
  recordPlay: vi.fn(),
  savePosition: vi.fn(),
  flush: vi.fn(),
  list: vi.fn(),
  remove: vi.fn().mockResolvedValue(2),
  undoRemove: vi.fn().mockResolvedValue(2),
  clear: vi.fn().mockResolvedValue(undefined),
  getResumePoint: vi.fn(),
  getContinueListening: vi.fn().mockResolvedValue(null),
  getFilterCounts: vi.fn().mockResolvedValue({ all: 3, songs: 3, albums: 2, artists: 2, playlists: 1 }),
  getSettings: vi.fn().mockResolvedValue({ privateMode: false, autoCleanupDays: 0, reduceAnimations: false }),
  setPrivateMode: vi.fn(),
  setAutoCleanup: vi.fn(),
  setReduceAnimations: vi.fn(),
  onUpdated: vi.fn(() => () => {}),
}));

vi.mock('@/config', () => ({ config: { desktop: true } }));

vi.mock('@/desktop', async () => {
  const actual = await vi.importActual<typeof import('@/desktop')>('@/desktop');
  return {
    ...actual,
    desktop: {
      platform: 'win32',
      downloads: { reveal: vi.fn() },
      localPlaylists: { list: vi.fn().mockResolvedValue([{ id: 'local:1', name: 'Roadtrip', tracks: [], createdAtMs: 0, updatedAtMs: 0 }]), onUpdated: vi.fn(() => () => {}) },
      playlistImport: { list: vi.fn().mockResolvedValue([]) },
      history: mockHistoryApi,
    },
  };
});

vi.mock('@tanstack/react-virtual', () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 74,
    getVirtualItems: () =>
      Array.from({ length: Math.min(count, 20) }, (_, index) => ({
        index,
        key: index,
        start: index * 74,
        size: 74,
      })),
    measureElement: () => {},
    scrollToIndex: () => {},
  }),
}));

import HistoryPage from '@/pages/HistoryPage';
import { useLocalHistory } from '@/playback/localHistory';

const makeEntry = (id: number, overrides: Partial<HistoryEntryDto> = {}): HistoryEntryDto => ({
  id,
  trackId: `t-${id}`,
  videoId: `vid-${id}`,
  title: `Track ${id}`,
  artist: `Artist ${id}`,
  artists: [{ name: `Artist ${id}`, id: `a-${id}` }],
  albumName: `Album ${id}`,
  albumId: `alb-${id}`,
  thumbnail: null,
  itemKind: 'song',
  playedAt: Date.now() - id * 10_000,
  positionMs: 45_000,
  durationMs: 200_000,
  completed: false,
  playCount: 1,
  source: 'library',
  sourceId: null,
  listenedMs: 45_000,
  unavailable: false,
  ...overrides,
});

describe('HistoryPage Phase 2', () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.clearAllMocks();
    const items = [
      makeEntry(1, { title: 'Midnight Sun', artist: 'Aurora', albumName: 'Sky', source: 'playlist', sourceId: 'local:1' }),
      makeEntry(2, { title: 'Daylight', artist: 'Aurora', albumName: 'Sky' }),
      makeEntry(3, { title: 'Starlight', artist: 'Nova', albumName: 'Orbit' }),
    ];
    mockHistoryApi.list.mockResolvedValue({ items, nextCursor: null, hasMore: false, totalCount: 3 });
    useLocalHistory.setState({
      items,
      loaded: true,
      loading: false,
      loadingMore: false,
      hasMore: false,
      nextCursor: null,
      totalCount: 3,
      filterCounts: { all: 3, songs: 3, albums: 2, artists: 2, playlists: 1 },
      filter: 'all',
      searchQuery: '',
      error: null,
      lastRemovedIds: [],
      scrollTop: 0,
    });
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it('renders filter chips with accurate counts, supports Ctrl+Click & Shift+Click multi-select, Ctrl+A, and Escape', async () => {
    const qc = new QueryClient();
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <HistoryPage />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });

    const tabs = [...host.querySelectorAll('[aria-label="Filter history"] [role="tab"]')].map((el) => el.textContent?.trim());
    expect(tabs).toEqual(['All3', 'Songs3', 'Albums2', 'Artists2', 'Playlists1']);

    const row1 = host.querySelector<HTMLDivElement>('[data-history-id="1"]')!;
    const row3 = host.querySelector<HTMLDivElement>('[data-history-id="3"]')!;
    expect(row1).toBeTruthy();
    expect(row3).toBeTruthy();

    // Ctrl+Click row 1
    await act(async () => {
      row1.dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true }));
    });
    expect(host.textContent).toContain('1 selected');

    // Shift+Click row 3 -> selects range 1..3
    await act(async () => {
      row3.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }));
    });
    expect(host.textContent).toContain('3 selected');

    // Escape clears selection
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    expect(host.textContent).not.toContain('selected');

    // Ctrl+A selects all visible rows
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', ctrlKey: true, bubbles: true }));
    });
    expect(host.textContent).toContain('3 selected');
  });

  it('highlights matched search text and switches to Albums grouping', async () => {
    useLocalHistory.setState({ searchQuery: 'Sun' });
    const qc = new QueryClient();
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <HistoryPage />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });
    const mark = host.querySelector('mark');
    expect(mark?.textContent).toBe('Sun');

    // Switch to Albums filter
    const albumsTab = [...host.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) =>
      b.textContent?.startsWith('Albums'),
    )!;
    await act(async () => {
      albumsTab.click();
    });
    expect(mockHistoryApi.list).toHaveBeenCalledWith(null, 30, 'albums', 'Sun');
  });
});
