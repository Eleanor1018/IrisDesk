/**
 * Exact Tauri v2 IPC contract for IrisDesk desktop console.
 * Reference: @tauri-apps/api/core (v2) — invoke() & isTauri().
 */
import { invoke, isTauri } from '@tauri-apps/api/core';

import type { DeskMode } from '../lib/desk';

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

export type PresenceState = 'off' | 'connecting' | 'online' | 'offline';

export type PeerAccess = 'ask' | 'view' | 'control';

export interface SavedPeer {
  id: string;
  name: string;
  endpoint: string;
  online: boolean;
  access: PeerAccess;
}

export interface LinkStats {
  samples: number;
  medianMs: number;
  p95Ms: number;
  pathChanges: number;
}

export interface TimingStat {
  samples: number;
  totalUs: number;
  maxUs: number;
}

export interface VideoTiming {
  capture: TimingStat;
  prepare: TimingStat;
  encode: TimingStat;
  decode: TimingStat;
  present: TimingStat;
  pixelBufferFrames: number;
  scaledPixelBufferFrames: number;
  materializedFrames: number;
}

export interface Status {
  phase: Phase;
  approvalId: string;
  approvalRemainingSecs: number;
  clipboardRequested: boolean;
  role: Role;
  server: string;
  defaultServer: string;
  serviceError: string;
  directory: string;
  presence: PresenceState;
  checkCode: string;
  controlGranted: boolean;
  clipboardGranted: boolean;
  reconnecting: boolean;
  viewOnly: boolean;
  toolsFocus: number;
  toolsAvailable: boolean;
  invite: string;
  inviteRemainingSecs: number;
  clipboardWarning: string;
  peer: string;
  peerId: string;
  message: string;
  route: string;
  pathDetail?: string;
  linkStats?: LinkStats;
  videoTiming?: VideoTiming;
  fps: number;
  rtt: number;
  width: number;
  height: number;
  connectMs: number;
  recoveryMs: number;
  hardware: string;
  deskAvailable: boolean;
  deskConnected: boolean;
  deskNumber: string;
  deskPin: string;
  deskRemainingSecs: number;
  deskError: string;
  devices: SavedDevice[];
  peers: SavedPeer[];
}

export interface DialPeerOptions {
  clipboard: boolean;
  peerId: string;
  quality: QualityMode;
  hardware: boolean;
  relay: boolean;
  pixelPerfect: boolean;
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
  identity: boolean;
  expectedPeer: string;
}

export const INITIAL_IDLE_STATUS: Status = {
  phase: 'idle',
  approvalId: '',
  approvalRemainingSecs: 0,
  clipboardRequested: false,
  role: null,
  server: '',
  defaultServer: '',
  serviceError: '',
  directory: '',
  presence: 'off',
  checkCode: '',
  controlGranted: false,
  clipboardGranted: false,
  reconnecting: false,
  viewOnly: false,
  toolsFocus: 0,
  toolsAvailable: false,
  invite: '',
  inviteRemainingSecs: 0,
  clipboardWarning: '',
  peer: '',
  peerId: '',
  message: '',
  route: '',
  pathDetail: '',
  linkStats: {
    samples: 0,
    medianMs: 0,
    p95Ms: 0,
    pathChanges: 0,
  },
  fps: 0,
  rtt: -1,
  width: 0,
  height: 0,
  connectMs: 0,
  recoveryMs: 0,
  hardware: '',
  deskAvailable: false,
  deskConnected: false,
  deskNumber: '',
  deskPin: '',
  deskRemainingSecs: 0,
  deskError: '',
  devices: [],
  peers: [],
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

const VALID_PRESENCES: ReadonlySet<string> = new Set<PresenceState>([
  'off',
  'connecting',
  'online',
  'offline',
]);

const VALID_PEER_ACCESS: ReadonlySet<string> = new Set<PeerAccess>([
  'ask',
  'view',
  'control',
]);

const PEER_ID_PATTERN = /^[0-9a-f]{64}$/;

export function isValidPeerId(value: string): boolean {
  return PEER_ID_PATTERN.test(value);
}

export function validateDirectoryUrl(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return '请输入目录地址。';
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return '请输入有效的 wss:// 目录地址。';
  }
  if (parsed.protocol !== 'wss:' || parsed.host.length === 0) {
    return '请输入有效的 wss:// 目录地址。';
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    return '请输入有效的 wss:// 目录地址。';
  }
  const normalizedPath = parsed.pathname.replace(/\/+$/, '').toLowerCase();
  if (
    normalizedPath === '/iris/presence' ||
    normalizedPath.endsWith('/iris/presence') ||
    normalizedPath.includes('/iris/presence/')
  ) {
    return '请输入基础 wss:// 地址，勿包含 /iris/presence。';
  }
  return null;
}

