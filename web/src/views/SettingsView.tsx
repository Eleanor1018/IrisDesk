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
  { value: 'text', label: '文字清晰' },
  { value: 'smooth', label: '流畅优先' },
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
          message="画面和传输设置将在下次连接时生效。"
        />
      ) : null}

      <div className="settings-grid">
        <section className="m3-card">
          <div className="section-head">
            <div>
              <h1 className="section-title">画面与传输</h1>
              <p className="section-sub">根据网络和使用场景选择画质。</p>
            </div>
            <Sliders size={18} color="var(--md-primary)" aria-hidden="true" />
          </div>

          <div className="page-stack">
            <div className="field">
              <span className="field__label">画质偏好</span>
              <SegmentedControl
                ariaLabel="画质偏好"
                options={QUALITY_OPTIONS}
                value={preferences.quality}
                onChange={(quality) => onUpdatePreferences({ quality })}
              />
              <span className="field__hint">
                阅读和编程优先保留分辨率，动态画面优先保留帧率。
              </span>
            </div>

            <Switch
              label="优先尝试硬件编解码"
              description="实际使用的编解码器可在「状态诊断」查看。"
              checked={preferences.hardware}
              onChange={(hardware) => onUpdatePreferences({ hardware })}
            />

            <Switch
              label="强制 TURN 中继"
              description="仅用于外网诊断。关闭时优先直连，必要时自动尝试中继。"
              checked={preferences.forceTurn}
              onChange={(forceTurn) => onUpdatePreferences({ forceTurn })}
            />

            <Switch
              label="优先整数倍缩放"
              description="窗口足够大时按整数倍显示，否则缩小以适应窗口。"
              checked={preferences.pixelPerfect}
              onChange={(pixelPerfect) => onUpdatePreferences({ pixelPerfect })}
            />
          </div>
        </section>

        <section className="m3-card" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div className="section-head" style={{ marginBottom: 0 }}>
            <div>
              <h2 className="section-title">外观与授权</h2>
              <p className="section-sub">主题更改立即生效。</p>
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
              选择「跟随系统」后，界面会随系统切换明暗。
            </span>
          </div>

          <div className="inline-notice inline-notice--info" role="note">
            <ShieldCheck size={16} className="inline-notice__icon" aria-hidden="true" />
            <div className="inline-notice__body">
              <div className="inline-notice__title">每次单独确认</div>
              <div>
                共享屏幕时由你决定是否允许键鼠控制。剪贴板同步需要双方同意。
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
              <span>恢复画面与传输默认值</span>
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}
