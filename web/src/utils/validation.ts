import type { Phase, Role } from '../api/backend';

export type ValidationResult =
  | { ok: true; value: string }
  | { ok: false; error: string };

/**
 * Validates that a custom relay server is a clean wss:// URL without embedded secrets.
 */
export function validateWssEndpoint(raw: string): ValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: '请输入 WSS 服务器地址（例如 wss://relay.example.com）。' };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'WSS 地址格式无效，请以 wss:// 开头填写完整主机地址。' };
  }

  if (parsed.protocol !== 'wss:') {
    return { ok: false, error: '出于传输安全限制，仅允许使用加密的 wss:// 服务器地址。' };
  }

  if (!parsed.hostname) {
    return { ok: false, error: 'WSS 服务器地址缺少有效主机名。' };
  }

  if (parsed.username || parsed.password) {
    return { ok: false, error: 'WSS 地址不得包含用户名或密码凭据。' };
  }

  if (parsed.search || parsed.hash) {
    return {
      ok: false,
      error: 'WSS 地址仅保存服务器端点，不得附加查询参数、一次性邀请码或片段。',
    };
  }

  return { ok: true, value: trimmed };
}

export function validateDeviceName(raw: string): ValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: '请输入便于辨识的设备或节点备注名称。' };
  }
  if (trimmed.length > 40) {
    return { ok: false, error: '备注名称请控制在 40 个字符以内。' };
  }
  return { ok: true, value: trimmed };
}

export function validateInviteCode(raw: string): ValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: '请输入或粘贴对方提供的一次性邀请码。' };
  }
  if (/[\r\n\t]/.test(trimmed)) {
    return { ok: false, error: '邀请码包含无效换行或制表符，请重新复制粘贴。' };
  }
  return { ok: true, value: trimmed };
}

export function isSessionActive(phase: Phase): boolean {
  return (
    phase === 'starting' ||
    phase === 'waiting' ||
    phase === 'connecting' ||
    phase === 'approval' ||
    phase === 'streaming'
  );
}

export function getPhaseLabel(phase: Phase): string {
  switch (phase) {
    case 'idle':
      return '空闲待命';
    case 'starting':
      return '正在启动';
    case 'waiting':
      return '等待接入';
    case 'connecting':
      return '正在连接';
    case 'approval':
      return '待本机授权';
    case 'streaming':
      return '会话进行中';
    case 'error':
      return '异常中断';
  }
}

export function getRoleLabel(role: Role): string {
  if (role === 'host') return '本机共享端';
  if (role === 'viewer') return '远端控制端';
  return '未分配';
}

export function formatClockTime(timestamp: number | null): string {
  if (timestamp === null) return '—';
  const date = new Date(timestamp);
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  const ss = String(date.getSeconds()).padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}