export function isValidDirectoryUrl(value: string): boolean {
  return validateDirectoryUrl(value) === null;
}

export function isValidServiceUrl(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === 'wss:' && parsed.host.length > 0;
  } catch {
    return false;
  }
}

const PRIVATE_ALIAS_PATTERN =
  /(?:wss:\/\/)?[^\s/:]*\.irisdesk\.invalid(?::\d+)?(?:\/[^\s]*)?/gi;
const DESK_NUMBER_PATTERN = /^\d{9}$/;
const DESK_PIN_PATTERN = /^[2-9A-HJ-NP-Z]{10}$/;
const IRIS_TOKEN_PATTERN = /\bIRIS1[-－—]\d{9}[-－—][0-9A-Za-z]{4,}\b/gi;
const WAN_TOKEN_PATTERN = /\bWAN1-[A-Za-z0-9+/=._-]{8,}/g;
const LAN_TOKEN_PATTERN = /\biris-lan-v1\.[A-Za-z0-9+/=._-]{8,}/g;

export function sanitizePrivateAlias(text: string): string {
  return text.replace(PRIVATE_ALIAS_PATTERN, '公网服务');
}

export function sanitizeSensitiveText(
  text: string,
  sensitiveSecret?: string | readonly string[],
): string {
  let out = text
    .replace(IRIS_TOKEN_PATTERN, '***')
    .replace(WAN_TOKEN_PATTERN, '***')
    .replace(LAN_TOKEN_PATTERN, '***');
  const secrets = (
    typeof sensitiveSecret === 'string'
      ? [sensitiveSecret]
      : Array.isArray(sensitiveSecret)
        ? [...sensitiveSecret]
        : []
  )
    .map((item) => item.trim())
    .filter((item) => item.length >= 4)
    .sort((a, b) => b.length - a.length);
  for (const secret of secrets) {
    if (out.includes(secret)) {
      out = out.split(secret).join('***');
    }
  }
  return sanitizePrivateAlias(out);
}

export function formatShortPeerId(peerId: string): string {
  const trimmed = peerId.trim();
  if (trimmed.length <= 14) return trimmed;
  return `${trimmed.slice(0, 8)}…${trimmed.slice(-6)}`;
}

