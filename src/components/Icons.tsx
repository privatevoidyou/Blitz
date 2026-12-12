import { useId } from 'react';

const P: Record<string, string[]> = {
  droplet: ['M12 2.8c-4.5 5.4-7 9-7 12.2a7 7 0 0014 0c0-3.2-2.5-6.8-7-12.2z'],
  trash: ['M4 7h16', 'M9 7V5h6v2', 'M6.5 7l1 12.5h9l1-12.5', 'M10 11v5', 'M14 11v5'],
  sys: ['M4 5h16v10H4z', 'M9 19h6', 'M12 15v4'],
  app: ['M5 5h6v6H5z', 'M13 5h6v6h-6z', 'M5 13h6v6H5z', 'M13 13h6v6h-6z'],
  reg: ['M5 4h10l4 4v12H5z', 'M9 12h6', 'M9 16h4'],
  lnk: ['M10 14a4 4 0 006 0l2-2a4 4 0 00-6-6l-1 1', 'M14 10a4 4 0 00-6 0l-2 2a4 4 0 006 6l1-1'],
  move: ['M3 8h6l2 2h10v9H3z', 'M9 14h6', 'M13 12l2 2-2 2'],
  big: ['M4 19V9', 'M10 19V5', 'M16 19v-7', 'M22 19H2'],
  dup: ['M8 8h11v11H8z', 'M5 16H4a1 1 0 01-1-1V4a1 1 0 011-1h11a1 1 0 011 1v1'],
  startup: ['M12 2v8', 'M6.4 5.6a8 8 0 1011.2 0'],
  archive: ['M3 6h18v4H3z', 'M5 10v9h14v-9', 'M10 14h4'],
  treemap: ['M3 4h11v9H3z', 'M14 4h7v5h-7z', 'M14 9h7v11h-7z', 'M3 13h11v7H3z'],
  spark: ['M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z', 'M19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8L19 16z'],
  folder: ['M3 6h6l2 2h10v10H3z'],
  undo: ['M9 14l-4-4 4-4', 'M5 10h9a5 5 0 110 10h-3'],
  palette: ['M12 3a9 9 0 000 18h1.5a2.5 2.5 0 002.2-3.7 1.8 1.8 0 011.6-2.6H19a2 2 0 002-2A9.7 9.7 0 0012 3z', 'M7.5 10.5h.01', 'M10.5 7.5h.01', 'M14.5 7.5h.01', 'M17 10.5h.01'],
  plus: ['M12 5v14', 'M5 12h14'],
  check: ['M5 12.5l4.5 4.5L19 7.5'],
  ask: ['M12 17h.01', 'M9.5 9a2.5 2.5 0 115 0c0 2-2.5 2-2.5 4', 'M12 3a9 9 0 100 18 9 9 0 000-18z'],
  chev: ['M6 9l6 6 6-6'],
  file: ['M6 3h8l4 4v14H6z', 'M14 3v4h4'],
  gear: ['M12 15.5a3.5 3.5 0 100-7 3.5 3.5 0 000 7z', 'M19.4 15a1.6 1.6 0 00.3 1.8l.1.1a2 2 0 11-2.8 2.8l-.1-.1a1.6 1.6 0 00-2.7 1.1V21a2 2 0 11-4 0v-.1a1.6 1.6 0 00-2.7-1.1l-.1.1a2 2 0 11-2.8-2.8l.1-.1A1.6 1.6 0 004.6 15H4.5a2 2 0 110-4h.1A1.6 1.6 0 005.7 8.2l-.1-.1a2 2 0 112.8-2.8l.1.1a1.6 1.6 0 002.7-1.1V4a2 2 0 114 0v.1a1.6 1.6 0 002.7 1.1l.1-.1a2 2 0 112.8 2.8l-.1.1a1.6 1.6 0 001.1 2.7h.1a2 2 0 110 4h-.1a1.6 1.6 0 00-1.5 1z'],
  refresh: ['M20 12a8 8 0 11-2.6-5.9', 'M20 4v5h-5'],
  send: ['M5 12h13', 'M13 6l6 6-6 6'],
  warn: ['M12 4l9 16H3z', 'M12 10v4', 'M12 17h.01'],
  close: ['M6 6l12 12', 'M18 6L6 18'],
  back: ['M15 6l-6 6 6 6'],
  bolt: ['M13 3L5 14h6l-1 7 8-11h-6l1-7z'],
  search: ['M11 19a8 8 0 100-16 8 8 0 000 16z', 'M21 21l-4.3-4.3'],
  shield: ['M12 3l8 3v6c0 5-3.4 8.3-8 9-4.6-.7-8-4-8-9V6z'],
  plug: ['M9 3v6', 'M15 3v6', 'M6 9h12v3a6 6 0 01-12 0z', 'M12 18v3'],
  harddrive: ['M4 13l2-7h12l2 7v6H4v-6z', 'M4 13h16', 'M8 16h.01', 'M11 16h.01'],
  external: ['M14 5h5v5', 'M10 14L19 5', 'M19 13v6H5V5h6'],
  pulse: ['M3 12h4l2.5-6 4 12 2.5-6H21'],
  copy: ['M9 9h10v10H9z', 'M5 15H4a1 1 0 01-1-1V4a1 1 0 011-1h10a1 1 0 011 1v1'],
  image: ['M4 5h16a1 1 0 011 1v12a1 1 0 01-1 1H4a1 1 0 01-1-1V6a1 1 0 011-1z', 'M8.5 10a1.5 1.5 0 100-.01', 'M21 15l-5-5L6 19'],
  camera: ['M4 8h3l2-3h6l2 3h3a1 1 0 011 1v9a1 1 0 01-1 1H4a1 1 0 01-1-1V9a1 1 0 011-1z', 'M12 16.5a3 3 0 100-6 3 3 0 000 6z'],
  popup: ['M4 6a2 2 0 012-2h12a2 2 0 012 2v12a2 2 0 01-2 2H6a2 2 0 01-2-2V6z', 'M12 12h6v6h-6z'],
  info: ['M12 3a9 9 0 100 18 9 9 0 000-18z', 'M12 11v5', 'M12 8h.01'],
};

