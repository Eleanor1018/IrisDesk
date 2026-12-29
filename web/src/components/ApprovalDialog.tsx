import { useEffect, useRef } from 'react';
import { AlertCircle, BookmarkCheck, Clock, Eye, ShieldCheck } from 'lucide-react';
import { isValidPeerId } from '../api/backend';
import { Fingerprint, Switch } from './UiParts';

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])';

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (el) => !el.hasAttribute('disabled') && el.getAttribute('aria-hidden') !== 'true',
  );
}

function formatCountdown(secs: number): string {
  const minutes = Math.floor(secs / 60);
  const seconds = secs % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
}

function formatCountdownAriaLabel(secs: number): string {
  const minutes = Math.floor(secs / 60);
  const seconds = secs % 60;
  if (minutes > 0 && seconds > 0) {
    return `剩余时间 ${minutes} 分 ${seconds} 秒`;
  }
  if (minutes > 0) {
    return `剩余时间 ${minutes} 分钟`;
  }
  return `剩余时间 ${seconds} 秒`;
}

interface ApprovalDialogProps {
  peer: string;
  peerId: string;
  savedPeerName: string;
  viewOnly: boolean;
  approvalId: string;
  checkCode: string;
  clipboardRequested: boolean;
  allowControl: boolean;
  allowClipboard: boolean;
  onToggleControl: (next: boolean) => void;
  onToggleClipboard: (next: boolean) => void;
  onApprove: () => void;
  onReject: () => void;
  busy: boolean;
  stale: boolean;
  remainingSecs: number;
  error: string;
}

export function ApprovalDialog({
  peer,
  peerId,
  savedPeerName,
  viewOnly,
  approvalId,
  checkCode,
  clipboardRequested,
  allowControl,
  allowClipboard,
  onToggleControl,
  onToggleClipboard,
  onApprove,
  onReject,
  busy,
  stale,
  remainingSecs,
  error,
}: ApprovalDialogProps) {
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const rejectRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const onFocusIn = (ev: FocusEvent) => {
      const container = dialogRef.current;
      if (!container) return;
      const target = ev.target;
      if (target instanceof Node && !container.contains(target)) {
        const focusables = getFocusableElements(container);
        (focusables[0] ?? container).focus();
      }
    };

    document.addEventListener('focusin', onFocusIn);
    return () => {
      document.removeEventListener('focusin', onFocusIn);
      if (previous && previous.isConnected) {
        previous.focus();
      }
    };
  }, []);

  useEffect(() => {
    rejectRef.current?.focus();
  }, [approvalId]);

  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && !ev.repeat) {
        ev.preventDefault();
        ev.stopPropagation();
        if (!busy) {
          onReject();
        }
        return;
      }

      if (ev.key !== 'Tab') return;
      const container = dialogRef.current;
      if (!container) return;

      const focusables = getFocusableElements(container);
      if (focusables.length === 0) {
        ev.preventDefault();
        container.focus();
        return;
      }

      const first = focusables[0] ?? container;
      const last = focusables[focusables.length - 1] ?? container;
      const active =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      const inside = active !== null && container.contains(active);

      if (ev.shiftKey) {
        if (!inside || active === first || active === container) {
          ev.preventDefault();
          last.focus();
        }
      } else if (!inside || active === last) {
        ev.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [busy, onReject]);

  const trimmedCheckCode = checkCode.trim();
  const verifiedPeerId = isValidPeerId(peerId) ? peerId : '';
  const verifiedSavedName = verifiedPeerId ? savedPeerName.trim() : '';
  const canApprove =
    !busy && !stale && remainingSecs > 0 && approvalId.trim().length > 0 && trimmedCheckCode.length > 0;
  const normalizedRemainingSecs =
    Number.isFinite(remainingSecs) && remainingSecs > 0 ? Math.ceil(remainingSecs) : 0;
  const showCountdown = !stale && normalizedRemainingSecs > 0;
  const countdownText = showCountdown ? formatCountdown(normalizedRemainingSecs) : '';
  const countdownAriaLabel = showCountdown
    ? formatCountdownAriaLabel(normalizedRemainingSecs)
    : '';

  return (
    <div className="modal-scrim" role="presentation">
      <div
        ref={dialogRef}
        className="modal-card"
        role="dialog"
        aria-modal="true"
        aria-labelledby="approval-dialog-title"
        tabIndex={-1}
      >
        <div className="modal-head">
          <div className="icon-badge is-primary">
            <ShieldCheck size={22} />
          </div>
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: '12px',
              flex: '1 1 auto',
              alignSelf: 'stretch',
              minWidth: 0,
            }}
          >
            <h2 id="approval-dialog-title" className="modal-title">
              连接请求
            </h2>
            {showCountdown ? (
              <span
                className="peer-alias-pill"
                role="timer"
                aria-live="off"
                aria-label={countdownAriaLabel}
                style={{
                  flexShrink: 0,
                  whiteSpace: 'nowrap',
                  fontVariantNumeric: 'tabular-nums',
                }}
              >
                <Clock size={13} aria-hidden="true" style={{ flexShrink: 0 }} />
                <span aria-hidden="true">{countdownText}</span>
              </span>
            ) : null}
          </div>
        </div>

        <div className="peer-callout">
          <div className="peer-callout-row">
            <span className="field-caption">请求方</span>
            <div className="peer-callout-values">
              {verifiedSavedName ? (
                <span className="peer-alias-pill">
                  <BookmarkCheck size={13} />
                  <span>{verifiedSavedName}</span>
                </span>
              ) : null}
              {verifiedSavedName ? null : (
                <strong className="peer-value">
                  {verifiedPeerId ? '未记住的设备' : peer.trim() || '未知设备'}
                </strong>
              )}
            </div>
          </div>
          {verifiedPeerId ? <Fingerprint peerId={verifiedPeerId} /> : null}
        </div>

        {trimmedCheckCode ? (
          <div className="check-code-box">
            <div className="check-code-text">
              <span className="check-code-label">核对码</span>
              <span className="check-code-hint">不一致请拒绝</span>
            </div>
            <strong className="check-code-value">{trimmedCheckCode}</strong>
          </div>
        ) : null}

        <div className="modal-toggles">
          {viewOnly ? (
            <div className="setting-row">
              <span className="setting-label">会话权限</span>
              <span className="meta-pill is-accent">
                <Eye size={13} />
                <span>仅观看</span>
              </span>
            </div>
          ) : (
            <>
              <div className="setting-row">
                <span className="setting-label">允许控制键鼠</span>
                <Switch
                  checked={allowControl}
                  onChange={onToggleControl}
                  disabled={busy}
                  ariaLabel="允许控制键鼠"
                />
              </div>
              {clipboardRequested ? (
                <div className="setting-row">
                  <span className="setting-label">跨设备同步剪贴板</span>
                  <Switch
                    checked={allowClipboard}
                    onChange={onToggleClipboard}
                    disabled={busy}
                    ariaLabel="跨设备同步剪贴板"
                  />
                </div>
              ) : null}
            </>
          )}
        </div>

        {error ? (
          <div className="inline-error" role="alert">
            <AlertCircle size={16} />
            <span>{error}</span>
          </div>
        ) : null}

        <div className="modal-actions">
          <button
            ref={rejectRef}
            type="button"
            className="btn btn-tonal-danger"
            disabled={busy}
            onClick={onReject}
          >
            拒绝
          </button>
          <button
            type="button"
            className="btn btn-filled"
            disabled={!canApprove}
            onClick={onApprove}
          >
            {!viewOnly && allowControl ? '允许控制' : '允许观看'}
          </button>
        </div>
      </div>
    </div>
  );
}
