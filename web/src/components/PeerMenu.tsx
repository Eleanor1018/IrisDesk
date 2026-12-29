import { useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { MoreHorizontal } from 'lucide-react';

export interface MenuAction {
  label: string;
  icon: ReactNode;
  danger?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

/** Secondary device actions. `info` is plain text above the menu items. */
export function PeerMenu({
  label,
  info,
  actions,
}: {
  label: string;
  info: ReactNode;
  actions: readonly MenuAction[];
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const items = () =>
      Array.from(
        rootRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? [],
      );
    items()[0]?.focus();
    rootRef.current?.querySelector('.peer-menu')?.scrollIntoView({ block: 'nearest' });

    const onPointerDown = (ev: PointerEvent) => {
      if (ev.target instanceof Node && !rootRef.current?.contains(ev.target)) setOpen(false);
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
        return;
      }
      if (ev.key === 'Tab') {
        setOpen(false);
        return;
      }
      const list = items();
      const step = { ArrowDown: 1, ArrowUp: -1 }[ev.key];
      let next: number;
      if (step) {
        const index = list.findIndex((item) => item === document.activeElement);
        next = (index + step + list.length) % list.length;
      } else if (ev.key === 'Home') next = 0;
      else if (ev.key === 'End') next = list.length - 1;
      else return;
      ev.preventDefault();
      list[next]?.focus();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  return (
    <div className="peer-menu-root" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className="icon-btn-sm"
        aria-label={label}
        title="更多操作"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((shown) => !shown)}
      >
        <MoreHorizontal size={17} />
      </button>
      {open ? (
        <div className="peer-menu">
          <div className="peer-menu-info">{info}</div>
          <div role="menu" aria-label={label}>
            {actions.map((action) => (
              <button
                key={action.label}
                type="button"
                role="menuitem"
                className={action.danger ? 'peer-menu-item is-danger' : 'peer-menu-item'}
                disabled={action.disabled}
                onClick={() => {
                  // Hand focus back first so a dialog can restore it later.
                  triggerRef.current?.focus();
                  setOpen(false);
                  action.onSelect();
                }}
              >
                {action.icon}
                <span>{action.label}</span>
              </button>
            ))}
          </div>
        </div>
      ) : null}
    </div>
  );
}
