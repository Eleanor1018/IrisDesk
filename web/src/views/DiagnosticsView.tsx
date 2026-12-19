import { Activity, Keyboard, LogOut, Maximize2, RefreshCw } from 'lucide-react';
import type { Status } from '../api/backend';
import { formatClockTime, getPhaseLabel, getRoleLabel } from '../utils/validation';
import { InlineNotice } from '../components/ui/InlineNotice';

interface DiagnosticsViewProps {
  status: Status;
  isDesktop: boolean;
  lastSyncedAt: number | null;
  pollError: string | null;
  onRefresh: () => void;
}

const SHORTCUTS = [
  { key: 'F8', title: '切换输入方式', hint: '在远程窗口切换键码直通和本机中文输入法。', icon: Keyboard },
  { key: 'F11', title: '切换全屏', hint: '在远程窗口进入全屏，再按一次退出。', icon: Maximize2 },
  { key: 'F12', title: '结束会话', hint: '在管理窗口或远程窗口停止共享或断开连接。', icon: LogOut },
];

export function DiagnosticsView({
  status,
  isDesktop,
  lastSyncedAt,
  pollError,
  onRefresh,
}: DiagnosticsViewProps) {
  const metrics = [
    ['会话阶段', lastSyncedAt ? getPhaseLabel(status.phase) : null],
    ['本机角色', status.role && getRoleLabel(status.role)],
    ['对方设备', status.peer],
    ['连接路径', status.route],
    ['画面分辨率', status.width > 0 && status.height > 0 ? `${status.width} × ${status.height}` : null],
    ['帧率', status.fps > 0 ? `${status.fps} FPS` : null],
    ['往返时延', status.rtt > 0 ? `${status.rtt} ms` : null],
    ['编解码器', status.hardware],
  ];

  return (
    <div id="panel-diagnostics" role="tabpanel" aria-labelledby="tab-diagnostics" className="page-stack">
      <section className="m3-card">
        <div className="section-head">
          <div>
            <h1 className="section-title">连接状态</h1>
            <p className="section-sub">
              {isDesktop
                ? lastSyncedAt ? `上次更新 ${formatClockTime(lastSyncedAt)}` : '等待会话状态…'
                : '请在桌面应用中查看实时数据。'}
            </p>
          </div>
          <button type="button" className="btn btn--outlined btn--sm" onClick={onRefresh} disabled={!isDesktop}>
            <RefreshCw size={14} aria-hidden="true" />
            <span>刷新</span>
          </button>
        </div>

        {pollError ? <InlineNotice tone="error" title="更新失败" message={pollError} /> : null}

        <div className="diag-grid" aria-label="会话数据">
          {metrics.map(([label, value]) => (
            <div key={label} className="metric-tile">
              <span className="metric-tile__label">{label}</span>
              <span className="metric-tile__value">{value || '—'}</span>
            </div>
          ))}
        </div>

        {status.message ? (
          <div className="switch-row" style={{ marginTop: 12 }}>
            <div className="switch-row__text">{status.message}</div>
            <Activity size={18} color="var(--md-primary)" aria-hidden="true" />
          </div>
        ) : null}
      </section>

      <section className="m3-card">
        <div className="section-head">
          <div>
            <h2 className="section-title">窗口快捷键</h2>
            <p className="section-sub">先点选对应窗口。部分键盘需要同时按住 Fn。</p>
          </div>
        </div>
        <div className="shortcut-grid">
          {SHORTCUTS.map(({ key, title, hint, icon: Icon }) => (
            <div className="shortcut-card" key={key}>
              <div className="shortcut-card__meta">
                <kbd className="kbd" style={{ alignSelf: 'flex-start' }}>{key}</kbd>
                <span className="switch-row__title" style={{ marginTop: 4 }}>{title}</span>
                <span className="switch-row__desc">{hint}</span>
              </div>
              <Icon size={18} color="var(--md-primary)" aria-hidden="true" />
            </div>
          ))}
        </div>
        <p className="section-sub" style={{ marginTop: 12 }}>
          Mac 和 Windows 互控时，左 Command 和左 Ctrl 互换。终端需要 Ctrl 时可用右 Ctrl。
        </p>
      </section>
    </div>
  );
}
