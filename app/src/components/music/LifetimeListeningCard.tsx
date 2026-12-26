import { Headphones } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { formatLifetimeAccessible, formatLifetimeHm } from '@/playback/localHistory';

/**
 * Compact Soul-SG glass card displaying cumulative lifetime listening time in
 * unbounded `H:MM` format (never wraps at 24h, never rounds up partial minutes).
 * Smoothly counts up once on initial mount (400ms ease-out); instant under reduced motion.
 */
export function LifetimeListeningCard({
  totalMs,
  reducedMotion,
  compact = false,
}: {
  totalMs: number;
  reducedMotion: boolean;
  compact?: boolean;
}) {
  const safeTotal = Number.isFinite(totalMs) && totalMs > 0 ? Math.floor(totalMs) : 0;
  const [displayMs, setDisplayMs] = useState(() => (reducedMotion ? safeTotal : 0));
  const animatedOnceRef = useRef(false);

  useEffect(() => {
    if (reducedMotion || animatedOnceRef.current) {
      setDisplayMs(safeTotal);
      return;
    }
    if (safeTotal <= 0) {
      setDisplayMs(0);
      return;
    }
    animatedOnceRef.current = true;
    const duration = 400;
    const start = performance.now();
    let raf = 0;

    const tick = (now: number) => {
      const t = Math.min(1, (now - start) / duration);
      // Ease-out cubic
      const eased = 1 - Math.pow(1 - t, 3);
      setDisplayMs(Math.round(safeTotal * eased));
      if (t < 1) {
        raf = requestAnimationFrame(tick);
      } else {
        setDisplayMs(safeTotal);
      }
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [safeTotal, reducedMotion]);

  const formatted = formatLifetimeHm(displayMs);
  const accessible = formatLifetimeAccessible(safeTotal);

  return (
    <div
      className={`glass-material artwork-stroke relative flex items-center gap-3.5 overflow-hidden rounded-[14px] shadow-[0_6px_22px_var(--glassMaterialShadowColor)] ${
        compact ? 'px-3.5 py-2.5' : 'px-4 py-3'
      } ${reducedMotion ? '' : 'animate-history-enter'}`}
      role="status"
      aria-label={`Total listened: ${accessible}`}
      data-testid="lifetime-listening-card"
    >
      <div className="grid size-9 shrink-0 place-items-center rounded-[10px] bg-key/18 text-key">
        <Headphones size={18} strokeWidth={2} />
      </div>
      <div className="min-w-0">
        <div className="type-caption-2 tracking-[0.14em] text-secondary uppercase">
          Total Listened
        </div>
        <div className="flex items-baseline gap-2">
          <span
            className={`font-bold tracking-[-0.02em] text-primary tabular-nums ${
              compact ? 'text-[22px] leading-[26px]' : 'text-[26px] leading-[30px]'
            }`}
            data-testid="lifetime-listening-value"
          >
            {formatted}
          </span>
          <span className="type-caption-2 tracking-[0.08em] text-tertiary uppercase">
            hours : minutes
          </span>
        </div>
      </div>
    </div>
  );
}
