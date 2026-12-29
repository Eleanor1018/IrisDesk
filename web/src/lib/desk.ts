export type NetworkMode = 'public' | 'lan';

export const DESK_NUMBER_LENGTH = 9;
export const DESK_PIN_LENGTH = 10;

const DESK_NUMBER_PATTERN = /^\d{9}$/;
const DESK_PIN_PATTERN = /^[2-9A-HJ-NP-Z]{10}$/;
const DIGITS_ONLY_DRAFT_PATTERN = /^[\d\s\-－—]+$/;
const DESK_INVITE_PREFIX_PATTERN = /^iris1(?:[\s\-－—]|$)/i;
// Chat apps often add a caption around the copied code, so it may sit anywhere
// in the text. A longer alphanumeric run on either side is a different token.
const DESK_INVITE_PATTERN =
  /(?<![0-9a-z])iris1[\s\-－—]+(\d{3}[\s\-－—]?\d{3}[\s\-－—]?\d{3})[\s\-－—]+([2-9a-hj-np-z]{5}[\s\-－—]?[2-9a-hj-np-z]{5})(?![0-9a-z])/gi;
// Capture the entire token before validating it. A malformed Wire key must
// never turn into a shorter, apparently valid keyless invite.
const EMBEDDED_LEGACY_PATTERN =
  /(?<![0-9A-Za-z_])(?:WAN1-|iris-lan-v1\.)[A-Za-z0-9+/=._-]{8,}/g;
const WAN_INVITE_PATTERN =
  /^WAN1-\d{9}-[2-9A-HJ-NP-Z]{8}\.[A-Za-z0-9_-]{43}$/;

const IRIS_TOKEN_PATTERN = /\bIRIS1[-－—]\d{9}[-－—][0-9A-Za-z]{4,}\b/gi;
const WAN_TOKEN_PATTERN = /\bWAN1-[A-Za-z0-9+/=._-]{8,}/g;
const LAN_TOKEN_PATTERN = /\biris-lan-v1\.[A-Za-z0-9+/=._-]{8,}/g;

export interface ParsedDeskInvite {
  deskNumber: string;
  deskPin: string;
  invite: string;
}

export function normalizeDeskNumber(raw: string): string {
  const digits = raw.replace(/[\s\-－—]/g, '');
  return DESK_NUMBER_PATTERN.test(digits) ? digits : '';
}

export function isValidDeskNumber(value: string): boolean {
  return DESK_NUMBER_PATTERN.test(value);
}

export function normalizeDeskPin(raw: string): string {
  const cleaned = raw.replace(/[\s\-－—]/g, '').toUpperCase();
  return DESK_PIN_PATTERN.test(cleaned) ? cleaned : '';
}

export function isValidDeskPin(value: string): boolean {
  return DESK_PIN_PATTERN.test(value);
}

export function sanitizeDeskPinDraft(raw: string): string {
  return raw.replace(/[\s\-－—]+/g, '').toUpperCase();
}

// Only suppress a single extra keystroke. A paste, replacement or unknown
// edit must reach validation instead of leaving the old target ready to dial.
export function shouldIgnoreTypedOverflow(
  previousLength: number,
  nextLength: number,
  limit: number,
  event?: Event,
): boolean {
  if (!event || !('inputType' in event) || !('data' in event)) return false;
  return (
    previousLength === limit &&
    nextLength === limit + 1 &&
    event.inputType === 'insertText' &&
    typeof event.data === 'string' &&
    event.data.length === 1
  );
}

export function formatDeskNumber(deskNumber: string): string {
  const normalized = normalizeDeskNumber(deskNumber);
  if (!normalized) return '';
  return `${normalized.slice(0, 3)} ${normalized.slice(3, 6)} ${normalized.slice(6, 9)}`;
}

export function formatDeskNumberDraft(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || !DIGITS_ONLY_DRAFT_PATTERN.test(trimmed)) {
    return raw;
  }
  const digits = trimmed.replace(/\D/g, '');
  if (!digits) return '';
  const groups: string[] = [];
  for (let i = 0; i < digits.length; i += 3) {
    groups.push(digits.slice(i, i + 3));
  }
  return groups.join(' ');
}

