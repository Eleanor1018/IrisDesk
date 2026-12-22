import { useEffect, useRef, useState } from 'react';
import { formatBackendError, getDesktopSettings, setDesktopSetting } from '../api/backend';
import type { DesktopSetting, DesktopSettings } from '../api/backend';

export function useDesktopSettings(
  visible: boolean,
  sharing: boolean,
  reportError: (message: string) => void,
) {
  const [desktopSettings, setSettings] = useState<DesktopSettings | null>(null);
  const [changingSetting, setChanging] = useState(false);
  const version = useRef(0);

  useEffect(() => {
    if (!visible || changingSetting) return;
    const generation = ++version.current;
    let timer: number | undefined;
    async function refresh() {
      try {
        const data = await getDesktopSettings();
        if (generation !== version.current) return;
        setSettings(data);
        // Idle inhibition is acquired asynchronously. Observe failures only
        // while the user is looking at this panel during a share.
        if (sharing && data.keepAwake && !data.awakeFailed) {
          timer = window.setTimeout(refresh, 3000);
        }
      } catch (err) {
        if (generation === version.current) reportError(formatBackendError(err));
      }
    }
    void refresh();
    return () => {
      ++version.current;
      window.clearTimeout(timer);
    };
  }, [visible, sharing, changingSetting, reportError]);

  async function changeDesktopSetting(key: DesktopSetting, enabled: boolean) {
    if (!visible || changingSetting) return;
    ++version.current;
    setChanging(true);
    reportError('');
    try {
      setSettings(await setDesktopSetting(key, enabled));
    } catch (err) {
      reportError(formatBackendError(err));
    } finally {
      setChanging(false);
    }
  }

  return { desktopSettings, changingSetting, changeDesktopSetting };
}
