import { useEffect, useRef, useState } from 'react';
import {
  Activity,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Eye,
  EyeOff,
  Monitor,
  Radio,
  Square,
} from 'lucide-react';
import type { Phase, Status } from '../api/backend';
import { copyText, formatServerHost } from '../lib/storage';

const PHASE_LABELS: Record<Phase, string> = {
  idle: '就绪',
  starting: '正在启动',
  waiting: '等待连接',
  connecting: '正在连接',
  approval: '等待确认',
  streaming: '已连接',
  error: '连接异常',
};

interface SessionPanelProps {
  status: Status;
  serverUrl: string;
  busy: boolean;
  onStop: () => void;
  onCopyError: (msg: string) => void;
}

export function SessionPanel({
  status,
  serverUrl,
  busy,
  onStop,
  onCopyError,
}: SessionPanelProps) {
  const [revealState, setRevealState] = useState<{ invite: string; shown: boolean }>({
    invite: '',
    shown: false,
  });
  const [copied, setCopied] = useState(false);
  const [diagToggle, setDiagToggle] = useState<boolean | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  const invite = status.invite.trim();
  const revealed = invite.length > 0 && revealState.invite === invite && revealState.shown;
  const isStreaming = status.phase === 'streaming';
  const hasDiagnostics =
    Boolean(status.route.trim()) ||
    Boolean(status.hardware.trim()) ||
    status.rtt > 0 ||
    status.fps > 0 ||
    (status.width > 0 && status.height > 0);
  const showDiag = diagToggle ?? isStreaming;

  async function handleCopy() {
    if (!invite) return;
    const ok = await copyText(invite);
    if (!ok) {
      setRevealState({ invite, shown: true });
      onCopyError('无法复制到剪贴板，请手动复制。');
      return;
    }
    setCopied(true);
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = window.setTimeout(() => setCopied(false), 1800);
  }

  return (
    <section className="session-card" aria-live="polite">
      <div className="session-head">
        <div className="session-state">
          <span className={isStreaming ? 'status-orb is-live' : 'status-orb is-pulse'} />
          <div>
            <h2 className="session-title">{PHASE_LABELS[status.phase]}</h2>
            <div className="session-meta">
              <span className="meta-pill">
                {status.role === 'host' ? <Radio size={13} /> : <Monitor size={13} />}
                {status.role === 'host' ? '共享本机' : '远程连接'}
              </span>
              <span className="meta-pill">{formatServerHost(serverUrl)}</span>
            </div>
          </div>
        </div>
        <button
          type="button"
          className="btn btn-danger"
          disabled={busy}
          onClick={onStop}
        >
          <Square size={14} fill="currentColor" />
          <span>{isStreaming ? '断开连接' : '停止'}</span>
        </button>
      </div>

      {status.peer.trim() ? (
        <div className="peer-strip">
          <span className="field-caption">对方设备</span>
          <strong className="peer-value">{status.peer}</strong>
        </div>
      ) : null}

      {invite ? (
        <div className="invite-panel">
          <div className="invite-panel-top">
            <span className="field-caption">邀请码</span>
            <div className="invite-actions">
              <button
                type="button"
                className="btn btn-text-sm"
                onClick={() => setRevealState({ invite, shown: !revealed })}
              >
                {revealed ? <EyeOff size={15} /> : <Eye size={15} />}
                <span>{revealed ? '隐藏' : '显示'}</span>
              </button>
              <button
                type="button"
                className="btn btn-tonal-sm"
                onClick={() => void handleCopy()}
              >
                {copied ? <Check size={15} /> : <Copy size={15} />}
                <span>{copied ? '已复制' : '复制'}</span>
              </button>
            </div>
          </div>
          <div className={revealed ? 'invite-code is-clear' : 'invite-code is-masked'}>
            {revealed ? invite : '••••••••••••••••••••••••••••••••'}
          </div>
        </div>
      ) : null}

      {isStreaming || hasDiagnostics ? (
        <div className="diag-block">
          <button
            type="button"
            className="diag-trigger"
            aria-expanded={showDiag}
            onClick={() => setDiagToggle(!showDiag)}
          >
            <span className="diag-trigger-left">
              <Activity size={15} />
              <span>连接详情</span>
            </span>
            {showDiag ? <ChevronUp size={16} /> : <ChevronDown size={16} />}
          </button>
          {showDiag ? (
            <dl className="diag-grid">
              <div className="diag-cell">
                <dt>链路</dt>
                <dd>{status.route.trim() || '—'}</dd>
              </div>
              <div className="diag-cell">
                <dt>延迟</dt>
                <dd>{status.rtt > 0 ? `${Math.round(status.rtt)} ms` : '—'}</dd>
              </div>
              <div className="diag-cell">
                <dt>帧率</dt>
                <dd>{status.fps > 0 ? `${Math.round(status.fps)} fps` : '—'}</dd>
              </div>
              <div className="diag-cell">
                <dt>分辨率</dt>
                <dd>
                  {status.width > 0 && status.height > 0
                    ? `${status.width} × ${status.height}`
                    : '—'}
                </dd>
              </div>
              <div className="diag-cell diag-span">
                <dt>硬件</dt>
                <dd>{status.hardware.trim() || '—'}</dd>
              </div>
            </dl>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
