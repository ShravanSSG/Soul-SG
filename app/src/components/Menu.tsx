import { Check } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

export type MenuPlacement = 'above-start' | 'above-end' | 'below-start' | 'below-end';

interface MenuProps {
  /** The element the menu opens from. */
  anchor: HTMLElement;
  placement?: MenuPlacement;
  onClose: () => void;
  label: string;
  /** At least as wide as the anchor (a pop-up button's menu). */
  matchWidth?: boolean;
  /** Width constraints for the popover panel. */
  panelClassName?: string;
  children: ReactNode;
}

const MENU_RADIUS = 16;

export function isReducedMotion(): boolean {
  return (
    window.matchMedia('(prefers-reduced-motion: reduce)').matches ||
    document.documentElement.dataset.reduceAnimations === 'true'
  );
}

function originFor(placement: MenuPlacement): string {
  if (placement === 'above-start') return 'bottom left';
  if (placement === 'above-end') return 'bottom right';
  if (placement === 'below-start') return 'top left';
  return 'top right';
}

function anchorRadiusPx(anchor: HTMLElement, rect: DOMRect): number {
  const raw = parseFloat(getComputedStyle(anchor).borderRadius) || 0;
  const maxR = Math.min(rect.width, rect.height) / 2;
  return Math.min(maxR, raw > 0 ? raw : 10);
}

