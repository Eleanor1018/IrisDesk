import {
  Check,
  Copy,
  Eye,
  EyeOff,
  Monitor,
  Radio,
  Share2,
  ShieldCheck,
  Square,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import type { Status } from '../api/backend';
import type { ActionFeedback } from '../types/console';
import { writeClipboardText } from '../utils/clipboard';
import { getPhaseLabel, getRoleLabel } from '../utils/validation';
import { InlineNotice } from './ui/InlineNotice';

interface SessionStageProps {
  status: Status;
  stopping: boolean;
  feedback: ActionFeedback | null;
  onDismissFeedback: () => void;
  onStop: () => void;
}

/**
 * Prominent live session view rendered on Home during starting, waiting,
 * connecting, approval, and streaming phases.
 */
export function SessionStage({
  status,
  stopping,
  feedback,
  onDismissFeedback,
  onStop,
}: SessionStageProps) {
  const [copied, setCopied] = useState(false);
  const [masked, setMasked] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const id = window.setTimeout(() => setCopied(false), 2400);
    return () => window.clearTimeout(id);
  }, [copied]);

  const isHost = status.role === 'host';
  const isStreaming = status.phase === 'streaming';
  const isWaiting = status.phase === 'waiting';
  const isTransitioning = status.phase === 'starting' || status.phase === 'connecting';

  const handleCopyInvite = async () => {
    if (!status.invite) return;
    const ok = await writeClipboardText(status.invite);
    if (ok) {
      setCopied(true);
    }
  };

  const displayInvite = masked
    ? status.invite.replace(/./g, '•')
    : status.invite || '正在生成一次性邀请码…';

  const resolutionText =
    status.width > 0 && status.height > 0 ? `${status.width} × ${status.height}` : '—';
  const fpsText = status.fps > 0 ? `${status.fps} FPS` : '—';
  const rttText = status.rtt > 0 ? `${status.rtt} ms` : '—';
  const hardwareText = status.hardware || '—';

  return (
    <section
      className={['m3-card', 'session-stage', isHost ? 'm3-card--host' : 'm3-card--viewer'].join(
        ' ',
      )}
      aria-label="当前远程会话"
    >
      <div className="session-stage__head">
        <div className="session-stage__lead">
          <div
            className={[
              'card-icon',
              isStreaming ? 'card-icon--success' : isHost ? 'card-icon--purple' : 'card-icon--blue',
            ].join(' ')}
          >
            {isStreaming ? (
              <Radio size={20} aria-hidden="true" />
            ) : isHost ? (
              <Share2 size={20} aria-hidden="true" />
            ) : (
              <Monitor size={20} aria-hidden="true" />
            )}
          </div>
          <div>
            <h2 className="card-title">
              {isStreaming
                ? isHost
                  ? '正在共享本机屏幕'
                  : '已连接远端桌面'
                : isWaiting
                  ? '一次性邀请码已就绪，等待对方接入'
                  : `${getRoleLabel(status.role)} · ${getPhaseLabel(status.phase)}`}
            </h2>
            <p className="card-subtitle">
              {status.message ||
                (isStreaming
                  ? isHost
                    ? '当前屏幕画面正向授权对端传输，点击右侧大按钮或按 F12 可随时中断。'
                    : '远端控制窗口已建立，按 F8 切换输入法、F11 全屏、F12 断开。'
                  : isWaiting
                    ? '请将下方一次性邀请码发送给对方；对方发起接入时，本机将弹出确认审批。'
                    : '正在协商安全通道，请稍候…')}
            </p>
          </div>
        </div>

        <button
          type="button"
          className="btn btn--danger btn--lg"
          disabled={stopping}
          onClick={onStop}
        >
          <Square size={16} fill="currentColor" aria-hidden="true" />
          <span>
            {stopping
              ? '正在停止…'
              : isStreaming
                ? isHost
                  ? '停止共享（F12）'
                  : '断开连接（F12）'
                : isHost
                  ? '停止共享'
                  : '取消连接'}
          </span>
        </button>
      </div>

      {isTransitioning ? (
        <div className="progress-track" role="progressbar" aria-label="连接进度">
          <div className="progress-track__bar" />
        </div>
      ) : null}

      {isHost && (isWaiting || status.invite) ? (
        <div className="field">
          <div className="field__label-row">
            <span className="field__label">一次性邀请码（仅本次有效，不写入磁盘）</span>
            <span className="field__hint">
              {status.route ? `当前通道：${status.route}` : '待对端接入'}
            </span>
          </div>
          <div className="invite-box">
            <span className="invite-box__code" aria-live="polite">
              {displayInvite}
            </span>
            <div className="invite-box__actions">
              <button
                type="button"
                className="btn btn--outlined btn--sm"
                onClick={() => setMasked((prev) => !prev)}
                disabled={!status.invite}
                aria-label={masked ? '显示邀请码' : '隐藏邀请码'}
              >
                {masked ? <Eye size={14} /> : <EyeOff size={14} />}
                <span>{masked ? '显示' : '遮蔽'}</span>
              </button>
              <button
                type="button"
                className="btn btn--primary btn--sm"
                onClick={() => void handleCopyInvite()}
                disabled={!status.invite}
              >
                {copied ? <Check size={14} /> : <Copy size={14} />}
                <span>{copied ? '已复制' : '复制邀请码'}</span>
              </button>
            </div>
          </div>
        </div>
      ) : null}

      <div className="telemetry-strip" aria-label="实时会话状态">
        <div className="metric-tile">
          <span className="metric-tile__label">对端设备</span>
          <span className="metric-tile__value">{status.peer || '—'}</span>
        </div>
        <div className="metric-tile">
          <span className="metric-tile__label">传输路由</span>
          <span className="metric-tile__value">{status.route || '—'}</span>
        </div>
        <div className="metric-tile">
          <span className="metric-tile__label">分辨率 / 帧率</span>
          <span className="metric-tile__value">
            {resolutionText === '—' && fpsText === '—' ? '—' : `${resolutionText} · ${fpsText}`}
          </span>
        </div>
        <div className="metric-tile">
          <span className="metric-tile__label">延迟 / 编解码</span>
          <span className="metric-tile__value">
            {rttText === '—' && hardwareText === '—' ? '—' : `${rttText} · ${hardwareText}`}
          </span>
        </div>
      </div>

      {isHost && isStreaming ? (
        <div className="inline-notice inline-notice--success" role="status">
          <ShieldCheck size={16} className="inline-notice__icon" aria-hidden="true" />
          <div className="inline-notice__body">
            本机屏幕共享处于激活状态。如需收回权限，随时点击上方「停止共享」或按下键盘 F12 即可立即终止。
          </div>
        </div>
      ) : null}

      {feedback ? (
        <InlineNotice
          tone={feedback.tone}
          message={feedback.message}
          onDismiss={onDismissFeedback}
        />
      ) : null}
    </section>
  );
}