export function formatDeskInvite(deskNumber: string, deskPin: string): string {
  const normalizedNumber = normalizeDeskNumber(deskNumber);
  const normalizedPin = normalizeDeskPin(deskPin);
  if (!normalizedNumber || !normalizedPin) return '';
  return `IRIS1-${normalizedNumber}-${normalizedPin}`;
}

export function parseDeskInvite(raw: string): ParsedDeskInvite | null {
  const trimmed = raw.trim();
  if (!trimmed || isLanInvite(trimmed) || isWanInvite(trimmed)) return null;
  if (trimmed.match(EMBEDDED_LEGACY_PATTERN)) return null;
  const found = new Map<string, ParsedDeskInvite>();
  for (const match of trimmed.matchAll(DESK_INVITE_PATTERN)) {
    const deskNumber = normalizeDeskNumber(match[1] ?? '');
    const deskPin = normalizeDeskPin(match[2] ?? '');
    if (!deskNumber || !deskPin) continue;
    const invite = `IRIS1-${deskNumber}-${deskPin}`;
    found.set(invite, { deskNumber, deskPin, invite });
  }
  // Two different codes in one message leave the target ambiguous.
  if (found.size !== 1) return null;
  return [...found.values()][0] ?? null;
}

/** Returns the only legacy share code in a pasted message, without its caption. */
export function extractLegacyInvite(raw: string): string {
  const found = new Set(raw.match(EMBEDDED_LEGACY_PATTERN) ?? []);
  if (found.size !== 1 || raw.match(DESK_INVITE_PATTERN)) return '';
  const [invite] = found;
  return invite && (isLanInvite(invite) || WAN_INVITE_PATTERN.test(invite)) ? invite : '';
}

/** Explains what is already wrong with a draft. Incomplete input is not an error yet. */
export function describeDeskNumberDraft(raw: string): string {
  const kind = classifyConnectInput(raw);
  if (kind === 'unknown') return '请输入 9 位数字的设备 ID，或粘贴完整的共享码。';
  if (kind !== 'desk-id') return '';
  const count = raw.replace(/\D/g, '').length;
  return count > DESK_NUMBER_LENGTH ? `设备 ID 是 9 位数字，当前有 ${count} 位。` : '';
}

export function describeDeskPinDraft(raw: string): string {
  const pin = sanitizeDeskPinDraft(raw);
  if (/[01IO]/.test(pin)) return '验证码不含 0、1、I、O，请核对相似的字符。';
  if (/[^2-9A-Z]/.test(pin)) return '验证码只包含大写字母和数字。';
  return pin.length > DESK_PIN_LENGTH ? `验证码是 10 位，当前有 ${pin.length} 位。` : '';
}

export function isDeskInvitePrefix(raw: string): boolean {
  return DESK_INVITE_PREFIX_PATTERN.test(raw.trim());
}

export function isLanInvite(invite: string): boolean {
  return invite.trim().startsWith('iris-lan-v1.');
}

export function isWanInvite(invite: string): boolean {
  return invite.trim().startsWith('WAN1-');
}

export type ConnectInputKind =
  | 'empty'
  | 'desk-invite'
  | 'desk-invite-invalid'
  | 'desk-id'
  | 'legacy-lan'
  | 'legacy-wan'
  | 'unknown';

export function classifyConnectInput(raw: string): ConnectInputKind {
  const trimmed = raw.trim();
  if (!trimmed) return 'empty';
  if (isLanInvite(trimmed)) return 'legacy-lan';
  if (isWanInvite(trimmed)) return 'legacy-wan';
  if (parseDeskInvite(trimmed)) return 'desk-invite';
  if (isDeskInvitePrefix(trimmed)) return 'desk-invite-invalid';
  if (DIGITS_ONLY_DRAFT_PATTERN.test(trimmed) && /\d/.test(trimmed)) return 'desk-id';
  return 'unknown';
}

export function isLegacyConnectKind(kind: ConnectInputKind): boolean {
  return kind === 'legacy-lan' || kind === 'legacy-wan';
}

export function shouldShowPinField(rawTarget: string, networkMode: NetworkMode): boolean {
  const kind = classifyConnectInput(rawTarget);
  if (isLegacyConnectKind(kind) || kind === 'desk-invite-invalid') {
    return false;
  }
  if (kind === 'desk-id' || kind === 'desk-invite') {
    return true;
  }
  return networkMode === 'public';
}

