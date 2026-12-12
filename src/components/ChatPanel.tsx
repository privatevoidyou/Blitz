import { Fragment, useEffect, useRef, useState } from 'react';
import { api } from '../api';
import { resolveActiveProvider, useStore } from '../state/store';
import { fmtSize, type UninstallProposal } from '../types';
import { EffortControl } from './EffortControl';
import { Icon } from './Icons';
import { ModelPicker } from './ModelPicker';

const CHIPS = [
  {
    label: '深挖 C 盘能删的',
    prompt:
      '请先执行/读取垃圾扫描和 C 盘空间，再用 inspect_directory 查看 C:\\、<用户目录>\\AppData\\Local、<用户目录>\\AppData\\Roaming 和 C:\\ProgramData 中占用最大的目录，找出确实可安全重建的缓存、临时文件、日志或卸载残留，直接调用 propose_cleanup_items 加入左侧「AI 推荐」，并用简短列表说明体积和影响。',
  },
  { label: '哪些放心删', prompt: '哪些可以放心删？请先查看扫描结果，直接说明并把推荐项加入左侧「AI 推荐」。' },
  { label: 'C 盘为啥满了', prompt: '请用 disk_usage 和 inspect_directory 查一下 C 盘为什么这么满，区分可直接清的缓存和需要搬家/卸载的软件。' },
  { label: '哪些启动项可关', prompt: '哪些开机启动项可以安全关闭？' },
];

const TOOL_NAME: Record<string, string> = {
  get_scan_summary: '扫描摘要',
  inspect_directory: '查看目录占用',
  get_item_detail: '条目详情',
  list_installed_apps: '已装软件',
  disk_usage: '磁盘占用',
  list_startup_items: '启动项',
  list_move_records: '搬家台账',
  propose_cleanup_items: '加入推荐',
  propose_uninstall_apps: '核对卸载入口',
  cli_snapshot: '采集本机热点',
  codex_cli: 'Codex 只读分析',
  claude_cli: 'Claude 只读分析',
};

const PATH_RE = /(?:[A-Za-z]:\\|<用户目录>\\|%[A-Za-z0-9_]+%\\)/;

