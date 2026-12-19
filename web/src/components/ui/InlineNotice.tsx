import { AlertCircle, Check, Info, ShieldAlert, X } from 'lucide-react';
import type { ActionFeedback } from '../../types/console';

interface InlineNoticeProps {
  tone: ActionFeedback['tone'];
  title?: string;
  message: string;
  onDismiss?: () => void;
}

export function InlineNotice({ tone, title, message, onDismiss }: InlineNoticeProps) {
  const isAlert = tone === 'error' || tone === 'warning';

  const renderIcon = () => {
    switch (tone) {
      case 'error':
        return <AlertCircle size={16} className="inline-notice__icon" aria-hidden="true" />;
      case 'warning':
        return <ShieldAlert size={16} className="inline-notice__icon" aria-hidden="true" />;
      case 'success':
        return <Check size={16} className="inline-notice__icon" aria-hidden="true" />;
      default:
        return <Info size={16} className="inline-notice__icon" aria-hidden="true" />;
    }
  };

  return (
    <div
      role={isAlert ? 'alert' : 'status'}
      aria-live={isAlert ? 'assertive' : 'polite'}
      className={`inline-notice inline-notice--${tone}`}
    >
      {renderIcon()}
      <div className="inline-notice__body">
        {title ? <div className="inline-notice__title">{title}</div> : null}
        <div>{message}</div>
      </div>
      {onDismiss ? (
        <button
          type="button"
          className="inline-notice__close"
          onClick={onDismiss}
          aria-label="关闭提示"
        >
          <X size={15} />
        </button>
      ) : null}
    </div>
  );
}
