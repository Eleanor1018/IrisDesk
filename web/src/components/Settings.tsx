import type { ReactNode } from 'react';
import '../styles/settings.css';

export type SettingsPage = 'general' | 'network' | 'media' | 'access';

const PAGES: ReadonlyArray<{ id: SettingsPage; label: string }> = [
  { id: 'general', label: '通用' },
  { id: 'network', label: '网络' },
  { id: 'media', label: '画面与输入' },
  { id: 'access', label: '设备权限' },
];

export function Settings({
  page,
  onPage,
  children,
}: {
  page: SettingsPage;
  onPage: (v: SettingsPage) => void;
  children: ReactNode;
}) {
  return (
    <div className="settings-frame">
      <div className="settings-tabs" role="group" aria-label="设置分类">
        {PAGES.map((tab) => {
          const active = page === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              className="settings-tab"
              aria-pressed={active}
              onClick={() => onPage(tab.id)}
            >
              {tab.label}
            </button>
          );
        })}
      </div>
      <div className="settings-stage">{children}</div>
    </div>
  );
}

export function PeerPreferences({
  name,
  access,
  wake,
}: {
  name: string;
  access: ReactNode;
  wake: ReactNode;
}) {
  return (
    <div className="setting-row peer-pref">
      <span className="setting-label peer-pref-name" title={name}>
        {name}
      </span>
      <div className="peer-pref-controls">
        <div className="peer-pref-access">{access}</div>
        <div className="peer-pref-wake">{wake}</div>
      </div>
    </div>
  );
}