export function findSavedPeerById(peers: readonly SavedPeer[], peerId: string): SavedPeer | null {
  if (!isValidPeerId(peerId)) return null;
  return peers.find((peer) => peer.id === peerId) ?? null;
}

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

  const peerId = typeof raw.peerId === 'string' && isValidPeerId(raw.peerId) ? raw.peerId : '';
  const rawDefaultServer = typeof raw.defaultServer === 'string' ? raw.defaultServer.trim() : '';
  const defaultServer =
    rawDefaultServer && isValidServiceUrl(rawDefaultServer) ? rawDefaultServer : '';
  const serviceError = typeof raw.serviceError === 'string' ? raw.serviceError.trim() : '';
  const rawDirectory = typeof raw.directory === 'string' ? raw.directory.trim() : '';
  const directory = rawDirectory && isValidDirectoryUrl(rawDirectory) ? rawDirectory : '';
  const presence: PresenceState =
    directory && typeof raw.presence === 'string' && VALID_PRESENCES.has(raw.presence)
      ? (raw.presence as PresenceState)
      : 'off';

  const peers: SavedPeer[] = Array.isArray(raw.peers)
    ? raw.peers
        .filter(
          (item): item is SavedPeer =>
            Boolean(item) &&
            typeof item === 'object' &&
            typeof item.id === 'string' &&
            isValidPeerId(item.id) &&
            typeof item.name === 'string' &&
            typeof item.endpoint === 'string',
        )
        .map((item) => ({
          id: item.id,
          name: item.name,
          endpoint: item.endpoint,
          online: item.online === true,
          access:
            typeof item.access === 'string' && VALID_PEER_ACCESS.has(item.access)
              ? (item.access as PeerAccess)
              : 'ask',
        }))
    : [];

  const route = typeof raw.route === 'string' ? raw.route : '';
  const deskAvailable = raw.deskAvailable === true;
  const deskConnected = deskAvailable && raw.deskConnected === true;
  const rawDeskNumber =
    deskConnected && typeof raw.deskNumber === 'string'
      ? raw.deskNumber.replace(/[\s\-－—]/g, '')
      : '';
  const deskNumber = DESK_NUMBER_PATTERN.test(rawDeskNumber) ? rawDeskNumber : '';
  const rawDeskPinSource = typeof raw.deskPin === 'string' ? raw.deskPin.trim() : '';
  const rawDeskPin = rawDeskPinSource.replace(/[\s\-－—]/g, '').toUpperCase();
  const rawDeskRemainingSecs =
    deskConnected &&
    typeof raw.deskRemainingSecs === 'number' &&
    Number.isFinite(raw.deskRemainingSecs) &&
    raw.deskRemainingSecs > 0
      ? Math.floor(raw.deskRemainingSecs)
      : 0;
  const deskPin =
    deskConnected && rawDeskRemainingSecs > 0 && DESK_PIN_PATTERN.test(rawDeskPin)
      ? rawDeskPin
      : '';
  const deskRemainingSecs = deskPin ? rawDeskRemainingSecs : 0;
  const deskErrorSecrets: string[] = [];
  if (rawDeskPinSource.length >= 4) deskErrorSecrets.push(rawDeskPinSource);
  if (rawDeskPin.length >= 4 && rawDeskPin !== rawDeskPinSource) deskErrorSecrets.push(rawDeskPin);
  const deskError =
    deskAvailable && typeof raw.deskError === 'string'
      ? sanitizeSensitiveText(
          raw.deskError.trim(),
          deskErrorSecrets.length > 0 ? deskErrorSecrets : undefined,
        )
      : '';

  const videoTiming = normalizeVideoTiming(raw.videoTiming);

  return {
    phase,
    role,
    approvalId: typeof raw.approvalId === 'string' ? raw.approvalId : '',
    approvalRemainingSecs:
      typeof raw.approvalRemainingSecs === 'number' && Number.isFinite(raw.approvalRemainingSecs)
        ? Math.max(0, Math.ceil(raw.approvalRemainingSecs))
        : 0,
    clipboardRequested: raw.clipboardRequested === true,
    server: typeof raw.server === 'string' ? raw.server : '',
    defaultServer,
    serviceError,
    directory,
    presence,
    checkCode: typeof raw.checkCode === 'string' ? raw.checkCode : '',
    controlGranted: raw.controlGranted === true,
    clipboardGranted: raw.clipboardGranted === true,
    reconnecting: raw.reconnecting === true,
    viewOnly: raw.viewOnly === true,
    toolsAvailable: raw.toolsAvailable === true,
    toolsFocus: typeof raw.toolsFocus === 'number' ? raw.toolsFocus : 0,
    invite: typeof raw.invite === 'string' ? raw.invite : '',
    inviteRemainingSecs:
      typeof raw.inviteRemainingSecs === 'number' &&
      Number.isFinite(raw.inviteRemainingSecs) &&
      raw.inviteRemainingSecs > 0
        ? Math.floor(raw.inviteRemainingSecs)
        : 0,
    clipboardWarning: typeof raw.clipboardWarning === 'string' ? raw.clipboardWarning.trim() : '',
    peer: typeof raw.peer === 'string' ? raw.peer : '',
    peerId,
    message: typeof raw.message === 'string' ? raw.message : '',
    route,
    pathDetail: normalizePathDetail(route, raw.pathDetail),
    linkStats: normalizeLinkStats(raw.linkStats),
    ...(videoTiming ? { videoTiming } : {}),
    fps: typeof raw.fps === 'number' && Number.isFinite(raw.fps) ? raw.fps : 0,
    rtt: normalizeRttMs(raw.rtt, route),
    width: typeof raw.width === 'number' && Number.isFinite(raw.width) ? raw.width : 0,
    height: typeof raw.height === 'number' && Number.isFinite(raw.height) ? raw.height : 0,
    connectMs: normalizeDurationMs(raw.connectMs),
    recoveryMs: normalizeDurationMs(raw.recoveryMs),
    hardware: typeof raw.hardware === 'string' ? raw.hardware : '',
    deskAvailable,
    deskConnected,
    deskNumber,
    deskPin,
    deskRemainingSecs,
    deskError,
    devices,
    peers,
  };
}

