import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import {
  Activity,
  AlertCircle,
  Bookmark,
  BookmarkCheck,
  Check,
  ChevronDown,
  ChevronUp,
  Clipboard,
  Copy,
  Eye,
  EyeOff,
  Globe,
  Monitor,
  MousePointer,
  Pencil,
  Radio,
  RefreshCw,
  Square,
  Wifi,
} from 'lucide-react';
import {
  classifyRoute,
  findSavedPeerById,
  formatBackendError,
  formatShortPeerId,
  isValidPeerId,
  normalizePathDetail,
  sanitizeSensitiveText,
} from '../api/backend';
import type { Phase, RouteKind, Status } from '../api/backend';
import {
  copyText,
  formatServerHost,
  isPrivateServiceAlias,
  maskServerUrl,
} from '../lib/storage';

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
  busy: boolean;
  onStop: () => void;
  onCopyError: (msg: string) => void;
  onTools: () => void;
  onPinPeer: (name: string, peerId: string) => Promise<void>;
}

export function SessionPanel({
  status,
  busy,
  onStop,
  onCopyError,
  onPinPeer,
  onTools,
}: SessionPanelProps) {
  const [revealState, setRevealState] = useState<{ invite: string; shown: boolean }>({
    invite: '',
    shown: false,
  });
  const [copiedInvite, setCopiedInvite] = useState('');
  const [diagToggle, setDiagToggle] = useState<boolean | null>(null);
  const [pinOpen, setPinOpen] = useState(false);
  const [pinName, setPinName] = useState('');
  const [pinBusy, setPinBusy] = useState(false);
  const [pinError, setPinError] = useState('');
  const copyTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const pinInputRef = useRef<HTMLInputElement | null>(null);

  const invite = status.invite.trim();
  const sessionServer = status.server.trim();
  const sessionServerTitle =
    sessionServer && !isPrivateServiceAlias(sessionServer)
      ? maskServerUrl(sessionServer)
      : undefined;
  const checkCode = status.checkCode.trim();
  const peerId = isValidPeerId(status.peerId) ? status.peerId : '';
  const matchedPeer = findSavedPeerById(status.peers, peerId);
  const revealed = invite.length > 0 && revealState.invite === invite && revealState.shown;
  const isStreaming = status.phase === 'streaming';
  const isReconnecting = status.reconnecting;
  const isViewOnlyHost = status.role === 'host' && status.viewOnly;
  const canPin = isStreaming && peerId.length > 0;
  const effectiveControlGranted = isViewOnlyHost ? false : status.controlGranted;
  const effectiveClipboardGranted = isViewOnlyHost ? false : status.clipboardGranted;
  const sanitizeSessionText = (value: string): string => {
    const trimmed = value.trim();
    if (!trimmed) return '';
    const secrets: string[] = [];
    if (invite.length >= 4) secrets.push(invite);
    if (status.deskPin.length >= 4) secrets.push(status.deskPin);
    return sanitizeSensitiveText(trimmed, secrets);
  };
  const safeStatusMessage = sanitizeSessionText(status.message);
  const safeClipboardWarning = sanitizeSessionText(status.clipboardWarning);
  const sessionTitle = isReconnecting ? '正在重连' : PHASE_LABELS[status.phase];
  const hasMeaningfulStatusMessage =
    safeStatusMessage.length > 0 &&
    safeStatusMessage !== PHASE_LABELS[status.phase] &&
    safeStatusMessage !== sessionTitle;
  const showStatusNote =
    hasMeaningfulStatusMessage &&
    (status.phase === 'connecting' || (isViewOnlyHost && status.phase === 'starting'));
  const showClipboardWarning = isStreaming && safeClipboardWarning.length > 0;
  const hasPeerInfo = status.peer.trim().length > 0 || peerId.length > 0;
  const showInvitePanel =
    invite.length > 0 &&
    status.role === 'host' &&
    status.phase === 'waiting' &&
    !hasPeerInfo &&
    !isReconnecting &&
    !checkCode;
  const copied = showInvitePanel && copiedInvite === invite;
  const showViewerCheckCode =
    checkCode.length > 0 &&
    status.role === 'viewer' &&
    !isStreaming &&
    status.phase !== 'idle' &&
    status.phase !== 'error';
  const isLiveStreaming = isStreaming && !isReconnecting;
  const routeInfo = formatRouteInfo(status.route, status.pathDetail ?? '');
  const hardwareLabel = status.hardware.trim();
  const rttText = formatRttMs(status.rtt, routeInfo.kind !== 'none');
  const fpsText =
    Number.isFinite(status.fps) && status.fps > 0 ? `${Math.round(status.fps)} fps` : '';
  const resolutionText =
    Number.isFinite(status.width) &&
    Number.isFinite(status.height) &&
    status.width > 0 &&
    status.height > 0
      ? `${Math.round(status.width)} × ${Math.round(status.height)}`
      : '';
  const connectTiming = formatTimingMs(status.connectMs);
  const recoveryTiming = formatTimingMs(status.recoveryMs);
  const timingCount = (connectTiming ? 1 : 0) + (recoveryTiming ? 1 : 0);
  const hardwareSpanClass =
    timingCount === 0
      ? 'diag-span'
      : timingCount === 1
        ? 'diag-span-3'
        : 'diag-span-2';
  const hasDiagnostics =
    Boolean(routeInfo.label) ||
    Boolean(hardwareLabel) ||
    Boolean(rttText) ||
    Boolean(fpsText) ||
    Boolean(resolutionText) ||
    Boolean(connectTiming) ||
    Boolean(recoveryTiming);
  const showDiagBlock = !isReconnecting && (isStreaming || hasDiagnostics);
  const showDiag = diagToggle ?? false;
  const toolsAvailable = status.toolsAvailable;
  const collapsedRttText = rttText ? `RTT ${rttText}` : '';
  const collapsedSummary =
    !showDiag && isLiveStreaming
      ? [routeInfo.label, collapsedRttText].filter(Boolean).join(' · ')
      : '';

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
    setCopiedInvite('');
  }, [invite, showInvitePanel]);

  useEffect(() => {
    setPinOpen(false);
    setPinName('');
    setPinError('');
  }, [canPin, peerId]);

  useEffect(() => {
    if (pinOpen) {
      pinInputRef.current?.focus();
      pinInputRef.current?.select();
    }
  }, [pinOpen]);

  async function handleCopy() {
    if (!showInvitePanel || !invite) return;
    const targetInvite = invite;
    const ok = await copyText(targetInvite);
    if (!mountedRef.current) return;
    if (!ok) {
      setRevealState({ invite: targetInvite, shown: true });
      onCopyError('无法复制到剪贴板，请手动复制。');
      return;
    }
    setCopiedInvite(targetInvite);
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current) setCopiedInvite('');
      copyTimerRef.current = null;
    }, 1800);
  }

  function openPinForm() {
    setPinName(matchedPeer ? matchedPeer.name : status.peer.trim());
    setPinError('');
    setPinOpen(true);
  }

  async function handlePinSubmit(ev: FormEvent) {
    ev.preventDefault();
    if (!canPin || pinBusy) return;
    const trimmed = pinName.trim();
    if (!trimmed) {
      setPinError('请输入设备名称。');
      pinInputRef.current?.focus();
      return;
    }
    const targetPeerId = peerId;
    setPinBusy(true);
    setPinError('');
    try {
      await onPinPeer(trimmed, targetPeerId);
      if (mountedRef.current) {
        setPinOpen(false);
        setPinName('');
      }
    } catch (err) {
      if (mountedRef.current) {
        setPinError(formatBackendError(err, invite));
      }
    } finally {
      if (mountedRef.current) setPinBusy(false);
    }
  }

  return (
    <section className="session-card" aria-live="polite">
      <div className="session-head">
        <div className="session-state">
          <span
            className={
              isReconnecting
                ? 'status-orb is-warn'
                : isStreaming
                  ? 'status-orb is-live'
                  : 'status-orb is-pulse'
            }
          />
          <div className="session-state-body">
            <div className="session-title-row">
              <h2 className="session-title">
                {isReconnecting ? '正在重连' : PHASE_LABELS[status.phase]}
              </h2>
              {isReconnecting ? (
                <RefreshCw size={16} className="reconnecting-icon" aria-hidden="true" />
              ) : null}
            </div>
            <div className="session-meta">
              <span className="meta-pill">
                {status.role === 'host' ? <Radio size={13} /> : <Monitor size={13} />}
                <span>{status.role === 'host' ? '共享本机' : '远程连接'}</span>
              </span>
              <span className="meta-pill" title={sessionServerTitle}>
                {sessionServer ? <Globe size={13} /> : <Wifi size={13} />}
                <span>{formatServerHost(sessionServer)}</span>
              </span>
              {isStreaming ? (
                <>
                  <span className={effectiveControlGranted ? 'meta-pill is-accent' : 'meta-pill'}>
                    {effectiveControlGranted ? <MousePointer size={13} /> : <Eye size={13} />}
                    <span>{effectiveControlGranted ? '可控制' : '仅观看'}</span>
                  </span>
                  {effectiveClipboardGranted ? (
                    <span className="meta-pill is-accent">
                      <Clipboard size={13} />
                      <span>跨设备同步剪贴板</span>
                    </span>
                  ) : null}
                </>
              ) : isViewOnlyHost ? (
                <span className="meta-pill">
                  <Eye size={13} />
                  <span>仅观看</span>
                </span>
              ) : null}
            </div>
          </div>
        </div>
        <div className="section-head-end">
          {isLiveStreaming && toolsAvailable ? (
            <button
              type="button"
              className="btn btn-tonal-sm"
              onClick={() => onTools()}
            >
              会话工具
            </button>
          ) : null}
          <button
            type="button"
            className="btn btn-danger session-stop-btn"
            disabled={busy}
            onClick={onStop}
          >
            <Square size={14} fill="currentColor" />
            <span>{isStreaming ? '断开连接' : '停止'}</span>
          </button>
        </div>
      </div>

      {showStatusNote ? (
        <div className="session-note" role="status">
          <Monitor size={15} />
          <span>{safeStatusMessage}</span>
        </div>
      ) : null}

      {showClipboardWarning ? (
        <div className="session-note" role="status">
          <Clipboard size={15} />
          <span>{safeClipboardWarning}</span>
        </div>
      ) : null}

      {hasPeerInfo ? (
        <div className="peer-strip-block">
          <div className="peer-strip-row">
            <div className="peer-identity">
              <span className="field-caption">对方设备</span>
              <div className="peer-identity-values">
                {matchedPeer ? (
                  <span className="peer-alias-pill">
                    <BookmarkCheck size={13} />
                    <span>{matchedPeer.name}</span>
                  </span>
                ) : null}
                {status.peer.trim() ? (
                  <strong className="peer-value">{status.peer.trim()}</strong>
                ) : !matchedPeer ? (
                  <strong className="peer-value">已验证设备</strong>
                ) : null}
                {peerId ? (
                  <code className="peer-id-chip" title={peerId}>
                    {formatShortPeerId(peerId)}
                  </code>
                ) : null}
              </div>
            </div>
            {canPin && !pinOpen ? (
              matchedPeer ? (
                <button
                  type="button"
                  className="icon-btn-sm"
                  aria-label="更新设备名称"
                  onClick={openPinForm}
                >
                  <Pencil size={15} />
                </button>
              ) : (
                <button
                  type="button"
                  className="btn btn-tonal-sm"
                  onClick={openPinForm}
                >
                  <Bookmark size={14} />
                  <span>记住设备</span>
                </button>
              )
            ) : null}
          </div>

          {canPin && pinOpen ? (
            <form className="pin-form" onSubmit={(ev) => void handlePinSubmit(ev)}>
              <input
                ref={pinInputRef}
                type="text"
                className="m3-input m3-input-sm"
                value={pinName}
                onChange={(ev) => {
                  setPinName(ev.target.value);
                  if (pinError) setPinError('');
                }}
                onKeyDown={(ev) => {
                  if (ev.key === 'Escape' && !pinBusy) {
                    setPinOpen(false);
                    setPinError('');
                  }
                }}
                placeholder="设备名称"
                aria-label="设备名称"
                autoComplete="off"
                disabled={pinBusy}
              />
              <button
                type="submit"
                className="btn btn-filled btn-xs"
                disabled={pinBusy || !pinName.trim()}
              >
                保存
              </button>
              <button
                type="button"
                className="btn btn-text-sm"
                disabled={pinBusy}
                onClick={() => {
                  setPinOpen(false);
                  setPinError('');
                }}
              >
                取消
              </button>
            </form>
          ) : null}

          {pinError ? (
            <div className="inline-error" role="alert">
              <AlertCircle size={15} />
              <span>{pinError}</span>
            </div>
          ) : null}
        </div>
      ) : null}

      {showViewerCheckCode ? (
        <div className="check-code-box">
          <span className="check-code-label">核对码</span>
          <strong className="check-code-value">{checkCode}</strong>
        </div>
      ) : null}

      {showInvitePanel ? (
        <div className="invite-panel">
          <div className="invite-panel-top">
            <span className="field-caption">共享码</span>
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

      {showDiagBlock ? (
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
            <span className="diag-trigger-right">
              {collapsedSummary ? (
                <span className="diag-trigger-summary">{collapsedSummary}</span>
              ) : null}
              {showDiag ? <ChevronUp size={16} /> : <ChevronDown size={16} />}
            </span>
          </button>
          {showDiag ? (
            <dl className="diag-grid">
              <div className="diag-cell">
                <dt>链路</dt>
                <dd className={routeInfo.label ? 'diag-route-value' : 'is-empty'}>
                  {routeInfo.kind === 'p2p' || routeInfo.kind === 'turn' ? (
                    <span
                      className={`diag-route-dot is-${routeInfo.kind}`}
                      aria-hidden="true"
                    />
                  ) : null}
                  <span>{routeInfo.label || '—'}</span>
                </dd>
              </div>
              <div className="diag-cell">
                <dt>RTT</dt>
                <dd className={rttText ? undefined : 'is-empty'}>{rttText || '—'}</dd>
              </div>
              <div className="diag-cell">
                <dt>帧率</dt>
                <dd className={fpsText ? undefined : 'is-empty'}>{fpsText || '—'}</dd>
              </div>
              <div className="diag-cell">
                <dt>分辨率</dt>
                <dd className={resolutionText ? 'diag-nowrap' : 'is-empty'}>
                  {resolutionText || '—'}
                </dd>
              </div>
              {connectTiming ? (
                <div className="diag-cell diag-cell-meta">
                  <dt>连接耗时</dt>
                  <dd>{connectTiming}</dd>
                </div>
              ) : null}
              {recoveryTiming ? (
                <div className="diag-cell diag-cell-meta">
                  <dt>恢复耗时</dt>
                  <dd>{recoveryTiming}</dd>
                </div>
              ) : null}
              <div className={`diag-cell diag-cell-meta ${hardwareSpanClass}`}>
                <dt>硬件</dt>
                <dd className={hardwareLabel ? 'diag-muted' : 'is-empty'}>
                  {hardwareLabel || '—'}
                </dd>
              </div>
            </dl>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

function formatRouteInfo(
  route: string,
  pathDetail?: string,
): { label: string; kind: RouteKind } {
  const trimmed = route.trim();
  if (!trimmed) return { label: '', kind: 'none' };
  const kind = classifyRoute(trimmed);
  const lower = trimmed.toLowerCase();
  let baseLabel: string;
  if (
    lower === 'p2p' ||
    lower === 'direct' ||
    lower === 'p2p direct' ||
    lower === 'direct (p2p)' ||
    lower === 'p2p 直连'
  ) {
    baseLabel = 'P2P 直连';
  } else if (
    lower === 'turn' ||
    lower === 'relay' ||
    lower === 'turn relay' ||
    lower === 'relay (turn)' ||
    lower === 'turn 中继'
  ) {
    baseLabel = 'TURN 中继';
  } else if (/\bp2p\b/i.test(trimmed)) {
    baseLabel = trimmed.includes('直连') ? trimmed : trimmed.replace(/\bp2p\b/i, 'P2P 直连');
  } else if (/\bturn\b/i.test(trimmed)) {
    baseLabel = trimmed.includes('中继') ? trimmed : trimmed.replace(/\bturn\b/i, 'TURN 中继');
  } else {
    baseLabel = trimmed;
  }

  const detail = normalizePathDetail(trimmed, pathDetail);
  const label =
    detail && !baseLabel.toLowerCase().includes(detail.toLowerCase())
      ? `${baseLabel} · ${detail}`
      : baseLabel;
  return { label, kind };
}

function formatRttMs(rtt: number, hasRoute: boolean): string {
  if (!hasRoute || typeof rtt !== 'number' || !Number.isFinite(rtt) || rtt < 0) return '';
  if (rtt < 1) return '<1 ms';
  return `${Math.round(rtt)} ms`;
}

function formatTimingMs(ms: number): string {
  if (!Number.isFinite(ms)) return '';
  const rounded = Math.round(ms);
  if (rounded <= 0 || rounded > 86_400_000) return '';
  if (rounded < 1000) return `${rounded} ms`;
  const tenths = Math.round(rounded / 100);
  if (tenths < 600) return `${(tenths / 10).toFixed(1)} s`;
  const totalSeconds = Math.round(rounded / 1000);
  const totalMinutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (totalMinutes < 60) {
    return seconds > 0 ? `${totalMinutes} 分 ${seconds} 秒` : `${totalMinutes} 分`;
  }
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return minutes > 0 ? `${hours} 小时 ${minutes} 分` : `${hours} 小时`;
}
