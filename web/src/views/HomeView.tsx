import {
  ArrowRight,
  ClipboardPaste,
  Globe,
  Link2,
  Lock,
  Monitor,
  RotateCcw,
  Share2,
  ShieldCheck,
  Wifi,
  X,
} from 'lucide-react';
import { type FormEvent, type RefObject, useState } from 'react';
import type { Status } from '../api/backend';
import type { ActionFeedback, NetworkMode, TransportPreferences } from '../types/console';
import { readClipboardText } from '../utils/clipboard';
import {
  isSessionActive,
  validateInviteCode,
  validateWssEndpoint,
} from '../utils/validation';
import { IrisDesktopArt } from '../components/art/IrisDesktopArt';
import { SessionStage } from '../components/SessionStage';
import { InlineNotice } from '../components/ui/InlineNotice';
import { SegmentedControl, type SegmentedOption } from '../components/ui/SegmentedControl';
import { Switch } from '../components/ui/Switch';

interface HomeViewProps {
  status: Status;
  isDesktop: boolean;
  preferences: TransportPreferences;
  busyAction: string | null;
  viewerMode: NetworkMode;
  viewerServer: string;
  hostMode: NetworkMode;
  hostServer: string;
  inviteInputRef: RefObject<HTMLInputElement | null>;
  onViewerModeChange: (mode: NetworkMode) => void;
  onViewerServerChange: (server: string) => void;
  onHostModeChange: (mode: NetworkMode) => void;
  onHostServerChange: (server: string) => void;
  onStartViewer: (invite: string, server: string, clipboard: boolean) => Promise<ActionFeedback | null>;
  onStartHost: (server: string) => Promise<ActionFeedback | null>;
  onStopSession: () => Promise<ActionFeedback | null>;
  onOpenDevices: () => void;
}

const NETWORK_OPTIONS: readonly SegmentedOption<NetworkMode>[] = [
  { value: 'lan', label: '局域网直连', icon: <Wifi size={14} aria-hidden="true" /> },
  { value: 'custom', label: '自定义 WSS', icon: <Globe size={14} aria-hidden="true" /> },
];

