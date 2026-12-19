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
  const [copyFailed, setCopyFailed] = useState(false);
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
    setCopied(ok);
    setCopyFailed(!ok);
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
                  ? '等待对方连接'
                  : `${getRoleLabel(status.role)} · ${getPhaseLabel(status.phase)}`}
            </h2>
            <p className="card-subtitle">
              {status.message ||
                (isStreaming
                  ? isHost
                    ? '对方可以看到本机主屏幕。'
                    : '请切换到远程窗口查看画面。'
                  : isWaiting
                    ? '把邀请码发给对方，收到请求后再确认共享。'
                    : '正在连接…')}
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

      {isHost && isWaiting ? (
        <div className="field">
          <div className="field__label-row">
            <span className="field__label">一次性邀请码</span>
            <span className="field__hint">
              {status.route ? `连接路径 ${status.route}` : '等待连接'}
            </span>
          </div>
          {copyFailed ? (
            <InlineNotice tone="warning" message="复制失败，请选中邀请码后手动复制。" />
          ) : null}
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
            在此窗口按 F12 或点「停止共享」即可结束本次会话。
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