export interface ConnectSubmissionParams {
  rawTarget: string;
  rawPin: string;
  networkMode: NetworkMode;
  activePublicServer: string;
  hasValidPublicServer: boolean;
  deskAvailable: boolean;
  effectiveIdentity: boolean;
}

export type ConnectSubmissionResult =
  | {
      ok: true;
      kind: 'desk' | 'legacy';
      invite: string;
      server: string;
      identity: boolean;
      secrets: string[];
    }
  | {
      ok: false;
      error: string;
      focus: 'target' | 'pin';
    };

export function resolveConnectSubmission(
  params: ConnectSubmissionParams,
): ConnectSubmissionResult {
  const trimmedTarget = params.rawTarget.trim();
  const kind = classifyConnectInput(trimmedTarget);

  if (kind === 'empty') {
    return {
      ok: false,
      error:
        params.networkMode === 'public' ? '请输入设备 ID 或共享码。' : '请输入共享码。',
      focus: 'target',
    };
  }

  if (kind === 'desk-invite') {
    const parsed = parseDeskInvite(trimmedTarget);
    if (!parsed) {
      return {
        ok: false,
        error: '连接信息格式无效，请检查 9 位设备 ID 和 10 位验证码。',
        focus: 'target',
      };
    }
    if (!params.hasValidPublicServer && !params.deskAvailable) {
      return {
        ok: false,
        error: '请先配置公网服务。',
        focus: 'target',
      };
    }
    return {
      ok: true,
      kind: 'desk',
      invite: parsed.invite,
      server: params.hasValidPublicServer ? params.activePublicServer : '',
      identity: true,
      secrets: [parsed.invite, parsed.deskPin],
    };
  }

  if (kind === 'desk-invite-invalid') {
    return {
      ok: false,
      error: '连接信息格式无效，请检查 9 位设备 ID 和 10 位验证码。',
      focus: 'target',
    };
  }

  if (kind === 'desk-id') {
    const deskNumber = normalizeDeskNumber(trimmedTarget);
    if (!deskNumber) {
      return {
        ok: false,
        error: '请输入 9 位设备 ID。',
        focus: 'target',
      };
    }
    const rawPin = params.rawPin.trim();
    if (!rawPin) {
      return {
        ok: false,
        error: '请输入临时验证码。',
        focus: 'pin',
      };
    }
    const deskPin = normalizeDeskPin(rawPin);
    if (!deskPin) {
      return {
        ok: false,
        error: '请输入 10 位临时验证码（大写字母或数字，不含 0、1、I、O）。',
        focus: 'pin',
      };
    }
    if (!params.hasValidPublicServer && !params.deskAvailable) {
      return {
        ok: false,
        error: '请先配置公网服务。',
        focus: 'target',
      };
    }
    const invite = formatDeskInvite(deskNumber, deskPin);
    return {
      ok: true,
      kind: 'desk',
      invite,
      server: params.hasValidPublicServer ? params.activePublicServer : '',
      identity: true,
      secrets: [invite, deskPin],
    };
  }

  // A rejected paste can still reach the field as plain text. Only submit
  // one complete token, even when the message starts with a legacy prefix.
  if (isLegacyConnectKind(kind) && extractLegacyInvite(trimmedTarget) !== trimmedTarget) {
    return { ok: false, error: '请只输入一个完整的共享码。', focus: 'target' };
  }

  if (kind === 'legacy-lan') {
    return {
      ok: true,
      kind: 'legacy',
      invite: trimmedTarget,
      server: '',
      identity: params.effectiveIdentity,
      secrets: [trimmedTarget],
    };
  }

  if (kind === 'legacy-wan') {
    if (!params.hasValidPublicServer) {
      return {
        ok: false,
        error: '公网共享码需要先配置公网服务。',
        focus: 'target',
      };
    }
    return {
      ok: true,
      kind: 'legacy',
      invite: trimmedTarget,
      server: params.activePublicServer,
      identity: params.effectiveIdentity,
      secrets: [trimmedTarget],
    };
  }

  return {
    ok: false,
    error:
      params.networkMode === 'public'
        ? '请输入 9 位数字的设备 ID，或粘贴完整的共享码。'
        : '无法识别这段共享码，请重新复制完整内容。',
    focus: 'target',
  };
}

