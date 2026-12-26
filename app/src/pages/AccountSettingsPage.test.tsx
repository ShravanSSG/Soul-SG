// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/config', () => ({
  config: {
    desktop: true,
    chromiumExtensionId: '',
    extensionChromeUrl: '',
    extensionFirefoxUrl: '',
    extensionManifestUrl: '',
    androidAppUrl: '',
    partyServerUrl: '',
  },
}));

vi.mock('@/extension/useExtension', () => ({
  useExtension: () => ({
    state: 'present',
    extension: {
      info: { version: 'V1-11-R-SG', browser: 'chromium', capabilities: ['lyrics', 'yt', 'discord'] },
      bridge: { call: vi.fn(), subscribe: () => () => {} },
    },
  }),
}));

vi.mock('@/extension/useYtAuth', () => ({
  useYtAuth: () => ({ state: 'unavailable' }),
  ytAuthSnapshot: () => ({
    browserSignedIn: false,
    connected: false,
    signedIn: false,
    accounts: [],
    active: null,
    problem: null,
  }),
}));

vi.mock('@/extension/useSpotifyAuth', () => ({
  openSpotifySignIn: vi.fn(),
  useRefreshSpotifyAuth: () => ({ mutate: vi.fn(), isPending: false }),
  useSetSpotifyConnected: () => ({ mutate: vi.fn(), isPending: false }),
  useSpotifyAuth: () => ({ state: 'unavailable' }),
}));

vi.mock('@/extension/useDiscord', () => ({
  useDiscord: () => ({
    state: 'ready',
    discord: { available: true, connected: false, enabled: false, user: null, gateway: 'idle', problem: null },
  }),
  useDiscordConnect: () => ({ mutate: vi.fn(), isPending: false }),
  useDiscordDisconnect: () => ({ mutate: vi.fn(), isPending: false }),
  useDiscordEnabled: () => ({ mutate: vi.fn(), isPending: false }),
  useDiscordOptions: (selector: (s: { options: Record<string, unknown>; set: () => void }) => unknown) =>
    selector({ options: {}, set: () => {} }),
}));

vi.mock('@/data/music/queries', () => ({
  useSignedIn: () => false,
}));

vi.mock('@/playback/historyReporting', () => ({
  useHistorySettings: (selector: (s: { share: boolean; setShare: () => void }) => unknown) =>
    selector({ share: false, setShare: () => {} }),
}));

vi.mock('@/playback/youtube/premium', () => ({
  useYoutubePremium: (selector: (s: { enabled: boolean; setEnabled: () => void }) => unknown) =>
    selector({ enabled: false, setEnabled: () => {} }),
}));

import AccountSettingsPage from './AccountSettingsPage';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe('AccountSettingsPage', () => {
  it('shows YouTube Music and Spotify as unavailable with identical non-clickable styling and no sign-in button', () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    act(() => {
      root.render(
        <QueryClientProvider client={queryClient}>
          <MemoryRouter>
            <AccountSettingsPage />
          </MemoryRouter>
        </QueryClientProvider>,
      );
    });

    const text = host.textContent ?? '';
    expect(text).not.toContain('Not signed in');
    expect(text).not.toContain('Continue with Google');

    const rows = Array.from(host.querySelectorAll('section')[0]?.children ?? []);
    const ytRow = rows.find((el) => el.textContent?.includes('YouTube Music'))!;
    const spotifyRow = rows.find((el) => el.textContent?.includes('Spotify'))!;
    const discordRow = rows.find((el) => el.textContent?.includes('Discord'))!;

    expect(ytRow).toBeTruthy();
    expect(spotifyRow).toBeTruthy();
    expect(discordRow).toBeTruthy();

    expect(ytRow.textContent).toContain('Not available in this version yet');
    expect(spotifyRow.textContent).toContain('Not available in this version yet');
    expect(discordRow.textContent).toContain('Not connected');

    // Non-clickable: no buttons or links inside YouTube Music row
    expect(ytRow.querySelectorAll('button, a')).toHaveLength(0);
    // Exact same status styling class as Spotify
    expect(ytRow.lastElementChild?.className).toBe(spotifyRow.lastElementChild?.className);
  });
});
