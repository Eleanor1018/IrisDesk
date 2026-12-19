/**
 * Safe clipboard helpers. Secrets/invites are never written to console or persistent storage.
 */
export async function writeClipboardText(text: string): Promise<boolean> {
  if (!text) return false;
  if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Fallback below for restricted webview permissions.
    }
  }

  try {
    const area = document.createElement('textarea');
    area.value = text;
    area.setAttribute('readonly', 'true');
    area.style.position = 'fixed';
    area.style.opacity = '0';
    area.style.pointerEvents = 'none';
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

export async function readClipboardText(): Promise<
  { ok: true; text: string } | { ok: false; error: string }
> {
  if (!navigator.clipboard || typeof navigator.clipboard.readText !== 'function') {
    return {
      ok: false,
      error: '当前环境不支持直接读取剪贴板，请使用快捷键 Ctrl/⌘+V 手动粘贴。',
    };
  }

  try {
    const text = await navigator.clipboard.readText();
    if (!text.trim()) {
      return { ok: false, error: '剪贴板为空，请先复制对方发来的一次性邀请码。' };
    }
    return { ok: true, text: text.trim() };
  } catch {
    return {
      ok: false,
      error: '未获得剪贴板读取权限，请在输入框中直接使用快捷键 Ctrl/⌘+V 粘贴。',
    };
  }
}
