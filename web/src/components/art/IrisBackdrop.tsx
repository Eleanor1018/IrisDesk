/**
 * Atmospheric Iris flower / petal vector backdrop.
 * Pure inline SVG with theme-aware tokens, zero external assets.
 */
export function IrisBackdrop() {
  return (
    <div className="iris-backdrop" aria-hidden="true">
      <svg
        className="iris-backdrop__svg"
        viewBox="0 0 1200 840"
        preserveAspectRatio="xMidYMid slice"
        fill="none"
      >
        {/* Top-right iris blossom petals */}
        <g transform="translate(895 -40)" stroke="var(--iris-petal-stroke)" strokeWidth="1.2">
          <path
            d="M150 28C215 92 222 186 152 252C82 186 88 92 150 28Z"
            fill="var(--iris-petal-pink)"
          />
          <path
            d="M22 162C98 134 176 164 214 236C140 264 64 234 22 162Z"
            fill="var(--iris-petal-blue)"
          />
          <path
            d="M288 156C214 134 148 172 118 248C194 272 260 232 288 156Z"
            fill="var(--iris-petal-lavender)"
          />
          <path
            d="M154 228C198 286 196 364 144 414C104 358 108 282 154 228Z"
            fill="none"
            strokeDasharray="4 6"
          />
        </g>

        {/* Bottom-left delicate botanical petals */}
        <g transform="translate(-84 496)" stroke="var(--iris-petal-stroke)" strokeWidth="1.2">
          <path
            d="M160 18C220 82 222 174 156 238C96 174 98 84 160 18Z"
            fill="var(--iris-petal-lavender)"
          />
          <path
            d="M26 178C104 148 182 174 224 242C146 272 70 246 26 178Z"
            fill="var(--iris-petal-pink)"
          />
          <path
            d="M294 174C224 148 158 184 132 256C204 282 270 246 294 174Z"
            fill="var(--iris-petal-blue)"
          />
        </g>

        {/* Subtle geometric contour arc tying desktop composition together */}
        <path
          d="M-30 220C210 150 380 310 610 260C840 210 1000 320 1240 250"
          stroke="var(--iris-petal-stroke)"
          strokeWidth="1"
          strokeDasharray="6 10"
          opacity="0.7"
        />
      </svg>
    </div>
  );
}
