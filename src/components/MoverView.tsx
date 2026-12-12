import { useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../api';
import { useStore } from '../state/store';
import { fmtBytes, type AppInfo, type MovePreflight } from '../types';
import { Icon } from './Icons';
import { LiquidButton, LiquidSegmented } from './LiquidKit';

const STEPS = [
  '复制到目标盘',
  '核对文件完整性',
  '原位置安全备份',
  '建立无损指向',
  '保存搬家记录',
];

export function MoverView() {
  const { apps, moveRecords, moveProgress, disks, theme, refreshAppsAndMoves, sendChat, toast_ } =
    useStore();
  const [tab, setTab] = useState<'apps' | 'records'>('apps');
  const [filter, setFilter] = useState<'all' | 'movable' | 'games'>('all');
  const [query, setQuery] = useState('');
  const [loading, setLoading] = useState(false);
  const [measured, setMeasured] = useState<Record<string, { sizeText: string; sizeMb: number; files: number }>>({});
  const [measuring, setMeasuring] = useState<string | null>(null);
  const [showManual, setShowManual] = useState(false);
  const [customPath, setCustomPath] = useState('');
  const [customName, setCustomName] = useState('');

  // 卸载确认弹窗
  const [uninstallTarget, setUninstallTarget] = useState<AppInfo | null>(null);
  const [uninstalling, setUninstalling] = useState(false);
  const [uninstallErr, setUninstallErr] = useState('');
  const [lastUninstalled, setLastUninstalled] = useState<AppInfo | null>(null);
  const [detailApp, setDetailApp] = useState<AppInfo | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ app: AppInfo; left: number; top: number } | null>(null);
  const [showAllApps, setShowAllApps] = useState(false);

  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setCtxMenu(null);
    };
    window.addEventListener('click', close);
    window.addEventListener('scroll', close, true);
    window.addEventListener('resize', close);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('click', close);
      window.removeEventListener('scroll', close, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('keydown', onKey);
    };
  }, [ctxMenu]);

  useEffect(() => {
    if (!detailApp) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setDetailApp(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [detailApp]);

  const openSystemAppsFor = async (name: string) => {
    try {
      await navigator.clipboard.writeText(name);
    } catch {
      /* ignore clipboard deny */
    }
    api
      .openSystemTool('installed_apps')
      .then(() => toast_(`已复制「${name}」，在打开的系统应用页粘贴搜索即可卸载`))
      .catch((e) => toast_(String(e)));
  };

  const openAppCtx = (e: React.MouseEvent, app: AppInfo) => {
    e.preventDefault();
    e.stopPropagation();
    const menuW = 250;
    const menuH = 320;
    const pad = 8;
    setCtxMenu({
      app,
      left: Math.max(pad, Math.min(e.clientX, window.innerWidth - menuW - pad)),
      top: Math.max(pad, Math.min(e.clientY, window.innerHeight - menuH - pad)),
    });
  };

  const ntfsTargets = useMemo(
    () =>
      disks
        .filter((d) => d.drive !== 'C:' && d.fs.toUpperCase() === 'NTFS')
        .sort((a, b) => b.freeGb - a.freeGb),
    [disks],
  );
  const [targetDrive, setTargetDrive] = useState<string>('');

  useEffect(() => {
    if (!targetDrive && ntfsTargets[0]) {
      setTargetDrive(ntfsTargets[0].drive);
    }
  }, [ntfsTargets, targetDrive]);

  const reload = () => {
    setLoading(true);
    refreshAppsAndMoves().finally(() => setLoading(false));
  };

  useEffect(() => {
    setLoading(true);
    refreshAppsAndMoves().finally(() => setLoading(false));
  }, [refreshAppsAndMoves]);

  // 搬家预检与执行模态状态
  const [modalOpen, setModalOpen] = useState(false);
  const [checking, setChecking] = useState(false);
  const [preflight, setPreflight] = useState<MovePreflight | null>(null);
  const [running, setRunning] = useState(false);
  const [moveError, setMoveError] = useState('');
  const [busyRecordId, setBusyRecordId] = useState<string | null>(null);
  const [confirmPurgeId, setConfirmPurgeId] = useState<string | null>(null);
  const pfSeqRef = useRef(0);
  const anyMutating = running || busyRecordId !== null || uninstalling;

  const isMovable = (a: AppInfo) => {
    if (a.canMove) return true;
    const m = a.location ? measured[a.location] : undefined;
    const sizeOnlyBlocked = a.reason.startsWith('大小未知') || a.reason.startsWith('占用较小');
    return a.drive === 'C:' && !!a.location && !a.isJunction && sizeOnlyBlocked && (m ? m.sizeMb >= 50 : false);
  };

  const visibleApps = useMemo(() => {
    const q = query.trim().toLowerCase();
    return apps.filter((a) => {
      if (filter === 'movable' && !isMovable(a)) {
        return false;
      }
      if (filter === 'games' && a.source !== 'steam' && a.source !== 'epic') {
        return false;
      }
      if (
        q &&
        !a.name.toLowerCase().includes(q) &&
        !a.publisher.toLowerCase().includes(q) &&
        !a.location.toLowerCase().includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [apps, filter, query, measured]);

  const movableCount = useMemo(() => apps.filter((a) => isMovable(a)).length, [apps, measured]);
  const observingCount = moveRecords.filter((m) => m.status === 'observing' && m.backupExists).length;

  useEffect(() => {
    setShowAllApps(false);
  }, [filter, query]);

  useEffect(() => {
    if (!uninstallTarget && !modalOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (uninstallTarget && !uninstalling) {
        setUninstallTarget(null);
        setUninstallErr('');
      } else if (modalOpen && !running) {
        pfSeqRef.current++;
        setModalOpen(false);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [uninstallTarget, uninstalling, modalOpen, running]);

  const confirmUninstall = async () => {
    if (!uninstallTarget || uninstalling) return;
    setUninstalling(true);
    setUninstallErr('');
    try {
      const msg = await api.uninstallApp(uninstallTarget.id);
      toast_(msg);
      setLastUninstalled(uninstallTarget);
      setUninstallTarget(null);
      setUninstallErr('');
    } catch (e) {
      const errMsg = String(e);
      setUninstallErr(errMsg);
      toast_(`无法卸载：${errMsg}`);
    } finally {
      setUninstalling(false);
    }
  };

  const openPreflight = async (name: string, path: string, driveOverride?: string) => {
    const drive = driveOverride || targetDrive || ntfsTargets[0]?.drive || 'D:';
    if (!path.trim()) {
      toast_('请输入要搬家的文件夹完整路径');
      return;
    }
    const mySeq = ++pfSeqRef.current;
    setModalOpen(true);
    setChecking(true);
    setPreflight(null);
    setMoveError('');
    try {
      const pf = await api.preflightMove(name, path.trim(), drive);
      if (mySeq !== pfSeqRef.current) return;
      setPreflight(pf);
    } catch (e) {
      if (mySeq !== pfSeqRef.current) return;
      setMoveError(String(e));
    } finally {
      if (mySeq === pfSeqRef.current) setChecking(false);
    }
  };

  const runMove = async () => {
    if (!preflight || !preflight.ok || anyMutating) return;
    setRunning(true);
    setMoveError('');
    useStore.setState({
      moveProgress: {
        step: 1,
        totalSteps: 5,
        label: '正在准备搬家…',
        doneBytes: 0,
        totalBytes: preflight.sourceBytes,
        doneFiles: 0,
        totalFiles: preflight.sourceFiles,
      },
    });
    try {
      const rec = await api.executeMove(preflight.appName, preflight.sourcePath, preflight.targetDrive);
      toast_(`「${rec.appName}」已搬到 ${rec.targetPath}，原备份会先保留，用着没问题再清理即可`);
      setModalOpen(false);
      setTab('records');
      await refreshAppsAndMoves();
    } catch (e) {
      setMoveError(String(e));
    } finally {
      setRunning(false);
      useStore.setState({ moveProgress: null });
    }
  };

  const measureApp = async (a: AppInfo) => {
    if (!a.location || measuring) return;
    setMeasuring(a.location);
    try {
      const m = await api.measureDir(a.location);
      setMeasured((prev) => ({
        ...prev,
        [a.location]: { sizeText: m.sizeText, sizeMb: m.sizeMb, files: m.files },
      }));
    } catch (e) {
      toast_(`测算失败：${String(e)}`);
    } finally {
      setMeasuring(null);
    }
  };

  const doPurge = async (id: string) => {
    if (anyMutating) return;
    setBusyRecordId(id);
    try {
      const reclaimed = await api.purgeMoveBackup(id);
      toast_(`旧备份已清理，真实腾出 ${fmtBytes(reclaimed)}`);
      setConfirmPurgeId(null);
      await refreshAppsAndMoves();
    } catch (e) {
      toast_(`清理失败：${String(e)}`);
    } finally {
      setBusyRecordId(null);
    }
  };

  const doRevert = async (id: string) => {
    if (anyMutating) return;
    setBusyRecordId(id);
    try {
      const rec = await api.revertMove(id);
      toast_(rec.revertNote || `已将「${rec.appName}」安全还原回原位置`);
      await refreshAppsAndMoves();
    } catch (e) {
      toast_(`还原失败：${String(e)}`);
    } finally {
      setBusyRecordId(null);
    }
  };

  return (
    <div className="view-pad">
      <div className="view-head glass-card">
        <div className="view-head-copy">
          <h2>
            卸载与搬家
            <span className="view-stat">共 {apps.length} 款软件</span>
          </h2>
          <p>
            一键调用软件自带卸载程序清理不用的应用，或把占 C 盘的大软件无损搬到其他盘，搬家后随时可还原。
          </p>
        </div>
        <div className="view-head-acts">
          <LiquidButton variant="glass" size="sm" disabled={loading} onClick={reload}>
            <Icon name="refresh" />
            {loading ? '刷新中…' : '刷新'}
          </LiquidButton>
          <LiquidSegmented
            theme={theme}
            width={220}
            height={34}
            value={tab}
            onChange={setTab}
            options={[
              { value: 'apps', label: '软件列表' },
              {
                value: 'records',
                label: observingCount ? `搬家记录 (${observingCount})` : `搬家记录 (${moveRecords.length})`,
              },
            ]}
          />
        </div>
      </div>

      {tab === 'apps' ? (
        <>
          {lastUninstalled ? (
            <div className="dup-bar glass-card">
              <span>
                已启动 <b>{lastUninstalled.name}</b> 的卸载向导，完成后点「刷新列表」更新状态。
              </span>
              <div className="app-row-btns">
                {lastUninstalled.location ? (
                  <button
                    className="mini-glass"
                    onClick={() =>
                      api.openInExplorer(lastUninstalled.location).catch((e) => toast_(String(e)))
                    }
                  >
                    检查残留目录
                  </button>
                ) : null}
                <LiquidButton
                  variant="glass"
                  size="sm"
                  onClick={() => {
                    setLastUninstalled(null);
                    reload();
                  }}
                >
                  刷新列表
                </LiquidButton>
              </div>
            </div>
          ) : null}

          <div className="toolbar-row">
            <div className="search-pill glass-card">
              <Icon name="search" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="搜索软件名称、厂商或安装位置…"
              />
            </div>
            <LiquidSegmented
              theme={theme}
              width={276}
              height={34}
              value={filter}
              onChange={setFilter}
              options={[
                { value: 'all', label: '全部软件' },
                { value: 'movable', label: `可搬家${movableCount ? ` (${movableCount})` : ''}` },
                { value: 'games', label: '游戏' },
              ]}
            />
          </div>

          {ntfsTargets.length > 0 ? (
            <div className="target-bar">
              <span className="target-lbl">搬家默认放到：</span>
              <div className="target-pills">
                {ntfsTargets.map((d) => (
                  <button
                    key={d.drive}
                    type="button"
                    className={`mini-glass ${targetDrive === d.drive ? 'on' : ''}`}
                    onClick={() => setTargetDrive(d.drive)}
                  >
                    {d.drive} 盘（剩 {d.freeGb} GB）
                  </button>
                ))}
              </div>
              <button
                type="button"
                className="link-btn"
                style={{ marginLeft: 'auto' }}
                onClick={() => setShowManual((v) => !v)}
              >
                {showManual ? '收起手动路径' : '手动搬家文件夹'}
              </button>
            </div>
          ) : null}

          {showManual ? (
            <div className="custom-move glass-card">
              <input
                className="glass-inp sm"
                style={{ width: 132, flex: '0 0 132px', minWidth: 110 }}
                value={customName}
                onChange={(e) => setCustomName(e.target.value)}
                placeholder="软件名称（可选）"
              />
              <input
                className="glass-inp sm"
                value={customPath}
                onChange={(e) => setCustomPath(e.target.value)}
                placeholder="粘贴 C 盘软件文件夹路径，例如 C:\Program Files\某软件"
                onKeyDown={(e) => {
                  if (e.key === 'Enter') openPreflight(customName, customPath);
                }}
              />
              <LiquidButton
                variant="glass"
                size="sm"
                disabled={!customPath.trim() || !targetDrive}
                onClick={() => openPreflight(customName, customPath)}
              >
                检测能否搬家
              </LiquidButton>
            </div>
          ) : null}

          {loading && apps.length === 0 ? (
            <div className="empty-glass glass-card">
              <span className="spin" />
              <b>正在读取已安装软件列表…</b>
            </div>
          ) : visibleApps.length === 0 ? (
            <div className="empty-glass glass-card">
              <b>没有找到匹配的软件</b>
              <p>可以清空搜索词，或切回「全部软件」查看。</p>
            </div>
          ) : (
            <div className="glass-sheet">
              {(showAllApps ? visibleApps : visibleApps.slice(0, 120)).map((a) => {
                const m = a.location ? measured[a.location] : undefined;
                const sizeText = m ? m.sizeText : a.sizeText;
                const canMoveNow = isMovable(a);
                const metaLine = [a.publisher, a.version ? `v${a.version}` : '', a.drive ? `${a.drive} 盘` : '']
                  .filter(Boolean)
                  .join(' · ');
                return (
                  <div
                    className="sheet-item"
                    key={a.id || `${a.name}-${a.location}`}
                    onContextMenu={(e) => openAppCtx(e, a)}
                  >
                    <div className="app-line" title="右键可打开安装目录、查看详情或复制路径">
                      <div className="app-row-main">
                        <div className="app-row-title">
                          <b>{a.name}</b>
                          {a.source === 'steam' || a.source === 'epic' ? (
                            <em className="pill-accent">{a.source.toUpperCase()}</em>
                          ) : null}
                          {a.isJunction ? <em className="pill-ok">已搬家</em> : null}
                        </div>
                        <div className="app-row-why">
                          {metaLine ? `${metaLine} · ` : ''}
                          {m ? `共 ${m.files.toLocaleString()} 个文件` : a.reason}
                        </div>
                      </div>
                      <div className="app-row-right horizontal">
                        <span className="app-row-size">{sizeText}</span>
                        <div className="app-row-btns">
                          {a.location && !m && a.sizeMb === 0 ? (
                            <button
                              className="mini-glass"
                              disabled={measuring === a.location}
                              onClick={() => measureApp(a)}
                            >
                              {measuring === a.location ? '测算中…' : '测大小'}
                            </button>
                          ) : null}
                          <button
                            className="mini-glass"
                            onClick={() =>
                              sendChat(
                                `我电脑里装了「${a.name}」（${a.publisher || '未知厂商'}，约 ${sizeText}），它是干什么用的？平时不用可以安全卸载吗？`,
                              )
                            }
                            title="问问 AI 这个软件有没有用"
                          >
                            问 AI
                          </button>
                          {canMoveNow && targetDrive ? (
                            <LiquidButton
                              variant="glass"
                              size="sm"
                              disabled={anyMutating}
                              onClick={() => openPreflight(a.name, a.location)}
                            >
                              搬到 {targetDrive}
                            </LiquidButton>
                          ) : null}
                          {a.canUninstall ? (
                            <LiquidButton
                              variant="danger"
                              size="sm"
                              disabled={anyMutating}
                              onClick={() => setUninstallTarget(a)}
                            >
                              卸载
                            </LiquidButton>
                          ) : (
                            <button
                              type="button"
                              className="mini-glass"
                              disabled={anyMutating}
                              onClick={() => openSystemAppsFor(a.name)}
                              title={a.uninstallHint || '在 Windows「已安装的应用」中查看并卸载'}
                            >
                              系统卸载
                            </button>
                          )}
                        </div>
                      </div>
                    </div>
                  </div>
                );
              })}
              {!showAllApps && visibleApps.length > 120 ? (
                <div className="sheet-item" style={{ justifyContent: 'center', padding: '10px 14px' }}>
                  <button
                    type="button"
                    className="mini-glass"
                    onClick={() => setShowAllApps(true)}
                  >
                    展开全部 {visibleApps.length} 款软件（还有 {visibleApps.length - 120} 款）
                  </button>
                </div>
              ) : null}
            </div>
          )}
        </>
      ) : (
        <div className="list-stack">
          {moveRecords.length === 0 ? (
            <div className="empty-glass glass-card">
              <div className="empty-orb">
                <Icon name="move" />
              </div>
              <b>还没有搬家记录</b>
              <p>从 C 盘搬出的软件会记录在这里；原备份会先保留，用着没问题再清理即可，随时支持还原。</p>
            </div>
          ) : (
            moveRecords.map((r) => {
              const daysLeft = Math.max(0, 7 - Math.floor((Date.now() / 1000 - r.movedAt) / 86400));
              const busy = busyRecordId === r.id;
              return (
                <div className="rec-card glass-card" key={r.id}>
                  <div className="rec-top">
                    <div className="rec-title">
                      <b>{r.appName}</b>
                      {r.status === 'observing' ? (
                        <em className="pill-warn">观察期 · 建议 {daysLeft} 天后再删备份</em>
                      ) : r.status === 'completed' ? (
                        <em className="pill-ok">已完成 · 已腾出 C 盘</em>
                      ) : (
                        <em className="pill-muted">已还原</em>
                      )}
                      {r.junctionValid ? <em className="pill-accent">运行正常</em> : null}
                    </div>
                    <span className="app-row-size">{fmtBytes(r.bytes)}</span>
                  </div>
                  <div className="rec-paths">
                    <div>
                      <span>原位置</span>
                      <code>{r.sourcePath}</code>
                    </div>
                    <div>
                      <span>新位置</span>
                      <code>{r.targetPath}</code>
                    </div>
                    {r.backupExists ? (
                      <div>
                        <span>旧备份位置</span>
                        <code>{r.backupPath}</code>
                      </div>
                    ) : null}
                    {r.revertedBackupPath ? (
                      <div>
                        <span>保留的副本</span>
                        <code>{r.revertedBackupPath}</code>
                      </div>
                    ) : null}
                  </div>
                  {r.revertNote ? <div className="app-row-why">{r.revertNote}</div> : null}
                  <div className="rec-foot">
                    <span>
                      {new Date(r.movedAt * 1000).toLocaleString('zh-CN')} · 共 {r.files.toLocaleString()} 个文件
                    </span>
                    <div className="app-row-btns">
                      {r.status !== 'reverted' ? (
                        <>
                          <LiquidButton
                            variant="glass"
                            size="sm"
                            onClick={() => api.openInExplorer(r.targetPath).catch((e) => toast_(String(e)))}
                          >
                            打开位置
                          </LiquidButton>
                          <LiquidButton
                            variant="glass"
                            size="sm"
                            disabled={anyMutating}
                            onClick={() => doRevert(r.id)}
                          >
                            <Icon name="undo" />
                            {busy ? '处理中…' : '一键还原'}
                          </LiquidButton>
                        </>
                      ) : null}
                      {r.backupExists && r.status === 'observing' ? (
                        confirmPurgeId === r.id ? (
                          <LiquidButton
                            variant="danger"
                            size="sm"
                            disabled={anyMutating}
                            onClick={() => doPurge(r.id)}
                          >
                            {busy ? '清理中…' : '确认删除旧备份'}
                          </LiquidButton>
                        ) : (
                          <LiquidButton
                            variant="primary"
                            size="sm"
                            disabled={anyMutating}
                            onClick={() => setConfirmPurgeId(r.id)}
                          >
                            删旧备份腾空间
                          </LiquidButton>
                        )
                      ) : null}
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>
      )}

      {uninstallTarget ? (
        <div
          className="sheet on"
          onClick={() => {
            if (!uninstalling) {
              setUninstallTarget(null);
              setUninstallErr('');
            }
          }}
        >
          <div className="panel popover-surface" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
            <h3>卸载「{uninstallTarget.name}」</h3>
            <div className="sub">
              {[uninstallTarget.publisher, uninstallTarget.sizeText !== '未知' ? `约 ${uninstallTarget.sizeText}` : '']
                .filter(Boolean)
                .join(' · ') || '已安装软件'}
            </div>
            <ul className="sheet-list">
              <li>
                <Icon name="check" />
                <span>{uninstallTarget.uninstallHint || '将启动该软件自带的官方卸载向导，安全卸载不强删系统文件。'}</span>
              </li>
              <li>
                <Icon name="shield" />
                <span>卸载过程中如弹出系统确认框，按提示操作即可；如不想卸可直接取消。</span>
              </li>
            </ul>
            {uninstallErr ? <div className="errbar">{uninstallErr}</div> : null}
            <div className="row2" style={{ flexWrap: 'wrap' }}>
              <LiquidButton
                variant="glass"
                disabled={uninstalling}
                onClick={() => {
                  setUninstallTarget(null);
                  setUninstallErr('');
                }}
              >
                取消
              </LiquidButton>
              {uninstallErr ? (
                <LiquidButton
                  variant="glass"
                  disabled={uninstalling}
                  onClick={() => {
                    const nm = uninstallTarget.name;
                    setUninstallTarget(null);
                    setUninstallErr('');
                    void openSystemAppsFor(nm);
                  }}
                >
                  打开系统应用页卸载
                </LiquidButton>
              ) : null}
              <LiquidButton variant="danger" disabled={uninstalling} onClick={confirmUninstall}>
                {uninstalling ? '正在启动…' : '启动官方卸载'}
              </LiquidButton>
            </div>
          </div>
        </div>
      ) : null}

      {modalOpen ? (
        <div
          className="sheet on"
          onClick={() => {
            if (!running) {
              pfSeqRef.current++;
              setModalOpen(false);
            }
          }}
        >
          <div className="panel popover-surface" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
            {checking ? (
              <>
                <h3>正在检查能否搬家…</h3>
                <div className="sub">核算文件夹大小、目标盘剩余空间，并检查软件是否正在运行</div>
                <div className="liquid-meter" style={{ margin: '18px 0' }}>
                  <i style={{ width: '48%' }} />
                </div>
                <div className="row2">
                  <LiquidButton variant="glass" onClick={() => setModalOpen(false)}>
                    取消
                  </LiquidButton>
                </div>
              </>
            ) : preflight ? (
              <>
                <h3>将「{preflight.appName}」搬到 {preflight.targetDrive} 盘</h3>
                <div className="sub">
                  {preflight.sourcePath} → {preflight.targetPath}
                </div>

                {!running && ntfsTargets.length > 1 ? (
                  <div className="preflight-drives">
                    <span>目标盘：</span>
                    {ntfsTargets.map((d) => (
                      <button
                        key={d.drive}
                        className={`mini-glass ${preflight.targetDrive === d.drive ? 'on' : ''}`}
                        onClick={() => {
                          setTargetDrive(d.drive);
                          openPreflight(preflight.appName, preflight.sourcePath, d.drive);
                        }}
                      >
                        {d.drive}（剩 {d.freeGb} GB）
                      </button>
                    ))}
                  </div>
                ) : null}

                <div className="summary">
                  <div>
                    <span>软件大小</span>
                    <b>{fmtBytes(preflight.sourceBytes)}</b>
                  </div>
                  <div>
                    <span>文件数量</span>
                    <b>{preflight.sourceFiles.toLocaleString()} 个</b>
                  </div>
                  <div>
                    <span>{preflight.targetDrive} 盘剩余</span>
                    <b>{fmtBytes(preflight.freeBytes)}</b>
                  </div>
                </div>

                {running && moveProgress ? (
                  <div className="move-steps">
                    <div className="move-step-lbl">
                      <b>{moveProgress.label}</b>
                      <span>
                        {moveProgress.totalBytes > 0
                          ? `${Math.round((moveProgress.doneBytes / moveProgress.totalBytes) * 100)}%`
                          : ''}
                      </span>
                    </div>
                    <div className="liquid-meter">
                      <i
                        style={{
                          width: `${
                            moveProgress.totalBytes > 0
                              ? Math.max(5, (moveProgress.doneBytes / moveProgress.totalBytes) * 100)
                              : (moveProgress.step / 5) * 100
                          }%`,
                        }}
                      />
                    </div>
                    <div className="step-dots">
                      {STEPS.map((st, idx) => (
                        <span
                          key={st}
                          className={
                            idx + 1 < moveProgress.step
                              ? 'done'
                              : idx + 1 === moveProgress.step
                                ? 'cur'
                                : ''
                          }
                        >
                          {idx + 1}. {st}
                        </span>
                      ))}
                    </div>
                  </div>
                ) : (
                  <ul className="sheet-list">
                    {preflight.blockers.map((b, i) => (
                      <li key={`b${i}`} className="bad">
                        <Icon name="warn" />
                        <span>{b}</span>
                      </li>
                    ))}
                    {preflight.warnings.map((w, i) => (
                      <li key={`w${i}`} className="warn">
                        <Icon name="shield" />
                        <span>{w}</span>
                      </li>
                    ))}
                  </ul>
                )}

                {moveError ? <div className="errbar">{moveError}</div> : null}

                <div className="row2">
                  <LiquidButton variant="glass" disabled={running} onClick={() => setModalOpen(false)}>
                    取消
                  </LiquidButton>
                  {!preflight.ok ? (
                    <LiquidButton
                      variant="glass"
                      onClick={() => openPreflight(preflight.appName, preflight.sourcePath, preflight.targetDrive)}
                    >
                      重新检测
                    </LiquidButton>
                  ) : null}
                  <LiquidButton
                    variant="primary"
                    disabled={!preflight.ok || anyMutating}
                    onClick={runMove}
                  >
                    {running ? '搬家中…' : preflight.needsAdmin ? '授权并开始搬家' : '开始搬家'}
                  </LiquidButton>
                </div>
              </>
            ) : (
              <>
                <h3>检测失败</h3>
                <div className="errbar">{moveError || '未知错误'}</div>
                <div className="row2">
                  <LiquidButton variant="glass" onClick={() => setModalOpen(false)}>
                    关闭
                  </LiquidButton>
                </div>
              </>
            )}
          </div>
        </div>
      ) : null}

      {ctxMenu ? (
        <div
          className="ctx-menu"
          role="menu"
          style={{ left: ctxMenu.left, top: ctxMenu.top }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            disabled={!ctxMenu.app.location}
            onClick={() => {
              const loc = ctxMenu.app.location;
              setCtxMenu(null);
              if (loc) api.openInExplorer(loc).catch((e) => toast_(`打开失败：${String(e)}`));
            }}
          >
            <Icon name="folder" />
            <span>{ctxMenu.app.location ? '打开安装文件夹' : '未登记安装目录'}</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const app = ctxMenu.app;
              setCtxMenu(null);
              setDetailApp(app);
            }}
          >
            <Icon name="info" />
            <span>查看软件详情</span>
          </button>
          {ctxMenu.app.location ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item"
              disabled={measuring === ctxMenu.app.location}
              onClick={() => {
                const app = ctxMenu.app;
                setCtxMenu(null);
                void measureApp(app);
              }}
            >
              <Icon name="search" />
              <span>测算真实占用</span>
            </button>
          ) : null}
          <div className="ctx-sep" />
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const nm = ctxMenu.app.name;
              setCtxMenu(null);
              navigator.clipboard
                .writeText(nm)
                .then(() => toast_('已复制软件名称'))
                .catch(() => toast_('复制失败'));
            }}
          >
            <Icon name="copy" />
            <span>复制软件名称</span>
          </button>
          {ctxMenu.app.location ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item"
              onClick={() => {
                const loc = ctxMenu.app.location;
                setCtxMenu(null);
                navigator.clipboard
                  .writeText(loc)
                  .then(() => toast_('已复制安装路径'))
                  .catch(() => toast_('复制失败'));
              }}
            >
              <Icon name="copy" />
              <span>复制安装路径</span>
            </button>
          ) : null}
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const a = ctxMenu.app;
              const m = a.location ? measured[a.location] : undefined;
              const sz = m ? m.sizeText : a.sizeText;
              setCtxMenu(null);
              sendChat(
                `我电脑里装了「${a.name}」（${a.publisher || '未知厂商'}，约 ${sz}），它是干什么用的？平时不用可以安全卸载吗？`,
              );
            }}
          >
            <Icon name="spark" />
            <span>问 AI 是什么 / 能否卸载</span>
          </button>
          <div className="ctx-sep" />
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const nm = ctxMenu.app.name;
              setCtxMenu(null);
              void openSystemAppsFor(nm);
            }}
          >
            <Icon name="external" />
            <span>在系统「已安装的应用」中查看</span>
          </button>
          {ctxMenu.app.canUninstall ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item danger"
              disabled={anyMutating}
              onClick={() => {
                const app = ctxMenu.app;
                setCtxMenu(null);
                setUninstallTarget(app);
              }}
            >
              <Icon name="trash" />
              <span>调用官方卸载</span>
            </button>
          ) : null}
        </div>
      ) : null}

      {detailApp ? (
        <div className="sheet on" role="dialog" aria-modal="true" onClick={() => setDetailApp(null)}>
          <div className="panel popover-surface" onClick={(e) => e.stopPropagation()}>
            <div className="panel-head">
              <h3>{detailApp.name}</h3>
            </div>
            <div className="panel-body">
              <div className="kv">
                <span>发布厂商</span>
                <span>{detailApp.publisher || '未登记'}</span>
              </div>
              <div className="kv">
                <span>版本号</span>
                <span>{detailApp.version || '未登记'}</span>
              </div>
              <div className="kv">
                <span>占用空间</span>
                <span>
                  {detailApp.location && measured[detailApp.location]
                    ? `${measured[detailApp.location].sizeText}（实测 ${measured[detailApp.location].files.toLocaleString()} 个文件）`
                    : detailApp.sizeText}
                </span>
              </div>
              <div className="kv">
                <span>来源类型</span>
                <span>
                  {detailApp.source === 'steam'
                    ? 'Steam 游戏库'
                    : detailApp.source === 'epic'
                      ? 'Epic 游戏库'
                      : 'Windows 已安装程序'}
                </span>
              </div>
              <div className="kv">
                <span>安装目录</span>
                <code style={{ textAlign: 'right', wordBreak: 'break-all' }}>
                  {detailApp.location || '未在系统中登记安装目录'}
                </code>
              </div>
              <div className="kv">
                <span>卸载方式</span>
                <span style={{ textAlign: 'right' }}>
                  {detailApp.uninstallHint || (detailApp.canUninstall ? '官方卸载程序' : '需在系统应用页移除')}
                </span>
              </div>
              <div className="kv">
                <span>搬家状态</span>
                <span style={{ textAlign: 'right' }}>{detailApp.reason}</span>
              </div>
              <div className="row2" style={{ marginTop: 14, flexWrap: 'wrap' }}>
                {detailApp.location ? (
                  <LiquidButton
                    variant="glass"
                    size="sm"
                    onClick={() =>
                      api.openInExplorer(detailApp.location).catch((e) => toast_(`打开失败：${String(e)}`))
                    }
                  >
                    <Icon name="folder" />
                    打开目录
                  </LiquidButton>
                ) : null}
                <LiquidButton
                  variant="glass"
                  size="sm"
                  onClick={() => {
                    const a = detailApp;
                    setDetailApp(null);
                    void openSystemAppsFor(a.name);
                  }}
                >
                  系统应用页
                </LiquidButton>
                {detailApp.canUninstall ? (
                  <LiquidButton
                    variant="danger"
                    size="sm"
                    onClick={() => {
                      const a = detailApp;
                      setDetailApp(null);
                      setUninstallTarget(a);
                    }}
                  >
                    调用官方卸载
                  </LiquidButton>
                ) : null}
                <LiquidButton variant="primary" size="sm" onClick={() => setDetailApp(null)}>
                  关闭
                </LiquidButton>
              </div>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
