import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { levelPosition, nearestIndex, ratioFromClientX } from '../lib/effort';
import { Icon } from './Icons';

export const EFFORT_LABEL: Record<string, string> = {
  minimal: '极低',
  low: '低',
  medium: '中',
  high: '高',
  xhigh: '极高',
  ultra: '超高',
  max: '最大',
};

interface Props {
  levels: string[];
  value: string;
  modelLabel: string;
  onChange: (e: string) => void;
}

export function EffortControl({ levels, value, modelLabel, onChange }: Props) {
  const [open, setOpen] = useState(false);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const [drag, setDrag] = useState<number | null>(null);
  const moved = useRef(false);
  const chip = useRef<HTMLButtonElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const track = useRef<HTMLDivElement>(null);

  const n = levels.length;
  const idx = levels.indexOf(value);
  const dragging = drag !== null;
  const liveIdx = dragging ? nearestIndex(drag, n) : idx;
  const livePos = dragging ? drag * 100 : idx < 0 ? 0 : levelPosition(idx, n);
  const activeMode = dragging || idx >= 0;
  const label = liveIdx < 0 ? '默认' : (EFFORT_LABEL[levels[liveIdx]] ?? levels[liveIdx]);

  useEffect(() => {
    if (!open) return;
    const update = () => setRect(chip.current?.getBoundingClientRect() ?? null);
    update();
    window.addEventListener('resize', update);
    window.addEventListener('scroll', update, true);
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (card.current?.contains(t) || chip.current?.contains(t)) return;
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('resize', update);
      window.removeEventListener('scroll', update, true);
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const ratioAt = (clientX: number) => {
    const el = track.current;
    if (!el) return 0;
    return ratioFromClientX(clientX, el.getBoundingClientRect());
  };

  const W = 288;
  const estH = 128;
  let style: React.CSSProperties = { width: W };
  if (rect) {
    let left = rect.right - W;
    left = Math.min(Math.max(10, left), window.innerWidth - W - 10);
    const spaceBelow = window.innerHeight - rect.bottom - 10;
    if (spaceBelow >= estH || spaceBelow >= rect.top) {
      style = { ...style, left, top: rect.bottom + 6 };
    } else {
      style = { ...style, left, bottom: window.innerHeight - rect.top + 6 };
    }
  }

  return (
    <>
      <button
        type="button"
        ref={chip}
        className={`eff-chip ${open ? 'open' : ''} ${idx >= 0 ? 'on' : ''}`}
        onClick={() => setOpen((o) => !o)}
        title="调整推理强度"
      >
        <span>推理 · {label}</span>
      </button>

      {open && rect
        ? createPortal(
            <div className="eff-card popover-surface" ref={card} style={style}>
              <div className="eff-head">
                <div className="eff-title">
                  <b>推理强度 · {label}</b>
                  <span>{modelLabel}</span>
                </div>
                <button
                  type="button"
                  className="eff-reset"
                  onClick={() => onChange('')}
                  title="恢复默认（不发送 reasoning_effort）"
                >
                  <Icon name="refresh" />
                  默认
                </button>
              </div>

              <div
                className={`eff-track ${dragging ? 'dragging' : ''}`}
                ref={track}
                role="slider"
                tabIndex={0}
                aria-valuemin={0}
                aria-valuemax={Math.max(0, n - 1)}
                aria-valuenow={Math.max(0, idx)}
                aria-label="推理强度"
                onPointerDown={(e) => {
                  e.currentTarget.setPointerCapture(e.pointerId);
                  moved.current = false;
                  setDrag(ratioAt(e.clientX));
                }}
                onPointerMove={(e) => {
                  if (drag === null) return;
                  const r = ratioAt(e.clientX);
                  if (Math.abs(r - drag) > 0.006) moved.current = true;
                  setDrag(r);
                }}
                onPointerUp={(e) => {
                  if (drag === null) return;
                  const r = ratioAt(e.clientX);
                  setDrag(null);
                  const lv = levels[nearestIndex(r, n)];
                  onChange(!moved.current && lv === value ? '' : lv);
                }}
                onPointerCancel={() => setDrag(null)}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowRight') {
                    e.preventDefault();
                    onChange(levels[Math.min(n - 1, Math.max(0, idx) + 1)]);
                  } else if (e.key === 'ArrowLeft') {
                    e.preventDefault();
                    if (idx <= 0) onChange('');
                    else onChange(levels[idx - 1]);
                  }
                }}
              >
                <div className="eff-rail" />
                <div className="eff-fill" style={{ width: activeMode ? `${livePos}%` : '0%' }} />
                {levels.map((lv, i) => (
                  <span
                    key={lv}
                    className={`eff-tick ${activeMode && i <= liveIdx ? 'on' : ''}`}
                    style={{ left: `${levelPosition(i, n)}%` }}
                  />
                ))}
                <div
                  className={`eff-knob ${activeMode ? 'on' : ''}`}
                  style={{ left: `${livePos}%` }}
                />
              </div>

              <div className="eff-labels">
                {levels.map((lv, i) => (
                  <button
                    key={lv}
                    type="button"
                    className={i === liveIdx ? 'on' : ''}
                    style={{ left: `${levelPosition(i, n)}%` }}
                    onClick={() => onChange(lv === value ? '' : lv)}
                  >
                    {EFFORT_LABEL[lv] ?? lv}
                  </button>
                ))}
              </div>
            </div>,
            document.body,
          )
        : null}
    </>
  );
}
