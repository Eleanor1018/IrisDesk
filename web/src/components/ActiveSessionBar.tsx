import { Radio, Square } from 'lucide-react';
import type { Status } from '../api/backend';
import { getPhaseLabel } from '../utils/validation';

interface ActiveSessionBarProps {
  status: Status;
  stopping: boolean;
  onStop: () => void;
  onGoHome: () => void;
}

/**
 * Persistent top banner shown on secondary tabs whenever a share/control session is active,
 * ensuring the user always has an unmistakable one-click Stop button.
 */
export function ActiveSessionBar({
  status,
  stopping,
  onStop,
  onGoHome,
}: ActiveSessionBarProps) {
  const isStreaming = status.phase === 'streaming';
  const isHost = status.role === 'host';

  const title = isStreaming
    ? isHost
      ? '正在共享本机屏幕'
      : '正在控制远端桌面'
    : `${isHost ? '本机共享' : '远端连接'} · ${getPhaseLabel(status.phase)}`;

  const details = [
    status.peer ? `对端：${status.peer}` : null,
    status.route ? `路由：${status.route}` : null,
    status.fps > 0 ? `${status.fps} FPS` : null,
    status.rtt > 0 ? `${status.rtt} ms` : null,
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <section
      className={['active-bar', !isStreaming ? 'active-bar--waiting' : ''].filter(Boolean).join(' ')}
      aria-label="当前活动会话"
    >
      <div className="active-bar__info">
        <Radio size={18} aria-hidden="true" />
        <div className="active-bar__meta">
          <span className="active-bar__title">{title}</span>
          <span className="active-bar__sub">
            {details || status.message || '会话处于活动状态，按 F12 可随时结束。'}
          </span>
        </div>
      </div>

      <div className="active-bar__actions">
        <button type="button" className="btn btn--outlined btn--sm" onClick={onGoHome}>
          查看会话
        </button>
        <button
          type="button"
          className="btn btn--danger btn--sm"
          disabled={stopping}
          onClick={onStop}
        >
          <Square size={13} fill="currentColor" aria-hidden="true" />
          <span>{stopping ? '正在停止…' : isHost ? '停止共享' : '断开连接'}</span>
        </button>
      </div>
    </section>
  );
}