function renderInlineMarkdown(text: string) {
  const parts = text.split(/(\[[^\]\n]+\]\(https?:\/\/[^\s)]+\)|\*\*[^*\n]+\*\*|`[^`\n]+`)/g);
  return parts.map((part, i) => {
    const lm = part.match(/^\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)$/);
    if (lm) {
      const [, label, href] = lm;
      return (
        <button
          key={i}
          type="button"
          className="msg-link"
          title={href}
          onClick={() => {
            api.openExternalUrl(href).catch((e) => useStore.getState().toast_(String(e)));
          }}
        >
          {label}
          <Icon name="external" />
        </button>
      );
    }
    if (part.startsWith('**') && part.endsWith('**') && part.length > 4) {
      return <strong key={i}>{part.slice(2, -2)}</strong>;
    }
    if (part.startsWith('`') && part.endsWith('`') && part.length > 2) {
      return (
        <code key={i} className="msg-code">
          {part.slice(1, -1)}
        </code>
      );
    }
    return part;
  });
}

function splitTableRow(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split('|')
    .map((c) => c.trim());
}

function isTableDivider(line: string): boolean {
  const t = line.trim();
  return t.includes('|') && /^\|?[\s:|\-]+\|?$/.test(t) && t.includes('-');
}

function renderMarkdown(text: string) {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const nodes: React.ReactNode[] = [];
  let i = 0;

  while (i < lines.length) {
    const raw = lines[i];
    const trimmed = raw.trim();
    if (!trimmed) {
      i++;
      continue;
    }

    // Markdown 表格
    if (trimmed.includes('|') && i + 1 < lines.length && isTableDivider(lines[i + 1])) {
      const headers = splitTableRow(trimmed);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].trim().includes('|') && lines[i].trim().length > 1) {
        rows.push(splitTableRow(lines[i]));
        i++;
      }
      nodes.push(
        <div className="msg-table-wrap" key={`t_${i}`}>
          <table className="msg-table">
            <thead>
              <tr>
                {headers.map((h, hi) => (
                  <th key={hi}>{renderInlineMarkdown(h)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((r, ri) => (
                <tr key={ri}>
                  {headers.map((_, ci) => (
                    <td key={ci}>{renderInlineMarkdown(r[ci] ?? '')}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      continue;
    }

    // 标题
    const hm = trimmed.match(/^#{1,4}\s+(.+)$/);
    if (hm) {
      nodes.push(
        <div className="msg-h" key={`h_${i}`}>
          {renderInlineMarkdown(hm[1])}
        </div>,
      );
      i++;
      continue;
    }

    // 无序列表
    if (/^[-*•]\s+/.test(trimmed)) {
      const items: string[] = [];
      while (i < lines.length && /^[-*•]\s+/.test(lines[i].trim())) {
        items.push(lines[i].trim().replace(/^[-*•]\s+/, ''));
        i++;
      }
      nodes.push(
        <ul className="msg-ul" key={`u_${i}`}>
          {items.map((it, ii) => (
            <li key={ii}>{renderInlineMarkdown(it)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    // 普通段落
    const para: string[] = [];
    while (i < lines.length) {
      const t = lines[i].trim();
      if (
        !t ||
        /^#{1,4}\s+/.test(t) ||
        /^[-*•]\s+/.test(t) ||
        (t.includes('|') && i + 1 < lines.length && isTableDivider(lines[i + 1]))
      ) {
        break;
      }
      para.push(lines[i]);
      i++;
    }
    nodes.push(
      <p className="msg-p" key={`p_${i}`}>
        {para.map((pl, pi) => (
          <Fragment key={pi}>
            {pi > 0 ? <br /> : null}
            {renderInlineMarkdown(pl)}
          </Fragment>
        ))}
      </p>,
    );
  }

  return nodes;
}

const MAX_IMAGES = 4;
const MAX_RAW_FILE_BYTES = 20 * 1024 * 1024;
const MAX_IMG_EDGE = 1600;
const ALLOWED_MIMES = new Set(['image/png', 'image/jpeg', 'image/webp', 'image/gif']);

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') resolve(reader.result);
      else reject(new Error('读取图片失败'));
    };
    reader.onerror = () => reject(new Error('读取图片失败'));
    reader.readAsDataURL(file);
  });
}

async function prepareImageFile(file: File): Promise<string> {
  const mime = (file.type || '').toLowerCase();
  if (!mime.startsWith('image/')) {
    throw new Error('仅支持 PNG、JPG、WEBP 或 GIF 图片');
  }
  if (file.size > MAX_RAW_FILE_BYTES) {
    throw new Error('图片过大（超过 20 MB），请截取需要分析的区域后再发');
  }
  const url = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error('无法解析该图片文件'));
      el.src = url;
    });
    const w = img.naturalWidth || img.width;
    const h = img.naturalHeight || img.height;
    if (w <= 0 || h <= 0) {
      throw new Error('图片尺寸无效');
    }
    const maxSide = Math.max(w, h);
    if (ALLOWED_MIMES.has(mime) && maxSide <= MAX_IMG_EDGE && file.size <= 900 * 1024) {
      return await readFileAsDataUrl(file);
    }
    const scale = maxSide > MAX_IMG_EDGE ? MAX_IMG_EDGE / maxSide : 1;
    const cw = Math.max(1, Math.round(w * scale));
    const ch = Math.max(1, Math.round(h * scale));
    const canvas = document.createElement('canvas');
    canvas.width = cw;
    canvas.height = ch;
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      return await readFileAsDataUrl(file);
    }
    ctx.drawImage(img, 0, 0, cw, ch);
    // 优先保留无损 PNG 以保证截图文字与路径清晰；体积偏大时自动转高质量 JPEG
    const png = canvas.toDataURL('image/png');
    if (png.length <= 1_900_000) {
      return png;
    }
    const jpg = canvas.toDataURL('image/jpeg', 0.86);
    if (jpg.length <= 5_400_000) {
      return jpg;
    }
    return canvas.toDataURL('image/jpeg', 0.72);
  } finally {
    URL.revokeObjectURL(url);
  }
}

export function ChatPanel() {
  const {
    chat,
    scan,
    sending,
    extractingMsgId,
    activeTool,
    settings,
    agents,
    models,
    sendChat,
    clearChat,
    extractProposalsForMessage,
    setModel,
    setEffort,
    setCat,
    showSettings,
    toast_,
  } = useStore();
  const [text, setText] = useState('');
  const [images, setImages] = useState<string[]>([]);
  const [dragOver, setDragOver] = useState(false);
  const [previewImg, setPreviewImg] = useState<string | null>(null);
  const [confirmUninstKey, setConfirmUninstKey] = useState<string | null>(null);
  const [busyUninstKey, setBusyUninstKey] = useState<string | null>(null);
  const [launchedUninst, setLaunchedUninst] = useState<Record<string, boolean>>({});
  const [dragging, setDragging] = useState(false);

  const launchSuggestedUninstall = async (rowKey: string, u: UninstallProposal) => {
    if (busyUninstKey) return;
    if (!u.canUninstall) {
      try {
        await navigator.clipboard.writeText(u.name);
      } catch {
        /* ignore */
      }
      api
        .openSystemTool('installed_apps')
        .then(() => toast_(`已复制「${u.name}」，在系统应用页粘贴搜索即可卸载`))
        .catch((e) => toast_(String(e)));
      return;
    }
    setBusyUninstKey(rowKey);
    try {
      const msg = await api.uninstallApp(u.appId);
      setConfirmUninstKey(null);
      setLaunchedUninst((prev) => ({ ...prev, [rowKey]: true }));
      toast_(msg);
      void useStore.getState().refreshAppsAndMoves();
    } catch (e) {
      toast_(String(e));
    } finally {
      setBusyUninstKey(null);
    }
  };
  const end = useRef<HTMLDivElement>(null);
  const taRef = useRef<HTMLTextAreaElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (!previewImg) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setPreviewImg(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [previewImg]);

  const addImageFiles = async (rawFiles: File[]) => {
    const imgFiles = rawFiles.filter((f) => (f.type || '').toLowerCase().startsWith('image/'));
    if (imgFiles.length === 0) {
      if (rawFiles.length > 0) {
        toast_('仅支持附加 PNG / JPG / WebP / GIF 图片截图');
      }
      return;
    }
    const remain = MAX_IMAGES - images.length;
    if (remain <= 0) {
      toast_(`单条消息最多附加 ${MAX_IMAGES} 张截图`);
      return;
    }
    const picked = imgFiles.slice(0, remain);
    if (imgFiles.length > remain) {
      toast_(`单条消息最多附加 ${MAX_IMAGES} 张截图，已自动取前 ${remain} 张`);
    }
    const nextUrls: string[] = [];
    let firstErr = '';
    for (const f of picked) {
      try {
        nextUrls.push(await prepareImageFile(f));
      } catch (err) {
        if (!firstErr) firstErr = err instanceof Error ? err.message : String(err);
      }
    }
    if (nextUrls.length > 0) {
      setImages((prev) => [...prev, ...nextUrls].slice(0, MAX_IMAGES));
    }
    if (firstErr) {
      toast_(firstErr);
    }
  };

  useEffect(() => {
    const applyClamped = () => {
      const maxW = Math.min(580, Math.max(300, window.innerWidth - 560));
      try {
        const saved = Number(window.localStorage.getItem('cleaner.chatWidth'));
        if (Number.isFinite(saved) && saved >= 300) {
          const clamped = Math.round(Math.min(maxW, Math.max(300, saved)));
          document.documentElement.style.setProperty('--chat-w', `${clamped}px`);
        }
      } catch {
        /* ignore */
      }
    };
    applyClamped();
    window.addEventListener('resize', applyClamped);
    return () => {
      window.removeEventListener('resize', applyClamped);
      dragCleanupRef.current?.();
    };
  }, []);

  useEffect(() => {
    const el = taRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(180, Math.max(46, el.scrollHeight))}px`;
  }, [text]);

  const startResize = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    dragCleanupRef.current?.();
    const startX = e.clientX;
    const aside = e.currentTarget.parentElement as HTMLElement | null;
    const startW = aside ? aside.getBoundingClientRect().width : 376;
    setDragging(true);
    const onMove = (ev: PointerEvent) => {
      const maxW = Math.min(580, Math.max(300, window.innerWidth - 560));
      const next = Math.round(Math.min(maxW, Math.max(300, startW + (startX - ev.clientX))));
      document.documentElement.style.setProperty('--chat-w', `${next}px`);
    };
    const finish = () => {
      setDragging(false);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      dragCleanupRef.current = null;
      try {
        const cur = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--chat-w'));
        if (Number.isFinite(cur)) window.localStorage.setItem('cleaner.chatWidth', String(Math.round(cur)));
      } catch {
        /* ignore */
      }
    };
    dragCleanupRef.current = finish;
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
  };

  const lastLen = chat[chat.length - 1]?.content.length ?? 0;
  useEffect(() => {
    end.current?.scrollIntoView({ behavior: sending ? 'auto' : 'smooth', block: 'end' });
  }, [chat.length, lastLen, sending]);

  const active = resolveActiveProvider(settings, agents);
  const showModelBar = active.kind === 'http' && (models.length > 0 || active.id === 'custom');

  const curModel = settings?.model
    ? models.find((m) => m.id === settings.model)
    : (models.find((m) => m.reasoning && m.reasoningLevels.length > 0) ?? models[0]);
  const canEffort = !!curModel && curModel.reasoning && curModel.reasoningLevels.length > 0;

  const connLabel =
    active.id === 'offline'
      ? '已离线'
      : active.connected
        ? `已连 · ${active.label}`
        : '未连接';

  const canSend = !sending && (text.trim().length > 0 || images.length > 0);

  const send = () => {
    const t = text.trim();
    if ((!t && images.length === 0) || sending) return;
    const pending = images;
    setText('');
    setImages([]);
    sendChat(t, pending);
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const items = Array.from(e.clipboardData?.items ?? []);
    const files: File[] = [];
    for (const it of items) {
      if (it.kind === 'file' && it.type.toLowerCase().startsWith('image/')) {
        const f = it.getAsFile();
        if (f) files.push(f);
      }
    }
    if (files.length === 0) return;
    const plain = e.clipboardData?.getData('text/plain') ?? '';
    if (!plain.trim()) {
      e.preventDefault();
    }
    void addImageFiles(files);
  };

  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setDragOver(false);
    const files = Array.from(e.dataTransfer?.files ?? []);
    if (files.length > 0) {
      void addImageFiles(files);
    }
  };

  return (
    <aside className={`chat ${dragging ? 'resizing' : ''}`} aria-label="AI 清理顾问">
      <div
        className="chat-resizer"
        onPointerDown={startResize}
        title="拖动调整对话框宽度"
        aria-hidden="true"
      />
      <div className="chat-head">
        <div className="chat-top">
          <div className="chat-title">
            <span>AI 助手</span>
            <em className="ro-tag">仅提建议</em>
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            {chat.length > 1 && !sending ? (
              <button
                type="button"
                className="link-btn"
                onClick={() => {
                  setImages([]);
                  clearChat();
                }}
                title="清空当前对话记录"
              >
                清空
              </button>
            ) : null}
            <button
              type="button"
              className={`conn-txt conn-btn ${active.connected ? 'on' : ''}`}
              onClick={() => showSettings(true, 'agent')}
              title={
                active.connected
                  ? `当前使用 ${active.label}（点击切换 AI 来源）`
                  : '点击前往设置选择 Codex / Claude / Ollama 或自定义接口'
              }
            >
              {connLabel}
            </button>
          </div>
        </div>

        {showModelBar ? (
          <div className="chat-controls">
            <ModelPicker
              compact
              value={settings?.model ?? ''}
              models={models}
              onChange={(id) => setModel(id)}
            />
            {canEffort ? (
              <EffortControl
                levels={curModel!.reasoningLevels}
                value={settings?.reasoningEffort ?? ''}
                modelLabel={curModel!.label}
                onChange={(e) => setEffort(e)}
              />
            ) : null}
          </div>
        ) : null}
      </div>

      <div className="msgs">
        {chat.map((m) => {
          const uniqueTools = m.tools ? Array.from(new Set(m.tools)) : [];
          const props = m.proposals ?? [];
          const hasProposals = props.length > 0;
          const propTotalMb = props.reduce((s, p) => s + p.mb, 0);
          const uninsts = m.uninstallProposals ?? [];
          const canExtract =
            m.id !== 'welcome' &&
            m.role === 'ai' &&
            !m.streaming &&
            !m.error &&
            PATH_RE.test(m.content) &&
            active.connected;
          const isExtracting = extractingMsgId === m.id;
          return (
            <div key={m.id} className={`msg ${m.role} ${m.error ? 'err' : ''}`}>
              {uniqueTools.length > 0 ? (
                <div className="tools">
                  {uniqueTools.map((t) => (
                    <span key={t} className={m.streaming && activeTool === t ? 'live' : ''}>
                      {TOOL_NAME[t] ?? t}
                    </span>
                  ))}
                </div>
              ) : null}
              {m.images && m.images.length > 0 ? (
                <div className="msg-imgs">
                  {m.images.map((src, idx) => (
                    <button
                      key={idx}
                      type="button"
                      className="msg-thumb"
                      onClick={() => setPreviewImg(src)}
                      title="点击查看大图"
                    >
                      <img src={src} alt={`截图 ${idx + 1}`} />
                    </button>
                  ))}
                </div>
              ) : null}
              <div className="msg-body">
                {m.role === 'ai' ? renderMarkdown(m.content) : renderInlineMarkdown(m.content)}
                {m.streaming ? <span className="stream-caret" /> : null}
                {m.streaming && !m.content && !activeTool ? (
                  <span className="muted-txt">思考中…</span>
                ) : null}
              </div>
              {uninsts.length > 0 ? (
                <div className="uninst-card">
                  <div className="uninst-head">已核对的官方卸载入口（点选确认后才启动）</div>
                  {uninsts.map((u) => {
                    const rk = `${m.id}:${u.appId}`;
                    const asking = confirmUninstKey === rk;
                    const busy = busyUninstKey === rk;
                    const done = !!launchedUninst[rk];
                    const sub = [u.publisher, u.sizeText !== '未知' ? u.sizeText : '']
                      .filter(Boolean)
                      .join(' · ');
                    return (
                      <div key={u.appId} className="uninst-row">
                        <div className="uninst-info">
                          <b>{u.name}</b>
                          {sub ? <span>{sub}</span> : null}
                          <p>{u.reason}</p>
                        </div>
                        <div className="uninst-acts">
                          {done ? (
                            <span className="tag safe">已唤起</span>
                          ) : u.canUninstall && asking ? (
                            <>
                              <button
                                type="button"
                                className="mini-glass"
                                disabled={busy}
                                onClick={() => setConfirmUninstKey(null)}
                              >
                                取消
                              </button>
                              <button
                                type="button"
                                className="mini-danger"
                                disabled={busy}
                                onClick={() => launchSuggestedUninstall(rk, u)}
                              >
                                {busy ? '启动中…' : '确认启动'}
                              </button>
                            </>
                          ) : u.canUninstall ? (
                            <button
                              type="button"
                              className="mini-danger"
                              disabled={!!busyUninstKey}
                              onClick={() => setConfirmUninstKey(rk)}
                              title={u.uninstallHint || '通过安全白名单接口启动官方卸载程序'}
                            >
                              官方卸载
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="mini-glass"
                              onClick={() => launchSuggestedUninstall(rk, u)}
                              title={u.uninstallHint || '复制软件名并打开系统已安装的应用'}
                            >
                              系统应用卸载
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              ) : null}
              {hasProposals ? (
                <div className="prop-card">
                  <div className="prop-preview">
                    {props.slice(0, 4).map((p) => (
                      <div className="prop-row" key={p.id} title={p.path}>
                        <span>{p.name}</span>
                        <b>{p.tot}</b>
                      </div>
                    ))}
                    {props.length > 4 ? (
                      <div className="prop-more">另有 {props.length - 4} 项</div>
                    ) : null}
                  </div>
                  <button
                    type="button"
                    className="proposal-link ready"
                    onClick={() => {
                      const hasAgentItems = (scan?.categories.find((c) => c.id === 'agent')?.items.length ?? 0) > 0;
                      if (hasAgentItems) {
                        setCat('agent');
                      } else {
                        toast_('左侧「AI 推荐」已清空或已清理完成');
                      }
                    }}
                  >
                    <span>
                      去左侧「AI 推荐」清理（{props.length} 项
                      {propTotalMb > 0 ? ` · ${fmtSize(propTotalMb)}` : ''}）
                    </span>
                    <Icon name="chev" className="rot-r" />
                  </button>
                </div>
              ) : canExtract ? (
                <>
                  <button
                    type="button"
                    className="proposal-link"
                    disabled={sending || !!extractingMsgId}
                    onClick={() => extractProposalsForMessage(m.id)}
                  >
                    <span className="prop-btn-lbl">
                      {isExtracting ? <i className="tag-dot" aria-hidden="true" /> : null}
                      {isExtracting ? '正在核验路径并实测大小…' : '加入可清理项到左侧「AI 推荐」'}
                    </span>
                    {!isExtracting ? <Icon name="plus" className="act-ico" /> : null}
                  </button>
                  {m.extractNote ? (
                    <div className="extract-note">
                      <div>{m.extractNote}</div>
                      {m.extractReasons && m.extractReasons.length > 0 ? (
                        <ul>
                          {m.extractReasons.map((r, ri) => (
                            <li key={ri}>{r}</li>
                          ))}
                        </ul>
                      ) : null}
                      {m.suggestMover ? (
                        <button
                          type="button"
                          className="inline-link"
                          onClick={() => setCat('move')}
                        >
                          前往左侧「卸载与搬家」卸载或搬家 →
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                </>
              ) : null}
            </div>
          );
        })}
        <div ref={end} />
      </div>

      <div className="chat-foot">
        <div className="chips">
          {CHIPS.map((c) => (
            <button
              key={c.label}
              type="button"
              className="chip"
              onClick={() => sendChat(c.prompt)}
              disabled={sending || !active.connected}
            >
              {c.label}
            </button>
          ))}
        </div>

        <div
          className={`composer ${dragOver ? 'drag-over' : ''}`}
          onDragOver={(e) => {
            if (Array.from(e.dataTransfer?.types ?? []).includes('Files')) {
              e.preventDefault();
              setDragOver(true);
            }
          }}
          onDragLeave={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
              setDragOver(false);
            }
          }}
          onDrop={handleDrop}
        >
          <input
            ref={fileRef}
            type="file"
            accept="image/png,image/jpeg,image/webp,image/gif"
            multiple
            hidden
            onChange={(e) => {
              const files = Array.from(e.target.files ?? []);
              e.target.value = '';
              if (files.length > 0) {
                void addImageFiles(files);
              }
            }}
          />
          {images.length > 0 ? (
            <div className="composer-imgs" aria-label="待发送截图">
              {images.map((src, idx) => (
                <div key={idx} className="composer-thumb">
                  <button
                    type="button"
                    className="composer-thumb-hit"
                    onClick={() => setPreviewImg(src)}
                    title="点击预览大图"
                  >
                    <img src={src} alt={`待发送截图 ${idx + 1}`} />
                  </button>
                  <button
                    type="button"
                    className="composer-thumb-del"
                    aria-label={`移除第 ${idx + 1} 张截图`}
                    onClick={() => setImages((prev) => prev.filter((_, i) => i !== idx))}
                  >
                    <Icon name="close" />
                  </button>
                </div>
              ))}
            </div>
          ) : null}
          <textarea
            ref={taRef}
            rows={2}
            className="composer-inp"
            value={text}
            placeholder={
              active.connected
                ? '问我：这个文件夹能删吗？支持 Ctrl+V 粘贴截图或拖入图片'
                : '装好 Codex / Claude 即可用，或点右上角设置接口'
            }
            onChange={(e) => setText(e.target.value)}
            onPaste={handlePaste}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                send();
              }
            }}
          />
          <div className="composer-bar">
            <div className="composer-bar-left">
              <button
                type="button"
                className="img-btn"
                disabled={sending || images.length >= MAX_IMAGES}
                onClick={() => fileRef.current?.click()}
                title={`添加截图或图片（最多 ${MAX_IMAGES} 张，也支持 Ctrl+V 直接粘贴）`}
                aria-label="添加截图"
              >
                <Icon name="image" />
                <span>{images.length > 0 ? `${images.length}/${MAX_IMAGES}` : '截图'}</span>
              </button>
              <span className="composer-tip">支持粘贴/拖入 · Enter 发送</span>
            </div>
            <button
              type="button"
              className={`send-btn ${canSend ? 'ready' : ''}`}
              onClick={send}
              disabled={!canSend}
              aria-label="发送"
            >
              <svg viewBox="0 0 16 16">
                <path d="M8 12.5V3.5M4.2 7.2L8 3.4l3.8 3.8" />
              </svg>
            </button>
          </div>
        </div>
      </div>

      {previewImg ? (
        <div
          className="img-lightbox"
          role="dialog"
          aria-modal="true"
          aria-label="图片预览"
          onClick={() => setPreviewImg(null)}
        >
          <button
            type="button"
            className="img-lightbox-close"
            aria-label="关闭预览"
            onClick={() => setPreviewImg(null)}
          >
            <Icon name="close" />
          </button>
          <img
            src={previewImg}
            alt="截图大图预览"
            onClick={(e) => e.stopPropagation()}
          />
        </div>
      ) : null}
    </aside>
  );
}
