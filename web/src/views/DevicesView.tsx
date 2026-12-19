import { Bookmark, Monitor, Plus, Server, Share2, ShieldCheck, Trash2 } from 'lucide-react';
import { type FormEvent, useState } from 'react';
import type { SavedDevice } from '../api/backend';
import type { ActionFeedback } from '../types/console';
import { validateDeviceName, validateWssEndpoint } from '../utils/validation';
import { InlineNotice } from '../components/ui/InlineNotice';

interface DevicesViewProps {
  devices: SavedDevice[];
  busyAction: string | null;
  onRemember: (name: string, endpoint: string) => Promise<ActionFeedback | null>;
  onForget: (name: string) => Promise<ActionFeedback | null>;
  onUseForViewer: (endpoint: string) => void;
  onUseForHost: (endpoint: string) => void;
}

/**
 * Saved WSS server endpoints (alias + wss:// URL only).
 * Never stores invites, credentials, or keys; filling an endpoint still requires a fresh invite.
 */
export function DevicesView({
  devices,
  busyAction,
  onRemember,
  onForget,
  onUseForViewer,
  onUseForHost,
}: DevicesViewProps) {
  const [name, setName] = useState('');
  const [endpoint, setEndpoint] = useState('');
  const [feedback, setFeedback] = useState<ActionFeedback | null>(null);

  const handleAdd = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setFeedback(null);

    const nameCheck = validateDeviceName(name);
    if (!nameCheck.ok) {
      setFeedback({ tone: 'error', message: nameCheck.error });
      return;
    }

    const endpointCheck = validateWssEndpoint(endpoint);
    if (!endpointCheck.ok) {
      setFeedback({ tone: 'error', message: endpointCheck.error });
      return;
    }

    const err = await onRemember(nameCheck.value, endpointCheck.value);
    if (err) {
      setFeedback(err);
      return;
    }

    setName('');
    setEndpoint('');
    setFeedback({
      tone: 'success',
      message: `已保存常用地址「${nameCheck.value}」。填入地址后仍需新的一次性邀请码方可连接。`,
    });
  };

  const handleForget = async (targetName: string) => {
    setFeedback(null);
    const err = await onForget(targetName);
    if (err) {
      setFeedback(err);
    }
  };

  return (
    <div id="panel-devices" role="tabpanel" aria-labelledby="tab-devices" className="page-stack">
      <section className="m3-card">
        <div className="section-head">
          <div>
            <h1 className="section-title">新增常用 WSS 地址</h1>
            <p className="section-sub">
              仅保存「备注名称」与「wss:// 服务器地址」，绝不存储任何邀请码、密码或会话密钥。
            </p>
          </div>
          <span className="meta-chip">
            <ShieldCheck size={12} aria-hidden="true" />
            不含凭据
          </span>
        </div>

        <form className="page-stack" onSubmit={(e) => void handleAdd(e)} noValidate>
          <div className="form-grid-2">
            <div className="field">
              <label htmlFor="device-name-input" className="field__label">
                备注名称
              </label>
              <div className="input-group">
                <input
                  id="device-name-input"
                  type="text"
                  className="input-group__control"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="例如：工作室中继节点"
                  maxLength={40}
                  autoComplete="off"
                />
              </div>
            </div>

            <div className="field">
              <label htmlFor="device-endpoint-input" className="field__label">
                WSS 服务器地址
              </label>
              <div className="input-group">
                <input
                  id="device-endpoint-input"
                  type="url"
                  className="input-group__control input-group__control--mono"
                  value={endpoint}
                  onChange={(e) => setEndpoint(e.target.value)}
                  placeholder="wss://relay.example.com"
                  autoComplete="off"
                  spellCheck={false}
                />
              </div>
            </div>

            <button
              type="submit"
              className="btn btn--primary"
              disabled={busyAction === 'remember'}
            >
              <Plus size={16} aria-hidden="true" />
              <span>{busyAction === 'remember' ? '正在保存…' : '保存地址'}</span>
            </button>
          </div>

          {feedback ? (
            <InlineNotice
              tone={feedback.tone}
              message={feedback.message}
              onDismiss={() => setFeedback(null)}
            />
          ) : null}
        </form>
      </section>

      <section className="m3-card">
        <div className="section-head">
          <div>
            <h2 className="section-title">已保存的地址簿（{devices.length}）</h2>
            <p className="section-sub">
              点击下方按钮仅将 WSS 服务器地址填入主页表单；每次发起远程控制仍必须向对方索取新的一次性邀请码。
            </p>
          </div>
        </div>

        {devices.length === 0 ? (
          <div className="empty-state">
            <Bookmark size={26} color="var(--md-primary)" aria-hidden="true" />
            <strong>暂无已保存的 WSS 地址</strong>
            <span>可在上方添加常用的自建 WSS 中继服务器，方便在连接或共享时快速填入。</span>
          </div>
        ) : (
          <div className="device-list" role="list">
            {devices.map((device) => {
              const deleting = busyAction === `forget:${device.name}`;
              return (
                <div key={device.name} className="device-item" role="listitem">
                  <div className="device-item__info">
                    <span className="device-item__name">{device.name}</span>
                    <span className="device-item__endpoint" title={device.endpoint}>
                      <Server size={12} style={{ verticalAlign: '-1px', marginRight: 5 }} aria-hidden="true" />
                      {device.endpoint}
                    </span>
                  </div>

                  <div className="device-item__actions">
                    <button
                      type="button"
                      className="btn btn--outlined btn--sm"
                      onClick={() => onUseForViewer(device.endpoint)}
                    >
                      <Monitor size={13} aria-hidden="true" />
                      <span>填入连接</span>
                    </button>
                    <button
                      type="button"
                      className="btn btn--tonal btn--sm"
                      onClick={() => onUseForHost(device.endpoint)}
                    >
                      <Share2 size={13} aria-hidden="true" />
                      <span>填入共享</span>
                    </button>
                    <button
                      type="button"
                      className="btn btn--danger-tonal btn--sm"
                      disabled={deleting}
                      onClick={() => void handleForget(device.name)}
                      aria-label={`删除 ${device.name}`}
                    >
                      <Trash2 size={13} aria-hidden="true" />
                      <span>{deleting ? '删除中' : '删除'}</span>
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
