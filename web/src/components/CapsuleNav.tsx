import { Activity, Bookmark, Monitor, Moon, Settings, Sun } from 'lucide-react';
import type { KeyboardEvent } from 'react';
import type { Phase } from '../api/backend';
import type { NavTab, ResolvedTheme } from '../types/console';
import { getPhaseLabel } from '../utils/validation';
import { IrisMark } from './art/IrisMark';

interface CapsuleNavProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  phase: Phase;
  isDesktop: boolean;
  savedCount: number;
  resolvedTheme: ResolvedTheme;
  onToggleTheme: () => void;
}

const NAV_ITEMS: readonly { id: NavTab; label: string }[] = [
  { id: 'home', label: '主页' },
  { id: 'devices', label: '常用地址' },
  { id: 'diagnostics', label: '状态诊断' },
  { id: 'settings', label: '偏好设置' },
];

/**
 * Original IrisDesk lavender glass capsule navigation bar.
 */
export function CapsuleNav({
  activeTab,
  onSelectTab,
  phase,
  isDesktop,
  savedCount,
  resolvedTheme,
  onToggleTheme,
}: CapsuleNavProps) {
  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (event.key === 'ArrowRight') {
      event.preventDefault();
      const next = NAV_ITEMS[(index + 1) % NAV_ITEMS.length];
      if (next) onSelectTab(next.id);
    } else if (event.key === 'ArrowLeft') {
      event.preventDefault();
      const prev = NAV_ITEMS[(index - 1 + NAV_ITEMS.length) % NAV_ITEMS.length];
      if (prev) onSelectTab(prev.id);
    }
  };

  const renderIcon = (id: NavTab) => {
    switch (id) {
      case 'home':
        return <Monitor size={15} aria-hidden="true" />;
      case 'devices':
        return <Bookmark size={15} aria-hidden="true" />;
      case 'diagnostics':
        return <Activity size={15} aria-hidden="true" />;
      case 'settings':
        return <Settings size={15} aria-hidden="true" />;
    }
  };

  const pillToneClass =
    phase === 'streaming'
      ? 'status-pill--live'
      : phase === 'approval'
        ? 'status-pill--approval'
        : phase === 'waiting' || phase === 'starting' || phase === 'connecting'
          ? 'status-pill--pending'
          : phase === 'error'
            ? 'status-pill--error'
            : '';

  const dotClass =
    phase === 'streaming'
      ? 'status-dot--live'
      : phase === 'approval'
        ? 'status-dot--approval'
        : phase === 'waiting' || phase === 'starting' || phase === 'connecting'
          ? 'status-dot--pending'
          : phase === 'error'
            ? 'status-dot--error'
            : '';

  const statusText = !isDesktop ? '浏览器预览' : getPhaseLabel(phase);

  return (
    <header className="top-header">
      <button
        type="button"
        className="brand-lockup"
        onClick={() => onSelectTab('home')}
        aria-label="返回 IrisDesk 主页"
      >
        <IrisMark size={30} />
        <span className="brand-lockup__text">
          <span className="brand-lockup__name">IrisDesk</span>
          <span className="brand-lockup__sub">远程桌面控制台</span>
        </span>
      </button>

      <nav className="capsule-nav-wrap" aria-label="主导航">
        <div className="capsule-nav" role="tablist" aria-label="控制台页面切换">
          {NAV_ITEMS.map((item, index) => {
            const active = activeTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                role="tab"
                id={`tab-${item.id}`}
                aria-selected={active}
                aria-controls={`panel-${item.id}`}
                tabIndex={active ? 0 : -1}
                className={['capsule-nav__item', active ? 'capsule-nav__item--active' : '']
                  .filter(Boolean)
                  .join(' ')}
                onClick={() => onSelectTab(item.id)}
                onKeyDown={(e) => handleKeyDown(e, index)}
              >
                {renderIcon(item.id)}
                <span>{item.label}</span>
                {item.id === 'devices' && savedCount > 0 ? (
                  <span className="capsule-nav__badge">{savedCount}</span>
                ) : null}
              </button>
            );
          })}
        </div>
      </nav>

      <div className="header-actions">
        <button
          type="button"
          className={['status-pill', pillToneClass].filter(Boolean).join(' ')}
          onClick={() => onSelectTab('diagnostics')}
          title="查看连接状态与诊断信息"
        >
          <span className={['status-dot', dotClass].filter(Boolean).join(' ')} aria-hidden="true" />
          <span>{statusText}</span>
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onToggleTheme}
          aria-label={resolvedTheme === 'dark' ? '切换为浅色主题' : '切换为深色主题'}
          title={resolvedTheme === 'dark' ? '切换为浅色主题' : '切换为深色主题'}
        >
          {resolvedTheme === 'dark' ? <Sun size={16} /> : <Moon size={16} />}
        </button>
      </div>
    </header>
  );
}
