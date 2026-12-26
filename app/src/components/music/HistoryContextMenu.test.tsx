// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { HistoryEntryDto } from '@/desktop';

const playHistoryEntryMock = vi.hoisted(() => vi.fn());

vi.mock('@/config', () => ({ config: { desktop: true } }));

vi.mock('@/playback/localHistory', async () => {
  const actual = await vi.importActual<typeof import('@/playback/localHistory')>('@/playback/localHistory');
  return {
    ...actual,
    playHistoryEntry: playHistoryEntryMock,
    removeHistoryItems: vi.fn(),
  };
});

import { HistoryContextMenu } from './HistoryContextMenu';

const baseEntry: HistoryEntryDto = {
  id: 42,
  trackId: 'vid-42',
  videoId: 'vid-42',
  title: 'Resume Target',
  artist: 'Target Artist',
  artists: [{ name: 'Target Artist', id: 'art-42' }],
  albumName: 'Target Album',
  albumId: 'alb-42',
  thumbnail: null,
  itemKind: 'song',
  playedAt: Date.now() - 30_000,
  positionMs: 75_000,
  durationMs: 210_000,
  completed: false,
  playCount: 2,
  source: 'library',
  sourceId: null,
  listenedMs: 120_000,
  unavailable: false,
};

describe('HistoryContextMenu Resume label & playback', () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it('shows Resume (from 1:15) and Play from start for an eligible incomplete entry, passing exact entry identity', async () => {
    const qc = new QueryClient();
    const onClose = vi.fn();
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <HistoryContextMenu entry={baseEntry} x={100} y={100} onClose={onClose} />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });

    const items = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
    const labels = items.map((el) => el.textContent?.trim() ?? '');
    expect(labels[0]).toContain('Resume');
    expect(labels[0]).toContain('from 1:15');
    expect(labels[1]).toBe('Play from start');

    await act(async () => {
      items[0]!.click();
    });
    expect(playHistoryEntryMock).toHaveBeenCalledWith(baseEntry, true);

    await act(async () => {
      items[1]!.click();
    });
    expect(playHistoryEntryMock).toHaveBeenCalledWith(baseEntry, false);
  });

  it('shows Play (and not Resume) when track is completed or under 10s', async () => {
    const qc = new QueryClient();
    const completedEntry = { ...baseEntry, completed: true };
    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <HistoryContextMenu entry={completedEntry} x={100} y={100} onClose={() => {}} />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });

    let labels = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].map(
      (el) => el.textContent?.trim() ?? '',
    );
    expect(labels[0]).toBe('Play');
    expect(labels.some((l) => l.includes('Resume'))).toBe(false);
    expect(labels.some((l) => l === 'Play from start')).toBe(false);

    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <HistoryContextMenu entry={{ ...baseEntry, positionMs: 8_000 }} x={100} y={100} onClose={() => {}} />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });

    labels = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].map(
      (el) => el.textContent?.trim() ?? '',
    );
    expect(labels[0]).toBe('Play');
    expect(labels.some((l) => l.includes('Resume'))).toBe(false);
  });
});
