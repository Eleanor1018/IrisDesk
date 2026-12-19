import { Clipboard, MousePointerClick, ShieldAlert, ShieldCheck, X } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { Status } from '../api/backend';
import type { ActionFeedback } from '../types/console';
import { InlineNotice } from './ui/InlineNotice';
import { Switch } from './ui/Switch';

interface ApprovalModalProps {
  status: Status;
  busyAction: string | null;
  feedback: ActionFeedback | null;
  onApprove: (control: boolean, clipboard: boolean) => void;
  onRefuse: () => void;
}

/**
 * Prominent host approval overlay shown whenever backend enters `approval` phase.
 * Security default: both allowControl and allowClipboard always start OFF (false).
 */
export function ApprovalModal({
  status,
  busyAction,
  feedback,
  onApprove,
  onRefuse,
}: ApprovalModalProps) {
  const [allowControl, setAllowControl] = useState<boolean>(false);
  const [allowClipboard, setAllowClipboard] = useState<boolean>(false);
  const refuseBtnRef = useRef<HTMLButtonElement | null>(null);

  // Reset sensitive permission toggles to OFF for every peer request.
  useEffect(() => {
    setAllowControl(false);
    setAllowClipboard(false);
    refuseBtnRef.current?.focus();
  }, [status.peer]);

  const isBusy = busyAction === 'approve' || busyAction === 'stop';

  return (
    <div className="approval-backdrop">
      <div
        className="approval-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="approval-dialog-title"
        aria-describedby="approval-dialog-desc"
      >
        <div className="card-head">
          <div className="card-icon card-icon--pink">
            <ShieldAlert size={22} aria-hidden="true" />
          </div>
          <div>
            <h2 id="approval-dialog-title" className="card-title">
              收到远程接入请求，请确认授权
            </h2>
            <p id="approval-dialog-desc" className="card-subtitle">
              请核对接入方标识，再决定是否允许其观看本机屏幕及开启额外权限。
            </p>
          </div>
        </div>

        <div className="approval-peer">
          <ShieldCheck size={24} aria-hidden="true" />
          <div>
            <div className="approval-peer__name">{status.peer || '未提供标识的接入方'}</div>
            <div className="approval-peer__sub">
              {status.route
                ? `接入路由：${status.route}`
                : status.message || '对方已提交有效的一次性邀请码'}
            </div>
          </div>
        </div>

        <div className="page-stack">
          <Switch
            emphasized
            label="允许远程操控鼠标与键盘"
            description={
              allowControl
                ? '已开启：批准后对方可向本机发送键鼠操作。'
                : '默认关闭：批准后对方仅可观看本机屏幕画面。'
            }
            checked={allowControl}
            onChange={setAllowControl}
            disabled={isBusy}
          />

          <Switch
            emphasized
            label="允许同步剪贴板内容"
            description={
              allowClipboard
                ? '已开启：批准后双方可互相传输剪贴板文本。'
                : '默认关闭：本机复制的敏感内容不会发送到对端。'
            }
            checked={allowClipboard}
            onChange={setAllowClipboard}
            disabled={isBusy}
          />
        </div>

        <div className="hero-pills">
          <span className="meta-chip">
            <MousePointerClick size={12} aria-hidden="true" />
            键鼠控制：{allowControl ? '允许' : '禁止（仅观看）'}
          </span>
          <span className="meta-chip">
            <Clipboard size={12} aria-hidden="true" />
            剪贴板：{allowClipboard ? '允许同步' : '关闭'}
          </span>
        </div>

        {feedback ? <InlineNotice tone={feedback.tone} message={feedback.message} /> : null}

        <div className="approval-actions">
          <button
            ref={refuseBtnRef}
            type="button"
            className="btn btn--danger-tonal btn--lg"
            disabled={isBusy}
            onClick={onRefuse}
          >
            <X size={16} aria-hidden="true" />
            <span>{busyAction === 'stop' ? '正在拒绝…' : '拒绝接入'}</span>
          </button>

          <button
            type="button"
            className="btn btn--primary btn--lg"
            disabled={isBusy}
            onClick={() => onApprove(allowControl, allowClipboard)}
          >
            <ShieldCheck size={16} aria-hidden="true" />
            <span>{busyAction === 'approve' ? '正在授权…' : '批准并开始共享'}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
