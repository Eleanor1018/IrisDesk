import { useEffect, useId, useRef } from 'react';
import { AlertCircle, ShieldCheck } from 'lucide-react';
import type { PeerAccess } from '../api/backend';
import { useModalKeys } from './ConfirmDialog';
import { Fingerprint } from './UiParts';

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

  useModalKeys(cardRef, busy, onCancel);

  const isControl = targetAccess === 'control';
  const permissionLabel = isControl ? '允许控制' : '允许观看';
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
            <span className="field-caption">访问本机</span>
            <span className={isControl ? 'access-pill is-control' : 'access-pill is-view'}>
              {permissionLabel}
            </span>
          </div>
          <Fingerprint peerId={peerId} />
        </div>

        <p className="modal-body">
          以后连接无需你确认。
        </p>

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
