import {
  ArrowLeftRight,
  Check,
  ChevronDown,
  Clock,
  Download,
  Monitor,
  Paperclip,
  Upload,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import { useSessionTools } from '../api/tools';
import '../styles/session-tools.css';

type DisplayInfo = {
  width: number;
  height: number;
  primary: boolean;
};

type FilePhase = 'offered' | 'transferring' | 'complete' | 'cancelled' | 'failed';

const BYTE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB'] as const;

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  let value = bytes;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < BYTE_UNITS.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const unit = BYTE_UNITS[unitIndex] ?? 'B';
  if (unitIndex === 0) {
    return `${Math.round(value)} ${unit}`;
  }
  const formatted = value >= 100 ? value.toFixed(0) : value.toFixed(1);
  return `${formatted} ${unit}`;
}

function formatDisplayLabel(display: DisplayInfo, index: number): string {
  const parts = [`屏幕 ${index + 1}`];
  if (display.primary) {
    parts.push('主屏');
  }
  if (display.width > 0 && display.height > 0) {
    parts.push(`${display.width}×${display.height}`);
  }
  return parts.join(' · ');
}

function getFileStatusLabel(phase: FilePhase, incoming: boolean): string {
  switch (phase) {
    case 'offered':
      return incoming ? '对方发来文件' : '等待对方接收';
    case 'transferring':
      return incoming ? '正在接收' : '正在发送';
    case 'complete':
      return incoming ? '已接收' : '已发送';
    case 'cancelled':
      return '已取消';
    case 'failed':
      return '传输失败';
  }
}

