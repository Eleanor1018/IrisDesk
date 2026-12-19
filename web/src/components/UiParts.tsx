import { useId } from 'react';
import { Check } from 'lucide-react';

export function IrisMark({ size = 28 }: { size?: number }) {
  const id = useId();
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 36 36"
      fill="none"
      aria-hidden="true"
      className="iris-mark"
    >
      <defs>
        <linearGradient id={id} x1="4" y1="4" x2="32" y2="32" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="var(--primary)" />
          <stop offset="100%" stopColor="var(--tertiary)" />
        </linearGradient>
      </defs>
      <rect width="36" height="36" rx="12" fill={`url(#${id})`} fillOpacity="0.14" />
      <ellipse
        cx="18"
        cy="18"
        rx="11"
        ry="5.4"
        stroke="var(--primary)"
        strokeWidth="2"
        transform="rotate(-32 18 18)"
      />
      <ellipse
        cx="18"
        cy="18"
        rx="11"
        ry="5.4"
        stroke="var(--tertiary)"
        strokeWidth="2"
        strokeOpacity="0.82"
        transform="rotate(32 18 18)"
      />
      <circle cx="18" cy="18" r="3.4" fill="var(--primary)" />
    </svg>
  );
}

interface SwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  ariaLabel: string;
}

export function Switch({ checked, onChange, disabled = false, ariaLabel }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      className={checked ? 'm3-switch is-on' : 'm3-switch'}
      onClick={() => onChange(!checked)}
    >
      <span className="m3-switch-thumb">{checked ? <Check size={12} strokeWidth={3} /> : null}</span>
    </button>
  );
}

interface SegmentedOption<T extends string> {
  value: T;
  label: string;
}

interface SegmentedProps<T extends string> {
  value: T;
  options: readonly SegmentedOption<T>[];
  onChange: (next: T) => void;
  ariaLabel: string;
}

export function Segmented<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
}: SegmentedProps<T>) {
  return (
    <div className="m3-segmented" role="radiogroup" aria-label={ariaLabel}>
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role="radio"
            aria-checked={active}
            className={active ? 'm3-seg-btn is-active' : 'm3-seg-btn'}
            onClick={() => onChange(opt.value)}
          >
            {active ? <Check size={14} strokeWidth={2.5} /> : null}
            <span>{opt.label}</span>
          </button>
        );
      })}
    </div>
  );
}
