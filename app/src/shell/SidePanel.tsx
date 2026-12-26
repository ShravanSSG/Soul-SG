import { lazy, Suspense, useEffect, useState } from 'react';
import { isReducedMotion } from '@/components/Menu';
import { useUi, type SidePanel as SidePanelType } from '@/state/ui';
import { UpNext } from './UpNext';

// am-lyrics is large; it loads the first time the panel opens (prompt §3).
const LyricsPanel = lazy(() => import('./LyricsPanel').then((m) => ({ default: m.LyricsPanel })));

const PANEL_EXIT_MS = 220;

/** Up Next / Lyrics glass panel (report §7) with GPU-only enter, exit, and view-swap transitions. */
export function SidePanel({ suppressed = false }: { suppressed?: boolean }) {
  const panel = useUi((s) => s.sidePanel);
  // Hidden under the full-screen player, which has its own lyrics: one am-lyrics at a time.
  const fullScreen = useUi((s) => s.fullScreen);
  const visible = Boolean(panel && !fullScreen && !suppressed);
  const [renderedPanel, setRenderedPanel] = useState<SidePanelType>(visible ? panel : null);
  const [closing, setClosing] = useState(false);

  useEffect(() => {
    if (visible && panel) {
      setRenderedPanel(panel);
      setClosing(false);
      return;
    }
    if (!renderedPanel) return;
    if (isReducedMotion()) {
      setRenderedPanel(null);
      setClosing(false);
      return;
    }
    setClosing(true);
    const t = setTimeout(() => {
      setRenderedPanel(null);
      setClosing(false);
    }, PANEL_EXIT_MS);
    return () => clearTimeout(t);
  }, [visible, panel, renderedPanel]);

  if (!renderedPanel) return null;

  return (
    <aside
      data-panel-closing={closing || undefined}
      className={`absolute inset-y-0 right-0 z-(--z-web-chrome) flex w-(--side-panel-width) flex-col glass-material shadow-glass will-change-transform [contain:layout_style] max-sm:w-full ${
        closing ? 'pointer-events-none animate-slide-out' : 'animate-slide-in'
      }`}
      aria-label={renderedPanel === 'up-next' ? 'Up Next' : 'Lyrics'}
    >
      <div key={renderedPanel} className="flex min-h-0 flex-1 flex-col animate-panel-swap">
        {renderedPanel === 'up-next' ? (
          <UpNext sidePanel />
        ) : (
          <Suspense fallback={null}>
            <LyricsPanel />
          </Suspense>
        )}
      </div>
    </aside>
  );
}
