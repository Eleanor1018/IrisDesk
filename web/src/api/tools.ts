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

export type ShortcutId =
  | 'switchApp'
  | 'showDesktop'
  | 'taskView'
  | 'taskManager'
  | 'search'
  | 'missionControl'
  | 'appWindows';

export interface ShortcutItem {
  id: ShortcutId;
  keys: string;
}

export type SessionAction =
  | { kind: 'audio' | 'muted' | 'allowSwitch'; enabled: boolean }
  | { kind: 'display'; index: number }
  | { kind: 'sendFile' }
  | { kind: 'acceptFile' | 'cancelFile'; id: number }
  | { kind: 'revokeControl' }
  | { kind: 'revokeClipboard' }
  | { kind: 'shortcut'; id: ShortcutId };

export interface SessionToolsState {
  token: string;
  host: boolean;
  permissionsOnly: boolean;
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
  canRevokeControl: boolean;
  canRevokeClipboard: boolean;
  shortcuts: ShortcutItem[];
}

type RawTools = Omit<
  SessionToolsState,
  'permissionsOnly' | 'canRevokeControl' | 'canRevokeClipboard' | 'shortcuts'
> & {
  permissionsOnly?: unknown;
  canRevokeControl?: unknown;
  canRevokeClipboard?: unknown;
  shortcuts?: unknown;
};

const SHORTCUT_IDS: ReadonlySet<string> = new Set<ShortcutId>([
  'switchApp',
  'showDesktop',
  'taskView',
  'taskManager',
  'search',
  'missionControl',
  'appWindows',
]);

function isShortcutId(value: unknown): value is ShortcutId {
  return typeof value === 'string' && SHORTCUT_IDS.has(value);
}

function normalizeShortcuts(raw: unknown): ShortcutItem[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<ShortcutId>();
  const items: ShortcutItem[] = [];
  for (const entry of raw) {
    if (!entry || typeof entry !== 'object') continue;
    const { id, keys } = entry as { id?: unknown; keys?: unknown };
    if (!isShortcutId(id) || seen.has(id) || typeof keys !== 'string') continue;
    const trimmedKeys = keys.trim();
    if (!trimmedKeys) continue;
    seen.add(id);
    items.push({ id, keys: trimmedKeys });
  }
  return items;
}

export function normalizeSessionTools(
  raw: RawTools | null | undefined,
): SessionToolsState | null {
  if (!raw || typeof raw !== 'object' || typeof raw.token !== 'string') {
    return null;
  }
  const host = Boolean(raw.host);
  const permissionsOnly = host && raw.permissionsOnly === true;
  return {
    ...raw,
    host,
    permissionsOnly,
    audio: permissionsOnly ? false : Boolean(raw.audio),
    muted: permissionsOnly ? false : Boolean(raw.muted),
    allowSwitch: permissionsOnly ? false : Boolean(raw.allowSwitch),
    displays: permissionsOnly ? [] : Array.isArray(raw.displays) ? raw.displays : [],
    selected:
      !permissionsOnly && typeof raw.selected === 'number' && Number.isFinite(raw.selected)
        ? raw.selected
        : 0,
    warning: typeof raw.warning === 'string' ? raw.warning : '',
    file: permissionsOnly ? null : (raw.file ?? null),
    canRevokeControl: host && raw.canRevokeControl === true,
    canRevokeClipboard: host && raw.canRevokeClipboard === true,
    shortcuts: host ? [] : normalizeShortcuts(raw.shortcuts),
  };
}

export function useSessionTools() {
  const [state, setState] = useState<SessionToolsState | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const session = useRef<string | undefined>(undefined);
  const generation = useRef(0);
  const busyRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    let timer: number;
    async function poll() {
      try {
        const raw = await invoke<RawTools | null>('session_tools');
        if (cancelled) return;
        const next = normalizeSessionTools(raw);
        const nextToken = next?.token;
        if (session.current !== nextToken) {
          session.current = nextToken;
          generation.current += 1;
          busyRef.current = false;
          setError('');
          setBusy(false);
        }
        setState(next);
      } catch {
        if (!cancelled) {
          if (session.current !== undefined) {
            session.current = undefined;
            generation.current += 1;
            busyRef.current = false;
            setError('');
            setBusy(false);
          }
          setState(null);
        }
      } finally {
        if (!cancelled) timer = window.setTimeout(poll, 240);
      }
    }
    void poll();
    return () => {
      cancelled = true;
      session.current = undefined;
      generation.current += 1;
      busyRef.current = false;
      window.clearTimeout(timer);
    };
  }, []);

  function act(action: SessionAction) {
    if (busyRef.current || !state || state.token !== session.current) return;
    if (
      state.permissionsOnly &&
      ((action.kind !== 'revokeControl' && action.kind !== 'revokeClipboard') ||
        (action.kind === 'revokeControl' && !state.canRevokeControl) ||
        (action.kind === 'revokeClipboard' && !state.canRevokeClipboard))
    ) {
      return;
    }
    const { token } = state;
    const gen = generation.current;
    busyRef.current = true;
    setBusy(true);
    setError('');
    void invoke<void>('session_action', { token, action })
      .catch((err) => {
        if (generation.current === gen && session.current === token) {
          setError(formatBackendError(err));
        }
      })
      .finally(() => {
        if (generation.current === gen && session.current === token) {
          busyRef.current = false;
          setBusy(false);
        }
      });
  }
  return { state, error, busy, act };
}
