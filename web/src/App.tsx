import { useCallback, useEffect, useRef, useState } from 'react';
import type { ActionFeedback, NavTab, NetworkMode } from './types/console';
import { isSessionActive } from './utils/validation';
import { useBackendStatus, type ActionResult } from './hooks/useBackendStatus';
import { useHotkeys } from './hooks/useHotkeys';
import { usePreferences } from './hooks/usePreferences';
import { useTheme } from './hooks/useTheme';
import { IrisBackdrop } from './components/art/IrisBackdrop';
import { ActiveSessionBar } from './components/ActiveSessionBar';
import { ApprovalModal } from './components/ApprovalModal';
import { CapsuleNav } from './components/CapsuleNav';
import { DevicesView } from './views/DevicesView';
import { DiagnosticsView } from './views/DiagnosticsView';
import { HomeView } from './views/HomeView';
import { SettingsView } from './views/SettingsView';

function toFeedback(result: ActionResult): ActionFeedback | null {
  if (result.ok) return null;
  return {
    tone: result.isPreview ? 'preview' : 'error',
    message: result.message,
  };
}

export function App() {
  const [activeTab, setActiveTab] = useState<NavTab>('home');
  const [viewerMode, setViewerMode] = useState<NetworkMode>('lan');
  const [viewerServer, setViewerServer] = useState<string>('');
  const [hostMode, setHostMode] = useState<NetworkMode>('lan');
  const [hostServer, setHostServer] = useState<string>('');
  const [approvalFeedback, setApprovalFeedback] = useState<ActionFeedback | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const inviteInputRef = useRef<HTMLInputElement | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const { preference: themePreference, resolved: resolvedTheme, setPreference, toggleLightDark } =
    useTheme();
  const { preferences, updatePreferences, resetPreferences } = usePreferences();
  const backend = useBackendStatus();

  const activeSession = isSessionActive(backend.status.phase);

  const showToast = useCallback((message: string) => {
    setToast(message);
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 2600);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (backend.status.phase !== 'approval') {
      setApprovalFeedback(null);
    }
  }, [backend.status.phase]);

  const handleStopWithToast = useCallback(async () => {
    const res = await backend.stop();
    if (!res.ok) {
      showToast(res.message);
      return toFeedback(res);
    }
    showToast('远程会话已终止。');
    return null;
  }, [backend, showToast]);

  const { imeMode, isFullscreen, toggleImeMode, toggleFullscreen } = useHotkeys({
    activeSession,
    onExitSession: () => {
      void handleStopWithToast();
    },
    onNotify: showToast,
  });

  const handleStartViewer = useCallback(
    async (invite: string, server: string, clipboard: boolean) => {
      const res = await backend.start({
        role: 'viewer',
        invite,
        server,
        quality: preferences.quality,
        hardware: preferences.hardware,
        relay: preferences.relay,
        pixelPerfect: preferences.pixelPerfect,
        clipboard,
      });
      return toFeedback(res);
    },
    [backend, preferences],
  );

  const handleStartHost = useCallback(
    async (server: string) => {
      const res = await backend.start({
        role: 'host',
        invite: '',
        server,
        quality: preferences.quality,
        hardware: preferences.hardware,
        relay: preferences.relay,
        pixelPerfect: preferences.pixelPerfect,
        clipboard: false,
      });
      return toFeedback(res);
    },
    [backend, preferences],
  );

  const handleApprove = useCallback(
    async (control: boolean, clipboard: boolean) => {
      setApprovalFeedback(null);
      const res = await backend.approve(control, clipboard);
      if (!res.ok) {
        setApprovalFeedback(toFeedback(res));
      }
    },
    [backend],
  );

  const handleRefuse = useCallback(async () => {
    setApprovalFeedback(null);
    const res = await backend.stop();
    if (!res.ok) {
      setApprovalFeedback(toFeedback(res));
    }
  }, [backend]);

  const handleUseForViewer = useCallback(
    (endpoint: string) => {
      setViewerMode('custom');
      setViewerServer(endpoint);
      setActiveTab('home');
      showToast('已填入控制端 WSS 地址，请输入新的一次性邀请码。');
      window.setTimeout(() => {
        inviteInputRef.current?.focus();
      }, 40);
    },
    [showToast],
  );

  const handleUseForHost = useCallback(
    (endpoint: string) => {
      setHostMode('custom');
      setHostServer(endpoint);
      setActiveTab('home');
      showToast('已填入共享端 WSS 地址。');
    },
    [showToast],
  );

  const handleRemember = useCallback(
    async (name: string, endpoint: string) => {
      const res = await backend.remember(name, endpoint);
      return toFeedback(res);
    },
    [backend],
  );

  const handleForget = useCallback(
    async (name: string) => {
      const res = await backend.forget(name);
      return toFeedback(res);
    },
    [backend],
  );

  return (
    <div className="app-shell">
      <IrisBackdrop />

      <CapsuleNav
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        phase={backend.status.phase}
        isDesktop={backend.isDesktop}
        savedCount={backend.status.devices.length}
        resolvedTheme={resolvedTheme}
        onToggleTheme={toggleLightDark}
      />

      <main className="main-content">
        {activeSession && activeTab !== 'home' ? (
          <ActiveSessionBar
            status={backend.status}
            stopping={backend.busyAction === 'stop'}
            onStop={() => void handleStopWithToast()}
            onGoHome={() => setActiveTab('home')}
          />
        ) : null}

        {activeTab === 'home' ? (
          <HomeView
            status={backend.status}
            isDesktop={backend.isDesktop}
            preferences={preferences}
            busyAction={backend.busyAction}
            viewerMode={viewerMode}
            viewerServer={viewerServer}
            hostMode={hostMode}
            hostServer={hostServer}
            inviteInputRef={inviteInputRef}
            onViewerModeChange={setViewerMode}
            onViewerServerChange={setViewerServer}
            onHostModeChange={setHostMode}
            onHostServerChange={setHostServer}
            onStartViewer={handleStartViewer}
            onStartHost={handleStartHost}
            onStopSession={handleStopWithToast}
            onOpenDevices={() => setActiveTab('devices')}
          />
        ) : null}

        {activeTab === 'devices' ? (
          <DevicesView
            devices={backend.status.devices}
            busyAction={backend.busyAction}
            onRemember={handleRemember}
            onForget={handleForget}
            onUseForViewer={handleUseForViewer}
            onUseForHost={handleUseForHost}
          />
        ) : null}

        {activeTab === 'diagnostics' ? (
          <DiagnosticsView
            status={backend.status}
            isDesktop={backend.isDesktop}
            lastSyncedAt={backend.lastSyncedAt}
            pollError={backend.pollError}
            imeMode={imeMode}
            isFullscreen={isFullscreen}
            stopping={backend.busyAction === 'stop'}
            onRefresh={() => void backend.refreshNow()}
            onToggleIme={toggleImeMode}
            onToggleFullscreen={() => void toggleFullscreen()}
            onStopSession={() => void handleStopWithToast()}
          />
        ) : null}

        {activeTab === 'settings' ? (
          <SettingsView
            preferences={preferences}
            themePreference={themePreference}
            activeSession={activeSession}
            onUpdatePreferences={updatePreferences}
            onResetPreferences={() => {
              resetPreferences();
              showToast('已恢复默认传输参数。');
            }}
            onChangeTheme={setPreference}
          />
        ) : null}
      </main>

      <footer className="hotkey-footer" aria-label="快捷键提示">
        <div className="hotkey-footer__group">
          <span className="hotkey-pill">
            <span className="kbd">F8</span>
            <span>输入法（{imeMode === 'local' ? '本地' : '远端直通'}）</span>
          </span>
          <span className="hotkey-pill">
            <span className="kbd">F11</span>
            <span>全屏切换</span>
          </span>
          <span className="hotkey-pill">
            <span className="kbd">F12</span>
            <span>退出会话</span>
          </span>
        </div>
        <span>IrisDesk · 无外网依赖 · 一次性会话授权</span>
      </footer>

      {backend.status.phase === 'approval' ? (
        <ApprovalModal
          status={backend.status}
          busyAction={backend.busyAction}
          feedback={approvalFeedback}
          onApprove={(control, clipboard) => void handleApprove(control, clipboard)}
          onRefuse={() => void handleRefuse()}
        />
      ) : null}

      {toast ? (
        <div className="toast-banner" role="status" aria-live="polite">
          {toast}
        </div>
      ) : null}
    </div>
  );
}
