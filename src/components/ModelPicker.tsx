import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import type { ModelInfo } from '../types';
import { Icon } from './Icons';

interface Props {
  value: string;
  models: ModelInfo[];
  onChange: (id: string) => void;
  /** 紧凑模式：用于聊天面板标题栏 */
  compact?: boolean;
  disabled?: boolean;
}

function ctxText(n: number) {
  if (!n) return '';
  if (n >= 1_000_000) return `${Math.round(n / 1_000_000)}M`;
  if (n >= 1000) return `${Math.round(n / 1000)}K`;
  return String(n);
}

export function ModelPicker({ value, models, onChange, compact, disabled }: Props) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState('');
  const [active, setActive] = useState(0);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);

  const current = models.find((m) => m.id === value);
  const label = current?.label ?? (value || '自动选择模型');

  const list = useMemo(() => {
    const k = q.trim().toLowerCase();
    if (!k) return models;
    return models.filter(
      (m) => m.label.toLowerCase().includes(k) || m.id.toLowerCase().includes(k),
    );
  }, [models, q]);

  useEffect(() => {
    if (!open) return;
    setQ('');
    setActive(0);
    const t = window.setTimeout(() => input.current?.focus(), 30);
    return () => window.clearTimeout(t);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const update = () => setRect(trigger.current?.getBoundingClientRect() ?? null);
    update();
    window.addEventListener('resize', update);
    window.addEventListener('scroll', update, true);
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (pop.current?.contains(t) || trigger.current?.contains(t)) return;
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

  const width = compact ? 330 : 400;
  let style: React.CSSProperties = { width };
  if (rect) {
    const below = window.innerHeight - rect.bottom - 12;
    let left = compact ? rect.right - width : rect.left;
    left = Math.min(Math.max(8, left), window.innerWidth - width - 8);
    if (below >= 260 || below >= rect.top) {
      style = { ...style, top: rect.bottom + 6, left };
    } else {
      style = { ...style, bottom: window.innerHeight - rect.top + 6, left };
    }
  }

  const choose = (id: string) => {
    onChange(id);
    setOpen(false);
  };

  return (
    <>
      <button
        ref={trigger}
        className={`mp-trigger ${compact ? 'compact' : ''} ${open ? 'open' : ''}`}
        disabled={disabled}
        onClick={() => setOpen((o) => !o)}
        title="切换模型"
      >
        <span className="mp-label">{label}</span>
        <Icon name="chev" className="mp-chev" />
      </button>

      {open && rect
        ? createPortal(
            <div className="mp-pop popover-surface" ref={pop} style={style}>
              <div className="mp-search">
                <Icon name="search" />
                <input
                  ref={input}
                  value={q}
                  placeholder="搜索模型名或供应商"
                  onChange={(e) => {
                    setQ(e.target.value);
                    setActive(0);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'ArrowDown') {
                      e.preventDefault();
                      setActive((a) => Math.min(a + 1, list.length));
                    } else if (e.key === 'ArrowUp') {
                      e.preventDefault();
                      setActive((a) => Math.max(a - 1, 0));
                    } else if (e.key === 'Enter') {
                      e.preventDefault();
                      const m = list[active - 1];
                      choose(m ? m.id : '');
                    }
                  }}
                />
              </div>

              <div className="mp-list">
                <button
                  className={`mp-item ${active === 0 ? 'on' : ''} ${!value ? 'sel' : ''}`}
                  onMouseEnter={() => setActive(0)}
                  onClick={() => choose('')}
                >
                  <div className="mp-main">
                    <b>自动选择</b>
                    <span>优先挑支持工具调用的模型</span>
                  </div>
                  {!value ? <Icon name="check" className="mp-check" /> : null}
                </button>

                {list.map((m, i) => (
                  <button
                    key={m.id}
                    className={`mp-item ${active === i + 1 ? 'on' : ''} ${value === m.id ? 'sel' : ''}`}
                    onMouseEnter={() => setActive(i + 1)}
                    onClick={() => choose(m.id)}
                  >
                    <div className="mp-main">
                      <b>{m.label}</b>
                      <span>{m.id}</span>
                    </div>
                    <div className="mp-badges">
                      {m.reasoning ? <em className="rsn">推理</em> : null}
                      {m.tools ? <em className="tool">工具</em> : null}
                      {m.context ? <em>{ctxText(m.context)}</em> : null}
                    </div>
                    {value === m.id ? <Icon name="check" className="mp-check" /> : null}
                  </button>
                ))}

                {list.length === 0 ? <div className="mp-empty">没有匹配的模型</div> : null}
              </div>

            </div>,
            document.body,
          )
        : null}
    </>
  );
}
