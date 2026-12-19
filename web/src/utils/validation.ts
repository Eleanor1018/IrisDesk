import type { Phase, Role } from '../api/backend';

export type ValidationResult =
  | { ok: true; value: string }
  | { ok: false; error: string };

/**
 * Validates that a signaling server is a clean wss:// URL without embedded secrets.
 */
export function validateWssEndpoint(raw: string): ValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: '请输入 WSS 信令服务器地址（例如 wss://signal.example.com）。' };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'WSS 地址格式无效，请以 wss:// 开头填写完整主机地址。' };
  }

  if (parsed.protocol !== 'wss:') {
    return { ok: false, error: '信令地址必须以 wss:// 开头。' };
  }

  if (!parsed.hostname) {
    return { ok: false, error: 'WSS 信令服务器地址缺少有效主机名。' };
  }

  if (parsed.username || parsed.password) {
    return { ok: false, error: 'WSS 地址不得包含用户名或密码凭据。' };
  }

  if (parsed.search || parsed.hash) {
    return {
      ok: false,
      error: '请移除查询参数、片段和邀请码。',
    };
  }

  return { ok: true, value: trimmed };
}

export function validateDeviceName(raw: string): ValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: '请输入备注名称。' };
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
  if (trimmed.length > 256) {
    return { ok: false, error: '邀请码过长，请检查粘贴的内容。' };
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
  if (role === 'host') return '共享端';
  if (role === 'viewer') return '主控端';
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
