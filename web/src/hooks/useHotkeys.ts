import { useCallback, useEffect, useState } from 'react';
import type { ImeMode } from '../types/console';

interface UseHotkeysOptions {
  activeSession: boolean;
  onExitSession: () => void;
  onNotify: (message: string) => void;
}

/**
 * Window keyboard shortcuts:
 * - F8: toggle IME routing indicator (local / remote passthrough)
 * - F11: toggle window fullscreen via Web Fullscreen API
 * - F12: exit active remote session immediately
 */
export function useHotkeys({ activeSession, onExitSession, onNotify }: UseHotkeysOptions) {
  const [imeMode, setImeMode] = useState<ImeMode>('local');
  const [isFullscreen, setIsFullscreen] = useState<boolean>(() =>
    typeof document !== 'undefined' ? Boolean(document.fullscreenElement) : false,
  );

  useEffect(() => {
    const onFullscreenChange = () => {
      setIsFullscreen(Boolean(document.fullscreenElement));
    };
    document.addEventListener('fullscreenchange', onFullscreenChange);
    return () => document.removeEventListener('fullscreenchange', onFullscreenChange);
  }, []);

  const toggleImeMode = useCallback(() => {
    setImeMode((prev) => {
      const next: ImeMode = prev === 'local' ? 'remote' : 'local';
      onNotify(
        next === 'remote'
          ? '已切换输入法模式（F8）：远端直通优先'
          : '已切换输入法模式（F8）：本地输入法',
      );
      return next;
    });
  }, [onNotify]);

  const toggleFullscreen = useCallback(async () => {
    try {
      if (document.fullscreenElement) {
        await document.exitFullscreen();
        onNotify('已退出全屏显示（F11）');
      } else if (document.documentElement.requestFullscreen) {
        await document.documentElement.requestFullscreen();
        onNotify('已进入全屏显示（F11）');
      } else {
        onNotify('当前窗口环境不支持网页全屏切换（F11）。');
      }
    } catch {
      onNotify('未能切换全屏状态，请使用桌面窗口标题栏或系统快捷键。');
    }
  }, [onNotify]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.repeat) return;

      if (event.key === 'F8') {
        event.preventDefault();
        toggleImeMode();
        return;
      }

      if (event.key === 'F11') {
        event.preventDefault();
        void toggleFullscreen();
        return;
      }

      if (event.key === 'F12') {
        if (activeSession) {
          event.preventDefault();
          onExitSession();
        } else {
          event.preventDefault();
          onNotify('当前没有正在进行的远程会话（F12 用于快速退出会话）。');
        }
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [activeSession, onExitSession, onNotify, toggleFullscreen, toggleImeMode]);

  return { imeMode, isFullscreen, toggleImeMode, toggleFullscreen };
}