/** Contextual glass menu that morphs from its trigger button's bounds. */
export function Menu({
  anchor,
  placement = 'below-end',
  onClose,
  label,
  matchWidth,
  panelClassName = 'max-w-[300px] min-w-[185px]',
  children,
}: MenuProps) {
  const panel = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const closingRef = useRef(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const revealAnchorTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [closing, setClosing] = useState(false);

  // Anchor the menu's corner directly onto the trigger button so the circle expands out of its exact spot.
  const [position] = useState<React.CSSProperties>(() => {
    const rect = anchor.getBoundingClientRect();
    const pad = 8;
    const width = matchWidth ? { minWidth: rect.width } : {};
    if (placement === 'above-start') {
      const bottom = Math.max(pad, window.innerHeight - rect.bottom);
      return { left: Math.max(pad, rect.left), bottom, maxHeight: window.innerHeight - bottom - pad, ...width };
    }
    if (placement === 'above-end') {
      const bottom = Math.max(pad, window.innerHeight - rect.bottom);
      return { right: Math.max(pad, window.innerWidth - rect.right), bottom, maxHeight: window.innerHeight - bottom - pad, ...width };
    }
    const top = Math.max(pad, rect.top);
    if (placement === 'below-start') {
      return { left: Math.max(pad, rect.left), top, maxHeight: window.innerHeight - top - pad, ...width };
    }
    return { right: Math.max(pad, window.innerWidth - rect.right), top, maxHeight: window.innerHeight - top - pad, ...width };
  });

  const requestClose = useCallback(
    (refocus = false) => {
      if (closingRef.current) return;
      closingRef.current = true;
      setClosing(true);

      const el = panel.current;
      const inner = content.current;
      const reducedMotion = isReducedMotion();
      if (!el || reducedMotion) {
        anchor.style.opacity = '';
        onClose();
        if (refocus) anchor.focus();
        return;
      }

      const menuRect = el.getBoundingClientRect();
      const anchorRect = anchor.getBoundingClientRect();
      const targetR = anchorRadiusPx(anchor, anchorRect);

      // Lock inner width so items don't wrap while collapsing.
      if (inner) {
        inner.style.width = `${inner.offsetWidth}px`;
      }
      el.style.transition = 'none';
      el.style.minWidth = '0px';
      el.style.width = `${menuRect.width}px`;
      el.style.height = `${menuRect.height}px`;
      el.style.borderRadius = `${MENU_RADIUS}px`;
      el.style.overflow = 'hidden';
      void el.offsetHeight;

      el.style.willChange = 'width, height, border-radius, opacity';
      el.style.transition =
        'width 0.3s var(--spring-close), height 0.3s var(--spring-close), border-radius 0.26s ease-out, opacity 0.1s ease-out 0.2s';
      el.style.width = `${anchorRect.width}px`;
      el.style.height = `${anchorRect.height}px`;
      el.style.borderRadius = `${targetR}px`;
      el.style.opacity = '0';

      if (inner) {
        inner.style.transition = 'opacity 0.1s ease-in, transform 0.22s ease-in';
        inner.style.opacity = '0';
        inner.style.transform = 'scale(0.86)';
      }

      revealAnchorTimer.current = setTimeout(() => {
        anchor.style.opacity = '';
      }, 190);

      closeTimer.current = setTimeout(() => {
        onClose();
        if (refocus) anchor.focus();
      }, 310);
    },
    [anchor, onClose],
  );

  useLayoutEffect(() => {
    const el = panel.current;
    const inner = content.current;
    if (!el) return;

    const reducedMotion = isReducedMotion();
    const prevAnchorTransition = anchor.style.transition;

    anchor.style.transition = 'none';
    anchor.style.opacity = '0';

    if (reducedMotion) {
      return () => {
        anchor.style.opacity = '';
        anchor.style.transition = prevAnchorTransition;
      };
    }

    // Clear prior inline dimensions before measuring (React StrictMode mounts twice).
    el.style.transition = 'none';
    el.style.width = '';
    el.style.height = '';
    el.style.minWidth = '';
    el.style.overflow = '';
    if (inner) inner.style.width = '';

    const fullW = el.offsetWidth;
    const fullH = el.offsetHeight;
    const anchorRect = anchor.getBoundingClientRect();
    const startR = anchorRadiusPx(anchor, anchorRect);

    if (inner) {
      inner.style.width = `${inner.offsetWidth}px`;
      inner.style.transition = 'none';
      inner.style.opacity = '0';
      inner.style.transform = 'scale(0.86)';
    }

    el.style.willChange = 'width, height, border-radius';
    el.style.transition = 'none';
    el.style.minWidth = '0px';
    el.style.overflow = 'hidden';
    el.style.width = `${anchorRect.width}px`;
    el.style.height = `${anchorRect.height}px`;
    el.style.borderRadius = `${startR}px`;

    void el.offsetHeight;

    let settleTimer: ReturnType<typeof setTimeout> | null = null;
    const raf = requestAnimationFrame(() => {
      el.style.transition =
        'width 0.5s var(--spring-hero), height 0.5s var(--spring-hero), border-radius 0.34s ease-out';
      el.style.width = `${fullW}px`;
      el.style.height = `${fullH}px`;
      el.style.borderRadius = `${MENU_RADIUS}px`;

      if (inner) {
        inner.style.transition = 'opacity 0.22s ease-out 0.06s, transform 0.46s var(--spring-soft) 0.03s';
        inner.style.opacity = '1';
        inner.style.transform = 'scale(1)';
      }

      // Release fixed dimensions after settling so submenus can resize.
      settleTimer = setTimeout(() => {
        if (!closingRef.current) {
          el.style.width = '';
          el.style.height = '';
          el.style.minWidth = '';
          el.style.overflow = '';
          el.style.willChange = 'auto';
          if (inner) inner.style.width = '';
        }
      }, 520);
    });

    return () => {
      cancelAnimationFrame(raf);
      if (settleTimer) clearTimeout(settleTimer);
      if (closeTimer.current) clearTimeout(closeTimer.current);
      if (revealAnchorTimer.current) clearTimeout(revealAnchorTimer.current);
      el.style.width = '';
      el.style.height = '';
      el.style.minWidth = '';
      el.style.overflow = '';
      el.style.borderRadius = '';
      el.style.willChange = '';
      if (inner) {
        inner.style.width = '';
        inner.style.opacity = '';
        inner.style.transform = '';
      }
      anchor.style.opacity = '';
      anchor.style.transition = prevAnchorTransition;
    };
  }, [anchor]);

  useEffect(() => {
    panel.current?.querySelector<HTMLElement>('[role^="menuitem"]')?.focus({ preventScroll: true });
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        requestClose(true);
      } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        const items = [...(panel.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]:not(:disabled)') ?? [])];
        const index = items.indexOf(document.activeElement as HTMLElement);
        const next = event.key === 'ArrowDown' ? index + 1 : index - 1;
        items[(next + items.length) % items.length]?.focus();
      }
    };
    const onPointerDown = (event: PointerEvent) => {
      if (!panel.current?.contains(event.target as Node)) requestClose();
    };
    const onScroll = (event: Event) => {
      if (!panel.current?.contains(event.target as Node)) requestClose();
    };
    const onResize = () => requestClose();
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  }, [requestClose]);

  return createPortal(
    <>
      <div
        className={`fixed inset-0 z-[calc(var(--z-contextual-menus)-1)] ${closing ? 'pointer-events-none' : ''}`}
        onPointerDown={() => requestClose()}
        aria-hidden="true"
      />
      <div
        ref={panel}
        className={`fixed z-(--z-contextual-menus) overflow-y-auto rounded-[16px] border-[0.5px] border-vibrant-divider bg-(--menuMaterialBackground) p-[6px] shadow-[inset_0_0.5px_0_rgba(255,255,255,0.28),0_12px_40px_var(--glassMaterialShadowColor)] [backdrop-filter:saturate(2.2)_blur(32px)] [contain:layout_style] ${panelClassName} ${closing ? 'pointer-events-none' : ''}`}
        style={position}
        role="menu"
        aria-label={label}
      >
        <div ref={content} style={{ transformOrigin: originFor(placement) }}>
          {children}
        </div>
      </div>
    </>,
    document.body,
  );
}

