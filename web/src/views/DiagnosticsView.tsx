import {
  Activity,
  Cpu,
  Keyboard,
  LogOut,
  Maximize2,
  Minimize2,
  RefreshCw,
  ShieldCheck,
} from 'lucide-react';
import type { Status } from '../api/backend';
import type { ImeMode } from '../types/console';
import {
  formatClockTime,
  getPhaseLabel,
  getRoleLabel,
  isSessionActive,
} from '../utils/validation';
import { InlineNotice } from '../components/ui/InlineNotice';

interface DiagnosticsViewProps {
  status: Status;
  isDesktop: boolean;
  lastSyncedAt: number | null;
  pollError: string | null;
  imeMode: ImeMode;
  isFullscreen: boolean;
  stopping: boolean;
  onRefresh: () => void;
  onToggleIme: () => void;
  onToggleFullscreen: () => void;
  onStopSession: () => void;
}

/**
 * Live diagnostics & telemetry view backed strictly by `invoke('status')`.
 * Never fabricates mock metrics when backend values are zero or empty.
 */
export function DiagnosticsView({
  status,
  isDesktop,
  lastSyncedAt,
  pollError,
  imeMode,
  isFullscreen,
  stopping,
  onRefresh,
  onToggleIme,
  onToggleFullscreen,
  onStopSession,
}: DiagnosticsViewProps) {
  const active = isSessionActive(status.phase);
  const resolution =
    status.width > 0 && status.height > 0 ? `${status.width} × ${status.height}` : '—';

  return (
    <div
      id="panel-diagnostics"
      role="tabpanel"
      aria-labelledby="tab-diagnostics"
      className="page-stack"
    >
      <section className="m3-card">
        <div className="section-head">
          <div>
            <h1 className="section-title">实时连接与后端状态</h1>
            <p className="section-sub">
              {isDesktop
                ? `每 500 ms 轮询 Tauri 核心状态 · 最近同步：${formatClockTime(lastSyncedAt)}`
                : '浏览器静态预览模式 · 保持空闲状态，未模拟任何虚假指标'}
            </p>
          </div>

          <button
            type="button"
            className="btn btn--outlined btn--sm"
            onClick={onRefresh}
            disabled={!isDesktop}
          >
            <RefreshCw size={14} aria-hidden="true" />
            <span>立即刷新</span>
          </button>
        </div>

        {!isDesktop ? (
          <div style={{ marginBottom: 12 }}>
            <InlineNotice
              tone="preview"
              title="浏览器静态预览"
              message="当前未检测到 Tauri 桌面容器（!isTauri()），状态保持 idle；桌面端运行时会自动每 500 ms 同步真实编解码与网络链路信息。"
            />
          </div>
        ) : null}

        {pollError ? (
          <div style={{ marginBottom: 12 }}>
            <InlineNotice
              tone="error"
              title="状态轮询失败"
              message={`无法获取后端状态：${pollError}`}
            />
          </div>
        ) : null}

        <div className="diag-grid" aria-label="核心状态字段">
          <div className="metric-tile">
            <span className="metric-tile__label">会话阶段</span>
            <span className="metric-tile__value">{getPhaseLabel(status.phase)}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">当前角色</span>
            <span className="metric-tile__value">{getRoleLabel(status.role)}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">对端标识</span>
            <span className="metric-tile__value">{status.peer || '—'}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">连接路由</span>
            <span className="metric-tile__value">{status.route || '—'}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">视频分辨率</span>
            <span className="metric-tile__value">{resolution}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">实时帧率</span>
            <span className="metric-tile__value">{status.fps > 0 ? `${status.fps} FPS` : '—'}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">往返时延 (RTT)</span>
            <span className="metric-tile__value">{status.rtt > 0 ? `${status.rtt} ms` : '—'}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-tile__label">硬件加速</span>
            <span className="metric-tile__value">{status.hardware || '—'}</span>
          </div>
        </div>

        <div className="switch-row" style={{ marginTop: 12 }}>
          <div className="switch-row__text">
            <span className="switch-row__title">核心状态消息</span>
            <span className="switch-row__desc">
              {status.message || '当前无后端状态消息（空闲）。'}
            </span>
          </div>
          <Activity size={18} color="var(--md-primary)" aria-hidden="true" />
        </div>
      </section>

      <section className="m3-card">
        <div className="section-head">
          <div>
            <h2 className="section-title">桌面窗口快捷键与控制</h2>
            <p className="section-sub">
              控制台与远程会话窗口统一使用以下全局按键，可直接点击测试或触发。
            </p>
          </div>
        </div>

        <div className="shortcut-grid">
          <div className="shortcut-card">
            <div className="shortcut-card__meta">
              <span className="kbd">F8</span>
              <span className="switch-row__title" style={{ marginTop: 4 }}>
                输入法切换
              </span>
              <span className="switch-row__desc">
                当前：{imeMode === 'local' ? '本地输入法' : '远端直通优先'}
              </span>
            </div>
            <button type="button" className="btn btn--outlined btn--sm" onClick={onToggleIme}>
              <Keyboard size={14} aria-hidden="true" />
              <span>切换</span>
            </button>
          </div>

          <div className="shortcut-card">
            <div className="shortcut-card__meta">
              <span className="kbd">F11</span>
              <span className="switch-row__title" style={{ marginTop: 4 }}>
                全屏显示
              </span>
              <span className="switch-row__desc">
                当前：{isFullscreen ? '已全屏' : '窗口模式'}
              </span>
            </div>
            <button
              type="button"
              className="btn btn--outlined btn--sm"
              onClick={onToggleFullscreen}
            >
              {isFullscreen ? (
                <Minimize2 size={14} aria-hidden="true" />
              ) : (
                <Maximize2 size={14} aria-hidden="true" />
              )}
              <span>{isFullscreen ? '退出' : '全屏'}</span>
            </button>
          </div>

          <div className="shortcut-card">
            <div className="shortcut-card__meta">
              <span className="kbd">F12</span>
              <span className="switch-row__title" style={{ marginTop: 4 }}>
                退出当前会话
              </span>
              <span className="switch-row__desc">
                {active ? '会话活动中，可立即终止' : '当前无活动会话'}
              </span>
            </div>
            <button
              type="button"
              className="btn btn--danger-tonal btn--sm"
              disabled={!active || stopping}
              onClick={onStopSession}
            >
              <LogOut size={14} aria-hidden="true" />
              <span>{stopping ? '停止中' : '退出'}</span>
            </button>
          </div>
        </div>

        <div className="hero-pills" style={{ marginTop: 12 }}>
          <span className="meta-chip">
            <ShieldCheck size={12} aria-hidden="true" />
            邀请码仅存内存、零日志输出
          </span>
          <span className="meta-chip">
            <Cpu size={12} aria-hidden="true" />
            无外网遥测与第三方字体请求
          </span>
        </div>
      </section>
    </div>
  );
}
