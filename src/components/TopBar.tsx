import { useCountUp } from '../hooks';
import { itemCleanedMb, LOCKED_CATS, useStore } from '../state/store';
import { fmtBytes, fmtSize } from '../types';
import { LiquidButton } from './LiquidKit';

export function TopBar() {
  const {
    scan,
    checked,
    progress,
    scanning,
    planning,
    cleaning,
    cleanProgress,
    cleanDoneIds,
    cleanItemStats,
    lastClean,
    moveProgress,
    organizeProgress,
    settings,
    startScan,
    resetDefault,
    openConfirm,
    showSettings,
  } = useStore();

  const allEditable = scan
    ? scan.categories
        .filter((c) => !LOCKED_CATS.has(c.id))
        .flatMap((c) => c.items)
        .filter((i) => !i.pending)
    : [];
  const checkedItems = allEditable.filter((i) => checked[i.id]);
  const hasAnyJunk = scan
    ? scan.categories
        .filter((c) => c.group === 1 && !LOCKED_CATS.has(c.id))
        .some((c) => c.items.some((i) => !i.pending))
    : false;
  const hasDefaultItem = allEditable.some((i) => i.defaultOn);

  const doneSet = cleaning ? new Set(cleanDoneIds) : null;
  const rawSelMb = checkedItems.reduce((s, i) => {
    if (!doneSet) return s + i.mb;
    return s + Math.max(0, i.mb - itemCleanedMb(i, doneSet, cleanItemStats[i.id]));
  }, 0);

  const bigSelCount = checkedItems.filter((i) => i.cat === 'big').length;
  const count = checkedItems.length;
  const isIdle = !scan && !scanning;
  const isCleanDone = !isIdle && !scanning && !cleaning && !!lastClean && count === 0;

  // 对原始 MB 连续插值，避免从 GB 递减跨过 1024 MB 到 MB 时出现数值回跳
  const shownMb = useCountUp(isIdle || scanning ? 0 : rawSelMb, cleaning ? 180 : 300);
  const clampedMb = shownMb < 0.05 ? 0 : shownMb;
  const useGb = clampedMb >= 1024;
  const heroText = useGb
    ? (clampedMb / 1024).toFixed(2)
    : clampedMb > 0 && clampedMb < 10
      ? clampedMb.toFixed(1)
      : Math.round(clampedMb).toString();
  const permanent = (settings?.deleteMode ?? 'permanent') === 'permanent';

  const busy = scanning || planning || cleaning || !!moveProgress || !!organizeProgress;
  const indeterminate =
    planning ||
    (cleaning &&
      (!cleanProgress ||
        cleanProgress.phase === 'elevating' ||
        cleanProgress.totalFiles === 0));
  let pct = 0;
  if (cleaning && cleanProgress && cleanProgress.totalFiles > 0) {
    pct = (cleanProgress.doneFiles / cleanProgress.totalFiles) * 100;
  } else if (moveProgress) {
    pct =
      moveProgress.totalBytes > 0
        ? (moveProgress.doneBytes / moveProgress.totalBytes) * 100
        : (moveProgress.step / Math.max(1, moveProgress.totalSteps)) * 100;
  } else if (scanning) {
    pct = progress.total > 0 ? (progress.done / progress.total) * 100 : 12;
  } else if (organizeProgress) {
    pct = organizeProgress.total > 0 ? (organizeProgress.done / organizeProgress.total) * 100 : 50;
  }

  let kicker = '可安全释放空间';
  let kickerCls = 'hero-kicker';
  if (isIdle) kicker = '准备就绪';
  else if (scanning) kicker = '正在全面扫描…';
  else if (cleaning) {
    kicker = cleanProgress?.phase === 'elevating' ? '等待管理员授权…' : '正在清理垃圾…';
  } else if (isCleanDone) {
    kicker = '清理完成';
    kickerCls = 'hero-kicker done';
  }

  const showScanAsPrimary =
    !cleaning && !planning && (isIdle || (count === 0 && (!!lastClean || !hasAnyJunk)));

  return (
    <>
      <div className="hero">
        <div className="hero-left">
          <div className={kickerCls}>{kicker}</div>
          {isIdle ? (
            <div className="hero-title">等待开始扫描</div>
          ) : scanning ? (
            <div className="hero-num">
              <b>{Math.round(pct)}</b>
              <span>%</span>
            </div>
          ) : (
            <div className={`hero-num ${cleaning ? 'counting' : ''}`}>
              <b>{heroText}</b>
              <span>{useGb ? 'GB' : 'MB'}</span>
            </div>
          )}
          <div className="hero-sub">
            {isIdle ? (
              '先扫描回收站、临时文件与常用软件缓存，绝不触碰聊天记录与个人文件'
            ) : scanning ? (
              <>
                正在检查：{progress.name || '准备中'}（{progress.done} / {progress.total}）
              </>
            ) : cleaning ? (
              cleanProgress?.phase === 'elevating' ? (
                '请在系统授权弹窗中点击「是」继续清理'
              ) : (
                <>
                  正在清理：{cleanProgress?.itemName || '处理中'}
                  {cleanProgress && cleanProgress.totalFiles > 0
                    ? `（${Math.min(cleanProgress.doneFiles, cleanProgress.totalFiles).toLocaleString()} / ${cleanProgress.totalFiles.toLocaleString()}）`
                    : ''}
                </>
              )
            ) : isCleanDone && lastClean ? (
              lastClean.deletedFiles > 0
                ? `刚刚已释放 ${fmtBytes(lastClean.freedBytes)}（共清理 ${lastClean.deletedFiles.toLocaleString()} 个文件）· 明细可在「设置 → 清理记录」查看`
                : '可安全清理的垃圾已全部清空'
            ) : scan ? (
              <>
                {lastClean && lastClean.deletedFiles > 0
                  ? `刚刚已释放 ${fmtBytes(lastClean.freedBytes)} · `
                  : ''}
                {count > 0
                  ? `已勾选 ${count} 项（共发现 ${fmtSize(scan.totalMb)}）`
                  : hasAnyJunk
                    ? `共发现 ${fmtSize(scan.totalMb)}，勾选需要清理的项目`
                    : '未发现需要清理的垃圾文件'}
                {bigSelCount > 0 ? ` · 含 ${bigSelCount} 个大文件` : ''}
                {count > 0 ? ` · ${permanent ? '直接清理释放空间' : '移入回收站'}` : ''}
              </>
            ) : null}
          </div>
        </div>

        <div className="hero-acts">
          {!isIdle && !scanning && !cleaning && hasDefaultItem ? (
            <LiquidButton variant="glass" size="md" onClick={resetDefault} disabled={planning}>
              恢复默认
            </LiquidButton>
          ) : null}
          {!showScanAsPrimary && !scanning && !cleaning ? (
            <LiquidButton variant="glass" size="md" onClick={() => startScan()} disabled={planning}>
              重新扫描
            </LiquidButton>
          ) : null}
          <LiquidButton
            variant="glass"
            size="md"
            onClick={() => showSettings(true)}
            disabled={planning || cleaning}
          >
            设置
          </LiquidButton>
          {scanning ? (
            <LiquidButton variant="primary" size="md" disabled>
              扫描中…
            </LiquidButton>
          ) : showScanAsPrimary ? (
            <LiquidButton variant="primary" size="md" sheen onClick={() => startScan()}>
              {isIdle ? '开始扫描' : '重新扫描'}
            </LiquidButton>
          ) : (
            <LiquidButton
              variant="primary"
              size="md"
              sheen={count > 0 && !planning && !cleaning}
              onClick={() => openConfirm()}
              disabled={!count || planning || cleaning}
            >
              {planning ? '准备中…' : cleaning ? '清理中…' : '一键清理'}
            </LiquidButton>
          )}
        </div>
      </div>

      <div className={`thin-progress ${busy ? 'busy' : ''} ${indeterminate ? 'indet' : ''}`} aria-hidden={!busy}>
        <i style={indeterminate ? undefined : { width: `${Math.max(busy ? 4 : 0, Math.min(100, pct)).toFixed(1)}%` }} />
      </div>
    </>
  );
}