interface MenuItemProps {
  onSelect: () => void;
  icon?: ReactNode;
  /** Optional subtitle below the label (Android's IosMenuRow description). */
  description?: string | null;
  /** Shows a checkmark (a radio-style choice); null leaves the space empty. */
  checked?: boolean | null;
  destructive?: boolean;
  disabled?: boolean;
  /** Extra text at the trailing edge. */
  trailing?: ReactNode;
  children: ReactNode;
}

export function MenuItem({
  onSelect,
  icon,
  description,
  checked,
  destructive,
  disabled,
  trailing,
  children,
}: MenuItemProps) {
  return (
    <button
      className="flex min-h-7 w-full items-center gap-2 rounded-[9px] px-2 py-1 text-start type-body text-primary transition-colors duration-100 enabled:hover:bg-quinary focus-visible:bg-quinary disabled:text-tertiary data-destructive:text-destructive"
      role={checked === undefined ? 'menuitem' : 'menuitemradio'}
      aria-checked={checked === undefined ? undefined : !!checked}
      data-destructive={destructive || undefined}
      disabled={disabled}
      onClick={onSelect}
    >
      {checked !== undefined && <span className="inline-grid w-3.5 flex-none place-items-center text-key">{checked && <Check size={14} strokeWidth={2.6} />}</span>}
      {icon && <span className="inline-grid w-5 flex-none place-items-center text-secondary">{icon}</span>}
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate">{children}</span>
        {description && <span className="truncate text-[11px] leading-[14px] text-secondary">{description}</span>}
      </span>
      {trailing && <span className="flex-none text-secondary">{trailing}</span>}
    </button>
  );
}

/** Side-by-side quick action tiles across the top of a track menu (Android's IosMenuQuickActions). */
export function MenuQuickActions({ children }: { children: ReactNode }) {
  return <div className="grid auto-cols-fr grid-flow-col gap-1 px-0.5 py-0.5">{children}</div>;
}

/** One tile of MenuQuickActions: icon stacked over a short centered label. */
export function MenuQuickAction({
  icon,
  label,
  active = false,
  disabled = false,
  onSelect,
}: {
  icon: ReactNode;
  label: string;
  active?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onClick={onSelect}
      className="flex flex-col items-center justify-center gap-1 rounded-[10px] px-1.5 py-2 text-center transition-colors duration-100 enabled:hover:bg-quinary focus-visible:bg-quinary disabled:opacity-45"
    >
      <span className={active ? 'text-key' : 'text-primary'}>{icon}</span>
      <span className="max-w-full truncate text-[11px] leading-[14px] font-medium text-primary">{label}</span>
    </button>
  );
}

export function MenuSeparator() {
  return <div className="mx-2 my-[5px] border-t-[0.5px] border-t-vibrant-divider" role="separator" />;
}

/** A non-interactive heading inside a menu. */
export function MenuHeader({ children }: { children: ReactNode }) {
  return <div className="px-2 pt-1.5 pb-1 type-subhead-emphasized text-secondary">{children}</div>;
}

const MENU_VIEW_OUT_MS = 190;
const MENU_VIEW_RESIZE_MS = 290;
const MENU_VIEW_RESIZE_EASING = 'cubic-bezier(0.22, 1, 0.36, 1)';