export type RouteKind = 'p2p' | 'turn' | 'other' | 'none';

export function classifyRoute(route: string): RouteKind {
  const trimmed = route.trim();
  if (!trimmed) return 'none';
  const lower = trimmed.toLowerCase();
  if (
    lower === 'p2p' ||
    lower === 'direct' ||
    lower === 'p2p direct' ||
    lower === 'direct (p2p)' ||
    lower === 'p2p 直连'
  ) {
    return 'p2p';
  }
  if (
    lower === 'turn' ||
    lower === 'relay' ||
    lower === 'turn relay' ||
    lower === 'relay (turn)' ||
    lower === 'turn 中继'
  ) {
    return 'turn';
  }
  if (/\bp2p\b/i.test(trimmed)) return 'p2p';
  if (/\bturn\b/i.test(trimmed)) return 'turn';
  return 'other';
}

export function normalizePathDetail(route: string, pathDetail: unknown): string {
  if (typeof pathDetail !== 'string') return '';
  const detail = pathDetail.trim().toLowerCase();
  if (!detail) return '';
  const kind = classifyRoute(route);
  if (kind === 'p2p') {
    if (detail === 'ipv4') return 'IPv4';
    if (detail === 'ipv6') return 'IPv6';
    return '';
  }
  if (kind === 'turn') {
    if (detail === 'udp') return 'UDP';
    if (detail === 'tcp') return 'TCP';
    if (detail === 'tls') return 'TLS';
    return '';
  }
  return '';
}

export function normalizeLinkStats(value: unknown): LinkStats {
  const raw = value as Partial<LinkStats> | null;
  const valid = (v: unknown, max: number): v is number =>
    typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 && v <= max;
  const pathChanges = valid(raw?.pathChanges, 0xffffffff) ? raw.pathChanges : 0;
  if (
    !valid(raw?.samples, 60) || raw.samples === 0 ||
    !valid(raw.medianMs, 60_000) || !valid(raw.p95Ms, 60_000) ||
    raw.p95Ms < raw.medianMs
  ) {
    return { samples: 0, medianMs: 0, p95Ms: 0, pathChanges };
  }
  return { samples: raw.samples, medianMs: raw.medianMs, p95Ms: raw.p95Ms, pathChanges };
}

function isNonNegSafeInt(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

function normalizeTimingStat(value: unknown): TimingStat {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    return { samples: 0, totalUs: 0, maxUs: 0 };
  }
  const raw = value as Partial<TimingStat>;
  if (
    !isNonNegSafeInt(raw.samples) ||
    raw.samples === 0 ||
    !isNonNegSafeInt(raw.totalUs) ||
    (raw.maxUs !== undefined && !isNonNegSafeInt(raw.maxUs))
  ) {
    return { samples: 0, totalUs: 0, maxUs: 0 };
  }
  return {
    samples: raw.samples,
    totalUs: raw.totalUs,
    maxUs: raw.maxUs ?? 0,
  };
}

export function normalizeVideoTiming(value: unknown): VideoTiming | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    return undefined;
  }
  const raw = value as Partial<VideoTiming>;
  return {
    capture: normalizeTimingStat(raw.capture),
    prepare: normalizeTimingStat(raw.prepare),
    encode: normalizeTimingStat(raw.encode),
    decode: normalizeTimingStat(raw.decode),
    present: normalizeTimingStat(raw.present),
    pixelBufferFrames: isNonNegSafeInt(raw.pixelBufferFrames) ? raw.pixelBufferFrames : 0,
    scaledPixelBufferFrames: isNonNegSafeInt(raw.scaledPixelBufferFrames)
      ? raw.scaledPixelBufferFrames
      : 0,
    materializedFrames: isNonNegSafeInt(raw.materializedFrames) ? raw.materializedFrames : 0,
  };
}

function normalizeRttMs(value: unknown, route: string): number {
  if (classifyRoute(route) === 'none') return -1;
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0) return -1;
  return value === 0 ? 0 : value;
}

