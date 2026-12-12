import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../api';
import { getSkin } from '../lib/skins';
import { useStore } from '../state/store';
import {
  fmtBytes,
  type DiskNode,
  type DiskTreeResult,
  type DupScanResult,
  type JobItem,
  type OrganizeBatch,
  type OrganizePlan,
  type StartupItem,
} from '../types';
import { Icon } from './Icons';
import { LiquidButton, LiquidSegmented, LiquidSwitch } from './LiquidKit';

// ============================================================================
// 1. 重复文件检测（blake3 三阶段极速去重，永不自动勾选）
// ============================================================================
export function DuplicatesView() {
  const { theme, organizeProgress, openConfirmCustom, toast_ } = useStore();
  const [roots, setRoots] = useState<string[]>([]);
  const [rootInput, setRootInput] = useState('');
  const [minMb, setMinMb] = useState<'1' | '10' | '50' | '100'>('10');
  const [scanning, setScanning] = useState(false);
  const [result, setResult] = useState<DupScanResult | null>(null);
  const [selected, setSelected] = useState<Record<string, { name: string; bytes: number }>>({});
  const mountedRef = useRef(true);
  const runScanRef = useRef<() => void>(() => {});

  useEffect(() => {
    mountedRef.current = true;
    api.defaultDupRoots().then((r) => {
      if (mountedRef.current) setRoots(r);
    }).catch(() => {});
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const addRoot = () => {
    const v = rootInput.trim().replace(/^"|"$/g, '');
    if (!v || roots.includes(v)) return;
    setRoots([...roots, v]);
    setRootInput('');
  };

  const runScan = async () => {
    setScanning(true);
    setSelected({});
    try {
      const res = await api.scanDuplicates(roots, Number(minMb));
      setResult(res);
    } catch (e) {
      toast_(`扫描失败：${String(e)}`);
    } finally {
      setScanning(false);
      useStore.setState({ organizeProgress: null });
    }
  };

  const toggleFile = (path: string, name: string, bytes: number) => {
    setSelected((prev) => {
      const next = { ...prev };
      if (next[path]) delete next[path];
      else next[path] = { name, bytes };
      return next;
    });
  };

  const pickExtras = () => {
    if (!result) return;
    const next: Record<string, { name: string; bytes: number }> = {};
    for (const g of result.groups) {
      for (const f of g.files) {
        if (!f.keepSuggested) next[f.path] = { name: f.name, bytes: g.sizeBytes };
      }
    }
    setSelected(next);
    toast_(`已为你选中 ${Object.keys(next).length} 个多余副本（每组最早/最短路径已保留）`);
  };

  const selEntries = Object.entries(selected);
  const selBytes = selEntries.reduce((s, [, v]) => s + v.bytes, 0);

  runScanRef.current = () => {
    if (mountedRef.current) void runScan();
  };

  const deleteSelected = () => {
    if (selEntries.length === 0) return;
    const items: JobItem[] = selEntries.map(([path, v], i) => ({
      id: `dup_${i}`,
      name: v.name,
      cat: 'dup',
      path,
    }));
    openConfirmCustom(items, () => {
      runScanRef.current();
    });
  };

  const dupProgress = organizeProgress?.kind === 'dup' ? organizeProgress : null;

  return (
    <div className="view-pad">
      <div className="view-head glass-card">
        <div className="view-head-copy">
          <h2>
            重复文件
            {result ? <span className="view-stat">可省 {fmtBytes(result.wastedBytes)}</span> : null}
          </h2>
          <p>按文件大小、文件头与完整内容三阶段精确比对，只报告不自动勾选，每组强制保留至少一份原件。</p>
        </div>
        <div className="view-head-acts">
          <LiquidSegmented
            theme={theme}
            width={236}
            height={34}
            value={minMb}
            onChange={setMinMb}
            options={[
              { value: '1', label: '≥ 1MB' },
              { value: '10', label: '≥ 10MB' },
              { value: '50', label: '≥ 50MB' },
              { value: '100', label: '≥ 100MB' },
            ]}
          />
          <LiquidButton variant="primary" size="sm" sheen={!scanning} disabled={scanning} onClick={runScan}>
            <Icon name="search" />
            {scanning ? '扫描中…' : '开始查重'}
          </LiquidButton>
        </div>
      </div>

      <div className="glass-card roots-box">
        <div className="root-chips">
          {roots.map((r) => (
            <span className="root-chip" key={r}>
              <code>{r}</code>
              <button onClick={() => setRoots(roots.filter((x) => x !== r))} title="移除">
                ×
              </button>
            </span>
          ))}
        </div>
        <div className="custom-inline">
          <input
            className="glass-inp sm"
            value={rootInput}
            onChange={(e) => setRootInput(e.target.value)}
            placeholder="追加扫描目录，例如 D:\Assets"
            onKeyDown={(e) => {
              if (e.key === 'Enter') addRoot();
            }}
          />
          <LiquidButton variant="glass" size="sm" onClick={addRoot}>
            <Icon name="plus" />
            添加目录
          </LiquidButton>
        </div>
      </div>

      {scanning ? (
        <div className="empty-glass glass-card">
          <span className="spin" />
          <b>{dupProgress?.phase ?? '正在检索重复文件…'}</b>
          <p>
            {dupProgress?.total
              ? `${dupProgress.done} / ${dupProgress.total} ${dupProgress.detail}`
              : `已遍历 ${dupProgress?.done ?? 0} 个文件`}
          </p>
        </div>
      ) : !result ? (
        <div className="empty-glass glass-card">
          <div className="empty-orb">
            <Icon name="dup" />
          </div>
          <b>选择目录与大小阈值后开始精确查重</b>
          <p>默认扫描下载、桌面、文档、图片与视频目录，预算 30 秒，绝不跟随符号链接。</p>
        </div>
      ) : result.groups.length === 0 ? (
        <div className="empty-glass glass-card">
          <div className="empty-orb">
            <Icon name={result.truncated ? 'warn' : 'check'} />
          </div>
          <b>
            {result.truncated
              ? `扫描已达 30 秒预算，暂未完成全部 ≥ ${result.minMb} MB 文件比对`
              : `未发现 ≥ ${result.minMb} MB 的重复文件`}
          </b>
          <p>
            已扫描 {result.scannedFiles.toLocaleString()} 个文件，用时 {(result.elapsedMs / 1000).toFixed(1)}s。
            {result.truncated ? '建议减少勾选目录或调高单文件阈值后重新查重。' : ''}
          </p>
        </div>
      ) : (
        <>
          <div className="dup-bar glass-card">
            <span>
              发现 <b>{result.totalGroups}</b> 组重复（{result.duplicateFiles} 个多余副本，可省{' '}
              <b>{fmtBytes(result.wastedBytes)}</b>）
              {result.skippedHardlinks ? ` · 已保守跳过 ${result.skippedHardlinks} 个硬链接` : ''}
              {result.truncated ? ' · 已达 30s 预算截断' : ''}
            </span>
            <div className="app-row-btns">
              <LiquidButton variant="glass" size="sm" onClick={pickExtras}>
                勾选建议外副本
              </LiquidButton>
              <LiquidButton
                variant="danger"
                size="sm"
                disabled={selEntries.length === 0}
                onClick={deleteSelected}
              >
                清理已选 ({selEntries.length} · {fmtBytes(selBytes)})
              </LiquidButton>
            </div>
          </div>

          <div className="list-stack">
            {result.groups.map((g) => (
              <div className="dup-group glass-card" key={`${g.hash}-${g.sizeBytes}`}>
                <div className="dup-group-head">
                  <span>
                    单文件 <b>{g.sizeText}</b> · {g.files.length} 份完全一致 · <code>#{g.hash}</code>
                  </span>
                  <em className="pill-warn">冗余 {fmtBytes(g.wastedBytes)}</em>
                </div>
                {g.files.map((f) => {
                  const on = !!selected[f.path];
                  return (
                    <div
                      key={f.path}
                      className={`dup-file ${on ? 'on' : ''}`}
                      onClick={() => toggleFile(f.path, f.name, g.sizeBytes)}
                    >
                      <span className={`cb ${on ? 'checked' : ''}`}>
                        <Icon name="check" />
                      </span>
                      <div className="dup-file-info">
                        <div className="dup-file-name">
                          <b>{f.name}</b>
                          {f.keepSuggested ? <em className="pill-ok">建议保留</em> : null}
                        </div>
                        <code>{f.dir}</code>
                      </div>
                      <span className="dup-file-time">{f.modified}</span>
                      <button
                        className="mini-glass"
                        onClick={(e) => {
                          e.stopPropagation();
                          api.openInExplorer(f.path).catch((err) => toast_(String(err)));
                        }}
                      >
                        定位
                      </button>
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

// ============================================================================
// 2. 开机启动项管理（Windows StartupApproved 原生无损开关 + 启动文件夹 .disabled）
// ============================================================================
export function StartupView() {
  const { sendChat, toast_ } = useStore();
  const [items, setItems] = useState<StartupItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState('');
  const [busyId, setBusyId] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setItems(await api.listStartupItems());
    } catch (e) {
      toast_(`读取启动项失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  }, [toast_]);

  useEffect(() => {
    load();
  }, [load]);

  const toggle = async (item: StartupItem, next: boolean) => {
    setBusyId(item.id);
    try {
      const updated = await api.setStartupEnabled(item.id, next);
      setItems((prev) => prev.map((x) => (x.id === item.id ? updated : x)));
      toast_(`已${next ? '启用' : '禁用'}「${item.name}」`);
    } catch (e) {
      toast_(`修改失败：${String(e)}`);
    } finally {
      setBusyId(null);
    }
  };

  const enabledCount = items.filter((i) => i.enabled).length;
  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (i) => i.name.toLowerCase().includes(q) || i.command.toLowerCase().includes(q),
    );
  }, [items, query]);

  return (
    <div className="view-pad">
      <div className="view-head glass-card">
        <div className="view-head-copy">
          <h2>
            开机启动项
            <span className="view-stat">
              已启用 {enabledCount} / {items.length}
            </span>
          </h2>
          <p>与 Windows 任务管理器同步的无损开机启动开关，不删除原始记录，随时一键恢复。</p>
        </div>
        <LiquidButton variant="glass" size="sm" onClick={load} disabled={loading}>
          <Icon name="refresh" />
          刷新
        </LiquidButton>
      </div>

      <div className="search-pill glass-card">
        <Icon name="search" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="搜索启动项名称或命令行…"
        />
      </div>

      {loading ? (
        <div className="empty-glass glass-card">
          <span className="spin" />
          <b>正在读取注册表与启动文件夹…</b>
        </div>
      ) : (
        <div className="list-stack">
          {visible.map((it) => (
            <div className="app-row glass-card" key={it.id}>
              <div className="app-row-main">
                <div className="app-row-title">
                  <b>{it.name}</b>
                  <em className={it.scope === 'machine' ? (it.needsAdmin ? 'pill-warn' : 'pill-muted') : 'pill-muted'}>
                    {it.scope === 'machine' ? (it.needsAdmin ? '系统级 · 需提权' : '系统级') : '当前用户'}
                  </em>
                  <em className="pill-muted">{it.location}</em>
                  {!it.targetExists ? <em className="pill-bad">目标缺失</em> : null}
                </div>
                <code className="app-row-path">{it.command}</code>
              </div>
              <div className="app-row-right horizontal">
                <button
                  className="mini-glass"
                  onClick={() =>
                    sendChat(`开机启动项「${it.name}」（命令：${it.command}）是干什么的？关掉会影响使用吗？`)
                  }
                >
                  问 AI
                </button>
                <LiquidSwitch
                  checked={it.enabled}
                  disabled={busyId === it.id}
                  label={`切换 ${it.name}`}
                  onChange={(v) => toggle(it, v)}
                />
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

// ============================================================================
// 3. 桌面 / 下载智能归档（预览 → 选择分组 → 移动 → 持久化一键撤销）
// ============================================================================
export function ArchiveView() {
  const { theme, toast_ } = useStore();
  const [target, setTarget] = useState<'downloads' | 'desktop'>('downloads');
  const [strategy, setStrategy] = useState<'type' | 'month'>('type');
  const [plan, setPlan] = useState<OrganizePlan | null>(null);
  const [batches, setBatches] = useState<OrganizeBatch[]>([]);
  const [enabledGroups, setEnabledGroups] = useState<Record<string, boolean>>({});
  const [loading, setLoading] = useState(false);
  const [applying, setApplying] = useState(false);
  const [undoingId, setUndoingId] = useState<string | null>(null);
  const reqSeqRef = useRef(0);
  const busy = applying || undoingId !== null;

  const loadPlan = useCallback(async () => {
    const mySeq = ++reqSeqRef.current;
    setPlan(null);
    setEnabledGroups({});
    setLoading(true);
    try {
      const [p, b] = await Promise.all([
        api.previewOrganize(target, strategy),
        api.listOrganizeBatches(),
      ]);
      if (mySeq !== reqSeqRef.current) return;
      setPlan(p);
      setBatches(b);
      const map: Record<string, boolean> = {};
      p.groups.forEach((g) => (map[g.name] = true));
      setEnabledGroups(map);
    } catch (e) {
      if (mySeq !== reqSeqRef.current) return;
      toast_(`预览失败：${String(e)}`);
    } finally {
      if (mySeq === reqSeqRef.current) setLoading(false);
    }
  }, [target, strategy, toast_]);

  useEffect(() => {
    loadPlan();
  }, [loadPlan]);

  const activeEntries = useMemo(
    () => (plan ? plan.entries.filter((e) => enabledGroups[e.group]) : []),
    [plan, enabledGroups],
  );
  const selectedGroupNames = useMemo(
    () => (plan ? plan.groups.filter((g) => enabledGroups[g.name]).map((g) => g.name) : []),
    [plan, enabledGroups],
  );

  const apply = async () => {
    if (!plan || !plan.planId || selectedGroupNames.length === 0 || busy) return;
    const mySeq = reqSeqRef.current;
    setApplying(true);
    try {
      const batch = await api.applyOrganize(plan.planId, selectedGroupNames);
      toast_(`已安全归档 ${batch.movedCount} 个文件，随时可在下方一键撤销`);
      if (mySeq === reqSeqRef.current) await loadPlan();
    } catch (e) {
      toast_(`归档失败：${String(e)}`);
      if (mySeq === reqSeqRef.current) await loadPlan();
    } finally {
      setApplying(false);
    }
  };

  const undo = async (batchId: string) => {
    if (busy) return;
    const mySeq = reqSeqRef.current;
    setUndoingId(batchId);
    try {
      const res = await api.undoOrganize(batchId);
      toast_(res.message);
      if (mySeq === reqSeqRef.current) await loadPlan();
    } catch (e) {
      toast_(`撤销失败：${String(e)}`);
    } finally {
      setUndoingId(null);
    }
  };

  return (
    <div className="view-pad">
      <div className="view-head glass-card">
        <div className="view-head-copy">
          <h2>文件归档</h2>
          <p>自动跳过快捷方式（.lnk）、下载中临时文件与隐藏系统文件；只移动不删除，支持按批次一键撤销。</p>
        </div>
        <div className="view-head-acts">
          <LiquidSegmented
            theme={theme}
            width={168}
            height={34}
            value={target}
            onChange={(v) => {
              if (!applying && undoingId === null) setTarget(v);
            }}
            options={[
              { value: 'downloads', label: '下载' },
              { value: 'desktop', label: '桌面' },
            ]}
          />
          <LiquidSegmented
            theme={theme}
            width={168}
            height={34}
            value={strategy}
            onChange={(v) => {
              if (!applying && undoingId === null) setStrategy(v);
            }}
            options={[
              { value: 'type', label: '按类型' },
              { value: 'month', label: '按月份' },
            ]}
          />
        </div>
      </div>

      {loading || !plan ? (
        <div className="empty-glass glass-card">
          <span className="spin" />
          <b>正在生成归档预览…</b>
        </div>
      ) : plan.totalFiles === 0 ? (
        <div className="empty-glass glass-card">
          <div className="empty-orb">
            <Icon name="check" />
          </div>
          <b>{target === 'desktop' ? '桌面' : '下载文件夹'} 已经很整洁了</b>
          <p>
            目录 <code>{plan.targetPath}</code> 下没有散落的待归档文件（已跳过 {plan.skippedCount} 个快捷方式/隐藏项）。
          </p>
        </div>
      ) : (
        <>
          <div className="dup-bar glass-card">
            <span>
              <code>{plan.targetPath}</code> · 已选 <b>{activeEntries.length}</b> / {plan.totalFiles} 个文件
              （跳过 {plan.skippedCount} 个快捷方式/系统文件）
            </span>
            <LiquidButton
              variant="primary"
              size="sm"
              sheen={activeEntries.length > 0 && !busy}
              disabled={activeEntries.length === 0 || busy}
              onClick={apply}
            >
              <Icon name="archive" />
              {applying ? '归档中…' : `归档 ${activeEntries.length} 个文件`}
            </LiquidButton>
          </div>

          <div className="group-grid">
            {plan.groups.map((g) => {
              const on = !!enabledGroups[g.name];
              return (
                <button
                  key={g.name}
                  className={`group-pill glass-card ${on ? 'on' : ''}`}
                  onClick={() => setEnabledGroups((p) => ({ ...p, [g.name]: !on }))}
                >
                  <div className="group-pill-top">
                    <b>{g.name}</b>
                    <span>{g.count} 个</span>
                  </div>
                  <div className="group-pill-sub">{g.sizeText}</div>
                </button>
              );
            })}
          </div>

          <div className="glass-card archive-preview">
            {activeEntries.slice(0, 60).map((e) => (
              <div className="archive-row" key={e.from}>
                <span className="archive-nm">{e.name}</span>
                <span className="archive-arrow">→ {e.group}/</span>
                <span className="archive-sz">{e.sizeText}</span>
              </div>
            ))}
            {activeEntries.length > 60 ? (
              <div className="archive-more">仅预览前 60 项，共将整理 {activeEntries.length} 个文件</div>
            ) : null}
          </div>
        </>
      )}

      {batches.length > 0 ? (
        <div className="list-stack" style={{ marginTop: 14 }}>
          <div className="section-mini-title">最近归档记录（可撤销）</div>
          {batches.slice(0, 6).map((b) => (
            <div className="app-row glass-card" key={b.batchId}>
              <div className="app-row-main">
                <div className="app-row-title">
                  <b>
                    整理了 {b.movedCount} 个文件（{fmtBytes(b.totalBytes)}）
                  </b>
                  {b.undone ? <em className="pill-muted">已撤销</em> : <em className="pill-ok">可还原</em>}
                </div>
                <code className="app-row-path">
                  {b.targetPath} · {new Date(b.time * 1000).toLocaleString('zh-CN')}
                </code>
              </div>
              {!b.undone ? (
                <LiquidButton variant="glass" size="sm" disabled={busy} onClick={() => undo(b.batchId)}>
                  <Icon name="undo" />
                  {undoingId === b.batchId ? '撤销中…' : '一键撤销'}
                </LiquidButton>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

// ============================================================================
// 4. 磁盘占用可视化（Squarified Treemap 琉璃矩形树图 + 下钻）
// ============================================================================
interface RectBox {
  node: DiskNode;
  x: number;
  y: number;
  w: number;
  h: number;
  color: string;
}

function layoutTreemap(nodes: DiskNode[], width: number, height: number, palette: string[]): RectBox[] {
  const valid = nodes.filter((n) => n.bytes > 0);
  const total = valid.reduce((s, n) => s + n.bytes, 0);
  if (!total || width <= 0 || height <= 0) return [];

  const result: RectBox[] = [];
  let x = 0;
  let y = 0;
  let w = width;
  let h = height;
  let remaining = valid.map((n, i) => ({
    node: n,
    area: (n.bytes / total) * width * height,
    color: palette[i % palette.length],
  }));

  const worst = (row: typeof remaining, side: number) => {
    const sum = row.reduce((s, r) => s + r.area, 0);
    if (!sum || !side) return Infinity;
    const maxA = Math.max(...row.map((r) => r.area));
    const minA = Math.min(...row.map((r) => r.area));
    const s2 = side * side;
    return Math.max((s2 * maxA) / (sum * sum), (sum * sum) / (s2 * minA));
  };

  while (remaining.length > 0) {
    const horiz = w >= h;
    const side = horiz ? h : w;
    const row = [remaining[0]];
    let i = 1;
    while (i < remaining.length) {
      const next = [...row, remaining[i]];
      if (worst(next, side) <= worst(row, side)) {
        row.push(remaining[i]);
        i++;
      } else {
        break;
      }
    }
    const rowArea = row.reduce((s, r) => s + r.area, 0);
    const thick = rowArea / Math.max(1, side);
    let offset = 0;
    for (const item of row) {
      const len = item.area / Math.max(1, thick);
      result.push(
        horiz
          ? { node: item.node, x, y: y + offset, w: thick, h: len, color: item.color }
          : { node: item.node, x: x + offset, y, w: len, h: thick, color: item.color },
      );
      offset += len;
    }
    if (horiz) {
      x += thick;
      w = Math.max(0, w - thick);
    } else {
      y += thick;
      h = Math.max(0, h - thick);
    }
    remaining = remaining.slice(row.length);
  }
  return result;
}

export function TreemapView() {
  const { disks, theme, organizeProgress, sendChat, toast_ } = useStore();
  const [root, setRoot] = useState('C:\\');
  const [pathInput, setPathInput] = useState('C:\\');
  const [tree, setTree] = useState<DiskTreeResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [hovered, setHovered] = useState<DiskNode | null>(null);
  const [boxSize, setBoxSize] = useState({ w: 680, h: 310 });
  const stageRef = useRef<HTMLDivElement>(null);
  const treeSeqRef = useRef(0);

  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      setBoxSize({
        w: Math.max(280, el.clientWidth),
        h: Math.max(200, el.clientHeight || 310),
      });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const analyze = useCallback(
    async (target: string) => {
      const clean = target.trim();
      if (!clean) return;
      const mySeq = ++treeSeqRef.current;
      setRoot(clean);
      setPathInput(clean);
      setTree(null);
      setLoading(true);
      setHovered(null);
      try {
        const res = await api.scanDiskTree(clean);
        if (mySeq !== treeSeqRef.current) return;
        setTree(res);
      } catch (e) {
        if (mySeq !== treeSeqRef.current) return;
        setTree(null);
        toast_(`分析失败：${String(e)}`);
      } finally {
        if (mySeq === treeSeqRef.current) {
          setLoading(false);
          useStore.setState({ organizeProgress: null });
        }
      }
    },
    [toast_],
  );

  useEffect(() => {
    analyze('C:\\');
  }, [analyze]);

  const skin = getSkin(theme);
  const rects = useMemo(
    () => (tree ? layoutTreemap(tree.children, boxSize.w, boxSize.h, skin.treePalette) : []),
    [tree, boxSize.w, boxSize.h, skin.treePalette],
  );

  const crumbs = useMemo(() => {
    const parts = root.replace(/\//g, '\\').split('\\').filter(Boolean);
    return parts.map((p, i) => ({
      label: i === 0 ? `${p}\\` : p,
      path: i === 0 ? `${p}\\` : `${parts.slice(0, i + 1).join('\\')}`,
    }));
  }, [root]);

  const treeProgress = organizeProgress?.kind === 'tree' ? organizeProgress : null;

  return (
    <div className="view-pad">
      <div className="view-head glass-card">
        <div className="view-head-copy">
            <h2>
              空间分布
              {tree ? <span className="view-stat">{tree.totalText}</span> : null}
              {tree?.truncated ? (
                <span className="view-stat">已达 18s 预算（部分统计）</span>
              ) : null}
            </h2>
          <p>点击任意色块下钻目录；已自动跳过 NTFS 目录联接，已搬家软件不会被重复计入 C 盘。</p>
        </div>
        <div className="view-head-acts">
          {disks.map((d) => (
            <button
              key={d.drive}
              className={`mini-glass ${root.toUpperCase().startsWith(d.drive) ? 'on' : ''}`}
              onClick={() => analyze(`${d.drive}\\`)}
            >
              {d.drive}
            </button>
          ))}
        </div>
      </div>

      <div className="custom-move glass-card">
        <div className="crumbs">
          {crumbs.map((c, i) => (
            <span key={c.path}>
              {i > 0 ? <i>/</i> : null}
              <button onClick={() => analyze(c.path)}>{c.label}</button>
            </span>
          ))}
        </div>
        <div className="custom-inline" style={{ maxWidth: 260 }}>
          <input
            className="glass-inp sm"
            value={pathInput}
            onChange={(e) => setPathInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') analyze(pathInput);
            }}
          />
          <LiquidButton variant="glass" size="sm" disabled={loading} onClick={() => analyze(pathInput)}>
            分析
          </LiquidButton>
        </div>
      </div>

      <div className="treemap-stage glass-card" ref={stageRef}>
        {loading ? (
          <div className="treemap-loading">
            <span className="spin" />
            <b>{treeProgress?.phase ?? '正在多线程测算占用…'}</b>
            <span>
              {treeProgress?.total
                ? `${treeProgress.done} / ${treeProgress.total} · ${treeProgress.detail}`
                : root}
            </span>
          </div>
        ) : rects.length === 0 ? (
          <div className="treemap-loading">
            <b>当前目录没有可统计的占用</b>
          </div>
        ) : (
          rects.map((r) => {
            const pad = 2.5;
            const rw = Math.max(0, r.w - pad * 2);
            const rh = Math.max(0, r.h - pad * 2);
            const showLabel = rw > 54 && rh > 34;
            const showSub = rw > 78 && rh > 52;
            return (
              <button
                key={`${r.node.path}-${r.node.name}`}
                className="tm-cell"
                style={{
                  left: r.x + pad,
                  top: r.y + pad,
                  width: rw,
                  height: rh,
                  backgroundColor: `${r.color}dc`,
                  color: skin.treeText,
                  cursor: r.node.isDir ? 'pointer' : 'default',
                }}
                onMouseEnter={() => setHovered(r.node)}
                onClick={() => {
                  if (r.node.isDir) analyze(r.node.path);
                }}
                title={`${r.node.name} · ${r.node.sizeText} (${(r.node.share * 100).toFixed(1)}%)`}
              >
                {showLabel ? (
                  <span className="tm-name" style={{ color: skin.treeText }}>
                    {r.node.name}
                  </span>
                ) : null}
                {showSub ? (
                  <span className="tm-size" style={{ color: skin.treeSub }}>
                    {r.node.sizeText} · {(r.node.share * 100).toFixed(1)}%
                  </span>
                ) : null}
              </button>
            );
          })
        )}
      </div>

      {hovered ? (
        <div className="tm-info glass-card">
          <div>
            <b>{hovered.name}</b>
            <code>{hovered.path}</code>
          </div>
          <span>
            <b>{hovered.sizeText}</b>（{(hovered.share * 100).toFixed(1)}% · {hovered.files.toLocaleString()} 个文件）
            {hovered.isDir ? ' · 点击下钻' : ''}
          </span>
        </div>
      ) : null}

      {tree && !loading ? (
        <div className="list-stack">
          {tree.children.slice(0, 12).map((c) => (
            <div className="app-row glass-card" key={`${c.path}-${c.name}`}>
              <div className="app-row-main">
                <div className="app-row-title">
                  <b>{c.name}</b>
                  <em className="pill-muted">{(c.share * 100).toFixed(1)}%</em>
                  <em className="pill-muted">{c.files.toLocaleString()} 文件</em>
                </div>
                <div className="liquid-meter" style={{ marginTop: 6 }}>
                  <i style={{ width: `${Math.max(1.5, c.share * 100).toFixed(1)}%` }} />
                </div>
              </div>
              <div className="app-row-right horizontal">
                <span className="app-row-size">{c.sizeText}</span>
                {c.isDir ? (
                  <button className="mini-glass" onClick={() => analyze(c.path)}>
                    进入
                  </button>
                ) : null}
                <button
                  className="mini-glass"
                  onClick={() => api.openInExplorer(c.path).catch((e) => toast_(String(e)))}
                >
                  打开
                </button>
                <button
                  className="mini-glass"
                  onClick={() =>
                    sendChat(`目录「${c.path}」占用了 ${c.sizeText}（约 ${c.files} 个文件），它一般存什么？里面有哪些子目录可以安全清理？`)
                  }
                >
                  问 AI
                </button>
              </div>
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
