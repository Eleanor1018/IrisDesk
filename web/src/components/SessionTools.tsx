import {
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import {
  ArrowLeftRight,
  Check,
  ChevronDown,
  ClipboardX,
  Clock,
  Download,
  Keyboard,
  Monitor,
  Paperclip,
  ShieldOff,
  Upload,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import { type ShortcutId, useSessionTools } from '../api/tools';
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
  const name = display.primary ? '主屏' : `屏幕 ${index + 1}`;
  return display.width > 0 && display.height > 0
    ? `${name}（${display.width}×${display.height}）`
    : name;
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

const SHORTCUT_LABELS: Record<ShortcutId, string> = {
  switchApp: '切换应用',
  showDesktop: '显示桌面',
  taskView: '任务视图',
  taskManager: '任务管理器',
  search: '系统搜索',
  missionControl: '调度中心',
  appWindows: '应用窗口',
};

const FOCUSABLE_SELECTOR =
  'button:not([disabled]):not([role="menuitem"]), select:not([disabled])';

function isFocusLostToDocument(active: Element | null, container: HTMLElement): boolean {
  return (
    active === null ||
    active === document.body ||
    active === document.documentElement ||
    active === container
  );
}

function getToolbarFocusables(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR));
}

export function SessionTools() {
  const { state, busy, error, act } = useSessionTools();
  const shortcutButtonId = useId();
  const shortcutMenuId = useId();
  const [shortcutMenuToken, setShortcutMenuToken] = useState<string | null>(null);
  const [activeShortcutIndex, setActiveShortcutIndex] = useState(0);
  const sectionRef = useRef<HTMLElement | null>(null);
  const shortcutWrapRef = useRef<HTMLDivElement | null>(null);
  const shortcutButtonRef = useRef<HTMLButtonElement | null>(null);
  const shortcutItemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const pendingMenuFocusRef = useRef<number | null>(null);
  const focusedElRef = useRef<HTMLElement | null>(null);
  const focusedKeyRef = useRef<string | null>(null);
  const focusedIndexRef = useRef(0);
  const pendingRestoreRef = useRef(false);
  const lastTokenRef = useRef<string | null>(null);

  const permissionsOnly = Boolean(state && state.host && state.permissionsOnly);
  const showShortcuts = Boolean(
    state && !state.host && !permissionsOnly && state.shortcuts.length > 0,
  );
  const isShortcutsOpen = Boolean(
    state && showShortcuts && !busy && shortcutMenuToken === state.token,
  );
  const safeActiveIndex =
    state && state.shortcuts.length > 0
      ? Math.min(Math.max(0, activeShortcutIndex), state.shortcuts.length - 1)
      : 0;

  useEffect(() => {
    if (
      shortcutMenuToken !== null &&
      (!state || !showShortcuts || shortcutMenuToken !== state.token)
    ) {
      setShortcutMenuToken(null);
    }
  }, [shortcutMenuToken, showShortcuts, state]);

  useEffect(() => {
    function clearFocusState() {
      focusedElRef.current = null;
      focusedKeyRef.current = null;
      pendingRestoreRef.current = false;
      pendingMenuFocusRef.current = null;
    }
    function handleDocumentMouseDown(e: MouseEvent) {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (shortcutWrapRef.current && !shortcutWrapRef.current.contains(target)) {
        setShortcutMenuToken(null);
      }
      if (sectionRef.current && !sectionRef.current.contains(target)) {
        clearFocusState();
      }
    }
    function handleDocumentFocusIn(e: FocusEvent) {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (shortcutWrapRef.current && !shortcutWrapRef.current.contains(target)) {
        setShortcutMenuToken(null);
      }
      if (sectionRef.current && !sectionRef.current.contains(target)) {
        clearFocusState();
      }
    }
    function handleDocumentKeyDown(e: KeyboardEvent) {
      if (e.key === 'Tab') {
        clearFocusState();
      }
    }
    function handleWindowBlur() {
      clearFocusState();
    }
    function handleWindowFocus() {
      const container = sectionRef.current;
      const active = document.activeElement;
      if (
        container &&
        active instanceof HTMLElement &&
        container.contains(active) &&
        active !== container &&
        !(active as HTMLButtonElement | HTMLSelectElement).disabled
      ) {
        focusedElRef.current = active;
        focusedKeyRef.current = active.dataset.toolFocus ?? null;
        pendingRestoreRef.current = false;
        if (active.getAttribute('role') !== 'menuitem') {
          const focusables = getToolbarFocusables(container);
          const index = focusables.indexOf(active);
          if (index >= 0) {
            focusedIndexRef.current = index;
          }
        }
      }
    }
    document.addEventListener('mousedown', handleDocumentMouseDown);
    document.addEventListener('focusin', handleDocumentFocusIn);
    document.addEventListener('focus', handleDocumentFocusIn, true);
    document.addEventListener('keydown', handleDocumentKeyDown);
    window.addEventListener('blur', handleWindowBlur);
    window.addEventListener('focus', handleWindowFocus);
    return () => {
      document.removeEventListener('mousedown', handleDocumentMouseDown);
      document.removeEventListener('focusin', handleDocumentFocusIn);
      document.removeEventListener('focus', handleDocumentFocusIn, true);
      document.removeEventListener('keydown', handleDocumentKeyDown);
      window.removeEventListener('blur', handleWindowBlur);
      window.removeEventListener('focus', handleWindowFocus);
    };
  }, []);

  useLayoutEffect(() => {
    if (!isShortcutsOpen || !state) {
      pendingMenuFocusRef.current = null;
      return;
    }
    if (pendingMenuFocusRef.current !== null) {
      const index = Math.min(
        Math.max(0, pendingMenuFocusRef.current),
        state.shortcuts.length - 1,
      );
      pendingMenuFocusRef.current = null;
      setActiveShortcutIndex(index);
      shortcutItemRefs.current[index]?.focus();
    }
  }, [isShortcutsOpen, state]);

  useLayoutEffect(() => {
    const prevToken = lastTokenRef.current;
    const nextToken = state?.token ?? null;
    lastTokenRef.current = nextToken;
    if (prevToken !== nextToken) {
      focusedIndexRef.current = 0;
    }

    const container = sectionRef.current;
    if (!container || !state) {
      focusedElRef.current = null;
      focusedKeyRef.current = null;
      pendingRestoreRef.current = false;
      return;
    }

    const prevEl = focusedElRef.current;
    const prevKey = focusedKeyRef.current;
    const hadFocus = prevEl !== null || prevKey !== null;
    if (!hadFocus && !pendingRestoreRef.current) return;

    const active = document.activeElement;
    const activeIsInsideContainer =
      active instanceof HTMLElement && container.contains(active);
    if (
      activeIsInsideContainer &&
      active !== container &&
      !(active as HTMLButtonElement | HTMLSelectElement).disabled
    ) {
      focusedElRef.current = active;
      focusedKeyRef.current = active.dataset.toolFocus ?? null;
      pendingRestoreRef.current = false;
      if (active.getAttribute('role') !== 'menuitem') {
        const focusables = getToolbarFocusables(container);
        const index = focusables.indexOf(active);
        if (index >= 0) {
          focusedIndexRef.current = index;
        }
      }
      return;
    }
    if (!activeIsInsideContainer && !isFocusLostToDocument(active, container)) {
      focusedElRef.current = null;
      focusedKeyRef.current = null;
      pendingRestoreRef.current = false;
      return;
    }

    const prevRemoved = prevEl !== null && !prevEl.isConnected;
    const prevDisabled =
      prevEl !== null &&
      prevEl.isConnected &&
      Boolean((prevEl as HTMLButtonElement | HTMLSelectElement).disabled);
    if (!prevRemoved && !prevDisabled && !pendingRestoreRef.current) {
      return;
    }

    if (busy) {
      pendingRestoreRef.current = true;
      return;
    }

    if (prevKey?.startsWith('shortcutItem:') && isShortcutsOpen) {
      const item = shortcutItemRefs.current[safeActiveIndex];
      if (item && !item.disabled) {
        pendingRestoreRef.current = false;
        item.focus();
        return;
      }
    }

    const preferredKey = prevKey?.startsWith('shortcutItem:') ? 'shortcuts' : prevKey;
    if (preferredKey) {
      const sameControl = Array.from(
        container.querySelectorAll<HTMLElement>('[data-tool-focus]'),
      ).find(
        (el) =>
          el.dataset.toolFocus === preferredKey &&
          el.getAttribute('role') !== 'menuitem' &&
          !(el as HTMLButtonElement | HTMLSelectElement).disabled,
      );
      if (sameControl) {
        pendingRestoreRef.current = false;
        sameControl.focus();
        return;
      }
    }

    const focusables = getToolbarFocusables(container);
    if (focusables.length > 0) {
      const nextIndex = Math.min(Math.max(0, focusedIndexRef.current), focusables.length - 1);
      pendingRestoreRef.current = false;
      focusables[nextIndex]?.focus();
      return;
    }

    pendingRestoreRef.current = false;
    focusedElRef.current = null;
    focusedKeyRef.current = null;
    container.focus();
  }, [state, busy, error, isShortcutsOpen, safeActiveIndex]);

  if (!state) return null;

  const currentState = state;
  const hasMultipleDisplays = currentState.displays.length > 1;
  const showDisplaySelect =
    !permissionsOnly &&
    hasMultipleDisplays &&
    (currentState.host || currentState.allowSwitch);
  const showAllowSwitch = !permissionsOnly && hasMultipleDisplays && currentState.host;
  const showRevokeControl = currentState.host && currentState.canRevokeControl;
  const showRevokeClipboard = currentState.host && currentState.canRevokeClipboard;
  const hasBarControls = !permissionsOnly || showRevokeControl || showRevokeClipboard;
  const selectedIndex =
    currentState.selected >= 0 && currentState.selected < currentState.displays.length
      ? currentState.selected
      : 0;

  const file = permissionsOnly ? null : currentState.file;
  const isFileActive =
    file !== null && (file.phase === 'offered' || file.phase === 'transferring');

  const errorText = error.trim();
  const warningText = currentState.warning.trim();
  const notices: Array<{ kind: 'error' | 'warn'; text: string }> = [];
  if (errorText) {
    notices.push({ kind: 'error', text: errorText });
  }
  if (warningText && warningText !== errorText) {
    notices.push({ kind: 'warn', text: warningText });
  }

  if (!hasBarControls && notices.length === 0) return null;

  function openShortcutsMenu(index: number) {
    if (busy || !showShortcuts) return;
    const clamped = Math.min(Math.max(0, index), currentState.shortcuts.length - 1);
    setActiveShortcutIndex(clamped);
    if (isShortcutsOpen) {
      shortcutItemRefs.current[clamped]?.focus();
    } else {
      pendingMenuFocusRef.current = clamped;
      setShortcutMenuToken(currentState.token);
    }
  }

  function closeShortcutsMenu(restoreTrigger: boolean) {
    pendingMenuFocusRef.current = null;
    setShortcutMenuToken(null);
    if (restoreTrigger) {
      shortcutButtonRef.current?.focus();
    }
  }

  function focusShortcutItem(index: number) {
    if (currentState.shortcuts.length === 0) return;
    const clamped = Math.min(Math.max(0, index), currentState.shortcuts.length - 1);
    setActiveShortcutIndex(clamped);
    shortcutItemRefs.current[clamped]?.focus();
  }

  function handleShortcutTriggerClick() {
    if (isShortcutsOpen) {
      closeShortcutsMenu(false);
    } else {
      openShortcutsMenu(0);
    }
  }

  function handleShortcutTriggerKeyDown(e: ReactKeyboardEvent<HTMLButtonElement>) {
    if (busy || !showShortcuts) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      e.stopPropagation();
      openShortcutsMenu(0);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      e.stopPropagation();
      openShortcutsMenu(currentState.shortcuts.length - 1);
    } else if (e.key === 'Escape' && isShortcutsOpen) {
      e.preventDefault();
      e.stopPropagation();
      closeShortcutsMenu(true);
    }
  }

  function handleShortcutMenuKeyDown(e: ReactKeyboardEvent<HTMLDivElement>) {
    const count = currentState.shortcuts.length;
    if (count === 0) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      e.stopPropagation();
      focusShortcutItem((safeActiveIndex + 1) % count);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      e.stopPropagation();
      focusShortcutItem((safeActiveIndex - 1 + count) % count);
    } else if (e.key === 'Home') {
      e.preventDefault();
      e.stopPropagation();
      focusShortcutItem(0);
    } else if (e.key === 'End') {
      e.preventDefault();
      e.stopPropagation();
      focusShortcutItem(count - 1);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeShortcutsMenu(true);
    } else if (e.key === 'Tab') {
      if (e.shiftKey) {
        e.preventDefault();
        e.stopPropagation();
        closeShortcutsMenu(true);
      } else {
        shortcutButtonRef.current?.focus();
        closeShortcutsMenu(false);
      }
    }
  }

  function handleShortcutSelect(id: ShortcutId) {
    if (busy || shortcutMenuToken !== currentState.token) return;
    focusedKeyRef.current = 'shortcuts';
    focusedElRef.current = shortcutButtonRef.current;
    pendingRestoreRef.current = true;
    setShortcutMenuToken(null);
    act({ kind: 'shortcut', id });
  }

  function handleSectionFocusCapture(e: ReactFocusEvent<HTMLElement>) {
    const target = e.target;
    const container = sectionRef.current;
    if (!(target instanceof HTMLElement) || !container || target === container) return;
    focusedElRef.current = target;
    focusedKeyRef.current = target.dataset.toolFocus ?? null;
    pendingRestoreRef.current = false;
    if (target.getAttribute('role') !== 'menuitem') {
      const focusables = getToolbarFocusables(container);
      const index = focusables.indexOf(target);
      if (index >= 0) {
        focusedIndexRef.current = index;
      }
    }
  }

  function handleSectionBlurCapture(e: ReactFocusEvent<HTMLElement>) {
    const container = sectionRef.current;
    const next = e.relatedTarget;
    if (next instanceof Node && container && container.contains(next)) {
      return;
    }
    if (next instanceof Node) {
      focusedElRef.current = null;
      focusedKeyRef.current = null;
      pendingRestoreRef.current = false;
      pendingMenuFocusRef.current = null;
      return;
    }
    const target = e.target;
    const targetDisabledOrRemoved =
      target instanceof HTMLElement &&
      (!target.isConnected ||
        Boolean((target as HTMLButtonElement | HTMLSelectElement).disabled));
    if (!targetDisabledOrRemoved && !pendingRestoreRef.current) {
      focusedElRef.current = null;
      focusedKeyRef.current = null;
      pendingRestoreRef.current = false;
      pendingMenuFocusRef.current = null;
    }
  }

  return (
    <section
      id="session-tools"
      ref={sectionRef}
      className="iris-tools"
      aria-label="会话工具"
      aria-busy={busy || undefined}
      tabIndex={-1}
      onFocusCapture={handleSectionFocusCapture}
      onBlurCapture={handleSectionBlurCapture}
    >
      {hasBarControls && (
        <div className="iris-tools-bar">
          {!permissionsOnly &&
            (currentState.host ? (
              <button
                type="button"
                className={`iris-tools-chip${currentState.audio ? ' iris-tools-chip-active' : ''}`}
                data-tool-focus="audio"
                aria-pressed={currentState.audio}
                disabled={busy}
                onClick={() => act({ kind: 'audio', enabled: !currentState.audio })}
              >
                {currentState.audio ? (
                  <Volume2 className="iris-tools-icon" size={15} aria-hidden="true" />
                ) : (
                  <VolumeX className="iris-tools-icon" size={15} aria-hidden="true" />
                )}
                <span>共享系统声音</span>
              </button>
            ) : currentState.audio ? (
              <button
                type="button"
                className={`iris-tools-chip${currentState.muted ? ' iris-tools-chip-muted' : ''}`}
                data-tool-focus="audio"
                aria-pressed={currentState.muted}
                disabled={busy}
                onClick={() => act({ kind: 'muted', enabled: !currentState.muted })}
              >
                {currentState.muted ? (
                  <VolumeX className="iris-tools-icon" size={15} aria-hidden="true" />
                ) : (
                  <Volume2 className="iris-tools-icon" size={15} aria-hidden="true" />
                )}
                <span>静音</span>
              </button>
            ) : (
              <span className="iris-tools-passive">
                <VolumeX className="iris-tools-icon" size={14} aria-hidden="true" />
                <span>未共享声音</span>
              </span>
            ))}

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
              data-tool-focus="display"
              aria-label="选择屏幕"
              value={selectedIndex}
              disabled={busy}
              onChange={(e) => act({ kind: 'display', index: Number(e.target.value) })}
            >
              {currentState.displays.map((display, index) => (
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
            className={`iris-tools-chip${currentState.allowSwitch ? ' iris-tools-chip-active' : ''}`}
            data-tool-focus="allowSwitch"
            aria-pressed={currentState.allowSwitch}
            disabled={busy}
            onClick={() => act({ kind: 'allowSwitch', enabled: !currentState.allowSwitch })}
          >
            <ArrowLeftRight className="iris-tools-icon" size={15} aria-hidden="true" />
            <span>允许对方切屏</span>
          </button>
        )}

        {showRevokeControl && (
          <button
            type="button"
            className="iris-tools-chip iris-tools-chip-danger"
            data-tool-focus="revokeControl"
            disabled={busy}
            onClick={() => act({ kind: 'revokeControl' })}
          >
            <ShieldOff className="iris-tools-icon" size={15} aria-hidden="true" />
            <span>收回键鼠</span>
          </button>
        )}

        {showRevokeClipboard && (
          <button
            type="button"
            className="iris-tools-chip iris-tools-chip-danger"
            data-tool-focus="revokeClipboard"
            disabled={busy}
            onClick={() => act({ kind: 'revokeClipboard' })}
          >
            <ClipboardX className="iris-tools-icon" size={15} aria-hidden="true" />
            <span>停止剪贴板同步</span>
          </button>
        )}

        {showShortcuts && (
          <div ref={shortcutWrapRef} className="iris-tools-menu-wrap">
            <button
              id={shortcutButtonId}
              ref={shortcutButtonRef}
              type="button"
              className={`iris-tools-chip${isShortcutsOpen ? ' iris-tools-chip-active' : ''}`}
              data-tool-focus="shortcuts"
              aria-haspopup="menu"
              aria-expanded={isShortcutsOpen}
              aria-controls={isShortcutsOpen ? shortcutMenuId : undefined}
              disabled={busy}
              onClick={handleShortcutTriggerClick}
              onKeyDown={handleShortcutTriggerKeyDown}
            >
              <Keyboard className="iris-tools-icon" size={15} aria-hidden="true" />
              <span>发送快捷键</span>
              <ChevronDown
                className={`iris-tools-icon iris-tools-menu-caret${isShortcutsOpen ? ' iris-tools-menu-caret-open' : ''}`}
                size={14}
                aria-hidden="true"
              />
            </button>
            {isShortcutsOpen && (
              <div
                id={shortcutMenuId}
                className="iris-tools-menu"
                role="menu"
                aria-labelledby={shortcutButtonId}
                onKeyDown={handleShortcutMenuKeyDown}
              >
                {currentState.shortcuts.map((shortcut, index) => (
                  <button
                    key={shortcut.id}
                    ref={(el) => {
                      shortcutItemRefs.current[index] = el;
                    }}
                    type="button"
                    role="menuitem"
                    className="iris-tools-menu-item"
                    data-tool-focus={`shortcutItem:${shortcut.id}`}
                    tabIndex={index === safeActiveIndex ? 0 : -1}
                    disabled={busy}
                    onFocus={() => setActiveShortcutIndex(index)}
                    onClick={() => handleShortcutSelect(shortcut.id)}
                  >
                    <span className="iris-tools-menu-label">
                      {SHORTCUT_LABELS[shortcut.id]}
                    </span>
                    <kbd className="iris-tools-menu-keys">{shortcut.keys}</kbd>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}

        {!permissionsOnly && !isFileActive && (
          <button
            type="button"
            className="iris-tools-send"
            data-tool-focus="sendFile"
            disabled={busy}
            onClick={() => act({ kind: 'sendFile' })}
          >
            <Paperclip className="iris-tools-icon" size={15} aria-hidden="true" />
            <span>发送文件</span>
          </button>
        )}
      </div>
      )}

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
                      aria-live="polite"
                    >
                      {getFileStatusLabel(file.phase, file.incoming)}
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
                        data-tool-focus="fileAccept"
                        disabled={busy}
                        onClick={() => act({ kind: 'acceptFile', id: file.id })}
                      >
                        <Check className="iris-tools-icon" size={14} aria-hidden="true" />
                        <span>接收</span>
                      </button>
                      <button
                        type="button"
                        className="iris-tools-btn iris-tools-btn-ghost"
                        data-tool-focus="fileReject"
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
                      data-tool-focus="fileCancel"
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