function normalizeDurationMs(value: unknown): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return 0;
  if (value <= 0 || value > 86_400_000) return 0;
  return Math.round(value);
}

/**
 * Formats an error for UI display while stripping any sensitive single-use invite token.
 */
export function formatBackendError(
  error: unknown,
  sensitiveSecret?: string | readonly string[],
): string {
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

  return sanitizeSensitiveText(raw, sensitiveSecret);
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

export async function pinPeer(name: string, peerId: string): Promise<void> {
  assertDesktop();
  const trimmedName = name.trim();
  if (!trimmedName) throw new Error('请输入设备名称。');
  if (!isValidPeerId(peerId)) throw new Error('当前设备身份无效。');
  await invoke<void>('pin_peer', { name: trimmedName, peerId });
}

export async function renamePeer(peerId: string, name: string): Promise<void> {
  assertDesktop();
  const trimmedName = name.trim();
  if (!trimmedName) throw new Error('请输入设备名称。');
  if (!isValidPeerId(peerId)) throw new Error('设备 ID 无效。');
  await invoke<void>('rename_peer', { peerId, name: trimmedName });
}

export async function forgetPeer(peerId: string): Promise<void> {
  assertDesktop();
  if (!isValidPeerId(peerId)) throw new Error('设备 ID 无效。');
  await invoke<void>('forget_peer', { peerId });
}

export async function setService(server: string): Promise<void> {
  assertDesktop();
  const trimmed = server.trim();
  if (trimmed && !isValidServiceUrl(trimmed)) {
    throw new Error('请输入有效的 wss:// 服务器地址。');
  }
  await invoke<void>('set_service', { server: trimmed });
}

export async function setDirectory(server: string): Promise<void> {
  assertDesktop();
  const trimmed = server.trim();
  if (trimmed) {
    const err = validateDirectoryUrl(trimmed);
    if (err) throw new Error(err);
  }
  await invoke<void>('set_directory', { server: trimmed });
}

export async function dialPeer(options: DialPeerOptions): Promise<void> {
  assertDesktop();
  if (!isValidPeerId(options.peerId)) throw new Error('设备 ID 无效。');
  const quality: QualityMode = options.quality === 'smooth' ? 'smooth' : 'text';
  await invoke<void>('dial_peer', {
    peerId: options.peerId,
    quality,
    hardware: options.hardware === true,
    relay: options.relay === true,
    pixelPerfect: options.pixelPerfect === true,
    clipboard: options.clipboard === true,
  });
}

export async function setPeerAccess(peerId: string, access: PeerAccess): Promise<void> {
  assertDesktop();
  if (!isValidPeerId(peerId)) throw new Error('设备 ID 无效。');
  if (!VALID_PEER_ACCESS.has(access)) throw new Error('访问权限无效。');
  await invoke<void>('set_access', { peerId, access });
}

export async function dismissResult(message: string): Promise<void> {
  assertDesktop();
  await invoke<void>('dismiss_result', { message });
}

export async function setHostMedia(quality: QualityMode, hardware: boolean): Promise<void> {
  assertDesktop();
  const mode: QualityMode = quality === 'smooth' ? 'smooth' : 'text';
  await invoke<void>('set_host_media', {
    quality: mode,
    hardware: hardware === true,
  });
}

export async function configureDesk(mode: DeskMode): Promise<void> {
  assertDesktop();
  await invoke<void>('configure_desk', { mode });
}

export async function rotateDesk(): Promise<void> {
  assertDesktop();
  await invoke<void>('rotate_desk');
}

export type DesktopSetting = 'background' | 'autostart' | 'notifications' | 'keepAwake';

export type DesktopSettings = Record<Exclude<DesktopSetting, 'autostart'>, boolean> & {
  autostart: boolean | null;
  trayAvailable: boolean;
  awakeFailed: boolean;
};

export function getDesktopSettings(): Promise<DesktopSettings> {
  assertDesktop();
  return invoke<DesktopSettings>('desktop_settings');
}

export function setDesktopSetting(key: DesktopSetting, enabled: boolean): Promise<DesktopSettings> {
  assertDesktop();
  return invoke<DesktopSettings>('set_desktop_setting', { key, enabled });
}
