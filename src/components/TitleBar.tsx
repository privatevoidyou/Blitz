import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect, useState } from 'react';
import { isTauriRuntime } from '../api';
import { useStore } from '../state/store';
import { fmtBytes, fmtSize } from '../types';
import { BrandMark, Icon } from './Icons';

export function TitleBar() {
  const {
    scan,
    scanning,
    planning,
    cleaning,
    cleanProgress,
    lastClean,
    isElevated,
    progress,
    moveProgress,
    organizeProgress,
    diagnosing,
    diagnoseProgress,
    sending,
    activeTool,
    unreadProposals,
    toast,
    setCat,
    showSettings,
    cycleTheme,
    relaunchAdmin,
  } = useStore();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const win = getCurrentWindow();
    win.isMaximized().then(setMaximized).catch(() => {});
    const onResize = () => {
      win.isMaximized().then(setMaximized).catch(() => {});
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  const handleDrag = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!isTauriRuntime()) return;
    if ((e.target as HTMLElement).closest('button')) return;
    if (e.detail === 2) {
      getCurrentWindow()
        .toggleMaximize()
        .then(() => getCurrentWindow().isMaximized().then(setMaximized))
        .catch(() => {});
      return;
    }
    if (e.button === 0) {
      getCurrentWindow().startDragging().catch(() => {});
    }
  };

  let statusText = lastClean
    ? lastClean.failedCount && lastClean.failedCount > 0
      ? `部分清理完成 · 失败 ${lastClean.failedCount} 个`
      : lastClean.deletedFiles > 0
        ? lastClean.deleteMode === 'recycle'
          ? `清理完成 · 已移入回收站 ${fmtBytes(lastClean.freedBytes)}`
          : `清理完成 · 已释放 ${fmtBytes(lastClean.freedBytes)}`
        : (lastClean.skippedCount ?? 0) > 0
          ? '目标文件被占用 · 已安全跳过'
          : '清理完成 · 电脑很干净'
    : scan
      ? scan.totalMb > 0
        ? `扫描完成 · 共发现 ${fmtSize(scan.totalMb)} 可清理`
        : '扫描完成 · 电脑很干净'
      : '准备就绪 · 点击开始扫描';
  let statusTone: 'idle' | 'busy' | 'notice' = 'idle';
  let clickable = false;

  if (cleaning && cleanProgress) {
    statusTone = 'busy';
    if (cleanProgress.phase === 'elevating') {
      statusText = '等待管理员授权…';
    } else {
      const pct =
        cleanProgress.totalFiles > 0
          ? Math.min(100, Math.round((cleanProgress.doneFiles / cleanProgress.totalFiles) * 100))
          : 0;
      statusText = `正在清理 · ${cleanProgress.itemName || '处理中'}${cleanProgress.totalFiles > 0 ? ` (${pct}%)` : ''}`;
    }
  } else if (planning) {
    statusTone = 'busy';
    statusText = '正在准备清理…';
  } else if (moveProgress) {
    statusTone = 'busy';
    statusText =
      moveProgress.totalBytes > 0
        ? `${moveProgress.label} ${fmtBytes(moveProgress.doneBytes)} / ${fmtBytes(moveProgress.totalBytes)}`
        : `${moveProgress.label}`;
  } else if (scanning) {
    statusTone = 'busy';
    statusText = `正在扫描 · ${progress.done} / ${progress.total} ${progress.name || ''}`.trim();
  } else if (diagnosing) {
    statusTone = 'busy';
    statusText = diagnoseProgress?.total
      ? `正在体检 C 盘 · ${diagnoseProgress.done} / ${diagnoseProgress.total} ${diagnoseProgress.name || ''}`.trim()
      : '正在体检 C 盘空间…';
  } else if (organizeProgress) {
    statusTone = 'busy';
    statusText = organizeProgress.total
      ? `${organizeProgress.phase} ${organizeProgress.done} / ${organizeProgress.total}`
      : `${organizeProgress.phase} 已遍历 ${organizeProgress.done} 项`;
  } else if (sending) {
    const toolLabel: Record<string, string> = {
      get_scan_summary: '扫描结果',
      inspect_directory: '目录占用',
      get_item_detail: '条目详情',
      list_installed_apps: '已装软件',
      disk_usage: '磁盘空间',
      list_startup_items: '开机启动项',
      list_move_records: '搬家记录',
      propose_cleanup_items: '整理建议',
      propose_uninstall_apps: '核对卸载入口',
      cli_snapshot: '本机摘要',
      codex_cli: 'Codex 分析',
      claude_cli: 'Claude 分析',
    };
    statusTone = 'busy';
    statusText = activeTool ? `AI 正在查看${toolLabel[activeTool] ?? '信息'}…` : 'AI 正在思考回复…';
  } else if (toast) {
    statusTone = 'notice';
    statusText = toast;
    clickable = unreadProposals > 0 && toast.includes('AI 推荐');
  } else if (unreadProposals > 0) {
    statusTone = 'notice';
    statusText = `收到 ${unreadProposals} 条新清理建议（未勾选）· 点击查看`;
    clickable = true;
  }

  return (
    <header className="titlebar" data-tauri-drag-region onMouseDown={handleDrag}>
      <div className="tb-left" data-tauri-drag-region>
        <BrandMark size={18} />
        <span className="tb-name">Cleara</span>
        {!isTauriRuntime() ? (
          <span className="tb-preview">预览数据</span>
        ) : isElevated ? (
          <span className="tb-admin" title="当前已以管理员身份运行，清理系统目录和搬家无需重复弹窗">
            管理员
          </span>
        ) : (
          <button
            type="button"
            className="tb-elevate"
            onClick={() => relaunchAdmin()}
            title="以管理员身份运行，避免清理系统目录时重复弹出授权窗口"
          >
            管理员模式
          </button>
        )}
      </div>

      <button
        type="button"
        className={`tb-status ${statusTone} ${clickable ? 'clickable' : ''}`}
        onClick={() => {
          if (clickable) setCat('agent');
        }}
        title={clickable ? '跳转到 AI 推荐列表' : statusText}
      >
        <i className="tb-dot" />
        <span>{statusText}</span>
      </button>

      <div className="tb-right">
        <button
          type="button"
          className="tb-tool"
          onClick={() => cycleTheme()}
          title="切换毛玻璃主题"
          aria-label="切换毛玻璃主题"
        >
          <Icon name="palette" />
        </button>
        <button
          type="button"
          className="tb-tool"
          onClick={() => showSettings(true)}
          title="设置"
          aria-label="打开设置"
        >
          <Icon name="gear" />
        </button>
        <span className="tb-div" aria-hidden="true" />
        <button
          type="button"
          className="tb-win"
          aria-label="最小化"
          onClick={() => {
            if (isTauriRuntime()) getCurrentWindow().minimize().catch(() => {});
          }}
        >
          <svg viewBox="0 0 12 12">
            <path d="M2.5 6h7" />
          </svg>
        </button>
        <button
          type="button"
          className="tb-win"
          aria-label={maximized ? '向下还原' : '最大化'}
          onClick={() => {
            if (!isTauriRuntime()) return;
            const win = getCurrentWindow();
            win
              .toggleMaximize()
              .then(() => win.isMaximized().then(setMaximized))
              .catch(() => {});
          }}
        >
          {maximized ? (
            <svg viewBox="0 0 12 12">
              <rect x="2.5" y="4" width="5.5" height="5.5" rx="0.8" />
              <path d="M4.5 4V2.8a.6.6 0 01.6-.6h4.1a.6.6 0 01.6.6v4.1a.6.6 0 01-.6.6H8" />
            </svg>
          ) : (
            <svg viewBox="0 0 12 12">
              <rect x="2.5" y="2.5" width="7" height="7" rx="1" />
            </svg>
          )}
        </button>
        <button
          type="button"
          className="tb-win close"
          aria-label="关闭"
          onClick={() => {
            if (isTauriRuntime()) getCurrentWindow().close().catch(() => {});
          }}
        >
          <svg viewBox="0 0 12 12">
            <path d="M2.8 2.8l6.4 6.4M9.2 2.8l-6.4 6.4" />
          </svg>
        </button>
      </div>
    </header>
  );
}