interface LeavingMenuView {
  id: number;
  key: string;
  direction: 'forward' | 'back';
  node: ReactNode;
}

/**
 * Reusable GPU-friendly submenu transition container for `<Menu>`.
 * - Smoothly expands/shrinks the menu container (width & height, 290ms ease-out deceleration)
 *   whenever the active view changes, preserving anchor position and preventing jumps.
 * - Cross-slides & fades incoming/outgoing content (transform + opacity, <= 190ms ease-out).
 * - Manages focus on forward/back navigation, handles rapid clicks mid-transition from the
 *   current animated size, and respects both OS and in-app reduced motion.
 */
export function MenuView({
  viewKey,
  depth,
  children,
}: {
  /** Stable key identifying the active menu view (e.g. 'main', 'playlists', 'sleep-timer'). */
  viewKey: string;
  /** Navigation depth: 0 for root menu, 1+ for nested submenus. */
  depth: number;
  children: ReactNode;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const incomingRef = useRef<HTMLDivElement>(null);
  const prevRef = useRef<{ key: string; depth: number; node: ReactNode }>({
    key: viewKey,
    depth,
    node: children,
  });
  const lastSizeRef = useRef<{ w: number; h: number }>({ w: 0, h: 0 });
  const resizingRef = useRef(false);
  const savedFocusByDepth = useRef<Map<number, HTMLElement>>(new Map());
  const seqRef = useRef(0);
  const clearTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const resizeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const resizeRafRef = useRef<number>(0);
  const focusRafRef = useRef<number>(0);
  const [leaving, setLeaving] = useState<LeavingMenuView | null>(null);
  const [direction, setDirection] = useState<'forward' | 'back' | null>(null);
  const reducedMotion = isReducedMotion();

  // Keep track of the live resting size so expand/shrink always starts from the exact outgoing dimensions.
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const measure = () => {
      if (resizingRef.current) return;
      const rect = el.getBoundingClientRect();
      const w = rect.width || el.offsetWidth;
      const h = rect.height || el.offsetHeight;
      if (w > 0 || h > 0) {
        lastSizeRef.current = { w, h };
      }
    };
    measure();
    if (typeof ResizeObserver !== 'function') return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useLayoutEffect(() => {
    const prev = prevRef.current;
    const container = containerRef.current;
    const incoming = incomingRef.current;
    if (prev.key === viewKey) {
      prev.node = children;
      if (container && !resizingRef.current) {
        const w = container.offsetWidth;
        const h = container.offsetHeight;
        if (w > 0 || h > 0) lastSizeRef.current = { w, h };
      }
      return;
    }

    const nextDir: 'forward' | 'back' = depth < prev.depth ? 'back' : 'forward';
    if (nextDir === 'forward' && document.activeElement instanceof HTMLElement && container?.contains(document.activeElement)) {
      savedFocusByDepth.current.set(prev.depth, document.activeElement);
    }

    if (clearTimerRef.current) {
      clearTimeout(clearTimerRef.current);
      clearTimerRef.current = null;
    }
    if (resizeTimerRef.current) {
      clearTimeout(resizeTimerRef.current);
      resizeTimerRef.current = null;
    }
    cancelAnimationFrame(resizeRafRef.current);

    if (isReducedMotion()) {
      resizingRef.current = false;
      if (container) {
        container.style.transition = '';
        container.style.width = '';
        container.style.height = '';
        container.style.willChange = '';
        container.removeAttribute('data-submenu-resizing');
      }
      setLeaving(null);
      setDirection(null);
    } else {
      const id = ++seqRef.current;
      setLeaving({ id, key: prev.key, direction: nextDir, node: prev.node });
      setDirection(nextDir);

      // Animate container dimensions from current (possibly mid-flight) size to the new view's natural size.
      if (container && incoming) {
        const midRect = container.getBoundingClientRect();
        const fromW = resizingRef.current && midRect.width > 0 ? midRect.width : lastSizeRef.current.w;
        const fromH = resizingRef.current && midRect.height > 0 ? midRect.height : lastSizeRef.current.h;

        container.style.transition = 'none';
        container.style.width = '';
        container.style.height = '';
        const toW = incoming.offsetWidth || container.offsetWidth;
        const toH = incoming.offsetHeight || container.offsetHeight;

        const shouldAnimateSize = (fromW > 0 && Math.abs(toW - fromW) > 1) || (fromH > 0 && Math.abs(toH - fromH) > 1);
        if (shouldAnimateSize) {
          resizingRef.current = true;
          container.setAttribute('data-submenu-resizing', toH >= fromH ? 'expand' : 'shrink');
          container.style.willChange = 'width, height';
          if (fromW > 0) container.style.width = `${fromW}px`;
          if (fromH > 0) container.style.height = `${fromH}px`;
          void container.offsetHeight;

          const startResize = () => {
            if (seqRef.current !== id) return;
            container.style.transition = `width ${MENU_VIEW_RESIZE_MS}ms ${MENU_VIEW_RESIZE_EASING}, height ${MENU_VIEW_RESIZE_MS}ms ${MENU_VIEW_RESIZE_EASING}`;
            if (toW > 0) container.style.width = `${toW}px`;
            if (toH > 0) container.style.height = `${toH}px`;
            lastSizeRef.current = { w: toW, h: toH };
          };
          resizeRafRef.current = requestAnimationFrame(startResize);

          resizeTimerRef.current = setTimeout(() => {
            resizeTimerRef.current = null;
            if (seqRef.current !== id) return;
            resizingRef.current = false;
            container.style.transition = '';
            container.style.width = '';
            container.style.height = '';
            container.style.willChange = '';
            container.removeAttribute('data-submenu-resizing');
          }, MENU_VIEW_RESIZE_MS + 20);
        } else {
          resizingRef.current = false;
          container.removeAttribute('data-submenu-resizing');
          if (toW > 0 || toH > 0) lastSizeRef.current = { w: toW, h: toH };
        }
      }

      clearTimerRef.current = setTimeout(() => {
        clearTimerRef.current = null;
        setLeaving((curr) => (curr && curr.id === id ? null : curr));
      }, MENU_VIEW_OUT_MS);
    }

    prevRef.current = { key: viewKey, depth, node: children };

    cancelAnimationFrame(focusRafRef.current);
    focusRafRef.current = requestAnimationFrame(() => {
      if (nextDir === 'back') {
        const saved = savedFocusByDepth.current.get(depth);
        savedFocusByDepth.current.delete(depth);
        if (saved && saved.isConnected && !saved.hasAttribute('disabled')) {
          saved.focus({ preventScroll: true });
          return;
        }
      }
      const firstItem = incomingRef.current?.querySelector<HTMLElement>('[role^="menuitem"]:not(:disabled)');
      firstItem?.focus({ preventScroll: true });
    });
  }, [viewKey, depth, children]);

  useEffect(() => {
    const container = containerRef.current;
    return () => {
      resizingRef.current = false;
      if (clearTimerRef.current) clearTimeout(clearTimerRef.current);
      if (resizeTimerRef.current) clearTimeout(resizeTimerRef.current);
      cancelAnimationFrame(resizeRafRef.current);
      cancelAnimationFrame(focusRafRef.current);
      if (container) {
        container.style.transition = '';
        container.style.width = '';
        container.style.height = '';
        container.style.willChange = '';
        container.removeAttribute('data-submenu-resizing');
      }
    };
  }, []);

  const inClass =
    !reducedMotion && direction === 'forward'
      ? 'animate-menu-view-in-forward'
      : !reducedMotion && direction === 'back'
        ? 'animate-menu-view-in-back'
        : '';

  const outClass =
    leaving?.direction === 'back'
      ? 'animate-menu-view-out-back'
      : 'animate-menu-view-out-forward';

  return (
    <div ref={containerRef} className="relative overflow-hidden">
      {leaving && !reducedMotion && (
        <div
          key={`leaving-${leaving.id}`}
          aria-hidden="true"
          data-submenu-leaving={leaving.direction}
          className={`pointer-events-none absolute top-0 right-0 left-0 will-change-[transform,opacity] ${outClass}`}
        >
          {leaving.node}
        </div>
      )}
      <div
        ref={incomingRef}
        key={viewKey}
        data-submenu-view={viewKey}
        data-submenu-direction={direction ?? 'initial'}
        className={`relative will-change-[transform,opacity] ${inClass}`}
      >
        {children}
      </div>
    </div>
  );
}
