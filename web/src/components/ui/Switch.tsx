import { Check } from 'lucide-react';
import { useId } from 'react';

interface SwitchProps {
  label: string;
  description?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  emphasized?: boolean;
}

/**
 * Accessible Material Design 3 Switch.
 * Reference: WAI-ARIA APG Switch Pattern (w3.org/WAI/ARIA/apg/patterns/switch).
 */
export function Switch({
  label,
  description,
  checked,
  onChange,
  disabled = false,
  emphasized = false,
}: SwitchProps) {
  const labelId = useId();
  const descId = useId();

  return (
    <div
      className={[
        'switch-row',
        emphasized ? 'switch-row--emphasized' : '',
        checked ? 'switch-row--active' : '',
      ]
        .filter(Boolean)
        .join(' ')}
    >
      <div className="switch-row__text">
        <span id={labelId} className="switch-row__title">
          {label}
        </span>
        {description ? (
          <span id={descId} className="switch-row__desc">
            {description}
          </span>
        ) : null}
      </div>

      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-labelledby={labelId}
        aria-describedby={description ? descId : undefined}
        disabled={disabled}
        className="m3-switch"
        onClick={() => onChange(!checked)}
      >
        <span className="m3-switch__thumb" aria-hidden="true">
          {checked ? <Check size={13} strokeWidth={2.75} /> : null}
        </span>
      </button>
    </div>
  );
}