export function SessionTools() {
  const { state, busy, error, act } = useSessionTools();
  if (!state) return null;

  const hasMultipleDisplays = state.displays.length > 1;
  const showDisplaySelect = hasMultipleDisplays && (state.host || state.allowSwitch);
  const showAllowSwitch = hasMultipleDisplays && state.host;
  const selectedIndex =
    state.selected >= 0 && state.selected < state.displays.length ? state.selected : 0;

  const file = state.file;
  const isFileActive =
    file !== null && (file.phase === 'offered' || file.phase === 'transferring');

  const errorText = error.trim();
  const warningText = state.warning.trim();
  const notices: Array<{ kind: 'error' | 'warn'; text: string }> = [];
  if (errorText) {
    notices.push({ kind: 'error', text: errorText });
  }
  if (warningText && warningText !== errorText) {
    notices.push({ kind: 'warn', text: warningText });
  }

  return (
    <section
      className="iris-tools"
      aria-label="会话工具"
      aria-busy={busy || undefined}
    >
      <div className="iris-tools-bar">
        {state.host ? (
          <button
            type="button"
            className={`iris-tools-chip${state.audio ? ' iris-tools-chip-active' : ''}`}
            aria-pressed={state.audio}
            disabled={busy}
            onClick={() => act({ kind: 'audio', enabled: !state.audio })}
          >
            {state.audio ? (
              <Volume2 className="iris-tools-icon" size={15} aria-hidden="true" />
            ) : (
              <VolumeX className="iris-tools-icon" size={15} aria-hidden="true" />
            )}
            <span>共享系统声音</span>
          </button>
        ) : state.audio ? (
          <button
            type="button"
            className={`iris-tools-chip${state.muted ? ' iris-tools-chip-muted' : ''}`}
            aria-pressed={state.muted}
            disabled={busy}
            onClick={() => act({ kind: 'muted', enabled: !state.muted })}
          >
            {state.muted ? (
              <VolumeX className="iris-tools-icon" size={15} aria-hidden="true" />
            ) : (
              <Volume2 className="iris-tools-icon" size={15} aria-hidden="true" />
            )}
            <span>{state.muted ? '取消静音' : '静音'}</span>
          </button>
        ) : (
          <span className="iris-tools-passive">
            <VolumeX className="iris-tools-icon" size={14} aria-hidden="true" />
            <span>未共享声音</span>
          </span>
        )}

        {showDisplaySelect && (
          <div
            className={`iris-tools-select-wrap${busy ? ' iris-tools-is-disabled' : ''}`}
          >
            <Monitor
              className="iris-tools-icon iris-tools-select-lead"
              size={15}
              aria-hidden="true"
            />
            <select
              className="iris-tools-select"
              aria-label="选择屏幕"
              value={selectedIndex}
              disabled={busy}
              onChange={(e) => act({ kind: 'display', index: Number(e.target.value) })}
            >
              {state.displays.map((display, index) => (
                <option key={index} value={index}>
                  {formatDisplayLabel(display, index)}
                </option>
              ))}
            </select>
            <ChevronDown
              className="iris-tools-icon iris-tools-select-trail"
              size={14}
              aria-hidden="true"
            />
          </div>
        )}

        {showAllowSwitch && (
          <button
            type="button"
            className={`iris-tools-chip${state.allowSwitch ? ' iris-tools-chip-active' : ''}`}
            aria-pressed={state.allowSwitch}
            disabled={busy}
            onClick={() => act({ kind: 'allowSwitch', enabled: !state.allowSwitch })}
          >
            <ArrowLeftRight className="iris-tools-icon" size={15} aria-hidden="true" />
            <span>允许对方切屏</span>
          </button>
        )}

        {!isFileActive && (
          <button
            type="button"
            className="iris-tools-send"
            disabled={busy}
            onClick={() => act({ kind: 'sendFile' })}
          >
            <Paperclip className="iris-tools-icon" size={15} aria-hidden="true" />
            <span>发送文件</span>
          </button>
        )}
      </div>

      {file && (() => {
        const safeSize = Math.max(0, file.size);
        const safeProgress =
          safeSize > 0
            ? Math.min(safeSize, Math.max(0, file.progress))
            : Math.max(0, file.progress);
        const progressRatio =
          safeSize > 0 ? safeProgress / safeSize : file.phase === 'complete' ? 1 : 0;
        const progressPercent = Math.round(progressRatio * 100);
        const progressWidth = `${(progressRatio * 100).toFixed(1)}%`;
        const fileName = file.name || '未命名文件';
        const fileError = file.error.trim();
        const showAcceptReject = file.phase === 'offered' && file.incoming;
        const showCancel =
          (file.phase === 'offered' && !file.incoming) ||
          file.phase === 'transferring';

        return (
          <div className={`iris-tools-file iris-tools-file-${file.phase}`}>
            <div className="iris-tools-file-head">
              <div className="iris-tools-file-main">
                <span
                  className={`iris-tools-file-badge iris-tools-file-badge-${file.phase}`}
                  aria-hidden="true"
                >
                  {file.phase === 'complete' ? (
                    <Check className="iris-tools-icon" size={16} />
                  ) : file.phase === 'failed' || file.phase === 'cancelled' ? (
                    <X className="iris-tools-icon" size={16} />
                  ) : file.phase === 'offered' && !file.incoming ? (
                    <Clock className="iris-tools-icon" size={16} />
                  ) : file.incoming ? (
                    <Download className="iris-tools-icon" size={16} />
                  ) : (
                    <Upload className="iris-tools-icon" size={16} />
                  )}
                </span>

                <div className="iris-tools-file-info">
                  <bdi className="iris-tools-file-name" title={fileName}>
                    {fileName}
                  </bdi>
                  <div className="iris-tools-file-meta">
                    <span
                      className={`iris-tools-file-status iris-tools-file-status-${file.phase}`}
                    >
                      {getFileStatusLabel(file.phase, file.incoming)}
                    </span>
                    <span className="iris-tools-file-dot" aria-hidden="true">
                      ·
                    </span>
                    <span className="iris-tools-file-size">
                      {file.phase === 'transferring'
                        ? `${formatBytes(safeProgress)} / ${formatBytes(safeSize)} (${progressPercent}%)`
                        : formatBytes(safeSize)}
                    </span>
                  </div>
                </div>
              </div>

              {(showAcceptReject || showCancel) && (
                <div className="iris-tools-file-actions">
                  {showAcceptReject && (
                    <>
                      <button
                        type="button"
                        className="iris-tools-btn iris-tools-btn-primary"
                        disabled={busy}
                        onClick={() => act({ kind: 'acceptFile', id: file.id })}
                      >
                        <Check className="iris-tools-icon" size={14} aria-hidden="true" />
                        <span>接收</span>
                      </button>
                      <button
                        type="button"
                        className="iris-tools-btn iris-tools-btn-ghost"
                        disabled={busy}
                        onClick={() => act({ kind: 'cancelFile', id: file.id })}
                      >
                        <X className="iris-tools-icon" size={14} aria-hidden="true" />
                        <span>拒绝</span>
                      </button>
                    </>
                  )}
                  {showCancel && (
                    <button
                      type="button"
                      className="iris-tools-btn iris-tools-btn-ghost"
                      disabled={busy}
                      onClick={() => act({ kind: 'cancelFile', id: file.id })}
                    >
                      <X className="iris-tools-icon" size={14} aria-hidden="true" />
                      <span>取消</span>
                    </button>
                  )}
                </div>
              )}
            </div>

            {file.phase === 'transferring' && (
              <div
                className="iris-tools-progress"
                role="progressbar"
                aria-label={file.incoming ? '文件接收进度' : '文件发送进度'}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={progressPercent}
                aria-valuetext={`${progressPercent}%`}
              >
                <div
                  className="iris-tools-progress-fill"
                  style={{ width: progressWidth }}
                />
              </div>
            )}

            {fileError && (
              <p className="iris-tools-file-error" role="alert">
                {fileError}
              </p>
            )}
          </div>
        );
      })()}

      {notices.length > 0 && (
        <div className="iris-tools-notices">
          {notices.map((notice) => (
            <div
              key={`${notice.kind}:${notice.text}`}
              className={`iris-tools-notice iris-tools-notice-${notice.kind}`}
              role={notice.kind === 'error' ? 'alert' : 'status'}
            >
              <svg
                className="iris-tools-icon iris-tools-notice-icon"
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                {notice.kind === 'error' ? (
                  <>
                    <circle cx="12" cy="12" r="10" />
                    <line x1="12" y1="8" x2="12" y2="12" />
                    <line x1="12" y1="16" x2="12.01" y2="16" />
                  </>
                ) : (
                  <>
                    <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z" />
                    <line x1="12" y1="9" x2="12" y2="13" />
                    <line x1="12" y1="17" x2="12.01" y2="17" />
                  </>
                )}
              </svg>
              <span className="iris-tools-notice-text">{notice.text}</span>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