export function formatDeskRemaining(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const total = Math.ceil(seconds);
  if (total >= 3600) {
    const hours = Math.floor(total / 3600);
    const mins = Math.floor((total % 3600) / 60);
    const secs = total % 60;
    return `${hours}:${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
  }
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  return `${mins}:${String(secs).padStart(2, '0')}`;
}

export function formatDeskRemainingAria(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const total = Math.ceil(seconds);
  const hours = Math.floor(total / 3600);
  const mins = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  const parts: string[] = [];
  if (hours > 0) parts.push(`${hours} 小时`);
  if (mins > 0) parts.push(`${mins} 分钟`);
  if (secs > 0 || parts.length === 0) parts.push(`${secs} 秒`);
  return `验证码有效期剩余 ${parts.join(' ')}`;
}

export function scrubSensitiveTokens(text: string): string {
  return text
    .replace(IRIS_TOKEN_PATTERN, '***')
    .replace(WAN_TOKEN_PATTERN, '***')
    .replace(LAN_TOKEN_PATTERN, '***');
}

export type DeskMode = 'lan' | 'viewer' | 'share';

export interface DeskSyncParams {
  desktop: boolean;
  hasStatus: boolean;
  deskAvailable: boolean;
  networkMode: NetworkMode;
  deskEnabled: boolean;
}

export function decideDeskSync(params: DeskSyncParams): DeskMode | null {
  if (!params.desktop || !params.hasStatus || !params.deskAvailable) return null;
  if (params.networkMode === 'lan') return 'lan';
  return params.deskEnabled ? 'share' : 'viewer';
}

export type RightCardMode =
  | 'legacy-waiting'
  | 'legacy-starting'
  | 'booting'
  | 'boot-offline'
  | 'desk-paused'
  | 'desk-stale'
  | 'desk-connecting'
  | 'desk-offline'
  | 'desk-updating'
  | 'desk-ready'
  | 'legacy-idle';

export interface RightCardStateParams {
  desktop: boolean;
  hasStatus: boolean;
  statusStale: boolean;
  networkMode: NetworkMode;
  deskEnabled: boolean;
  deskSyncing: boolean;
  deskSyncError: string;
  pollError: string;
  activePublicServer: string;
  isInlineHostStarting: boolean;
  isInlineHostWaiting: boolean;
  startingShare: boolean;
  deskAvailable: boolean;
  deskConnected: boolean;
  deskNumber: string;
  deskPin: string;
  deskRemainingSecs: number;
  deskError: string;
}

export interface RightCardResolution {
  mode: RightCardMode;
  showSelfHostedSettingsLink: boolean;
}

export function resolveRightCardState(params: RightCardStateParams): RightCardResolution {
  if (params.isInlineHostWaiting) {
    return { mode: 'legacy-waiting', showSelfHostedSettingsLink: false };
  }
  if (params.isInlineHostStarting || params.startingShare) {
    return { mode: 'legacy-starting', showSelfHostedSettingsLink: false };
  }
  if (params.desktop && !params.hasStatus) {
    return {
      mode: params.pollError ? 'boot-offline' : 'booting',
      showSelfHostedSettingsLink: false,
    };
  }
  if (params.networkMode === 'public' && params.hasStatus && params.deskAvailable) {
    if (!params.deskEnabled) {
      return { mode: 'desk-paused', showSelfHostedSettingsLink: false };
    }
    if (params.statusStale) {
      return { mode: 'desk-stale', showSelfHostedSettingsLink: false };
    }
    if (params.deskSyncing) {
      return { mode: 'desk-connecting', showSelfHostedSettingsLink: false };
    }
    if (!params.deskConnected) {
      const hasErr = Boolean(params.deskError.trim() || params.deskSyncError.trim());
      return {
        mode: hasErr ? 'desk-offline' : 'desk-connecting',
        showSelfHostedSettingsLink: false,
      };
    }
    const validCode =
      isValidDeskNumber(params.deskNumber) &&
      isValidDeskPin(params.deskPin) &&
      Number.isFinite(params.deskRemainingSecs) &&
      params.deskRemainingSecs > 0;
    return {
      mode: validCode ? 'desk-ready' : 'desk-updating',
      showSelfHostedSettingsLink: false,
    };
  }
  const showSelfHostedSettingsLink =
    params.desktop &&
    params.hasStatus &&
    params.networkMode === 'public' &&
    !params.deskAvailable &&
    !params.activePublicServer.trim();
  return { mode: 'legacy-idle', showSelfHostedSettingsLink };
}
