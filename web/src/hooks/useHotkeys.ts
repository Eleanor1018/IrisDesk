import { useEffect } from 'react';

// F8 and F11 are handled by the native viewer. This listener is scoped to the
// management WebView and only active while a session can actually be stopped.
export function useHotkeys(active: boolean, onStop: () => void) {
  useEffect(() => {
    if (!active) return;
    const stop = (event: KeyboardEvent) => {
      if (event.key !== 'F12' || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) {
        return;
      }
      event.preventDefault();
      if (!event.repeat) onStop();
    };
    window.addEventListener('keydown', stop);
    return () => window.removeEventListener('keydown', stop);
  }, [active, onStop]);
}
