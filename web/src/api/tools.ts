import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { formatBackendError } from './backend';

export interface WakeConfig {
  mac: string;
  helper: string;
  allowFrom: string;
}

export const loadWake = (peerId: string) => invoke<WakeConfig>('load_wake', { peerId });
export const saveWake = (peerId: string, config: WakeConfig) =>
  invoke<void>('save_wake', { peerId, config });
export const wakePeer = (peerId: string) => invoke<string>('wake_peer', { peerId });

type Action =
  | { kind: 'audio' | 'muted' | 'allowSwitch'; enabled: boolean }
  | { kind: 'display'; index: number }
  | { kind: 'sendFile' }
  | { kind: 'acceptFile' | 'cancelFile'; id: number };

interface Tools {
  token: string;
  host: boolean;
  audio: boolean;
  muted: boolean;
  allowSwitch: boolean;
  displays: Array<{ width: number; height: number; primary: boolean }>;
  selected: number;
  warning: string;
  file: null | {
    id: number;
    name: string;
    size: number;
    progress: number;
    incoming: boolean;
    phase: 'offered' | 'transferring' | 'complete' | 'cancelled' | 'failed';
    error: string;
  };
}

export function useSessionTools() {
  const [state, setState] = useState<Tools | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const session = useRef<string | undefined>(undefined);

  useEffect(() => {
    let cancelled = false;
    let timer: number;
    async function poll() {
      try {
        const next = await invoke<Tools | null>('session_tools');
        if (cancelled) return;
        if (session.current !== next?.token) {
          setError('');
          setBusy(false);
          session.current = next?.token;
        }
        setState(next);
      } catch {
        if (!cancelled) setState(null);
      } finally {
        if (!cancelled) timer = window.setTimeout(poll, 240);
      }
    }
    void poll();
    return () => {
      cancelled = true;
      session.current = undefined;
      window.clearTimeout(timer);
    };
  }, []);

  function act(action: Action) {
    if (busy || !state || state.token !== session.current) return;
    const { token } = state;
    setBusy(true);
    setError('');
    void invoke<void>('session_action', { token, action })
      .catch((err) => {
        if (session.current === token) setError(formatBackendError(err));
      })
      .finally(() => {
        if (session.current === token) setBusy(false);
      });
  }
  return { state, error, busy, act };
}