export function HomeView({
  status,
  isDesktop,
  preferences,
  busyAction,
  viewerMode,
  viewerServer,
  hostMode,
  hostServer,
  inviteInputRef,
  onViewerModeChange,
  onViewerServerChange,
  onHostModeChange,
  onHostServerChange,
  onStartViewer,
  onStartHost,
  onStopSession,
  onOpenDevices,
}: HomeViewProps) {
  // Single-use invitation stays in transient component memory only — never persisted.
  const [invite, setInvite] = useState<string>('');
  const [viewerClipboard, setViewerClipboard] = useState<boolean>(false);
  const [viewerFeedback, setViewerFeedback] = useState<ActionFeedback | null>(null);
  const [hostFeedback, setHostFeedback] = useState<ActionFeedback | null>(null);
  const [stageFeedback, setStageFeedback] = useState<ActionFeedback | null>(null);

  const active = isSessionActive(status.phase);

  const handlePasteInvite = async () => {
    const res = await readClipboardText();
    if (!res.ok) {
      setViewerFeedback({ tone: 'warning', message: res.error });
      return;
    }
    setInvite(res.text);
    setViewerFeedback(null);
    inviteInputRef.current?.focus();
  };

  const handleConnectSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setViewerFeedback(null);

    const inviteCheck = validateInviteCode(invite);
    if (!inviteCheck.ok) {
      setViewerFeedback({ tone: 'error', message: inviteCheck.error });
      return;
    }

    let server = '';
    if (viewerMode === 'custom') {
      const endpointCheck = validateWssEndpoint(viewerServer);
      if (!endpointCheck.ok) {
        setViewerFeedback({ tone: 'error', message: endpointCheck.error });
        return;
      }
      server = endpointCheck.value;
    }

    const resultFeedback = await onStartViewer(inviteCheck.value, server, viewerClipboard);
    if (resultFeedback) {
      setViewerFeedback(resultFeedback);
    } else {
      setInvite('');
    }
  };

  const handleShareSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setHostFeedback(null);

    let server = '';
    if (hostMode === 'custom') {
      const endpointCheck = validateWssEndpoint(hostServer);
      if (!endpointCheck.ok) {
        setHostFeedback({ tone: 'error', message: endpointCheck.error });
        return;
      }
      server = endpointCheck.value;
    }

    const resultFeedback = await onStartHost(server);
    if (resultFeedback) {
      setHostFeedback(resultFeedback);
    }
  };

  const handleStop = async () => {
    setStageFeedback(null);
    const resultFeedback = await onStopSession();
    if (resultFeedback) {
      setStageFeedback(resultFeedback);
    }
  };

  return (
    <div id="panel-home" role="tabpanel" aria-labelledby="tab-home" className="page-stack">
      {/* Spacious hero header with IrisDesk line-art computer illustration */}
      <section className="hero-card" aria-label="IrisDesk 概览">
        <div className="hero-card__copy">
          <span className="hero-eyebrow">
            <Lock size={12} aria-hidden="true" />
            <span>一次性邀请码 · 本机明示授权</span>
          </span>
          <h1 className="hero-title">清晰轻盈的远程桌面协作</h1>
          <p className="hero-desc">
            支持局域网直连或自定义 WSS 中继。邀请码仅本次会话有效，绝不持久化；受控端默认关闭键鼠控制与剪贴板。
          </p>
          <div className="hero-pills">
            <span className="meta-chip">
              画质：{preferences.quality === 'text' ? '文字清晰' : '流畅优先'}
            </span>
            <span className="meta-chip">
              硬件加速：{preferences.hardware ? '开启' : '关闭'}
            </span>
            {!isDesktop ? (
              <span className="meta-chip">当前为浏览器静态预览</span>
            ) : null}
          </div>
        </div>

        <IrisDesktopArt phase={status.phase} />
      </section>

      {status.phase === 'error' ? (
        <div className="m3-card">
          <div className="session-stage__head">
            <InlineNotice
              tone="error"
              title="上次会话发生异常"
              message={status.message || '远程核心返回错误状态，请重置或重新发起会话。'}
            />
            <button
              type="button"
              className="btn btn--outlined btn--sm"
              disabled={busyAction === 'stop'}
              onClick={() => void handleStop()}
            >
              <RotateCcw size={14} aria-hidden="true" />
              <span>重置状态</span>
            </button>
          </div>
        </div>
      ) : null}

      {active ? (
        <SessionStage
          status={status}
          stopping={busyAction === 'stop'}
          feedback={stageFeedback}
          onDismissFeedback={() => setStageFeedback(null)}
          onStop={() => void handleStop()}
        />
      ) : (
        <div className="home-grid">
          {/* Action 1: Control remote desktop (Viewer) */}
          <form className="m3-card m3-card--viewer action-card" onSubmit={(e) => void handleConnectSubmit(e)} noValidate>
            <div className="card-head">
              <div className="card-icon card-icon--blue">
                <Monitor size={20} aria-hidden="true" />
              </div>
              <div>
                <h2 className="card-title">控制远端设备</h2>
                <p className="card-subtitle">输入对方生成的一次性邀请码发起远程连接</p>
              </div>
            </div>

            <div className="action-card__body">
              <div className="field">
                <div className="field__label-row">
                  <label htmlFor="viewer-invite-input" className="field__label">
                    一次性邀请码
                  </label>
                  <span className="field__hint">每次连接均需重新获取</span>
                </div>
                <div className="input-group">
                  <input
                    ref={inviteInputRef}
                    id="viewer-invite-input"
                    type="text"
                    className="input-group__control input-group__control--mono"
                    value={invite}
                    onChange={(e) => {
                      setInvite(e.target.value);
                      if (viewerFeedback) setViewerFeedback(null);
                    }}
                    placeholder="输入或粘贴单次邀请码"
                    autoComplete="off"
                    autoCorrect="off"
                    spellCheck={false}
                  />
                  {invite ? (
                    <button
                      type="button"
                      className="btn btn--ghost btn--sm"
                      onClick={() => setInvite('')}
                      aria-label="清空邀请码"
                    >
                      <X size={14} />
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="btn btn--outlined btn--sm"
                    onClick={() => void handlePasteInvite()}
                  >
                    <ClipboardPaste size={13} aria-hidden="true" />
                    <span>粘贴</span>
                  </button>
                </div>
              </div>

              <div className="field">
                <span className="field__label">连接通道</span>
                <SegmentedControl
                  ariaLabel="控制端连接通道"
                  options={NETWORK_OPTIONS}
                  value={viewerMode}
                  onChange={(mode) => {
                    onViewerModeChange(mode);
                    setViewerFeedback(null);
                  }}
                  tone="blue"
                />
              </div>

              {viewerMode === 'custom' ? (
                <div className="field">
                  <div className="field__label-row">
                    <label htmlFor="viewer-server-input" className="field__label">
                      WSS 服务器地址
                    </label>
                    <button
                      type="button"
                      className="btn btn--ghost btn--sm"
                      onClick={onOpenDevices}
                    >
                      管理常用地址
                    </button>
                  </div>
                  <div className="input-group">
                    <input
                      id="viewer-server-input"
                      type="url"
                      className="input-group__control input-group__control--mono"
                      value={viewerServer}
                      onChange={(e) => {
                        onViewerServerChange(e.target.value);
                        if (viewerFeedback) setViewerFeedback(null);
                      }}
                      placeholder="wss://relay.example.com"
                      autoComplete="off"
                      spellCheck={false}
                    />
                  </div>
                  {status.devices.length > 0 ? (
                    <div className="quick-chips" aria-label="快速填入常用地址">
                      <span className="quick-chips__label">常用：</span>
                      {status.devices.map((device) => (
                        <button
                          key={device.name}
                          type="button"
                          className={[
                            'chip-btn',
                            viewerServer.trim() === device.endpoint ? 'chip-btn--active' : '',
                          ]
                            .filter(Boolean)
                            .join(' ')}
                          onClick={() => onViewerServerChange(device.endpoint)}
                          title={`填入 ${device.endpoint}`}
                        >
                          <Link2 size={12} aria-hidden="true" />
                          <span>{device.name}</span>
                        </button>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}

              <Switch
                label="请求剪贴板同步"
                description="默认关闭；最终仍需受控端批准后生效"
                checked={viewerClipboard}
                onChange={setViewerClipboard}
              />
            </div>

            <div className="action-card__footer">
              {viewerFeedback ? (
                <InlineNotice
                  tone={viewerFeedback.tone}
                  message={viewerFeedback.message}
                  onDismiss={() => setViewerFeedback(null)}
                />
              ) : null}

              <button
                type="submit"
                className="btn btn--secondary btn--lg btn--full"
                disabled={busyAction !== null}
              >
                <span>{busyAction === 'start:viewer' ? '正在发起连接…' : '连接远端桌面'}</span>
                <ArrowRight size={16} aria-hidden="true" />
              </button>
            </div>
          </form>

          {/* Action 2: Share this screen (Host) */}
          <form className="m3-card m3-card--host action-card" onSubmit={(e) => void handleShareSubmit(e)} noValidate>
            <div className="card-head">
              <div className="card-icon card-icon--purple">
                <Share2 size={20} aria-hidden="true" />
              </div>
              <div>
                <h2 className="card-title">共享本机屏幕</h2>
                <p className="card-subtitle">生成一次性邀请码，经本机审批后再建立会话</p>
              </div>
            </div>

            <div className="action-card__body">
              <div className="field">
                <span className="field__label">共享网络方式</span>
                <SegmentedControl
                  ariaLabel="共享端网络方式"
                  options={NETWORK_OPTIONS}
                  value={hostMode}
                  onChange={(mode) => {
                    onHostModeChange(mode);
                    setHostFeedback(null);
                  }}
                  tone="purple"
                />
              </div>

              {hostMode === 'custom' ? (
                <div className="field">
                  <div className="field__label-row">
                    <label htmlFor="host-server-input" className="field__label">
                      自定义 WSS 服务器
                    </label>
                    <button
                      type="button"
                      className="btn btn--ghost btn--sm"
                      onClick={onOpenDevices}
                    >
                      管理常用地址
                    </button>
                  </div>
                  <div className="input-group">
                    <input
                      id="host-server-input"
                      type="url"
                      className="input-group__control input-group__control--mono"
                      value={hostServer}
                      onChange={(e) => {
                        onHostServerChange(e.target.value);
                        if (hostFeedback) setHostFeedback(null);
                      }}
                      placeholder="wss://relay.example.com"
                      autoComplete="off"
                      spellCheck={false}
                    />
                  </div>
                  {status.devices.length > 0 ? (
                    <div className="quick-chips" aria-label="快速填入常用地址">
                      <span className="quick-chips__label">常用：</span>
                      {status.devices.map((device) => (
                        <button
                          key={device.name}
                          type="button"
                          className={[
                            'chip-btn',
                            hostServer.trim() === device.endpoint ? 'chip-btn--active' : '',
                          ]
                            .filter(Boolean)
                            .join(' ')}
                          onClick={() => onHostServerChange(device.endpoint)}
                          title={`填入 ${device.endpoint}`}
                        >
                          <Link2 size={12} aria-hidden="true" />
                          <span>{device.name}</span>
                        </button>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : (
                <div className="inline-notice inline-notice--info" role="note">
                  <Wifi size={16} className="inline-notice__icon" aria-hidden="true" />
                  <div className="inline-notice__body">
                    局域网模式下直接在本机监听，无需外部中继服务器，适合同一内网内的低延迟协助。
                  </div>
                </div>
              )}

              <div className="switch-row">
                <div className="switch-row__text">
                  <span className="switch-row__title">零信任接入保护已就绪</span>
                  <span className="switch-row__desc">
                    对方连接时将弹出醒目审批卡片，键鼠控制与剪贴板均默认关闭，共享期间可随时一键停止。
                  </span>
                </div>
                <ShieldCheck size={20} color="var(--md-primary)" aria-hidden="true" />
              </div>
            </div>

            <div className="action-card__footer">
              {hostFeedback ? (
                <InlineNotice
                  tone={hostFeedback.tone}
                  message={hostFeedback.message}
                  onDismiss={() => setHostFeedback(null)}
                />
              ) : null}

              <button
                type="submit"
                className="btn btn--primary btn--lg btn--full"
                disabled={busyAction !== null}
              >
                <Share2 size={16} aria-hidden="true" />
                <span>{busyAction === 'start:host' ? '正在生成邀请码…' : '生成一次性邀请码并共享'}</span>
              </button>
            </div>
          </form>
        </div>
      )}
    </div>
  );
}
