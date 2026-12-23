import { useEffect, useId, useRef, useState } from 'react';
import type { FormEvent, MouseEvent } from 'react';
import { Power, X } from 'lucide-react';
import { loadWake, saveWake, wakePeer } from '../api/tools';
import type { WakeConfig } from '../api/tools';
import '../styles/wake.css';

export interface WakePeer {
  id: string;
  name: string;
}

export interface WakeButtonProps {
  peer: WakePeer;
  peers: Array<WakePeer>;
  online: boolean;
  disabled: boolean;
}

const EMPTY_CONFIG: WakeConfig = {
  mac: '',
  helper: '',
  allowFrom: '',
};

const MAC_PATTERN =
  /^([0-9a-fA-F]{2}(:[0-9a-fA-F]{2}){5}|[0-9a-fA-F]{2}(-[0-9a-fA-F]{2}){5})$/;

function formatError(err: unknown): string {
  if (typeof err === 'string') {
    return err.trim() || '操作失败';
  }
  if (err instanceof Error) {
    return err.message.trim() || '操作失败';
  }
  return '操作失败';
}

function sanitizeLoaded(raw: WakeConfig, targetId: string): WakeConfig {
  const helper = raw.helper && raw.helper !== targetId ? raw.helper : '';
  if (helper) {
    return { mac: '', helper, allowFrom: '' };
  }
  const allowFrom =
    raw.allowFrom && raw.allowFrom !== targetId ? raw.allowFrom : '';
  return {
    mac: raw.mac ? raw.mac.trim() : '',
    helper: '',
    allowFrom,
  };
}

function normalizeConfig(config: WakeConfig): WakeConfig {
  if (config.helper) {
    return { mac: '', helper: config.helper, allowFrom: '' };
  }
  return {
    mac: config.mac.trim().replace(/-/g, ':'),
    helper: '',
    allowFrom: config.allowFrom,
  };
}

function validateForSave(config: WakeConfig, targetId: string): string | null {
  if (config.helper) {
    if (config.helper === targetId) {
      return '不能选择当前设备作为代发设备';
    }
    return null;
  }

  if (!config.mac) {
    if (config.allowFrom) {
      return '请先填写 MAC 地址';
    }
    return null;
  }

  if (!MAC_PATTERN.test(config.mac)) {
    return 'MAC 地址格式无效';
  }

  if (config.allowFrom === targetId) {
    return '不能选择当前设备';
  }

  return null;
}

function validateForWake(config: WakeConfig, targetId: string): string | null {
  const saveErr = validateForSave(config, targetId);
  if (saveErr) {
    return saveErr;
  }
  if (!config.helper && !config.mac) {
    return '请先填写 MAC 地址或选择代发设备';
  }
  return null;
}

