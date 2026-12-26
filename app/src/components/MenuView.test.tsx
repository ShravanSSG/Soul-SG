// @vitest-environment happy-dom
import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MenuItem, MenuView } from './Menu';
import { SidePanel } from '@/shell/SidePanel';
import { useUi } from '@/state/ui';

vi.mock('@/shell/UpNext', () => ({
  UpNext: () => <div data-testid="up-next-mock">Up Next Content</div>,
}));

vi.mock('@/shell/LyricsPanel', () => ({
  LyricsPanel: () => <div data-testid="lyrics-panel-mock">Lyrics Panel Content</div>,
}));

function SubmenuHarness() {
  const [view, setView] = useState<'main' | 'playlists' | 'lyrics-offset' | 'sleep-timer'>('main');
  return (
    <div role="menu">
      <MenuView viewKey={view} depth={view === 'main' ? 0 : 1}>
        {view === 'main' && (
          <>
            <MenuItem onSelect={() => setView('playlists')}>Add to playlist</MenuItem>
            <MenuItem onSelect={() => setView('lyrics-offset')}>Lyrics offset</MenuItem>
            <MenuItem onSelect={() => setView('sleep-timer')}>Sleep timer</MenuItem>
          </>
        )}
        {view === 'playlists' && (
          <>
            <MenuItem onSelect={() => setView('main')}>Back</MenuItem>
            <MenuItem onSelect={() => {}}>My Local Playlist</MenuItem>
          </>
        )}
        {view === 'lyrics-offset' && (
          <>
            <MenuItem onSelect={() => setView('main')}>Back</MenuItem>
            <div data-testid="offset-controls">0 ms</div>
          </>
        )}
        {view === 'sleep-timer' && (
          <>
            <MenuItem onSelect={() => setView('main')}>Back</MenuItem>
            <MenuItem onSelect={() => {}}>15 minutes</MenuItem>
          </>
        )}
      </MenuView>
    </div>
  );
}

function getMenuItem(container: HTMLElement, label: string): HTMLButtonElement {
  const btn = Array.from(container.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]')).find(
    (el) => (el.textContent || '').trim() === label,
  );
  if (!btn) throw new Error(`MenuItem "${label}" not found`);
  return btn;
}

