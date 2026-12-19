import { Laptop, Moon, RotateCcw, ShieldCheck, Sliders, Sun } from 'lucide-react';
import type { QualityMode } from '../api/backend';
import type { ThemePreference, TransportPreferences } from '../types/console';
import { InlineNotice } from '../components/ui/InlineNotice';
import { SegmentedControl, type SegmentedOption } from '../components/ui/SegmentedControl';
import { Switch } from '../components/ui/Switch';

interface SettingsViewProps {
  preferences: TransportPreferences;
  themePreference: ThemePreference;
  activeSession: boolean;
  onUpdatePreferences: (patch: Partial<TransportPreferences>) => void;
  onResetPreferences: () => void;
  onChangeTheme: (next: ThemePreference) => void;
}

const QUALITY_OPTIONS: readonly SegmentedOption<QualityMode>[] = [
  { value: 'text', label: '文字清晰 (text)' },
  { value: 'smooth', label: '流畅优先 (smooth)' },
];

const THEME_OPTIONS: readonly SegmentedOption<ThemePreference>[] = [
  { value: 'light', label: '浅色', icon: <Sun size={14} aria-hidden="true" /> },
  { value: 'dark', label: '深色', icon: <Moon size={14} aria-hidden="true" /> },
  { value: 'system', label: '跟随系统', icon: <Laptop size={14} aria-hidden="true" /> },
];

export function SettingsView({
  preferences,
  themePreference,
  activeSession,
  onUpdatePreferences,
  onResetPreferences,
  onChangeTheme,
}: SettingsViewProps) {
  return (
    <div id="panel-settings" role="tabpanel" aria-labelledby="tab-settings" className="page-stack">
      {activeSession ? (
        <InlineNotice
          tone="info"
          message="当前已有远程会话运行中；修改后的画面与传输参数将在下一次发起共享或连接时生效。"
        />
      ) : null}

      <div className="settings-grid">
        <section className="m3-card">
          <div className="section-head">
            <div>
              <h1 className="section-title">画面与传输参数</h1>
              <p className="section-sub">发起共享或远端控制时传递给核心会话引擎</p>
            </div>
            <Sliders size={18} color="var(--md-primary)" aria-hidden="true" />
          </div>

          <div className="page-stack">
            <div className="field">
              <span className="field__label">画面编码偏好</span>
              <SegmentedControl
                ariaLabel="画面编码偏好"
                options={QUALITY_OPTIONS}
                value={preferences.quality}
                onChange={(quality) => onUpdatePreferences({ quality })}
              />
              <span className="field__hint">
                「文字清晰」适合文档与代码界面；「流畅优先」适合高动态画面。
              </span>
            </div>

            <Switch
              label="启用硬件编解码加速"
              description="优先调用 GPU / 系统媒体引擎降低 CPU 占用（hardware）"
              checked={preferences.hardware}
              onChange={(hardware) => onUpdatePreferences({ hardware })}
            />

            <Switch
              label="允许中继回退"
              description="点对点直连受阻时自动通过 WSS 服务器转发（relay）"
              checked={preferences.relay}
              onChange={(relay) => onUpdatePreferences({ relay })}
            />

            <Switch
              label="像素点对点对齐"
              description="禁用缩放插值以保持原始像素锐利度（pixelPerfect）"
              checked={preferences.pixelPerfect}
              onChange={(pixelPerfect) => onUpdatePreferences({ pixelPerfect })}
            />
          </div>
        </section>

        <section className="m3-card" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div className="section-head" style={{ marginBottom: 0 }}>
            <div>
              <h2 className="section-title">外观与安全策略</h2>
              <p className="section-sub">自定义 IrisDesk Material Design 3 主题模式</p>
            </div>
          </div>

          <div className="field">
            <span className="field__label">界面主题</span>
            <SegmentedControl
              ariaLabel="界面主题选择"
              options={THEME_OPTIONS}
              value={themePreference}
              onChange={onChangeTheme}
              tone="blue"
            />
            <span className="field__hint">
              浅色采用 #fef7ff 鸢尾浅紫底色与柔和花瓣光晕；深色适配低光桌面环境。
            </span>
          </div>

          <div className="inline-notice inline-notice--info" role="note">
            <ShieldCheck size={16} className="inline-notice__icon" aria-hidden="true" />
            <div className="inline-notice__body">
              <div className="inline-notice__title">不可覆盖的安全默认值</div>
              <div>
                为防止误授权，控制端剪贴板请求及共享端审批开关（允许控制 / 允许剪贴板）每次会话始终重置为关闭，不会随偏好保存。
              </div>
            </div>
          </div>

          <div style={{ marginTop: 'auto', display: 'flex', justifyContent: 'flex-end' }}>
            <button
              type="button"
              className="btn btn--outlined btn--sm"
              onClick={onResetPreferences}
            >
              <RotateCcw size={14} aria-hidden="true" />
              <span>恢复默认传输参数</span>
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}
