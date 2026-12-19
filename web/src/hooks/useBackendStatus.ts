import { useCallback, useEffect, useRef, useState } from 'react';
import {
  INITIAL_IDLE_STATUS,
  PreviewModeError,
  approveConnection,
  fetchStatus,
  forgetDevice,
  formatBackendError,
  isDesktopRuntime,
  rememberDevice,
  startSession,
  stopSession,
  type StartOptions,
  type Status,
} from '../api/backend';

export type ActionResult =
  | { ok: true }
  | { ok: false; isPreview: boolean; message: string };

const POLL_INTERVAL_MS = 500;

/**
 * Polls Tauri backend `status` every 500ms when inside desktop runtime.
 * Remains cleanly idle in static browser preview with inline action explanations.
 */
export function useBackendStatus() {
  const [isDesktop] = useState<boolean>(() => isDesktopRuntime());
  const [status, setStatus] = useState<Status>(INITIAL_IDLE_STATUS);
  const [lastSyncedAt, setLastSyncedAt] = useState<number | null>(null);
  const [pollError, setPollError] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);

  const mountedRef = useRef<boolean>(true);
  const inFlightRef = useRef<boolean>(false);

  const pollOnce = useCallback(async () => {
    if (!isDesktop || inFlightRef.current) return;
    inFlightRef.current = true;
    try {
      const next = await fetchStatus();
      if (mountedRef.current) {
        setStatus(next);
        setLastSyncedAt(Date.now());
        setPollError(null);
      }
    } catch (error) {
      if (mountedRef.current) {
        setPollError(formatBackendError(error));
      }
    } finally {
      inFlightRef.current = false;
    }
  }, [isDesktop]);

  useEffect(() => {
    mountedRef.current = true;
    if (!isDesktop) {
      return () => {
        mountedRef.current = false;
      };
    }

    // StrictMode mounts twice in development. Each effect owns exactly one
    // timer, and pollOnce also prevents overlap on slow status calls.
    void pollOnce();
    const timer = window.setInterval(() => void pollOnce(), POLL_INTERVAL_MS);
    return () => {
      mountedRef.current = false;
      window.clearInterval(timer);
    };
  }, [isDesktop, pollOnce]);

  const runCommand = useCallback(
    async (
      actionKey: string,
      fn: () => Promise<void>,
      sensitiveSecret?: string,
    ): Promise<ActionResult> => {
      setBusyAction(actionKey);
      try {
        await fn();
        await pollOnce();
        return { ok: true };
      } catch (error) {
        if (error instanceof PreviewModeError) {
          return { ok: false, isPreview: true, message: error.message };
        }
        return {
          ok: false,
          isPreview: false,
          message: formatBackendError(error, sensitiveSecret),
        };
      } finally {
        if (mountedRef.current) {
          setBusyAction((current) => (current === actionKey ? null : current));
        }
      }
    },
    [pollOnce],
  );

  const start = useCallback(
    (options: StartOptions) =>
      runCommand(`start:${options.role}`, () => startSession(options), options.invite),
    [runCommand],
  );

  const approve = useCallback(
    (approvalId: string, control: boolean, clipboard: boolean) =>
      runCommand('approve', () => approveConnection(approvalId, control, clipboard)),
    [runCommand],
  );

  const stop = useCallback(() => runCommand('stop', () => stopSession()), [runCommand]);

  const remember = useCallback(
    (name: string, endpoint: string) =>
      runCommand('remember', () => rememberDevice(name, endpoint)),
    [runCommand],
  );

  const forget = useCallback(
    (name: string) => runCommand(`forget:${name}`, () => forgetDevice(name)),
    [runCommand],
  );

  return {
    status,
    isDesktop,
    lastSyncedAt,
    pollError,
    busyAction,
    refreshNow: pollOnce,
    start,
    approve,
    stop,
    remember,
    forget,
  };
}