describe('MenuView universal submenu transitions', () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    delete document.documentElement.dataset.reduceAnimations;
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockReturnValue({
        matches: false,
        media: '(prefers-reduced-motion: reduce)',
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      }),
    });
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    delete document.documentElement.dataset.reduceAnimations;
    useUi.setState({ sidePanel: null, fullScreen: false });
  });

  it('renders root view with initial direction and no leaving snapshot', () => {
    act(() => root.render(<SubmenuHarness />));
    const viewEl = host.querySelector('[data-submenu-view="main"]');
    expect(viewEl).not.toBeNull();
    expect(viewEl?.getAttribute('data-submenu-direction')).toBe('initial');
    expect(host.querySelector('[data-submenu-leaving]')).toBeNull();
  });

  it('animates forward into Add to playlist, retains outgoing snapshot briefly, then cleans up', () => {
    act(() => root.render(<SubmenuHarness />));
    act(() => getMenuItem(host, 'Add to playlist').click());

    const incoming = host.querySelector('[data-submenu-view="playlists"]');
    const leaving = host.querySelector('[data-submenu-leaving="forward"]');
    expect(incoming?.getAttribute('data-submenu-direction')).toBe('forward');
    expect(incoming?.className).toContain('animate-menu-view-in-forward');
    expect(leaving).not.toBeNull();
    expect(leaving?.getAttribute('aria-hidden')).toBe('true');

    act(() => {
      vi.advanceTimersByTime(220);
    });
    expect(host.querySelector('[data-submenu-leaving]')).toBeNull();
  });

  it('reverses direction cleanly on Back navigation from Lyrics offset', () => {
    act(() => root.render(<SubmenuHarness />));
    act(() => getMenuItem(host, 'Lyrics offset').click());
    expect(host.querySelector('[data-submenu-view="lyrics-offset"]')?.getAttribute('data-submenu-direction')).toBe('forward');

    act(() => getMenuItem(host, 'Back').click());
    const incoming = host.querySelector('[data-submenu-view="main"]');
    const leaving = host.querySelector('[data-submenu-leaving="back"]');
    expect(incoming?.getAttribute('data-submenu-direction')).toBe('back');
    expect(incoming?.className).toContain('animate-menu-view-in-back');
    expect(leaving).not.toBeNull();
  });

  it('handles Sleep timer submenu and rapid switching without duplicate leaving layers', () => {
    act(() => root.render(<SubmenuHarness />));
    act(() => getMenuItem(host, 'Sleep timer').click());
    expect(host.querySelector('[data-submenu-view="sleep-timer"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-submenu-leaving]').length).toBe(1);

    act(() => getMenuItem(host, 'Back').click());
    act(() => getMenuItem(host, 'Add to playlist').click());
    expect(host.querySelectorAll('[data-submenu-leaving]').length).toBe(1);
    expect(host.querySelector('[data-submenu-view="playlists"]')).not.toBeNull();

    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(host.querySelector('[data-submenu-leaving]')).toBeNull();
  });

  it('cleans up cleanly if unmounted mid-transition', () => {
    act(() => root.render(<SubmenuHarness />));
    act(() => getMenuItem(host, 'Add to playlist').click());
    expect(() => act(() => root.unmount())).not.toThrow();
    act(() => {
      vi.advanceTimersByTime(300);
    });
    root = createRoot(host);
  });

  it('disables directional slide and leaving snapshot when in-app Reduce Animations is enabled', () => {
    document.documentElement.dataset.reduceAnimations = 'true';
    act(() => root.render(<SubmenuHarness />));
    act(() => getMenuItem(host, 'Add to playlist').click());

    const incoming = host.querySelector('[data-submenu-view="playlists"]');
    expect(incoming?.className).not.toContain('animate-menu-view-in-forward');
    expect(host.querySelector('[data-submenu-leaving]')).toBeNull();
  });

  it('moves focus to the incoming submenu on forward navigation and restores it on Back', () => {
    const rafSpy = vi.spyOn(window, 'requestAnimationFrame').mockImplementation((cb) => {
      cb(0);
      return 1;
    });
    try {
      act(() => root.render(<SubmenuHarness />));
      const trigger = getMenuItem(host, 'Add to playlist');
      trigger.focus();
      expect(document.activeElement).toBe(trigger);

      act(() => trigger.click());
      const backBtn = getMenuItem(host, 'Back');
      expect(document.activeElement).toBe(backBtn);

      act(() => backBtn.click());
      expect(document.activeElement).toBe(getMenuItem(host, 'Add to playlist'));
    } finally {
      rafSpy.mockRestore();
    }
  });

  it('smoothly shrinks and expands container dimensions when view height changes, then releases inline sizes', () => {
    const rafSpy = vi.spyOn(window, 'requestAnimationFrame').mockImplementation((cb) => {
      cb(0);
      return 1;
    });
    const heights: Record<string, number> = {
      main: 420,
      playlists: 160,
      'sleep-timer': 340,
    };
    const origOffsetH = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetHeight');
    const origOffsetW = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth');
    Object.defineProperty(HTMLElement.prototype, 'offsetHeight', {
      configurable: true,
      get() {
        const key = this.getAttribute?.('data-submenu-view');
        if (key && heights[key]) return heights[key];
        const innerKey = this.querySelector?.('[data-submenu-view]')?.getAttribute('data-submenu-view');
        return (innerKey && heights[innerKey]) || 240;
      },
    });
    Object.defineProperty(HTMLElement.prototype, 'offsetWidth', {
      configurable: true,
      get() {
        return 240;
      },
    });

    try {
      act(() => root.render(<SubmenuHarness />));
      const container = host.querySelector('[data-submenu-view="main"]')?.parentElement as HTMLDivElement;
      expect(container).not.toBeNull();

      // Shrink: root (420px) -> playlists (160px)
      act(() => getMenuItem(host, 'Add to playlist').click());
      expect(container.getAttribute('data-submenu-resizing')).toBe('shrink');
      expect(container.style.height).toBe('160px');
      expect(container.style.transition).toContain('height 290ms');

      act(() => {
        vi.advanceTimersByTime(320);
      });
      expect(container.getAttribute('data-submenu-resizing')).toBeNull();
      expect(container.style.height).toBe('');

      // Expand: playlists (160px) -> main (420px)
      act(() => getMenuItem(host, 'Back').click());
      expect(container.getAttribute('data-submenu-resizing')).toBe('expand');
      expect(container.style.height).toBe('420px');

      act(() => {
        vi.advanceTimersByTime(320);
      });
      expect(container.getAttribute('data-submenu-resizing')).toBeNull();
      expect(container.style.height).toBe('');
    } finally {
      rafSpy.mockRestore();
      if (origOffsetH) Object.defineProperty(HTMLElement.prototype, 'offsetHeight', origOffsetH);
      if (origOffsetW) Object.defineProperty(HTMLElement.prototype, 'offsetWidth', origOffsetW);
    }
  });

  it('skips container resize inline styles when Reduce Animations is enabled', () => {
    document.documentElement.dataset.reduceAnimations = 'true';
    act(() => root.render(<SubmenuHarness />));
    const container = host.querySelector('[data-submenu-view="main"]')?.parentElement as HTMLDivElement;
    act(() => getMenuItem(host, 'Add to playlist').click());
    expect(container.getAttribute('data-submenu-resizing')).toBeNull();
    expect(container.style.height).toBe('');
    expect(container.style.transition).toBe('');
  });
});

describe('SidePanel (Lyrics / Up Next) enter and exit animations', () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    delete document.documentElement.dataset.reduceAnimations;
    useUi.setState({ sidePanel: null, fullScreen: false });
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockReturnValue({
        matches: false,
        media: '(prefers-reduced-motion: reduce)',
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      }),
    });
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    delete document.documentElement.dataset.reduceAnimations;
  });

  it('slides in when Lyrics panel opens and slides out before unmounting on close', () => {
    act(() => root.render(<SidePanel />));
    expect(host.querySelector('aside[aria-label="Lyrics"]')).toBeNull();

    act(() => {
      useUi.setState({ sidePanel: 'lyrics' });
    });
    const panel = host.querySelector('aside[aria-label="Lyrics"]');
    expect(panel).not.toBeNull();
    expect(panel?.className).toContain('animate-slide-in');

    act(() => {
      useUi.setState({ sidePanel: null });
    });
    expect(panel?.getAttribute('data-panel-closing')).toBe('true');
    expect(panel?.className).toContain('animate-slide-out');

    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(host.querySelector('aside[aria-label="Lyrics"]')).toBeNull();
  });

  it('unmounts immediately on close when Reduce Animations is enabled', () => {
    document.documentElement.dataset.reduceAnimations = 'true';
    act(() => root.render(<SidePanel />));
    act(() => {
      useUi.setState({ sidePanel: 'up-next' });
    });
    expect(host.querySelector('aside[aria-label="Up Next"]')).not.toBeNull();

    act(() => {
      useUi.setState({ sidePanel: null });
    });
    expect(host.querySelector('aside[aria-label="Up Next"]')).toBeNull();
  });
});
