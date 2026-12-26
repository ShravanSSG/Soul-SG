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
  remove: vi.fn(),
  undoRemove: vi.fn(),
  clear: vi.fn(),
  getResumePoint: vi.fn(),
  getContinueListening: vi.fn(),
  getFilterCounts: vi.fn(),
  getSettings: vi.fn(),
  setPrivateMode: vi.fn(),
  setAutoCleanup: vi.fn(),
  setReduceAnimations: vi.fn(),
  onUpdated: vi.fn(() => () => {}),
}));

vi.mock('@/config', () => ({
  config: { desktop: true },
}));

vi.mock('@/desktop', async () => {
  const actual = await vi.importActual<typeof import('@/desktop')>('@/desktop');
  return {
    ...actual,
    desktop: {
      platform: 'win32',
      downloads: { reveal: vi.fn() },
      localPlaylists: { list: vi.fn().mockResolvedValue([]), onUpdated: vi.fn(() => () => {}) },
      playlistImport: { list: vi.fn().mockResolvedValue([]) },
      history: mockHistoryApi,
    },
  };
});

import { ContinueListeningCard } from '@/components/music/ContinueListeningCard';
import { useLocalHistory } from '@/playback/localHistory';

const sampleEntry: HistoryEntryDto = {
  id: 11,
  trackId: 'vid-11',
  videoId: 'vid-11',
  title: 'Night Drive',
  artist: 'Synth Wave',
  artists: [{ name: 'Synth Wave', id: 'art-11' }],
  albumName: 'Neon',
  albumId: 'alb-11',
  thumbnail: null,
  itemKind: 'song',
  playedAt: Date.now() - 60_000,
  positionMs: 65_000,
  durationMs: 200_000,
  completed: false,
  playCount: 2,
  source: 'library',
  sourceId: null,
  listenedMs: 130_000,
  unavailable: false,
};

describe('ContinueListeningCard', () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.clearAllMocks();
    mockHistoryApi.getContinueListening.mockResolvedValue(sampleEntry);
    useLocalHistory.setState({ continueListening: sampleEntry });
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it('renders unfinished candidate with progress and Resume button', async () => {
    const qc = new QueryClient();
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <ContinueListeningCard />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });
    expect(host.textContent).toContain('Continue Listening');
    expect(host.textContent).toContain('Night Drive');
    expect(host.textContent).toContain('1:05 / 3:20');
    expect(host.textContent).toContain('Resume');
  });

  it('hides card when candidate is completed or missing local file', async () => {
    useLocalHistory.setState({ continueListening: { ...sampleEntry, completed: true } });
    mockHistoryApi.getContinueListening.mockResolvedValue({ ...sampleEntry, completed: true });
    const qc = new QueryClient();
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <ContinueListeningCard />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });
    expect(host.textContent).toBe('');

    useLocalHistory.setState({ continueListening: { ...sampleEntry, unavailable: true } });
    mockHistoryApi.getContinueListening.mockResolvedValue({ ...sampleEntry, unavailable: true });
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <ContinueListeningCard />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });
    expect(host.textContent).toBe('');
  });
});
