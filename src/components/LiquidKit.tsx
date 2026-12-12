import type { ThemeId } from '../types';

export interface SegOption<T extends string> {
  value: T;
  label: string;
}

/** 克制的纯正磨砂分段控制器（丝滑平移滑块，无浮夸变形与反光） */
export function LiquidSegmented<T extends string>({
  options,
  value,
  onChange,
  width,
  height = 32,
}: {
  options: SegOption<T>[];
  value: T;
  onChange: (v: T) => void;
  theme?: ThemeId;
  height?: number;
  width?: number;
}) {
  const n = Math.max(1, options.length);
  const idx = Math.max(0, options.findIndex((o) => o.value === value));

  return (
    <div
      className="seg-bar"
      role="tablist"
      style={{ height, width: width ? `${width}px` : '100%' }}
    >
      <span
        className="seg-thumb"
        aria-hidden="true"
        style={{
          width: `calc((100% - 6px) / ${n})`,
          transform: `translateX(${idx * 100}%)`,
        }}
      />
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role="tab"
            aria-selected={active}
            className={`seg-btn ${active ? 'on' : ''}`}
            onClick={() => onChange(opt.value)}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/** 极简 macOS 风格磨砂开关 */
export function LiquidSwitch({
  checked,
  onChange,
  disabled = false,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  label?: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      className={`fswitch ${checked ? 'on' : ''}`}
      onClick={(e) => {
        e.stopPropagation();
        if (!disabled) onChange(!checked);
      }}
    >
      <span className="fswitch-knob" />
    </button>
  );
}

/** 克制哑光按钮（去除外发光、斜扫光与厚边果冻） */
export function LiquidButton({
  variant = 'glass',
  size = 'md',
  sheen: _sheen,
  className = '',
  children,
  ...rest
}: React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: 'primary' | 'glass' | 'jelly' | 'danger';
  size?: 'sm' | 'md';
  sheen?: boolean;
}) {
  const mapped = variant === 'jelly' ? 'primary' : variant;
  return (
    <button
      type="button"
      {...rest}
      className={`fbtn fbtn-${mapped} fbtn-${size} ${className}`}
    >
      {children}
    </button>
  );
}
