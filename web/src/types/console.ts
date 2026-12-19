import type { QualityMode } from '../api/backend';

export type NavTab = 'home' | 'devices' | 'diagnostics' | 'settings';

export type ThemePreference = 'light' | 'dark' | 'system';

export type ResolvedTheme = 'light' | 'dark';

export type NetworkMode = 'lan' | 'custom';

export interface TransportPreferences {
  quality: QualityMode;
  hardware: boolean;
  forceTurn: boolean;
  pixelPerfect: boolean;
}

export interface ActionFeedback {
  tone: 'info' | 'warning' | 'error' | 'success' | 'preview';
  message: string;
}
