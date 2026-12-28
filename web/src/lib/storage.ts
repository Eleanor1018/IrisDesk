import type { QualityMode } from '../api/backend';

export type ThemeMode = 'system' | 'light' | 'dark';

export interface Preferences {
  quality: QualityMode;
  hardware: boolean;
  relay: boolean;
  pixelPerfect: boolean;
  clipboard: boolean;
  identity: boolean;
  deskEnabled: boolean;
  theme: ThemeMode;
}

const PREFS_KEY = 'irisdesk.prefs.v1';

export const DEFAULT_PREFS: Preferences = {
  quality: 'text',
  hardware: true,
  relay: false,
  pixelPerfect: false,
  clipboard: true,
  identity: false,
  deskEnabled: true,
  theme: 'system',
};

export function loadPreferences(): Preferences {
  try {
    const raw = window.localStorage.getItem(PREFS_KEY);
    if (!raw) return DEFAULT_PREFS;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return DEFAULT_PREFS;
    const rec = parsed as Record<string, unknown>;
    return {
      quality: rec.quality === 'smooth' ? 'smooth' : 'text',
      hardware: typeof rec.hardware === 'boolean' ? rec.hardware : DEFAULT_PREFS.hardware,
      relay: typeof rec.relay === 'boolean' ? rec.relay : DEFAULT_PREFS.relay,
      pixelPerfect:
        typeof rec.pixelPerfect === 'boolean' ? rec.pixelPerfect : DEFAULT_PREFS.pixelPerfect,
      clipboard: typeof rec.clipboard === 'boolean' ? rec.clipboard : DEFAULT_PREFS.clipboard,
      identity: typeof rec.identity === 'boolean' ? rec.identity : DEFAULT_PREFS.identity,
      deskEnabled:
        typeof rec.deskEnabled === 'boolean' ? rec.deskEnabled : DEFAULT_PREFS.deskEnabled,
      theme:
        rec.theme === 'light' || rec.theme === 'dark' || rec.theme === 'system'
          ? rec.theme
          : DEFAULT_PREFS.theme,
    };
  } catch {
    return DEFAULT_PREFS;
  }
}

export function savePreferences(prefs: Preferences): void {
  try {
    window.localStorage.setItem(
      PREFS_KEY,
      JSON.stringify({
        quality: prefs.quality,
        hardware: prefs.hardware,
        relay: prefs.relay,
        pixelPerfect: prefs.pixelPerfect,
        clipboard: prefs.clipboard,
        identity: prefs.identity,
        deskEnabled: prefs.deskEnabled,
        theme: prefs.theme,
      }),
    );
  } catch {
    return;
  }
}

export function resolveTheme(mode: ThemeMode): 'light' | 'dark' {
  if (mode === 'light' || mode === 'dark') return mode;
  if (typeof window !== 'undefined' && window.matchMedia) {
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }
  return 'light';
}

export function applyTheme(mode: ThemeMode): void {
  const resolved = resolveTheme(mode);
  document.documentElement.dataset.theme = resolved;
  document.documentElement.style.colorScheme = resolved;
}

export function isValidWssUrl(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === 'wss:' && parsed.host.length > 0;
  } catch {
    return false;
  }
}

export function isPrivateServiceAlias(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    const host = parsed.hostname.toLowerCase();
    return (
      parsed.protocol === 'wss:' &&
      (host === 'irisdesk.invalid' || host.endsWith('.irisdesk.invalid'))
    );
  } catch {
    return trimmed.toLowerCase().includes('.irisdesk.invalid');
  }
}

export function hasCredentialPath(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    return (
      (parsed.pathname !== '' && parsed.pathname !== '/') ||
      parsed.search.length > 0 ||
      parsed.hash.length > 0 ||
      parsed.username.length > 0 ||
      parsed.password.length > 0
    );
  } catch {
    return false;
  }
}

export function maskServerUrl(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return '';
  if (isPrivateServiceAlias(trimmed)) return '专属公网服务';
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== 'wss:' || !parsed.host) return 'wss://•••';
    const base = `wss://${parsed.host}`;
    return hasCredentialPath(trimmed) ? `${base}/•••` : base;
  } catch {
    return 'wss://•••';
  }
}

export function formatServerHost(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return '局域网';
  if (isPrivateServiceAlias(trimmed)) return '公网';
  try {
    return new URL(trimmed).host || '公网';
  } catch {
    return trimmed;
  }
}

export async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      return fallbackCopyText(text);
    }
  }
  return fallbackCopyText(text);
}

function fallbackCopyText(text: string): boolean {
  try {
    const el = document.createElement('textarea');
    el.value = text;
    el.readOnly = true;
    el.style.position = 'fixed';
    el.style.opacity = '0';
    el.style.pointerEvents = 'none';
    document.body.appendChild(el);
    el.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}

export async function pasteText(): Promise<string | null> {
  if (navigator.clipboard && typeof navigator.clipboard.readText === 'function') {
    try {
      return await navigator.clipboard.readText();
    } catch {
      return null;
    }
  }
  return null;
}
