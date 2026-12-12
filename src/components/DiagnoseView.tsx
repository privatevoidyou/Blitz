import { useEffect, useMemo, useState } from 'react';
import { api } from '../api';
import { normalizeTheme, SKINS } from '../lib/skins';
import { useStore } from '../state/store';
import {
  fmtBytes,
  type DiagnoseAction,
  type DiagnoseEntry,
  type NavSection,
} from '../types';
import { Icon } from './Icons';
import { LiquidButton, LiquidSegmented } from './LiquidKit';

type SubTab = 'actions' | 'breakdown' | 'growth';
type GrowthMode = 'recent' | 'snapshot';
type SnapBase = 'prev' | 'first';

function fmtSignedBytes(delta: number): string {
  const abs = Math.abs(delta);
  const sign = delta > 0 ? '+' : delta < 0 ? '-' : '';
  return `${sign}${fmtBytes(abs)}`;
}

function fmtPct(bytes: number, total: number): string {
  if (total <= 0 || bytes <= 0) return '0%';
  const p = (bytes / total) * 100;
  if (p < 0.1) return '<0.1%';
  return p >= 10 ? `${p.toFixed(0)}%` : `${p.toFixed(1)}%`;
}

function GrowthRow({
  entry,
  mode,
  maxMetric,
  groupName,
  onOpen,
  onAsk,
}: {
  entry: DiagnoseEntry;
  mode: GrowthMode;
  maxMetric: number;
  groupName: string;
  onOpen: (path: string) => void;
  onAsk: (e: DiagnoseEntry) => void;
}) {
  const metric = mode === 'snapshot' ? Math.max(0, entry.deltaBytes ?? 0) : entry.recent30dBytes;
  const barW = maxMetric > 0 ? Math.max(4, Math.min(100, (metric / maxMetric) * 100)) : 0;

  return (
    <div className="diag-item">
      <div className="diag-item-main">
        <div className="diag-item-top">
          <span className="diag-item-name" title={entry.name}>
            {entry.name}
          </span>
          {groupName ? <span className="badge-soft">{groupName}</span> : null}
          {entry.tag ? <span className="diag-tag">{entry.tag}</span> : null}
        </div>
        <div className="diag-item-path" title={entry.path}>
          {entry.path}
        </div>
        <div className="diag-mini-bar" aria-hidden="true">
          <i style={{ width: `${barW.toFixed(1)}%` }} />
        </div>
        <div className="diag-item-meta">
          <span>当前总计 {entry.sizeText}</span>
          {mode === 'recent' && entry.recent7dBytes >= 10 * 1024 * 1024 ? (
            <span>近 7 天修改占用 {fmtBytes(entry.recent7dBytes)}</span>
          ) : null}
        </div>
      </div>

      <div className="diag-item-right">
        <span className="diag-delta up">
          {mode === 'snapshot'
            ? fmtSignedBytes(entry.deltaBytes ?? 0)
            : `+${fmtBytes(entry.recent30dBytes)}`}
        </span>
        <span className="diag-delta-cap">{mode === 'snapshot' ? '净增加' : '近 30 天修改占用'}</span>
        <div className="diag-row-acts">
          {entry.canOpen ? (
            <button type="button" className="mini-glass" onClick={() => onOpen(entry.path)}>
              打开
            </button>
          ) : null}
          <button type="button" className="mini-glass" onClick={() => onAsk(entry)}>
            问 AI
          </button>
        </div>
      </div>
    </div>
  );
}