export function WakeButton({
  peer,
  peers,
  online,
  disabled,
}: WakeButtonProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const sessionRef = useRef(0);
  const backdropPressRef = useRef(false);

  const [open, setOpen] = useState(false);
  const [reloadToken, setReloadToken] = useState(0);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<'save' | 'wake' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [saved, setSaved] = useState<WakeConfig>(EMPTY_CONFIG);
  const [draft, setDraft] = useState<WakeConfig>(EMPTY_CONFIG);

  const titleId = useId();
  const helperSelectId = useId();
  const macInputId = useId();
  const allowSelectId = useId();

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) {
      return;
    }
    if (open) {
      if (!dialog.open) {
        dialog.showModal();
      }
    } else if (dialog.open) {
      dialog.close();
    }
  }, [open]);

  useEffect(() => {
    if (!open) {
      return;
    }

    const session = ++sessionRef.current;
    setLoading(true);
    setLoadError(null);
    setError(null);
    setNotice(null);

    void loadWake(peer.id)
      .then((raw) => {
        if (sessionRef.current !== session) {
          return;
        }
        const clean = sanitizeLoaded(raw, peer.id);
        setSaved(clean);
        setDraft(clean);
        setLoading(false);
      })
      .catch((err: unknown) => {
        if (sessionRef.current !== session) {
          return;
        }
        setLoadError(formatError(err));
        setLoading(false);
      });

    return () => {
      sessionRef.current += 1;
    };
  }, [open, peer.id, reloadToken]);

  const otherPeers = peers.filter((item) => item.id !== peer.id);
  const hasUnknownHelper =
    draft.helper !== '' &&
    !otherPeers.some((item) => item.id === draft.helper);
  const hasUnknownAllowFrom =
    draft.allowFrom !== '' &&
    !otherPeers.some((item) => item.id === draft.allowFrom);

  const normalizedDraft = normalizeConfig(draft);
  const normalizedSaved = normalizeConfig(saved);

  const isDirty =
    normalizedDraft.helper !== normalizedSaved.helper ||
    normalizedDraft.mac !== normalizedSaved.mac ||
    normalizedDraft.allowFrom !== normalizedSaved.allowFrom;

  const isConfigured =
    normalizedDraft.helper !== '' || normalizedDraft.mac !== '';

  useEffect(() => {
    if (disabled && open) {
      sessionRef.current += 1;
      setOpen(false);
    }
  }, [disabled, open]);

  const isFormDisabled = disabled || loading || loadError !== null || busy !== null;
  const isLocalMode = draft.helper === '';
  const macHasError =
    isLocalMode &&
    error !== null &&
    (draft.mac.trim() === ''
      ? draft.allowFrom !== ''
      : !MAC_PATTERN.test(draft.mac.trim()));

  function openDialog() {
    if (disabled) {
      return;
    }
    setDraft(EMPTY_CONFIG);
    setSaved(EMPTY_CONFIG);
    setLoading(true);
    setLoadError(null);
    setError(null);
    setNotice(null);
    setBusy(null);
    setOpen(true);
  }

  function closeDialog() {
    sessionRef.current += 1;
    setOpen(false);
    setBusy(null);
    setLoading(false);
    setLoadError(null);
    setError(null);
    setNotice(null);
    setDraft(EMPTY_CONFIG);
    setSaved(EMPTY_CONFIG);
  }

  function handleDialogClose() {
    if (open) {
      closeDialog();
    }
  }

  function handleDialogMouseDown(event: MouseEvent<HTMLDialogElement>) {
    backdropPressRef.current = event.target === dialogRef.current;
  }

  function handleDialogClick(event: MouseEvent<HTMLDialogElement>) {
    const startedOnBackdrop = backdropPressRef.current;
    backdropPressRef.current = false;
    if (startedOnBackdrop && event.target === dialogRef.current) {
      closeDialog();
    }
  }

  function handleHelperChange(nextHelper: string) {
    setError(null);
    setNotice(null);
    setDraft({
      mac: '',
      helper: nextHelper,
      allowFrom: '',
    });
  }

  function handleMacChange(nextMac: string) {
    setError(null);
    setNotice(null);
    setDraft((prev) => ({
      ...prev,
      mac: nextMac,
    }));
  }

  function handleAllowFromChange(nextAllowFrom: string) {
    setError(null);
    setNotice(null);
    setDraft((prev) => ({
      ...prev,
      allowFrom: nextAllowFrom,
    }));
  }

  async function handleSave() {
    if (isFormDisabled) {
      return;
    }

    const validationError = validateForSave(normalizedDraft, peer.id);
    if (validationError) {
      setError(validationError);
      setNotice(null);
      return;
    }

    const session = sessionRef.current;
    setError(null);
    setNotice(null);
    setBusy('save');

    try {
      await saveWake(peer.id, normalizedDraft);
      if (sessionRef.current !== session) {
        return;
      }
      setSaved(normalizedDraft);
      setDraft(normalizedDraft);
      setNotice(
        normalizedDraft.helper === '' && normalizedDraft.mac === ''
          ? '已清除唤醒设置'
          : '已保存',
      );
    } catch (err: unknown) {
      if (sessionRef.current !== session) {
        return;
      }
      setError(formatError(err));
    } finally {
      if (sessionRef.current === session) {
        setBusy(null);
      }
    }
  }

  async function handleWake() {
    if (isFormDisabled) {
      return;
    }

    const validationError = validateForWake(normalizedDraft, peer.id);
    if (validationError) {
      setError(validationError);
      setNotice(null);
      return;
    }

    const session = sessionRef.current;
    setError(null);
    setNotice(null);
    setBusy('wake');

    try {
      if (isDirty) {
        await saveWake(peer.id, normalizedDraft);
        if (sessionRef.current !== session) {
          return;
        }
        setSaved(normalizedDraft);
        setDraft(normalizedDraft);
      }

      const message = await wakePeer(peer.id);
      if (sessionRef.current !== session) {
        return;
      }
      setNotice(message.trim() || '已发送唤醒包');
    } catch (err: unknown) {
      if (sessionRef.current !== session) {
        return;
      }
      setError(formatError(err));
    } finally {
      if (sessionRef.current === session) {
        setBusy(null);
      }
    }
  }

  function handleFormSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (isFormDisabled) {
      return;
    }
    if (online) {
      void handleSave();
      return;
    }
    if (isConfigured) {
      void handleWake();
    } else {
      void handleSave();
    }
  }

  return (
    <>
      <button
        type="button"
        className={`iris-wake-trigger ${
          online ? 'iris-wake-trigger--online' : 'iris-wake-trigger--offline'
        }`}
        disabled={disabled}
        title={online ? '唤醒设置' : `唤醒 ${peer.name}`}
        aria-label={online ? '唤醒设置' : undefined}
        aria-haspopup="dialog"
        onClick={openDialog}
      >
        <Power size={15} strokeWidth={2} aria-hidden="true" />
        {!online && <span className="iris-wake-trigger-label">唤醒</span>}
      </button>

      <dialog
        ref={dialogRef}
        className="iris-wake-dialog"
        aria-labelledby={titleId}
        onCancel={(event) => {
          event.preventDefault();
          closeDialog();
        }}
        onClose={handleDialogClose}
        onMouseDown={handleDialogMouseDown}
        onClick={handleDialogClick}
      >
        {open && (
          <div className="iris-wake-sheet">
            <header className="iris-wake-header">
              <h2 id={titleId} className="iris-wake-title">
                {online ? '唤醒设置' : '远程唤醒'}
              </h2>
              <button
                type="button"
                className="iris-wake-close"
                aria-label="关闭"
                title="关闭"
                onClick={closeDialog}
              >
                <X size={16} strokeWidth={2} aria-hidden="true" />
              </button>
            </header>

            <div className="iris-wake-peer">
              <div className="iris-wake-peer-info">
                <span className="iris-wake-peer-label">当前</span>
                <span className="iris-wake-peer-name" title={peer.name}>
                  {peer.name}
                </span>
              </div>
              <span
                className={`iris-wake-status ${
                  online
                    ? 'iris-wake-status--online'
                    : 'iris-wake-status--offline'
                }`}
              >
                <span className="iris-wake-status-dot" aria-hidden="true" />
                {online ? '在线' : '离线'}
              </span>
            </div>

            <form
              className="iris-wake-form"
              noValidate
              onSubmit={handleFormSubmit}
            >
              {loading ? (
                <div
                  className="iris-wake-loading"
                  role="status"
                  aria-live="polite"
                >
                  <span className="iris-wake-spinner" aria-hidden="true" />
                  <span>加载中…</span>
                </div>
              ) : loadError !== null ? (
                <div
                  className="iris-wake-feedback iris-wake-feedback--error iris-wake-feedback--row"
                  role="alert"
                >
                  <span className="iris-wake-feedback-text">{loadError}</span>
                  <button
                    type="button"
                    className="iris-wake-retry"
                    onClick={() => setReloadToken((n) => n + 1)}
                  >
                    重试
                  </button>
                </div>
              ) : (
                <div className="iris-wake-fields">
                  <div className="iris-wake-field">
                    <label
                      htmlFor={helperSelectId}
                      className="iris-wake-label"
                    >
                      发送方式
                    </label>
                    <div className="iris-wake-select-wrap">
                      <select
                        id={helperSelectId}
                        className="iris-wake-control iris-wake-select"
                        value={draft.helper}
                        disabled={isFormDisabled}
                        onChange={(event) =>
                          handleHelperChange(event.target.value)
                        }
                      >
                        <option value="">本机局域网</option>
                        {otherPeers.map((item) => (
                          <option key={item.id} value={item.id}>
                            通过 {item.name}
                          </option>
                        ))}
                        {hasUnknownHelper && (
                          <option value={draft.helper}>
                            通过 {draft.helper}
                          </option>
                        )}
                      </select>
                    </div>
                  </div>

                  {isLocalMode ? (
                    <>
                      <div className="iris-wake-field">
                        <label
                          htmlFor={macInputId}
                          className="iris-wake-label"
                        >
                          MAC 地址
                        </label>
                        <input
                          id={macInputId}
                          type="text"
                          className={`iris-wake-control iris-wake-input ${
                            macHasError ? 'iris-wake-control--invalid' : ''
                          }`}
                          value={draft.mac}
                          placeholder="00:11:22:33:44:55"
                          autoComplete="off"
                          autoCapitalize="off"
                          autoCorrect="off"
                          spellCheck={false}
                          disabled={isFormDisabled}
                          aria-invalid={macHasError}
                          onChange={(event) =>
                            handleMacChange(event.target.value)
                          }
                        />
                      </div>

                      <div className="iris-wake-field">
                        <label
                          htmlFor={allowSelectId}
                          className="iris-wake-label"
                        >
                          允许代发请求来自
                        </label>
                        <div className="iris-wake-select-wrap">
                          <select
                            id={allowSelectId}
                            className="iris-wake-control iris-wake-select"
                            value={draft.allowFrom}
                            disabled={isFormDisabled}
                            onChange={(event) =>
                              handleAllowFromChange(event.target.value)
                            }
                          >
                            <option value="">不允许</option>
                            {otherPeers.map((item) => (
                              <option key={item.id} value={item.id}>
                                {item.name}
                              </option>
                            ))}
                            {hasUnknownAllowFrom && (
                              <option value={draft.allowFrom}>
                                {draft.allowFrom}
                              </option>
                            )}
                          </select>
                        </div>
                      </div>
                    </>
                  ) : (
                    <p className="iris-wake-reminder">
                      请在代发设备上配置这台电脑的唤醒权限
                    </p>
                  )}

                  {error !== null && (
                    <div
                      className="iris-wake-feedback iris-wake-feedback--error"
                      role="alert"
                    >
                      {error}
                    </div>
                  )}

                  {notice !== null && (
                    <div
                      className="iris-wake-feedback iris-wake-feedback--ok"
                      role="status"
                      aria-live="polite"
                    >
                      {notice}
                    </div>
                  )}
                </div>
              )}

              <footer className="iris-wake-actions">
                <button
                  type="button"
                  className="iris-wake-btn iris-wake-btn--text"
                  onClick={closeDialog}
                >
                  取消
                </button>

                <button
                  type="button"
                  className={`iris-wake-btn ${
                    online ? 'iris-wake-btn--primary' : 'iris-wake-btn--tonal'
                  }`}
                  disabled={isFormDisabled}
                  onClick={() => void handleSave()}
                >
                  {busy === 'save' && (
                    <span
                      className="iris-wake-spinner iris-wake-spinner--sm"
                      aria-hidden="true"
                    />
                  )}
                  <span>{busy === 'save' ? '保存中…' : '保存'}</span>
                </button>

                {!online && (
                  <button
                    type="button"
                    className="iris-wake-btn iris-wake-btn--primary"
                    disabled={isFormDisabled || !isConfigured}
                    onClick={() => void handleWake()}
                  >
                    {busy === 'wake' ? (
                      <span
                        className="iris-wake-spinner iris-wake-spinner--sm"
                        aria-hidden="true"
                      />
                    ) : (
                      <Power size={15} strokeWidth={2} aria-hidden="true" />
                    )}
                    <span>{busy === 'wake' ? '唤醒中…' : '唤醒'}</span>
                  </button>
                )}
              </footer>
            </form>
          </div>
        )}
      </dialog>
    </>
  );
}
