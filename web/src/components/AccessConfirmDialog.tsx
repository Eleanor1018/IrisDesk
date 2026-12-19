import { useEffect, useId, useRef } from 'react';
import { AlertCircle, ShieldCheck } from 'lucide-react';
import { formatShortPeerId } from '../api/backend';
import type { PeerAccess } from '../api/backend';

interface AccessConfirmDialogProps {
  peerId: string;
  peerName: string;
  currentAccess: PeerAccess;
  targetAccess: 'view' | 'control';
  busy: boolean;
  stale: boolean;
  error: string;
  onConfirm: () => void;
  onCancel: () => void;
  onRevertToAsk: () => void;
}

export function AccessConfirmDialog({
  peerId,
  peerName,
  currentAccess,
  targetAccess,
  busy,
  stale,
  error,
  onConfirm,
  onCancel,
  onRevertToAsk,
}: AccessConfirmDialogProps) {
  const titleId = useId();
  const cardRef = useRef<HTMLDivElement | null>(null);
  const cancelBtnRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    cancelBtnRef.current?.focus();
  }, [peerId, targetAccess]);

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
      const focusables = Array.from(
        card.querySelectorAll<HTMLElement>(
          'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), [tabindex]:not([tabindex="-1"])',
        ),
      );
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (!first || !last) {
        ev.preventDefault();
        card.focus();
        return;
      }
      if (first === last) {
        ev.preventDefault();
        first.focus();
        return;
      }
      const active = document.activeElement as HTMLElement | null;
      if (ev.shiftKey) {
        if (!active || active === first || active === card || !card.contains(active)) {
          ev.preventDefault();
          last.focus();
        }
      } else if (!active || active === last || active === card || !card.contains(active)) {
        ev.preventDefault();
        first.focus();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [busy, onCancel]);

  const isControl = targetAccess === 'control';
  const permissionLabel = isControl ? '允许控制 · 免确认' : '允许观看 · 免确认';
  const confirmLabel = isControl ? '确认允许控制' : '确认允许观看';
  const displayError = error || (stale ? '状态已过期，请稍后重试。' : '');

  return (
    <div
      className="modal-scrim"
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget && !busy) {
          onCancel();
        }
      }}
    >
      <div
        ref={cardRef}
        className="modal-card"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
      >
        <div className="modal-head">
          <div className={isControl ? 'icon-badge is-danger' : 'icon-badge is-primary'}>
            <ShieldCheck size={20} />
          </div>
          <h2 id={titleId} className="modal-title">
            确认本机访问权限
          </h2>
        </div>

        <div className="peer-callout">
          <div className="peer-callout-row">
            <span className="field-caption">设备</span>
            <span className="peer-value">{peerName}</span>
          </div>
          <div className="peer-callout-id">
            <span className="field-caption">设备 ID</span>
            <code className="peer-id-chip" title={peerId}>
              {formatShortPeerId(peerId)}
            </code>
          </div>
          <div className="peer-callout-id">
            <span className="field-caption">访问本机</span>
            <span className={isControl ? 'access-pill is-control' : 'access-pill is-view'}>
              {permissionLabel}
            </span>
          </div>
        </div>

        {displayError ? (
          <div className="inline-error" role="alert">
            <AlertCircle size={16} />
            <span>{displayError}</span>
          </div>
        ) : null}

        <div className="modal-actions">
          <button
            ref={cancelBtnRef}
            type="button"
            className="btn btn-tonal"
            disabled={busy}
            onClick={onCancel}
          >
            取消
          </button>
          <button
            type="button"
            className={isControl ? 'btn btn-danger' : 'btn btn-filled'}
            disabled={busy || stale}
            onClick={onConfirm}
          >
            {confirmLabel}
          </button>
        </div>

        {currentAccess !== 'ask' ? (
          <button
            type="button"
            className="btn btn-text-sm modal-revert-btn"
            disabled={busy}
            onClick={onRevertToAsk}
          >
            恢复每次确认
          </button>
        ) : null}
      </div>
    </div>
  );
}
