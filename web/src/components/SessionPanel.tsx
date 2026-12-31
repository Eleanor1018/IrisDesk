import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import {
  Activity,
  AlertCircle,
  Bookmark,
  Check,
  ChevronDown,
  ChevronUp,
  Clipboard,
  Copy,
  Eye,
  EyeOff,
  Globe,
  Keyboard,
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
  isValidPeerId,
  normalizeLinkStats,
  normalizePathDetail,
  normalizeVideoTiming,
  sanitizeSensitiveText,
} from '../api/backend';
import type { Phase, Role, RouteKind, Status, TimingStat, VideoTiming } from '../api/backend';
import {
  copyText,
  formatServerHost,
  isPrivateServiceAlias,
  maskServerUrl,
} from '../lib/storage';
import { SessionTools } from './SessionTools';
import { Fingerprint } from './UiParts';

const PHASE_LABELS: Record<Phase, string> = {
  idle: '就绪',
  starting: '正在启动',
  waiting: '等待连接',
  connecting: '正在连接',
  approval: '等待确认',
  streaming: '已连接',
  error: '连接异常',
};

const SHORTCUTS: readonly [key: string, action: string][] = [
  ['I', '中文输入'],
  ['F', '全屏'],
  ['P', '像素对齐'],
  ['T', '会话工具'],
  ['D', '断开连接（按两次）'],
];

const MIN_LINK_STATS_SAMPLES = 5;

type VideoTimingStageKey = 'capture' | 'prepare' | 'encode' | 'decode' | 'present';

const HOST_VIDEO_TIMING_STAGES: readonly (readonly [VideoTimingStageKey, string])[] = [
  ['capture', '采集耗时'],
  ['prepare', '预处理耗时'],
  ['encode', '编码耗时'],
];

const VIEWER_VIDEO_TIMING_STAGES: readonly (readonly [VideoTimingStageKey, string])[] = [
  ['decode', '解码耗时'],
  ['present', '呈现耗时'],
];

/** Names assigned by the app until someone picks a recognizable one. */
function isPlaceholderName(name: string, peerId: string): boolean {
  const base = `设备 ${peerId.slice(0, 8)}`;
  return name === base || name.startsWith(`${base} (`);
}

interface SessionPanelProps {
  status: Status;
  busy: boolean;
  stopArmed: boolean;
  onStop: () => void;
  onCopyError: (msg: string) => void;
  onPinPeer: (name: string, peerId: string) => Promise<void>;
}

