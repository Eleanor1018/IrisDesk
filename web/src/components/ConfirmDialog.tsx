import { useEffect, useId, useRef } from 'react';
import type { RefObject } from 'react';
import { AlertCircle } from 'lucide-react';

const FOCUSABLE =
  'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), summary, [tabindex]:not([tabindex="-1"])';

/** Keeps Tab inside an open modal and lets Escape cancel it. */
export function useModalKeys(
  cardRef: RefObject<HTMLDivElement | null>,
  busy: boolean,
  onCancel: () => void,
) {
  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        if (!busy) {
          ev.preventDefault();
          onCancel();
        }
        return;
      }
      const card = cardRef.current;
      if (ev.key !== 'Tab' || !card) return;
      const items = Array.from(card.querySelectorAll<HTMLElement>(FOCUSABLE));
      const first = items[0];
      const last = items[items.length - 1];
      if (!first || !last) {
        ev.preventDefault();
        card.focus();
        return;
      }
      const active = document.activeElement;
      const outside = !active || active === card || !card.contains(active);
      if (ev.shiftKey ? outside || active === first : outside || active === last) {
        ev.preventDefault();
        (ev.shiftKey ? last : first).focus();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [busy, cardRef, onCancel]);
}

export interface ConfirmRequest {
  title: string;
  body?: string;
  confirmLabel: string;
  run: () => void;
}

export function ConfirmDialog({
  request,
  onClose,
}: {
  request: ConfirmRequest;
  onClose: () => void;
}) {
  const titleId = useId();
  const bodyId = useId();
  const cardRef = useRef<HTMLDivElement | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  useModalKeys(cardRef, false, onClose);

  useEffect(() => {
    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    cancelRef.current?.focus();
    return () => {
      if (previous?.isConnected) previous.focus();
    };
  }, []);

  return (
    <div
      className="modal-scrim"
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget) onClose();
      }}
    >
      <div
        ref={cardRef}
        className="modal-card"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={request.body ? bodyId : undefined}
        tabIndex={-1}
      >
        <div className="modal-head">
          <div className="icon-badge is-danger">
            <AlertCircle size={20} />
          </div>
          <h2 id={titleId} className="modal-title">
            {request.title}
          </h2>
        </div>
        {request.body ? (
          <p id={bodyId} className="modal-body">
            {request.body}
          </p>
        ) : null}
        <div className="modal-actions">
          <button ref={cancelRef} type="button" className="btn btn-tonal-subtle" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="btn btn-danger"
            onClick={() => {
              onClose();
              request.run();
            }}
          >
            {request.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
