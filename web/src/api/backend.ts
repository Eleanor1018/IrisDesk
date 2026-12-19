/**
 * Exact Tauri v2 IPC contract for IrisDesk desktop console.
 * Reference: @tauri-apps/api/core (v2) — invoke() & isTauri().
 */
import { invoke, isTauri } from '@tauri-apps/api/core';

export type Phase =
  | 'idle'
  | 'starting'
  | 'waiting'
  | 'connecting'
  | 'approval'
  | 'streaming'
  | 'error';

export type Role = 'host' | 'viewer' | null;

export interface SavedDevice {
  name: string;
  endpoint: string;
}

export interface Status {
  phase: Phase;
  approvalId: string;
  clipboardRequested: boolean;
  role: Role;
  server: string;
  checkCode: string;
  controlGranted: boolean;
  clipboardGranted: boolean;
  reconnecting: boolean;
  invite: string;
  peer: string;
  message: string;
  route: string;
  fps: number;
  rtt: number;
  width: number;
  height: number;
  hardware: string;
  devices: SavedDevice[];
}

export type QualityMode = 'text' | 'smooth';

export interface StartOptions {
  role: 'host' | 'viewer';
  invite: string;
  server: string;
  quality: QualityMode;
  hardware: boolean;
  relay: boolean;
  pixelPerfect: boolean;
  clipboard: boolean;
}

export const INITIAL_IDLE_STATUS: Status = {
  phase: 'idle',
  approvalId: '',
  clipboardRequested: false,
  role: null,
  server: '',
  checkCode: '',
  controlGranted: false,
  clipboardGranted: false,
  reconnecting: false,
  invite: '',
  peer: '',
  message: '',
  route: '',
  fps: 0,
  rtt: 0,
  width: 0,
  height: 0,
  hardware: '',
  devices: [],
};

export const PREVIEW_ACTION_MESSAGE =
  '请在 IrisDesk 桌面应用中执行此操作。';

export class PreviewModeError extends Error {
  constructor(message = PREVIEW_ACTION_MESSAGE) {
    super(message);
    this.name = 'PreviewModeError';
  }
}

export function isDesktopRuntime(): boolean {
  try {
    return isTauri();
  } catch {
    return false;
  }
}

const VALID_PHASES: ReadonlySet<string> = new Set<Phase>([
  'idle',
  'starting',
  'waiting',
  'connecting',
  'approval',
  'streaming',
  'error',
]);

export function normalizeStatus(raw: Partial<Status> | null | undefined): Status {
  if (!raw || typeof raw !== 'object') {
    return INITIAL_IDLE_STATUS;
  }

  const phase: Phase =
    typeof raw.phase === 'string' && VALID_PHASES.has(raw.phase) ? (raw.phase as Phase) : 'idle';
  const role: Role = raw.role === 'host' || raw.role === 'viewer' ? raw.role : null;

  const devices: SavedDevice[] = Array.isArray(raw.devices)
    ? raw.devices
        .filter(
          (item): item is SavedDevice =>
            Boolean(item) && typeof item.name === 'string' && typeof item.endpoint === 'string',
        )
        .map((item) => ({
          name: item.name,
          endpoint: item.endpoint,
        }))
    : [];

  return {
    phase,
    role,
    approvalId: typeof raw.approvalId === 'string' ? raw.approvalId : '',
    clipboardRequested: raw.clipboardRequested === true,
    server: typeof raw.server === 'string' ? raw.server : '',
    checkCode: typeof raw.checkCode === 'string' ? raw.checkCode : '',
    controlGranted: raw.controlGranted === true,
    clipboardGranted: raw.clipboardGranted === true,
    reconnecting: raw.reconnecting === true,
    invite: typeof raw.invite === 'string' ? raw.invite : '',
    peer: typeof raw.peer === 'string' ? raw.peer : '',
    message: typeof raw.message === 'string' ? raw.message : '',
    route: typeof raw.route === 'string' ? raw.route : '',
    fps: typeof raw.fps === 'number' && Number.isFinite(raw.fps) ? raw.fps : 0,
    rtt: typeof raw.rtt === 'number' && Number.isFinite(raw.rtt) ? raw.rtt : 0,
    width: typeof raw.width === 'number' && Number.isFinite(raw.width) ? raw.width : 0,
    height: typeof raw.height === 'number' && Number.isFinite(raw.height) ? raw.height : 0,
    hardware: typeof raw.hardware === 'string' ? raw.hardware : '',
    devices,
  };
}

/**
 * Formats an error for UI display while stripping any sensitive single-use invite token.
 */
export function formatBackendError(error: unknown, sensitiveSecret?: string): string {
  let raw = '操作失败，请稍后重试。';
  if (error instanceof Error && error.message.trim()) {
    raw = error.message.trim();
  } else if (typeof error === 'string' && error.trim()) {
    raw = error.trim();
  } else if (
    error &&
    typeof error === 'object' &&
    'message' in error &&
    typeof (error as { message: unknown }).message === 'string'
  ) {
    const msg = (error as { message: string }).message.trim();
    if (msg) {
      raw = msg;
    }
  }

  const secret = sensitiveSecret?.trim();
  if (secret && secret.length >= 4 && raw.includes(secret)) {
    return raw.split(secret).join('***');
  }
  return raw;
}

function assertDesktop(): void {
  if (!isDesktopRuntime()) {
    throw new PreviewModeError();
  }
}

export async function fetchStatus(): Promise<Status> {
  assertDesktop();
  const res = await invoke<Status>('status');
  return normalizeStatus(res);
}

export async function startSession(options: StartOptions): Promise<void> {
  assertDesktop();
  await invoke<void>('start', { options });
}

export async function approveConnection(approvalId: string, control: boolean, clipboard: boolean): Promise<void> {
  assertDesktop();
  if (!approvalId.trim()) throw new Error('请求已失效，请让对方重新连接。');
  await invoke<void>('approve', { approvalId, control, clipboard });
}

export async function stopSession(): Promise<void> {
  assertDesktop();
  await invoke<void>('stop');
}

export async function rememberDevice(name: string, endpoint: string): Promise<void> {
  assertDesktop();
  await invoke<void>('remember', { name, endpoint });
}

export async function forgetDevice(name: string): Promise<void> {
  assertDesktop();
  await invoke<void>('forget', { name });
}