export function DiagnoseView() {
  const {
    diagnose,
    diagnosing,
    diagnoseProgress,
    diagnoseError,
    isElevated,
    theme,
    scan,
    runDiagnose,
    relaunchAdmin,
    setCat,
    startScan,
    sendChat,
    toast_,
  } = useStore();

  const [tab, setTab] = useState<SubTab>('actions');
  const [growthMode, setGrowthMode] = useState<GrowthMode>('recent');
  const [snapBase, setSnapBase] = useState<SnapBase>('prev');
  const [hoverSeg, setHoverSeg] = useState<string | null>(null);
  const [openGroups, setOpenGroups] = useState<Record<string, boolean>>({});
  const [copiedId, setCopiedId] = useState<string | null>(null);

  useEffect(() => {
    if (!diagnose && !diagnosing && !diagnoseError) {
      runDiagnose();
    }
  }, [diagnose, diagnosing, diagnoseError, runDiagnose]);

  useEffect(() => {
    if (diagnose && diagnose.groups.length > 0 && Object.keys(openGroups).length === 0) {
      setOpenGroups({ [diagnose.groups[0].id]: true });
    }
  }, [diagnose, openGroups]);

  const skin = SKINS[normalizeTheme(theme)];
  const palette = skin.treePalette;

  const segments = useMemo(() => {
    if (!diagnose || diagnose.totalBytes <= 0) return [];
    const list = diagnose.groups.map((g, idx) => ({
      id: g.id,
      name: g.name,
      bytes: g.bytes,
      share: (g.bytes / diagnose.totalBytes) * 100,
      color: palette[idx % palette.length],
      clickable: true,
    }));
    if (diagnose.otherBytes > 0) {
      list.push({
        id: 'other',
        name: '其他系统文件',
        bytes: diagnose.otherBytes,
        share: (diagnose.otherBytes / diagnose.totalBytes) * 100,
        color: 'var(--w-scroll-hover)',
        clickable: false,
      });
    }
    return list;
  }, [diagnose, palette]);

  const groupNameMap = useMemo(() => {
    const m = new Map<string, string>();
    for (const g of diagnose?.groups ?? []) {
      m.set(g.id, g.name);
    }
    return m;
  }, [diagnose]);

  const openPath = (path: string) => {
    api.openInExplorer(path).catch((err) => toast_(`打开失败：${String(err)}`));
  };

  const askAboutEntry = (e: DiagnoseEntry) => {
    const extra =
      e.recent30dBytes >= 50 * 1024 * 1024
        ? `（当前 ${e.sizeText}，近 30 天修改文件占用 ${fmtBytes(e.recent30dBytes)}）`
        : `（当前 ${e.sizeText}）`;
    sendChat(
      `请帮我看看 C 盘里的「${e.name}」（路径：${e.path}）${extra}：为什么这么占空间？里面有没有可以安全删除或迁移的子目录，删了会有什么影响？`,
    );
  };

  const runAction = async (act: DiagnoseAction) => {
    try {
      if (
        act.actionKind === 'virtual_memory' ||
        act.actionKind === 'system_protection' ||
        act.actionKind === 'cleanmgr' ||
        act.actionKind === 'storage_sense' ||
        act.actionKind === 'installed_apps'
      ) {
        const msg = await api.openSystemTool(act.actionTarget || act.actionKind);
        toast_(msg);
      } else if (act.actionKind === 'nav') {
        const target = act.actionTarget as NavSection;
        setCat(target);
        if (target === 'sys' && !scan) {
          startScan();
        }
      } else if (act.actionKind === 'open_path' && act.actionTarget) {
        await api.openInExplorer(act.actionTarget);
      } else if (act.actionKind === 'ask_ai' && act.actionTarget) {
        sendChat(act.actionTarget);
      }
    } catch (e) {
      toast_(String(e));
    }
  };

  const copyCommand = async (id: string, cmd: string) => {
    try {
      await navigator.clipboard.writeText(cmd);
      setCopiedId(id);
      toast_('命令已复制，请右键开始菜单打开「终端（管理员）」后粘贴运行');
      window.setTimeout(() => {
        setCopiedId((cur) => (cur === id ? null : cur));
      }, 2200);
    } catch {
      toast_('复制失败，请手动选中命令复制');
    }
  };

  const jumpToGroup = (id: string) => {
    setTab('breakdown');
    setOpenGroups((prev) => ({ ...prev, [id]: true }));
  };

  const usedPct =
    diagnose && diagnose.totalBytes > 0
      ? Math.min(100, (diagnose.usedBytes / diagnose.totalBytes) * 100)
      : 0;
  const activeDiff =
    diagnose && snapBase === 'first' && diagnose.vsFirst ? diagnose.vsFirst : diagnose?.vsPrev ?? null;
  const hasSnapshotDiff = !!diagnose?.vsPrev;
  const effectiveGrowthMode: GrowthMode =
    growthMode === 'snapshot' && hasSnapshotDiff ? 'snapshot' : 'recent';
  const growthList =
    effectiveGrowthMode === 'snapshot'
      ? activeDiff?.growers ?? []
      : diagnose?.recentGrowers ?? [];
  const maxGrowthMetric = growthList.reduce((m, e) => {
    const v = effectiveGrowthMode === 'snapshot' ? Math.max(0, e.deltaBytes ?? 0) : e.recent30dBytes;
    return Math.max(m, v);
  }, 0);

  const progPct =
    diagnoseProgress && diagnoseProgress.total > 0
      ? Math.max(8, Math.min(100, (diagnoseProgress.done / diagnoseProgress.total) * 100))
      : 16;

  return (
    <div className="view-pad">
      <div className="view-head glass-card">
        <div className="view-head-copy">
          <h2>
            C 盘空间体检
            {diagnose ? (
              <span className="view-stat">已用 {usedPct.toFixed(0)}%</span>
            ) : null}
          </h2>
          <p>
            把普通垃圾清理看不见的虚拟内存、隐藏目录、社交与浏览器离线膨胀、系统更新一并拆清楚，并记录快照追踪空间变化。
          </p>
        </div>
        <div className="view-head-acts">
          <LiquidButton
            variant="glass"
            size="sm"
            onClick={() =>
              api.openSystemTool('storage_sense').then(toast_).catch((e) => toast_(String(e)))
            }
          >
            <Icon name="external" />
            存储感知
          </LiquidButton>
          <LiquidButton variant="primary" size="sm" disabled={diagnosing} onClick={runDiagnose}>
            <Icon name="refresh" />
            {diagnosing ? '体检中…' : '重新体检'}
          </LiquidButton>
        </div>
      </div>

      {diagnosing && !diagnose ? (
        <div className="glass-sheet diag-loading">
          <div className="diag-loading-top">
            <b>正在深入分析 C 盘空间去向与近期修改文件占用…</b>
            <span>{Math.round(progPct)}%</span>
          </div>
          <div className="diag-prog">
            <i style={{ width: `${progPct.toFixed(1)}%` }} />
          </div>
          <div className="muted-txt">
            当前检查：{diagnoseProgress?.name || '读取目录信息'}（全程只读，不会改动任何文件）
          </div>
        </div>
      ) : diagnoseError && !diagnose ? (
        <div className="empty-sheet glass-sheet">
          <b>体检未能完成</b>
          <p>{diagnoseError}</p>
          <LiquidButton variant="primary" size="sm" onClick={runDiagnose}>
            重试体检
          </LiquidButton>
        </div>
      ) : diagnose ? (
        <>
          {diagnoseError ? <div className="errbar">重新体检失败：{diagnoseError}</div> : null}
          <div className="glass-card diag-summary">
            {diagnosing ? (
              <div className="diag-prog diag-prog-slim" aria-label="正在刷新体检">
                <i style={{ width: `${progPct.toFixed(1)}%` }} />
              </div>
            ) : null}

            <div className="diag-cap-row">
              <div className="diag-cap-main">
                <span className="diag-cap-kicker">本地磁盘 (C:) 当前可用</span>
                <div className="diag-cap-num">
                  <b>{fmtBytes(diagnose.freeBytes)}</b>
                  <span>
                    已用 {fmtBytes(diagnose.usedBytes)} · 共 {fmtBytes(diagnose.totalBytes)}
                  </span>
                </div>
              </div>
              <div className="diag-cap-badges">
                {diagnose.vsPrev ? (
                  <span
                    className={`diag-pill ${
                      diagnose.vsPrev.usedDeltaBytes > 20 * 1024 * 1024
                        ? 'up'
                        : diagnose.vsPrev.usedDeltaBytes < -20 * 1024 * 1024
                          ? 'down'
                          : ''
                    }`}
                  >
                    较 {diagnose.vsPrev.baselineLabel} 已用{' '}
                    {fmtSignedBytes(diagnose.vsPrev.usedDeltaBytes)}
                  </span>
                ) : (
                  <span className="diag-pill">已建立第 1 份基准快照 · 下次可对比净增长</span>
                )}
                {!isElevated && !diagnose.shadowReadable ? (
                  <button
                    type="button"
                    className="mini-glass"
                    onClick={() => relaunchAdmin()}
                  >
                    管理员重启看还原点
                  </button>
                ) : null}
              </div>
            </div>

            <div className="diag-stack" role="img" aria-label="C 盘空间构成比例">
              {segments.map((seg) => (
                <button
                  key={seg.id}
                  type="button"
                  disabled={!seg.clickable}
                  className={`diag-seg ${hoverSeg && hoverSeg !== seg.id ? 'dim' : ''}`}
                  style={{
                    width: `${Math.max(0.8, seg.share).toFixed(2)}%`,
                    background: seg.color,
                  }}
                  title={`${seg.name}：${fmtBytes(seg.bytes)}（${fmtPct(seg.bytes, diagnose.totalBytes)}）`}
                  onMouseEnter={() => setHoverSeg(seg.id)}
                  onMouseLeave={() => setHoverSeg(null)}
                  onClick={() => seg.clickable && jumpToGroup(seg.id)}
                />
              ))}
            </div>

            <div className="diag-legend">
              {segments.map((seg) => (
                <button
                  key={seg.id}
                  type="button"
                  disabled={!seg.clickable}
                  className={`diag-leg-item ${hoverSeg === seg.id ? 'on' : ''}`}
                  onMouseEnter={() => setHoverSeg(seg.id)}
                  onMouseLeave={() => setHoverSeg(null)}
                  onClick={() => seg.clickable && jumpToGroup(seg.id)}
                >
                  <i style={{ background: seg.color }} aria-hidden="true" />
                  <span>{seg.name}</span>
                  <b>{fmtBytes(seg.bytes)}</b>
                  <em>{fmtPct(seg.bytes, diagnose.totalBytes)}</em>
                </button>
              ))}
              <span className="diag-leg-item free">
                <i aria-hidden="true" />
                <span>可用空间</span>
                <b>{fmtBytes(diagnose.freeBytes)}</b>
                <em>{fmtPct(diagnose.freeBytes, diagnose.totalBytes)}</em>
              </span>
            </div>
          </div>

          <div className="diag-tab-row">
            <LiquidSegmented
              theme={theme}
              width={340}
              height={34}
              value={tab}
              onChange={setTab}
              options={[
                { value: 'actions', label: `恢复建议 (${diagnose.actions.length})` },
                { value: 'breakdown', label: `空间去哪了 (${diagnose.groups.length})` },
                { value: 'growth', label: '谁在悄悄涨' },
              ]}
            />
            <span className="muted-txt">
              耗时 {(diagnose.elapsedMs / 1000).toFixed(1)} 秒 · 已存 {diagnose.snapshotCount} 份快照
            </span>
          </div>

          {tab === 'actions' ? (
            <div className="diag-actions">
              {diagnose.actions.map((act) => (
                <div key={act.id} className="glass-card diag-act-card">
                  <div className="diag-act-head">
                    <div className="diag-act-title-wrap">
                      <span className={`tag ${act.priority === 'high' ? 'safe' : act.priority === 'medium' ? 'suggest' : 'mute'}`}>
                        {act.priorityLabel}
                      </span>
                      <h3>{act.title}</h3>
                    </div>
                    <span className="diag-act-est">{act.estimateText}</span>
                  </div>
                  <p className="diag-act-why">{act.why}</p>
                  {act.steps.length > 0 ? (
                    <ol className="diag-steps">
                      {act.steps.map((s, idx) => (
                        <li key={idx}>{s}</li>
                      ))}
                    </ol>
                  ) : null}
                  {act.command ? (
                    <div className="diag-cmd-box">
                      <code>{act.command}</code>
                      <button
                        type="button"
                        className="mini-glass"
                        onClick={() => copyCommand(act.id, act.command)}
                      >
                        <Icon name={copiedId === act.id ? 'check' : 'copy'} />
                        {copiedId === act.id ? '已复制' : '复制命令'}
                      </button>
                    </div>
                  ) : null}
                  {act.commandHint ? (
                    <div className="diag-cmd-hint">{act.commandHint}</div>
                  ) : null}
                  {act.actionKind !== 'none' && act.actionLabel ? (
                    <div className="diag-act-foot">
                      <LiquidButton
                        variant={act.priority === 'high' ? 'primary' : 'glass'}
                        size="sm"
                        onClick={() => runAction(act)}
                      >
                        {act.actionLabel}
                      </LiquidButton>
                      {act.id === 'act_chat_browser' && act.actionTarget ? (
                        <LiquidButton
                          variant="glass"
                          size="sm"
                          onClick={() => {
                            const isBrowser =
                              act.actionTarget.toLowerCase().includes('edge\\user data') ||
                              act.actionTarget.toLowerCase().includes('chrome\\user data');
                            const prompt = isBrowser
                              ? `请帮我排查「${act.actionTarget}」里各配置文件（Default / Profile 等）以及 Default\\IndexedDB 中体积最大、很久没改动的站点数据文件夹，按大小和最后修改时间列给我看；明确安全的缓存可直接加入左侧「AI 推荐」，旧站点数据等我挑完或确认后再加入（不要碰书签、密码和登录态）。`
                              : `请帮我逐层检查「${act.actionTarget}」里占用较大的子目录和最后修改时间，告诉我哪些缓存或更新包能安全删除，确认安全的直接加入左侧「AI 推荐」（绝不碰聊天记录与个人文件）。`;
                            sendChat(prompt);
                          }}
                        >
                          {act.actionTarget.toLowerCase().includes('edge\\user data') ||
                          act.actionTarget.toLowerCase().includes('chrome\\user data')
                            ? '让 AI 查旧站点与子目录'
                            : '让 AI 查缓存子目录'}
                        </LiquidButton>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          ) : null}

          {tab === 'breakdown' ? (
            <div className="diag-groups">
              {diagnose.groups.map((g, idx) => {
                const isOpen = !!openGroups[g.id];
                const color = palette[idx % palette.length];
                const maxItem = g.items.reduce(
                  (m, it) => (it.hardlinkNote ? m : Math.max(m, it.bytes)),
                  0,
                );
                return (
                  <div key={g.id} className="glass-sheet diag-group">
                    <button
                      type="button"
                      className="diag-group-head"
                      aria-expanded={isOpen}
                      onClick={() =>
                        setOpenGroups((prev) => ({ ...prev, [g.id]: !prev[g.id] }))
                      }
                    >
                      <span className="diag-dot" style={{ background: color }} aria-hidden="true" />
                      <div className="diag-group-copy">
                        <div className="diag-group-title">
                          <b>{g.name}</b>
                          {g.recent30dBytes >= 150 * 1024 * 1024 ? (
                            <span className="diag-chip">
                              近 30 天修改占用 {fmtBytes(g.recent30dBytes)}
                            </span>
                          ) : null}
                          {g.deltaBytes ? (
                            <span className={`diag-chip ${g.deltaBytes > 0 ? 'up' : 'down'}`}>
                              较上次 {fmtSignedBytes(g.deltaBytes)}
                            </span>
                          ) : null}
                        </div>
                        <p>{g.summary}</p>
                      </div>
                      <div className="diag-group-size">
                        <b>{g.sizeText}</b>
                        <span>{fmtPct(g.bytes, diagnose.totalBytes)}</span>
                      </div>
                      <Icon name="chev" className={`diag-chev ${isOpen ? 'open' : ''}`} />
                    </button>

                    {isOpen ? (
                      <div className="diag-group-body">
                        {g.items.length === 0 ? (
                          <div className="diag-empty-sub">该分类下暂未发现大于 25 MB 的条目。</div>
                        ) : (
                          g.items.map((it) => {
                            const w =
                              !it.hardlinkNote && maxItem > 0
                                ? Math.max(3, Math.min(100, (it.bytes / maxItem) * 100))
                                : 0;
                            return (
                              <div key={`${it.path}-${it.name}`} className="diag-item">
                                <div className="diag-item-main">
                                  <div className="diag-item-top">
                                    <span className="diag-item-name" title={it.name}>
                                      {it.name}
                                    </span>
                                    {it.tag ? <span className="diag-tag">{it.tag}</span> : null}
                                    {it.recent30dBytes >= 100 * 1024 * 1024 ? (
                                      <span className="diag-chip">
                                        近 30 天 +{fmtBytes(it.recent30dBytes)}
                                      </span>
                                    ) : null}
                                    {it.deltaBytes ? (
                                      <span
                                        className={`diag-chip ${it.deltaBytes > 0 ? 'up' : 'down'}`}
                                      >
                                        {fmtSignedBytes(it.deltaBytes)}
                                      </span>
                                    ) : null}
                                  </div>
                                  <div className="diag-item-path" title={it.path}>
                                    {it.path}
                                  </div>
                                  {w > 0 ? (
                                    <div className="diag-mini-bar" aria-hidden="true">
                                      <i style={{ width: `${w.toFixed(1)}%`, background: color }} />
                                    </div>
                                  ) : null}
                                  {it.note ? <div className="diag-item-note">{it.note}</div> : null}
                                </div>
                                <div className="diag-item-right">
                                  <span className="diag-item-val">{it.sizeText}</span>
                                  <div className="diag-row-acts">
                                    {it.canOpen ? (
                                      <button
                                        type="button"
                                        className="mini-glass"
                                        onClick={() => openPath(it.path)}
                                      >
                                        打开
                                      </button>
                                    ) : null}
                                    {!it.locked ? (
                                      <button
                                        type="button"
                                        className="mini-glass"
                                        onClick={() => askAboutEntry(it)}
                                      >
                                        问 AI
                                      </button>
                                    ) : it.path.toLowerCase().includes('pagefile') ? (
                                      <button
                                        type="button"
                                        className="mini-glass"
                                        onClick={() =>
                                          api
                                            .openSystemTool('virtual_memory')
                                            .then(toast_)
                                            .catch((e) => toast_(String(e)))
                                        }
                                      >
                                        去调整
                                      </button>
                                    ) : it.path.toLowerCase().includes('system volume') ? (
                                      <button
                                        type="button"
                                        className="mini-glass"
                                        onClick={() =>
                                          api
                                            .openSystemTool('system_protection')
                                            .then(toast_)
                                            .catch((e) => toast_(String(e)))
                                        }
                                      >
                                        去查看
                                      </button>
                                    ) : null}
                                  </div>
                                </div>
                              </div>
                            );
                          })
                        )}
                      </div>
                    ) : null}
                  </div>
                );
              })}

              {diagnose.otherBytes > 0 ? (
                <div className="glass-card diag-other-note">
                  <div>
                    <b>其他系统文件与未展开目录：{fmtBytes(diagnose.otherBytes)}</b>
                    <p>
                      包含 Windows 核心程序文件、休眠/还原点未开放读取部分、小于 25 MB 的零散目录以及系统卷元数据。如需逐层钻取，可切到左侧「空间分布」。
                    </p>
                  </div>
                  <LiquidButton variant="glass" size="sm" onClick={() => setCat('treemap')}>
                    打开空间分布
                  </LiquidButton>
                </div>
              ) : null}
            </div>
          ) : null}

          {tab === 'growth' ? (
            <div className="diag-growth">
              <div className="glass-card diag-growth-bar">
                <div className="diag-growth-copy">
                  {hasSnapshotDiff ? (
                    effectiveGrowthMode === 'snapshot' && activeDiff ? (
                      <span>
                        对比 <b>{activeDiff.baselineLabel}</b> 快照：C 盘已用空间{' '}
                        <b className={activeDiff.usedDeltaBytes > 0 ? 'txt-up' : 'txt-down'}>
                          {fmtSignedBytes(activeDiff.usedDeltaBytes)}
                        </b>
                        （当时已用 {fmtBytes(activeDiff.baselineUsedBytes)}）。
                      </span>
                    ) : (
                      <span>
                        按文件最近修改时间统计，找出 <b>近 30 天修改文件占用最大</b> 的目录（已自动排除系统核心库与静态软件本体）。
                      </span>
                    )
                  ) : (
                    <span>
                      已将本次体检存为 <b>第 1 份基准快照</b>；过几天再来点「重新体检」，就能精确对比每个目录净涨了多少。下面先按{' '}
                      <b>近 30 天修改文件占用</b> 定位当前最活跃的占用来源：
                    </span>
                  )}
                </div>
                {hasSnapshotDiff ? (
                  <div className="diag-growth-ctrls">
                    <LiquidSegmented
                      theme={theme}
                      width={216}
                      height={30}
                      value={effectiveGrowthMode}
                      onChange={setGrowthMode}
                      options={[
                        { value: 'recent', label: '近 30 天修改占用' },
                        { value: 'snapshot', label: '历史快照对比' },
                      ]}
                    />
                    {effectiveGrowthMode === 'snapshot' && diagnose.vsFirst ? (
                      <button
                        type="button"
                        className="mini-glass"
                        onClick={() => setSnapBase((b) => (b === 'prev' ? 'first' : 'prev'))}
                      >
                        {snapBase === 'prev'
                          ? `改对比最早（${diagnose.vsFirst.baselineLabel}）`
                          : `改对比上次（${diagnose.vsPrev?.baselineLabel ?? ''}）`}
                      </button>
                    ) : null}
                  </div>
                ) : null}
              </div>

              {diagnose.pagefileBytes >= 8 * 1073741824 ? (
                <div className="diag-tip-strip">
                  <span>
                    动态波动提示：虚拟内存文件 <b>C:\pagefile.sys</b> 当前占{' '}
                    <b>{fmtBytes(diagnose.pagefileBytes)}</b>。即使你没下载任何文件，高负载时它也会临时涨大十几 GB，导致可用空间肉眼可见缩水。
                  </span>
                  <button
                    type="button"
                    className="link-btn"
                    onClick={() =>
                      api
                        .openSystemTool('virtual_memory')
                        .then(toast_)
                        .catch((e) => toast_(String(e)))
                    }
                  >
                    去改放其他盘 →
                  </button>
                </div>
              ) : null}

              {growthList.length === 0 ? (
                <div className="empty-sheet glass-sheet">
                  <b>
                    {effectiveGrowthMode === 'snapshot'
                      ? '相较基准快照，暂无明显净增目录'
                      : '近 30 天内未发现大幅修改占用目录'}
                  </b>
                  <p>
                    {effectiveGrowthMode === 'snapshot'
                      ? '若总占用仍有波动，通常来自虚拟内存自动伸缩或刚产生的临时缓存。'
                      : '你可以切回「空间去哪了」查看历史存量占用最大的目录。'}
                  </p>
                </div>
              ) : (
                <div className="glass-sheet diag-growth-list">
                  {growthList.map((e) => (
                    <GrowthRow
                      key={e.path}
                      entry={e}
                      mode={effectiveGrowthMode}
                      maxMetric={maxGrowthMetric}
                      groupName={groupNameMap.get(e.groupId) ?? ''}
                      onOpen={openPath}
                      onAsk={askAboutEntry}
                    />
                  ))}
                </div>
              )}
            </div>
          ) : null}

          {diagnose.caveats.length > 0 ? (
            <div className="view-footnote diag-caveats">
              {diagnose.caveats.map((c, i) => (
                <div key={i}>• {c}</div>
              ))}
            </div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
