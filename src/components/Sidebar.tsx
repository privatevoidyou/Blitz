import { useEffect } from 'react';
import { api, isTauriRuntime } from '../api';
import { itemCleanedMb, useStore } from '../state/store';
import { fmtSize, type Category, type CleanItemStat, type NavSection } from '../types';
import { Icon } from './Icons';

interface NavEntry {
  id: NavSection;
  name: string;
  icon: string;
  meta: string;
  badge?: number;
}

function compactMb(mb: number): string {
  if (mb <= 0) return '';
  if (mb >= 1024) return `${(mb / 1024).toFixed(2)} GB`;
  if (mb >= 100) return `${Math.round(mb)} MB`;
  return fmtSize(mb);
}

function catMeta(
  c: Category | undefined,
  id: NavSection,
  doneSet: Set<string> | null,
  stats: Record<string, CleanItemStat>,
): string {
  if (!c) return '';
  const liveMb = (items: Category['items']) =>
    items.reduce((s, i) => {
      if (!doneSet) return s + i.mb;
      return s + Math.max(0, i.mb - itemCleanedMb(i, doneSet, stats[i.id]));
    }, 0);
  if (id === 'move') {
    return compactMb(c.items.reduce((s, i) => s + i.mb, 0));
  }
  if (id === 'big') {
    return compactMb(liveMb(c.items.filter((i) => !i.pending)));
  }
  if (id === 'reg' || id === 'lnk') {
    const tot = c.items
      .filter((i) => !doneSet || !doneSet.has(i.id))
      .reduce((s, i) => s + i.files, 0);
    return tot > 0 ? `${tot} 项` : '';
  }
  return compactMb(liveMb(c.items));
}

export function Sidebar() {
  const {
    scan,
    cat,
    disks,
    mem,
    unreadProposals,
    moveRecords,
    cleaning,
    cleanDoneIds,
    cleanItemStats,
    setCat,
    refreshMem,
  } = useStore();

  useEffect(() => {
    void refreshMem();
    const timer = window.setInterval(() => {
      if (!document.hidden) void refreshMem();
    }, 10000);
    return () => window.clearInterval(timer);
  }, [refreshMem]);
  const byId = new Map((scan?.categories ?? []).map((c) => [c.id, c]));
  const doneSet = cleaning ? new Set(cleanDoneIds) : null;
  const observingMoves = moveRecords.filter(
    (m) => m.status === 'observing' && m.backupExists,
  ).length;

  const cleanGroup: NavEntry[] = [
    { id: 'sys', name: '系统垃圾', icon: 'sys', meta: catMeta(byId.get('sys'), 'sys', doneSet, cleanItemStats) },
    { id: 'app', name: '软件缓存', icon: 'app', meta: catMeta(byId.get('app'), 'app', doneSet, cleanItemStats) },
    { id: 'lnk', name: '无效快捷方式', icon: 'lnk', meta: catMeta(byId.get('lnk'), 'lnk', doneSet, cleanItemStats) },
    { id: 'reg', name: '注册表残留', icon: 'reg', meta: catMeta(byId.get('reg'), 'reg', doneSet, cleanItemStats) },
  ];
  const agentCat = byId.get('agent');
  if (agentCat && agentCat.items.length > 0) {
    cleanGroup.push({
      id: 'agent',
      name: 'AI 推荐',
      icon: 'spark',
      meta: '',
      badge: unreadProposals || agentCat.items.length,
    });
  }

  const spaceGroup: NavEntry[] = [
    { id: 'diagnose', name: 'C 盘体检', icon: 'pulse', meta: '' },
    { id: 'booster', name: '内存加速', icon: 'bolt', meta: mem ? `${mem.percent}%` : '' },
    {
      id: 'move',
      name: '卸载与搬家',
      icon: 'move',
      meta: '',
      badge: observingMoves > 0 ? observingMoves : undefined,
    },
    { id: 'big', name: '大文件', icon: 'big', meta: catMeta(byId.get('big'), 'big', doneSet, cleanItemStats) },
  ];

  const organizeGroup: NavEntry[] = [
    { id: 'dup', name: '重复文件', icon: 'dup', meta: '' },
    { id: 'startup', name: '开机启动', icon: 'startup', meta: '' },
    { id: 'archive', name: '文件归档', icon: 'archive', meta: '' },
    { id: 'treemap', name: '空间分布', icon: 'treemap', meta: '' },
  ];

  const renderGroup = (title: string, items: NavEntry[]) => (
    <div className="nav-group">
      <div className="nav-cap">{title}</div>
      {items.map((item) => (
        <button
          key={item.id}
          type="button"
          className={`nav-item ${cat === item.id ? 'on' : ''}`}
          onClick={() => setCat(item.id)}
        >
          <Icon name={item.icon} />
          <span className="nav-nm">{item.name}</span>
          {item.badge ? (
            <span className="nav-badge">{item.badge}</span>
          ) : item.meta ? (
            <span className="nav-val">{item.meta}</span>
          ) : null}
        </button>
      ))}
    </div>
  );

  const cDisk = disks.find((d) => d.drive === 'C:') ?? disks[0];
  const cPct = cDisk && cDisk.totalGb > 0 ? Math.min(100, (cDisk.usedGb / cDisk.totalGb) * 100) : 0;

  return (
    <nav className="side" aria-label="主导航">
      <div className="side-scroll">
        {renderGroup('一键清理', cleanGroup)}
        {renderGroup('软件与空间', spaceGroup)}
        {renderGroup('实用整理', organizeGroup)}
      </div>

      <div className="side-dock">
        {cDisk ? (
          <button
            type="button"
            className="disk-card"
            onClick={() => setCat('diagnose')}
            title="打开 C 盘空间体检，查看空间去向与恢复建议"
          >
            <div className="disk-card-row">
              <span>本地磁盘 ({cDisk.drive})</span>
              <b>{cPct.toFixed(0)}%</b>
            </div>
            <div className="meter">
              <i className={cPct > 85 ? 'warn' : ''} style={{ width: `${cPct.toFixed(1)}%` }} />
            </div>
            <div className="disk-card-sub">
              可用 {cDisk.freeGb} GB · 共 {cDisk.totalGb} GB
            </div>
          </button>
        ) : null}
        {mem ? (
          <div className="mem-card-wrap">
            <button
              type="button"
              className="disk-card mem-card"
              onClick={() => setCat('booster')}
              title="打开内存加速，温和关闭占用应用并整理后台内存"
            >
              <div className="disk-card-row">
                <span>系统内存</span>
                <b>{mem.percent}%</b>
              </div>
              <div className="meter">
                <i className={mem.percent >= 80 ? 'warn' : ''} style={{ width: `${Math.min(100, mem.percent)}%` }} />
              </div>
            </button>
            {isTauriRuntime() ? (
              <button
                type="button"
                className="mem-pop-btn"
                onClick={() => api.toggleBoosterPopup()}
                title="呼出托盘内存加速悬浮小窗"
                aria-label="呼出悬浮加速小窗"
              >
                <Icon name="popup" />
              </button>
            ) : null}
          </div>
        ) : null}
      </div>
    </nav>
  );
}