export function Icon({ name, className }: { name: string; className?: string }) {
  const paths = P[name] ?? P.file;
  return (
    <svg className={className} viewBox="0 0 24 24" aria-hidden="true">
      {paths.map((d, i) => (
        <path key={i} d={d} />
      ))}
    </svg>
  );
}

/** 品牌微标（与桌面/托盘图标保持一致的黑曜玻璃 + 铂白清扫环 + 冰蓝星芒） */
export function BrandMark({ size = 18 }: { size?: number }) {
  const uid = useId().replace(/:/g, '');
  const bgId = `cl-bg-${uid}`;
  const glowId = `cl-glow-${uid}`;
  const arcId = `cl-arc-${uid}`;
  return (
    <svg
      className="tb-mark-svg"
      width={size}
      height={size}
      viewBox="0 0 32 32"
      fill="none"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={bgId} x1="4" y1="3" x2="28" y2="29" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1e2738" />
          <stop offset="100%" stopColor="#0f141e" />
        </linearGradient>
        <radialGradient id={glowId} cx="22" cy="10" r="13" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#7dd3fc" stopOpacity="0.48" />
          <stop offset="100%" stopColor="#7dd3fc" stopOpacity="0" />
        </radialGradient>
        <linearGradient id={arcId} x1="7" y1="8" x2="23" y2="25" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#ffffff" />
          <stop offset="100%" stopColor="#c7daf0" />
        </linearGradient>
      </defs>
      <rect x="1.5" y="1.5" width="29" height="29" rx="8" fill={`url(#${bgId})`} />
      <rect x="1.5" y="1.5" width="29" height="29" rx="8" fill={`url(#${glowId})`} />
      <rect
        x="2"
        y="2"
        width="28"
        height="28"
        rx="7.5"
        stroke="#ffffff"
        strokeOpacity="0.22"
        strokeWidth="1"
      />
      <path
        d="M15.8 8.7A7.5 7.5 0 1 0 22.9 17.4"
        stroke={`url(#${arcId})`}
        strokeWidth="2.9"
        strokeLinecap="round"
      />
      <path
        d="M21.5 5.8C21.7 8.4 23.1 9.8 25.7 10C23.1 10.2 21.7 11.6 21.5 14.2C21.3 11.6 19.9 10.2 17.3 10C19.9 9.8 21.3 8.4 21.5 5.8Z"
        fill="#bae6fd"
      />
    </svg>
  );
}
