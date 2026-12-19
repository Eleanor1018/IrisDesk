import { useEffect, useRef } from 'react';
import { AlertCircle, ShieldCheck } from 'lucide-react';
import { Switch } from './UiParts';

interface ApprovalDialogProps {
  peer: string;
  approvalId: string;
  clipboardRequested: boolean;
  allowControl: boolean;
  allowClipboard: boolean;
  onToggleControl: (next: boolean) => void;
  onToggleClipboard: (next: boolean) => void;
  onApprove: () => void;
  onReject: () => void;
  busy: boolean;
  stale: boolean;
  error: string;
}

export function ApprovalDialog({
  peer,
  approvalId,
  clipboardRequested,
  allowControl,
  allowClipboard,
  onToggleControl,
  onToggleClipboard,
  onApprove,
  onReject,
  busy,
  stale,
  error,
}: ApprovalDialogProps) {
  const rejectRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    rejectRef.current?.focus();
  }, [approvalId]);

  const canApprove = !busy && !stale && approvalId.trim().length > 0;

  return (
    <div className="modal-scrim" role="presentation">
      <div
        className="modal-card"
        role="dialog"
        aria-modal="true"
        aria-labelledby="approval-dialog-title"
      >
        <div className="modal-head">
          <div className="icon-badge is-primary">
            <ShieldCheck size={22} />
          </div>
          <h2 id="approval-dialog-title" className="modal-title">
            连接请求
          </h2>
        </div>

        <div className="peer-callout">
          <span className="field-caption">请求方</span>
          <strong className="peer-value">{peer.trim() || '未知设备'}</strong>
        </div>

        <div className="modal-toggles">
          <div className="setting-row">
            <span className="setting-label">远程控制</span>
            <Switch
              checked={allowControl}
              onChange={onToggleControl}
              disabled={busy}
              ariaLabel="远程控制"
            />
          </div>
          {clipboardRequested ? (
            <div className="setting-row">
              <span className="setting-label">剪贴板同步</span>
              <Switch
                checked={allowClipboard}
                onChange={onToggleClipboard}
                disabled={busy}
                ariaLabel="剪贴板同步"
              />
            </div>
          ) : null}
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
            允许
          </button>
        </div>
      </div>
    </div>
  );
}