export function SessionPanel({
  status,
  busy,
  stopArmed,
  onStop,
  onCopyError,
  onPinPeer,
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
  const isHost = status.role === 'host';
  const sessionTitle = isReconnecting
    ? '正在重连'
    : isHost && isStreaming
      ? '正在共享本机屏幕'
      : PHASE_LABELS[status.phase];
  const stopLabel = !isStreaming
    ? isReconnecting
      ? '取消重连'
      : '停止'
    : isHost
      ? '停止共享'
      : stopArmed
        ? '再次点击断开'
        : '断开连接';
  // The transport's own peer value is an address or a session ID, so it is
  // only the headline when no verified identity exists.
  const peerTitle = matchedPeer?.name || (peerId ? '未记住的设备' : status.peer.trim());
  const needsName = matchedPeer !== null && isPlaceholderName(matchedPeer.name, peerId);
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
  const linkStats = normalizeLinkStats(status.linkStats);
  const hasLinkLatency = linkStats.samples >= MIN_LINK_STATS_SAMPLES;
  const medianRttText = hasLinkLatency ? formatLatencyMs(linkStats.medianMs) : '';
  const p95RttText = hasLinkLatency ? formatLatencyMs(linkStats.p95Ms) : '';
  const pathChangesText = linkStats.pathChanges > 0 ? `${linkStats.pathChanges} 次` : '';
  const hasPathChanges = pathChangesText.length > 0;
  const fpsText =
    Number.isFinite(status.fps) && status.fps > 0 ? `${Math.round(status.fps)} fps` : '';
  const resolutionText =
    Number.isFinite(status.width) &&
    Number.isFinite(status.height) &&
    status.width > 0 &&
    status.height > 0
      ? `${Math.round(status.width)} × ${Math.round(status.height)}`
      : '';
  const videoTimingItems = buildVideoTimingItems(status.role, normalizeVideoTiming(status.videoTiming));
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
    hasLinkLatency ||
    hasPathChanges ||
    videoTimingItems.length > 0 ||
    Boolean(connectTiming) ||
    Boolean(recoveryTiming);
  const showDiagBlock = !isReconnecting && (isStreaming || hasDiagnostics);
  const showDiag = diagToggle ?? false;
  const toolsAvailable = status.toolsAvailable;
  const collapsedRttText = rttText;
  const collapsedSummary =
    !showDiag && isLiveStreaming
      ? [routeInfo.label, collapsedRttText].filter(Boolean).join(' ')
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
    setPinName(
      matchedPeer && !isPlaceholderName(matchedPeer.name, peerId) ? matchedPeer.name : '',
    );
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
    <section className="session-card">
      <span className="sr-only" role="status">
        {sessionTitle}
      </span>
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
                {sessionTitle}
              </h2>
              {isReconnecting ? (
                <RefreshCw size={16} className="reconnecting-icon" aria-hidden="true" />
              ) : null}
            </div>
            <div className="session-meta">
              {isHost && isStreaming ? null : (
                <span className="meta-pill">
                  {isHost ? <Radio size={13} /> : <Monitor size={13} />}
                  <span>{isHost ? '共享本机' : '远程连接'}</span>
                </span>
              )}
              <span className="meta-pill" title={sessionServerTitle}>
                {sessionServer ? <Globe size={13} /> : <Wifi size={13} />}
                <span>{formatServerHost(sessionServer)}</span>
              </span>
              {isStreaming ? (
                <>
                  <span className={effectiveControlGranted ? 'meta-pill is-accent' : 'meta-pill'}>
                    {effectiveControlGranted ? <MousePointer size={13} /> : <Eye size={13} />}
                    <span>
                      {isHost
                        ? effectiveControlGranted
                          ? '对方可控制键鼠'
                          : '对方仅观看'
                        : effectiveControlGranted
                          ? '可控制'
                          : '仅观看'}
                    </span>
                  </span>
                  {effectiveClipboardGranted ? (
                    <span className="meta-pill is-accent">
                      <Clipboard size={13} />
                      <span>剪贴板同步中</span>
                    </span>
                  ) : null}
                </>
              ) : isViewOnlyHost ? (
                <span className="meta-pill">
                  <Eye size={13} />
                  <span>对方仅观看</span>
                </span>
              ) : null}
            </div>
          </div>
        </div>
        <div className="section-head-end">
          <button
            type="button"
            className="btn btn-danger session-stop-btn"
            disabled={busy}
            onClick={onStop}
          >
            <Square size={14} fill="currentColor" />
            <span>{stopLabel}</span>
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
                <strong className="peer-value">{peerTitle}</strong>
              </div>
            </div>
            {canPin && !pinOpen ? (
              needsName ? (
                <button type="button" className="btn btn-tonal-sm" onClick={openPinForm}>
                  命名
                </button>
              ) : matchedPeer ? (
                <button
                  type="button"
                  className="icon-btn-sm"
                  aria-label="修改设备名称"
                  title="修改设备名称"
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
                placeholder="例如：书房电脑"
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
          <div className="check-code-text">
            <span className="check-code-label">核对码</span>
            <span className="check-code-hint">请与对方核对</span>
          </div>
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

      {isLiveStreaming && toolsAvailable ? <SessionTools /> : null}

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
              {hasLinkLatency ? (
                <>
                  <div
                    className={`diag-cell diag-cell-meta${hasPathChanges ? '' : ' diag-span-2'}`}
                    title="当前路径近期有效往返延迟（RTT）中位数"
                  >
                    <dt>RTT 典型延迟</dt>
                    <dd className="diag-nowrap">{medianRttText}</dd>
                  </div>
                  <div
                    className={`diag-cell diag-cell-meta${hasPathChanges ? '' : ' diag-span-2'}`}
                    title="当前路径近期有效往返延迟（RTT）P95"
                  >
                    <dt>RTT P95</dt>
                    <dd className="diag-nowrap">{p95RttText}</dd>
                  </div>
                </>
              ) : null}
              {hasPathChanges ? (
                <div
                  className={`diag-cell diag-cell-meta ${hasLinkLatency ? 'diag-span-2' : 'diag-span'}`}
                  title="当前会话内实际媒体路径切换次数"
                >
                  <dt>路径切换</dt>
                  <dd className="diag-nowrap">{pathChangesText}</dd>
                </div>
              ) : null}
              {videoTimingItems.map((item, index) => (
                <div
                  key={item.key}
                  className={`diag-cell diag-cell-meta${videoTimingSpanClass(index, videoTimingItems.length)}`}
                >
                  <dt>{item.label}</dt>
                  <dd className="diag-nowrap">{item.value}</dd>
                </div>
              ))}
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
              {peerId || status.peer.trim() ? (
                <div className="diag-cell diag-cell-meta diag-span">
                  <dt>对方标识</dt>
                  <dd className="diag-muted">
                    {status.peer.trim()}
                    {peerId ? <Fingerprint peerId={peerId} /> : null}
                  </dd>
                </div>
              ) : null}
            </dl>
          ) : null}
        </div>
      ) : null}

      {isLiveStreaming && !isHost ? (
        <details className="shortcut-help">
          <summary>
            <Keyboard size={15} aria-hidden="true" />
            <span>远程窗口快捷键</span>
          </summary>
          <p>按住 {/Mac/i.test(navigator.userAgent) ? 'Control + Option' : 'Ctrl + Alt'} + Shift</p>
          <dl>
            {SHORTCUTS.map(([key, action]) => (
              <div key={key}>
                <dt>
                  <kbd>{key}</kbd>
                </dt>
                <dd>{action}</dd>
              </div>
            ))}
          </dl>
        </details>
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
      ? `${baseLabel}（${detail}）`
      : baseLabel;
  return { label, kind };
}

function formatLatencyMs(ms: number): string {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms < 0) return '';
  if (ms < 1) return '<1 ms';
  return `${Math.round(ms)} ms`;
}

function formatRttMs(rtt: number, hasRoute: boolean): string {
  if (!hasRoute) return '';
  return formatLatencyMs(rtt);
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

function buildVideoTimingItems(
  role: Role,
  videoTiming: VideoTiming | undefined,
): { key: VideoTimingStageKey; label: string; value: string }[] {
  if (!videoTiming) return [];
  const stages =
    role === 'host'
      ? HOST_VIDEO_TIMING_STAGES
      : role === 'viewer'
        ? VIEWER_VIDEO_TIMING_STAGES
        : [...HOST_VIDEO_TIMING_STAGES, ...VIEWER_VIDEO_TIMING_STAGES];
  const items: { key: VideoTimingStageKey; label: string; value: string }[] = [];
  for (const [key, label] of stages) {
    const value = formatStageAvgMs(videoTiming[key]);
    if (value) items.push({ key, label, value });
  }
  return items;
}

function videoTimingSpanClass(index: number, count: number): string {
  if (count === 1) return ' diag-span';
  if (count === 2) return ' diag-span-2';
  if (count === 3 && index === 2) return ' diag-span-2';
  if (count === 5 && index === 4) return ' diag-span';
  return '';
}

function formatStageAvgMs(stat: TimingStat): string {
  if (
    !Number.isSafeInteger(stat.samples) ||
    stat.samples <= 0 ||
    !Number.isSafeInteger(stat.totalUs) ||
    stat.totalUs < 0
  ) {
    return '';
  }
  const avgMs = stat.totalUs / stat.samples / 1000;
  if (!Number.isFinite(avgMs) || avgMs < 0 || avgMs > 86_400_000) return '';
  if (avgMs < 0.1) return '<0.1 ms';
  const tenths = Math.round(avgMs * 10);
  if (tenths < 100) return `${(tenths / 10).toFixed(1)} ms`;
  return `${Math.round(avgMs)} ms`;
}
