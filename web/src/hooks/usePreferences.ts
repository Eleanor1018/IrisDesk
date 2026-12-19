import { useCallback, useState } from 'react';
import type { TransportPreferences } from '../types/console';

const STORAGE_KEY = 'irisdesk.ui.transport';

/**
 * Only non-sensitive transport preferences are persisted locally.
 * Invites, keys, and clipboard/control opt-ins are NEVER persisted.
 */
export const DEFAULT_TRANSPORT_PREFERENCES: TransportPreferences = {
  quality: 'text',
  hardware: true,
  forceTurn: false,
  pixelPerfect: false,
};

function readStoredPreferences(): TransportPreferences {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_TRANSPORT_PREFERENCES;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') {
      return DEFAULT_TRANSPORT_PREFERENCES;
    }
    const record = parsed as Record<string, unknown>;
    return {
      quality: record.quality === 'smooth' ? 'smooth' : 'text',
      hardware:
        typeof record.hardware === 'boolean'
          ? record.hardware
          : DEFAULT_TRANSPORT_PREFERENCES.hardware,
      // Legacy 'relay' meant automatic fallback. Forcing TURN requires a new opt-in.
      forceTurn: record.forceTurn === true,
      pixelPerfect:
        typeof record.pixelPerfect === 'boolean'
          ? record.pixelPerfect
          : DEFAULT_TRANSPORT_PREFERENCES.pixelPerfect,
    };
  } catch {
    return DEFAULT_TRANSPORT_PREFERENCES;
  }
}

export function usePreferences() {
  const [preferences, setPreferences] = useState<TransportPreferences>(readStoredPreferences);

  const updatePreferences = useCallback((patch: Partial<TransportPreferences>) => {
    setPreferences((prev) => {
      const next: TransportPreferences = { ...prev, ...patch };
      try {
        window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
      } catch {
        // Ignore storage unavailability.
      }
      return next;
    });
  }, []);

  const resetPreferences = useCallback(() => {
    setPreferences(DEFAULT_TRANSPORT_PREFERENCES);
    try {
      window.localStorage.removeItem(STORAGE_KEY);
    } catch {
      // Ignore storage unavailability.
    }
  }, []);

  return { preferences, updatePreferences, resetPreferences };
}
