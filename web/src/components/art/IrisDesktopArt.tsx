import type { Phase } from '../../api/backend';

interface IrisDesktopArtProps {
  phase: Phase;
}

/**
 * Original fine line-art desktop computer illustration unique to IrisDesk.
 * Reflects connection phase calmly without distracting motion.
 */
export function IrisDesktopArt({ phase }: IrisDesktopArtProps) {
  const isLive = phase === 'streaming';
  const isBusy =
    phase === 'starting' ||
    phase === 'waiting' ||
    phase === 'connecting' ||
    phase === 'approval';

  return (
    <svg
      className="hero-art"
      viewBox="0 0 248 128"
      fill="none"
      role="img"
      aria-label="IrisDesk 远程桌面线稿插画"
    >
      {/* Soft iris petal halo behind monitor */}
      <ellipse cx="144" cy="64" rx="76" ry="44" fill="var(--iris-art-pink)" opacity="0.52" />
      <ellipse cx="76" cy="54" rx="46" ry="30" fill="var(--iris-art-blue)" opacity="0.65" />

      {/* Decorative iris petal curves behind frame */}
      <path
        d="M204 22C222 36 226 58 212 76C194 64 190 40 204 22Z"
        fill="var(--iris-art-pink)"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.25"
        strokeLinejoin="round"
      />
      <path
        d="M36 86C52 72 72 72 84 86C68 100 48 100 36 86Z"
        fill="var(--iris-art-blue)"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.2"
        strokeLinejoin="round"
      />

      {/* Primary desktop monitor chassis */}
      <rect
        x="76"
        y="18"
        width="124"
        height="80"
        rx="12"
        fill="var(--iris-art-screen)"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.6"
      />
      {/* Top window chrome dots inside screen */}
      <circle cx="90" cy="30" r="2.2" fill="var(--iris-art-stroke)" opacity="0.7" />
      <circle cx="98" cy="30" r="2.2" fill="var(--iris-art-muted)" />
      <circle cx="106" cy="30" r="2.2" fill="var(--iris-art-pink)" stroke="var(--iris-art-stroke)" strokeWidth="0.8" />
      <line
        x1="86"
        y1="38"
        x2="190"
        y2="38"
        stroke="var(--iris-art-muted)"
        strokeWidth="1"
        opacity="0.55"
      />

      {/* Inner screen line-art: Iris petal window & calm workspace lines */}
      <rect
        x="90"
        y="46"
        width="54"
        height="38"
        rx="7"
        fill="var(--iris-art-blue)"
        fillOpacity="0.48"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.25"
      />
      <path
        d="M117 53C121 59 121 65 117 70C113 65 113 59 117 53Z"
        fill="var(--iris-art-stroke)"
        opacity="0.72"
      />
      <path
        d="M105 64C111 63 115 66 117 71C111 72 107 69 105 64Z"
        fill="var(--iris-art-pink)"
        stroke="var(--iris-art-stroke)"
        strokeWidth="0.9"
      />
      <path
        d="M129 64C123 63 119 66 117 71C123 72 127 69 129 64Z"
        fill="var(--iris-art-screen)"
        stroke="var(--iris-art-stroke)"
        strokeWidth="0.9"
      />

      {/* Right side minimal UI cards inside screen */}
      <rect
        x="151"
        y="46"
        width="36"
        height="16"
        rx="5"
        fill="var(--iris-art-pink)"
        fillOpacity="0.65"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.15"
      />
      <line
        x1="156"
        y1="70"
        x2="184"
        y2="70"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.3"
        strokeLinecap="round"
        opacity="0.6"
      />
      <line
        x1="156"
        y1="77"
        x2="176"
        y2="77"
        stroke="var(--iris-art-muted)"
        strokeWidth="1.3"
        strokeLinecap="round"
      />

      {/* Monitor stand & minimal desk baseline */}
      <path
        d="M128 98L124 112H152L148 98"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
      <line
        x1="108"
        y1="112"
        x2="168"
        y2="112"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <line
        x1="28"
        y1="117"
        x2="220"
        y2="117"
        stroke="var(--iris-art-muted)"
        strokeWidth="1"
        strokeDasharray="3 5"
        opacity="0.65"
      />

      {/* Secondary floating remote node card + encrypted arc */}
      <rect
        x="18"
        y="30"
        width="44"
        height="34"
        rx="8"
        fill="var(--iris-art-screen)"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.4"
      />
      <line
        x1="26"
        y1="42"
        x2="52"
        y2="42"
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.3"
        strokeLinecap="round"
      />
      <line
        x1="26"
        y1="50"
        x2="44"
        y2="50"
        stroke="var(--iris-art-muted)"
        strokeWidth="1.3"
        strokeLinecap="round"
      />

      {/* Peer link arc */}
      <path
        d="M62 46C69 40 73 40 76 45"
        stroke={isLive ? 'var(--md-success)' : 'var(--md-primary)'}
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeDasharray={isBusy ? '3 3' : undefined}
      />
      <circle
        cx="69"
        cy="42"
        r="3.2"
        fill={isLive ? 'var(--md-success)' : isBusy ? 'var(--md-primary)' : 'var(--iris-art-pink)'}
        stroke="var(--iris-art-stroke)"
        strokeWidth="1.1"
      />

      {/* Minimal sparkle accent */}
      <path
        d="M214 90L216 95L221 97L216 99L214 104L212 99L207 97L212 95L214 90Z"
        fill="var(--md-primary)"
        opacity="0.55"
      />
    </svg>
  );
}
