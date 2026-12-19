/**
 * Custom geometric Iris flower brand emblem unique to IrisDesk.
 */
interface IrisMarkProps {
  size?: number;
}

export function IrisMark({ size = 30 }: IrisMarkProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 36 36"
      fill="none"
      aria-hidden="true"
      focusable="false"
    >
      <rect width="36" height="36" rx="11" fill="var(--md-primary)" />
      <path
        d="M18 6.5C21.2 11.4 21.3 15.8 18 19.6C14.7 15.8 14.8 11.4 18 6.5Z"
        fill="var(--md-on-primary)"
      />
      <path
        d="M7.6 15.7C12.7 14.7 16.5 16.7 17.8 20.9C13.3 21.8 9.6 19.8 7.6 15.7Z"
        fill="#dcecff"
      />
      <path
        d="M28.4 15.7C23.3 14.7 19.5 16.7 18.2 20.9C22.7 21.8 26.4 19.8 28.4 15.7Z"
        fill="#ffdfeb"
      />
      <path
        d="M18 20.4C19.6 22.8 19.6 25.8 18 28.5C16.4 25.8 16.4 22.8 18 20.4Z"
        fill="var(--md-on-primary)"
        opacity="0.92"
      />
    </svg>
  );
}
