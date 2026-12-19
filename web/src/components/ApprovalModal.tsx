import { ShieldAlert, ShieldCheck, X } from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import type { Status } from '../api/backend';
import type { ActionFeedback } from '../types/console';
import { InlineNotice } from './ui/InlineNotice';
import { Switch } from './ui/Switch';

interface ApprovalModalProps {
  status: Status;
  busyAction: string | null;
  pollError: string | null;
  onApprove: (id: string, control: boolean, clipboard: boolean) => Promise<ActionFeedback | null>;
  onRefuse: () => Promise<ActionFeedback | null>;
}

// App keys this component by approvalId: even consecutive requests from the
// same peer get new defaults, focus and command feedback before first paint.
export function ApprovalModal({
  status,
  busyAction,
  pollError,
  onApprove,
  onRefuse,
}: ApprovalModalProps) {
  const [allowControl, setAllowControl] = useState(false);
  const [allowClipboard, setAllowClipboard] = useState(false);
  const [feedback, setFeedback] = useState<ActionFeedback | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const refuse = useRef<HTMLButtonElement>(null);
  const busy = busyAction === 'approve' || busyAction === 'stop';
  const invalid = !status.approvalId.trim() || Boolean(pollError);
  const clipboard = status.clipboardRequested && allowClipboard;

  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    refuse.current?.focus();
    return () => element?.close();
  }, []);

  const decide = async (accept: boolean) => {
    if (busy || (accept && invalid)) return;
    setFeedback(null);
    const result = accept
      ? await onApprove(status.approvalId, allowControl, clipboard)
      : await onRefuse();
    setFeedback(result);
  };

  return (
    <dialog
      ref={dialog}
      className="approval-dialog"
      role="alertdialog"
      aria-labelledby="approval-dialog-title"
      aria-describedby="approval-dialog-desc"
      onCancel={(event) => {
        event.preventDefault();
        void decide(false);
      }}
    >
      <div className="card-head">
        <div className="card-icon card-icon--pink">
          <ShieldAlert size={22} aria-hidden="true" />
        </div>
        <div>
          <h2 id="approval-dialog-title" className="card-title">允许对方查看你的屏幕？</h2>
          <p id="approval-dialog-desc" className="card-subtitle">请先核对连接方，再选择本次权限。</p>
        </div>
      </div>

      <div className="approval-peer">
        <div>
          <div className="approval-peer__name">{status.peer || '未提供设备标识'}</div>
          {status.route ? <div className="approval-peer__sub">{status.route}</div> : null}
        </div>
      </div>

      <div className="page-stack">
        <Switch
          emphasized
          label="允许使用键盘和鼠标"
          description={allowControl ? '对方可在这台电脑上点击、输入和操作应用。' : '关闭时，对方只能观看屏幕。'}
          checked={allowControl}
          onChange={setAllowControl}
          disabled={busy || invalid}
        />
        {status.clipboardRequested ? (
          <Switch
            label="同步剪贴板文本"
            description="双方新复制的文本会互相发送，可能包含密码或验证码。"
            checked={clipboard}
            onChange={setAllowClipboard}
            disabled={busy || invalid}
          />
        ) : null}
      </div>

      {invalid ? (
        <InlineNotice tone="error" message="无法确认当前请求。请拒绝后让对方重新连接。" />
      ) : feedback ? <InlineNotice tone={feedback.tone} message={feedback.message} /> : null}

      <div className="approval-actions">
        <button
          ref={refuse}
          type="button"
          className="btn btn--danger-tonal btn--lg"
          disabled={busy}
          onClick={() => void decide(false)}
        >
          <X size={16} aria-hidden="true" />
          <span>{busyAction === 'stop' ? '正在拒绝…' : '拒绝连接'}</span>
        </button>
        <button
          type="button"
          className="btn btn--primary btn--lg"
          disabled={busy || invalid}
          onClick={() => void decide(true)}
        >
          <ShieldCheck size={16} aria-hidden="true" />
          <span>{busyAction === 'approve' ? '正在授权…' : allowControl ? '共享并允许控制' : '共享屏幕'}</span>
        </button>
      </div>
    </dialog>
  );
}
