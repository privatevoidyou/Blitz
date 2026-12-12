import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api, isTauriRuntime } from '../api';
import { normalizeTheme, SKINS } from '../lib/skins';
import { useStore } from '../state/store';
import {
  fmtBytes,
  type BoosterGroup,
  type BoosterSnapshot,
  type BoostReport,
  type ListeningPort,
  type ThemeId,
} from '../types';
import { BrandMark, Icon } from './Icons';
import { LiquidButton, LiquidSegmented } from './LiquidKit';

type BoostTab = 'apps' | 'bg' | 'ports';

function shortKeyLabel(key: string): string {
  const clean = key.replace(/\//g, '\\').replace(/\\+$/, '');
  const parts = clean.split('\\');
  return parts[parts.length - 1] || key;
}

function clampMenu(x: number, y: number, w = 250, h = 220) {
  const pad = 8;
  return {
    left: Math.max(pad, Math.min(x, window.innerWidth - w - pad)),
    top: Math.max(pad, Math.min(y, window.innerHeight - h - pad)),
  };
}

function monogram(name: string): string {
  const src = (name || '?').trim();
  const ch = Array.from(src).find((c) => /[\p{L}\p{N}]/u.test(c)) ?? src[0] ?? '?';
  return ch.toUpperCase();
}

function AppAvatar({ iconData, name, bg }: { iconData: string; name: string; bg: string }) {
  if (iconData) {
    return (
      <span className="boost-ico img" aria-hidden="true">
        <img src={iconData} alt="" />
      </span>
    );
  }
  return (
    <span className="boost-ico" style={{ background: bg }} aria-hidden="true">
      {monogram(name)}
    </span>
  );
}

export function BoosterView({
  variant = 'page',
  themeOverride,
}: {
  variant?: 'page' | 'popup';
  themeOverride?: ThemeId;
}) {
  const storeTheme = useStore((s) => s.theme);
  const toast_ = useStore((s) => s.toast_);
  const refreshMem = useStore((s) => s.refreshMem);
  const sendChat = useStore((s) => s.sendChat);
  const theme = normalizeTheme(themeOverride ?? storeTheme);
  const palette = SKINS[theme].treePalette;
  const isPopup = variant === 'popup';

  const [tab, setTab] = useState<BoostTab>('apps');
  const [snap, setSnap] = useState<BoosterSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [boosting, setBoosting] = useState(false);
  const [query, setQuery] = useState('');
  const [showWl, setShowWl] = useState(false);
  const [showSysPorts, setShowSysPorts] = useState(false);
  const [confirmPortKey, setConfirmPortKey] = useState<string | null>(null);
  const [busyPortKey, setBusyPortKey] = useState<string | null>(null);
  const [report, setReport] = useState<BoostReport | null>(null);
  const [popupNotice, setPopupNotice] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<
    | { kind: 'group'; group: BoosterGroup; left: number; top: number }
    | { kind: 'port'; port: ListeningPort; left: number; top: number }
    | null
  >(null);
  const reqSeqRef = useRef(0);
  const boostingRef = useRef(false);
  boostingRef.current = boosting;

  const notify = useCallback(
    (msg: string) => {
      if (isPopup) {
        setPopupNotice(msg);
        window.setTimeout(() => {
          setPopupNotice((cur) => (cur === msg ? null : cur));
        }, 3000);
      } else {
        toast_(msg);
      }
    },
    [isPopup, toast_],
  );

  const reload = useCallback(
    async (silent = false) => {
      const seq = ++reqSeqRef.current;
      if (!silent) setLoading(true);
      try {
        const next = await api.boosterScan();
        if (seq !== reqSeqRef.current) return;
        setSnap(next);
        useStore.setState({ mem: next.memory });
      } catch (e) {
        if (seq === reqSeqRef.current) {
          notify(`读取进程列表失败：${String(e)}`);
        }
      } finally {
        if (!silent && seq === reqSeqRef.current) setLoading(false);
      }
    },
    [notify],
  );

  useEffect(() => {
    let disposed = false;
    void reload();
    const timer = window.setInterval(() => {
      if (!document.hidden && !boostingRef.current) void reload(true);
    }, 6000);
    const unsubs: (() => void)[] = [];
    const sub = (p: Promise<() => void>) => {
      p.then((fn) => {
        if (disposed) fn();
        else unsubs.push(fn);
      }).catch(() => {});
    };
    sub(
      api.onBoosterChanged(() => {
        if (!disposed && !boostingRef.current) void reload(true);
      }),
    );
    if (isPopup) {
      sub(
        api.onBoosterOpened(() => {
          if (disposed) return;
          setCtxMenu(null);
          setConfirmPortKey(null);
          setQuery('');
          setReport(null);
          void reload(false);
        }),
      );
    }
    return () => {
      disposed = true;
      window.clearInterval(timer);
      unsubs.forEach((fn) => fn());
    };
  }, [isPopup, reload]);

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

  const toggleGroup = async (g: BoosterGroup) => {
    if (boosting || !snap) return;
    const nextOn = !g.checked;
    setSnap((cur) =>
      cur
        ? {
            ...cur,
            groups: cur.groups.map((item) => (item.key === g.key ? { ...item, checked: nextOn } : item)),
          }
        : cur,
    );
    try {
      const cfg = await api.boosterSetChecked(g.key, nextOn);
      setSnap((cur) => (cur ? { ...cur, config: cfg } : cur));
    } catch (e) {
      notify(`保存勾选失败：${String(e)}`);
      void reload(true);
    }
  };

  const patchCfg = async (patch: Partial<BoosterSnapshot['config']>) => {
    if (!snap || boosting) return;
    const nextCfg = { ...snap.config, ...patch };
    setSnap((cur) => (cur ? { ...cur, config: { ...cur.config, ...patch } } : cur));
    try {
      const saved = await api.boosterPatchOptions(nextCfg.trimMemory, nextCfg.killTree, nextCfg.deepTrim);
      setSnap((cur) => (cur ? { ...cur, config: saved } : cur));
      if ('killTree' in patch) {
        void reload(true);
      }
    } catch (e) {
      notify(`保存选项失败：${String(e)}`);
      void reload(true);
    }
  };

  const setWhitelist = async (key: string, add: boolean, label?: string) => {
    try {
      await api.boosterUpdateWhitelist(key, add);
      notify(add ? `已将「${label ?? shortKeyLabel(key)}」加入白名单` : '已移出白名单');
      await reload(true);
    } catch (e) {
      notify(String(e));
    }
  };

  const executeBoost = async () => {
    if (!snap || boosting) return;
    const selectedKeys = snap.groups.filter((g) => g.checked).map((g) => g.key);
    const trimBg = snap.config.trimMemory;
    const killTree = snap.config.killTree;
    const deepTrim = snap.elevated && snap.config.deepTrim;
    if (selectedKeys.length === 0 && !trimBg && !deepTrim) {
      notify('请先勾选要结束的程序，或开启「整理后台」');
      return;
    }
    setBoosting(true);
    setReport(null);
    try {
      const rep = await api.boosterRun(selectedKeys, trimBg, killTree, deepTrim);
      setReport(rep);
      await reload(true);
      void refreshMem();
    } catch (e) {
      notify(`加速失败：${String(e)}`);
    } finally {
      setBoosting(false);
    }
  };

  const killSingleGroup = async (g: BoosterGroup) => {
    if (boosting) return;
    setBoosting(true);
    try {
      const rep = await api.boosterRun([g.key], false, snap?.config.killTree ?? true, false);
      setReport(rep);
      await reload(true);
      void refreshMem();
    } catch (e) {
      notify(String(e));
    } finally {
      setBoosting(false);
    }
  };

  const trimSingleGroup = async (g: BoosterGroup) => {
    if (boosting) return;
    try {
      const msg = await api.boosterTrimGroup(g.key);
      notify(msg);
      await reload(true);
      void refreshMem();
    } catch (e) {
      notify(String(e));
    }
  };

  const killPort = async (p: ListeningPort, rk: string) => {
    if (busyPortKey || boosting) return;
    setBusyPortKey(rk);
    try {
      const msg = await api.boosterKillPort(
        p.pid,
        p.created100ns,
        p.port,
        snap?.config.killTree ?? true,
      );
      setConfirmPortKey(null);
      notify(msg);
      await reload(true);
      void refreshMem();
    } catch (e) {
      notify(String(e));
    } finally {
      setBusyPortKey(null);
    }
  };

  const launchTool = (toolId: 'this_pc' | 'screenshot') => {
    api
      .openSystemTool(toolId)
      .then((msg) => {
        if (!isTauriRuntime()) notify(msg);
      })
      .catch((e) => notify(String(e)));
  };

  const q = query.trim().toLowerCase();

  const appGroups = useMemo(() => {
    const list = (snap?.groups ?? []).filter((g) => g.kind !== 'background');
    if (!q) return list;
    return list.filter(
      (g) =>
        g.name.toLowerCase().includes(q) ||
        g.windowTitle.toLowerCase().includes(q) ||
        g.exeName.toLowerCase().includes(q) ||
        g.childrenNames.some((c) => c.toLowerCase().includes(q)) ||
        g.ports.some((pt) => String(pt).includes(q)),
    );
  }, [snap, q]);

  const bgGroups = useMemo(() => {
    const list = (snap?.groups ?? []).filter((g) => g.kind === 'background');
    if (!q) return list;
    return list.filter(
      (g) =>
        g.name.toLowerCase().includes(q) ||
        g.exeName.toLowerCase().includes(q) ||
        g.path.toLowerCase().includes(q) ||
        g.ports.some((pt) => String(pt).includes(q)),
    );
  }, [snap, q]);

  const { userPorts, sysPorts } = useMemo(() => {
    const all = snap?.ports ?? [];
    const matched = q
      ? all.filter(
          (p) =>
            String(p.port).includes(q) ||
            p.localAddr.toLowerCase().includes(q) ||
            p.name.toLowerCase().includes(q) ||
            p.exeName.toLowerCase().includes(q) ||
            p.parentName.toLowerCase().includes(q),
        )
      : all;
    return {
      userPorts: matched.filter((p) => !p.protected),
      sysPorts: matched.filter((p) => p.protected),
    };
  }, [snap, q]);

  const checkedCount = (snap?.groups ?? []).filter((g) => g.checked).length;
  const pct = snap?.memory.percent ?? 0;
  const memTone = pct >= 88 ? 'bad' : pct >= 78 ? 'warn' : '';
  const ctaLabel = boosting
    ? '正在整理…'
    : checkedCount > 0
      ? `结束 ${checkedCount} 项并加速`
      : '一键整理内存';

  const currentGroups = tab === 'apps' ? appGroups : bgGroups;

  return (
    <div className={isPopup ? 'boost-popup-body' : 'view-pad boost-page'}>
      {isPopup ? (
        <div className="boost-pop-head">
          <div className="boost-pop-title">
            <BrandMark size={18} />
            <b>内存与端口</b>
            <span className={`boost-pct-badge ${memTone}`}>{pct}%</span>
          </div>
          <div className="boost-pop-acts">
            <button
              type="button"
              className="tb-tool"
              onClick={() => reload(false)}
              disabled={loading || boosting}
              title="刷新进程与端口"
              aria-label="刷新进程与端口"
            >
              <Icon name="refresh" />
            </button>
            <button
              type="button"
              className="mini-glass"
              onClick={() => api.showMainWindow()}
              title="打开 Cleara 主窗口"
            >
              主界面
            </button>
          </div>
        </div>
      ) : (
        <div className="view-head glass-card">
          <div className="view-head-copy">
            <h2>
              内存加速
              {snap ? (
                <span className={`view-stat ${memTone === 'bad' ? 'txt-up' : ''}`}>
                  已用 {pct}% · 可用 {fmtBytes(snap.memory.availBytes)}
                </span>
              ) : null}
            </h2>
            <p>
              统一管理前台与托盘软件、后台常驻进程，以及本机存活的监听端口与服务；带窗口程序关闭时自动保留 5 秒保存提示，绝不触碰系统关键进程。
            </p>
          </div>
          <div className="view-head-acts">
            {isTauriRuntime() ? (
              <LiquidButton
                variant="glass"
                size="sm"
                onClick={() => api.toggleBoosterPopup()}
                title="在任务栏角落呼出或收起托盘悬浮小窗"
              >
                <Icon name="popup" />
                悬浮小窗
              </LiquidButton>
            ) : null}
            <LiquidButton
              variant="glass"
              size="sm"
              disabled={loading || boosting}
              onClick={() => reload(false)}
            >
              <Icon name="refresh" />
              {loading ? '刷新中…' : '刷新'}
            </LiquidButton>
          </div>
        </div>
      )}

      <div className={isPopup ? 'boost-pop-controls' : 'glass-card boost-ctrl-card'}>
        <div className="boost-top-bar">
          <LiquidSegmented
            theme={theme}
            width={isPopup ? undefined : 310}
            height={30}
            value={tab}
            onChange={(v) => {
              setTab(v);
              setConfirmPortKey(null);
            }}
            options={[
              { value: 'apps', label: `应用 (${snap?.appCount ?? 0})` },
              { value: 'bg', label: `后台 (${snap?.bgGroupCount ?? 0})` },
              { value: 'ports', label: `端口 (${snap?.portCount ?? 0})` },
            ]}
          />
          {!isPopup ? (
            <div className="search-pill glass-card boost-search inline">
              <Icon name="search" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={
                  tab === 'ports' ? '搜端口号、程序名或父进程…' : '搜软件名、进程名或端口…'
                }
              />
              {query ? (
                <button
                  type="button"
                  className="boost-clr"
                  aria-label="清空搜索"
                  onClick={() => setQuery('')}
                >
                  <Icon name="close" />
                </button>
              ) : null}
            </div>
          ) : null}
        </div>

        {isPopup ? (
          <div className="search-pill glass-card boost-search">
            <Icon name="search" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={tab === 'ports' ? '搜索端口号或服务进程…' : '搜索软件名、后台进程或端口…'}
            />
            {query ? (
              <button
                type="button"
                className="boost-clr"
                aria-label="清空搜索"
                onClick={() => setQuery('')}
              >
                <Icon name="close" />
              </button>
            ) : null}
          </div>
        ) : null}

        {snap ? (
          <div className="boost-pill-row">
            <div className="boost-pills">
              <button
                type="button"
                className={`boost-pill ${snap.config.trimMemory ? 'on' : ''}`}
                disabled={boosting}
                onClick={() => patchCfg({ trimMemory: !snap.config.trimMemory })}
                title={`加速时温和整理 ${snap.bgCount} 个纯闲置后台进程，自动跳过前台/托盘应用、正在放音的音频进程与系统驱动`}
              >
                <i aria-hidden="true" />
                <span>整理后台 ({snap.bgCount})</span>
              </button>
              <button
                type="button"
                className={`boost-pill ${snap.config.killTree ? 'on' : ''}`}
                disabled={boosting}
                onClick={() => patchCfg({ killTree: !snap.config.killTree })}
                title="结束选中项时连同创建时间校验过的子进程一起结束"
              >
                <i aria-hidden="true" />
                <span>含子进程</span>
              </button>
              <button
                type="button"
                className={`boost-pill ${snap.elevated && snap.config.deepTrim ? 'on' : ''}`}
                disabled={boosting || !snap.elevated}
                onClick={() => patchCfg({ deepTrim: !snap.config.deepTrim })}
                title={
                  snap.elevated
                    ? '安全回收系统低优先级备用缓存页（Standby List），绝不打断音频播放与系统服务'
                    : '需要管理员权限'
                }
              >
                <i aria-hidden="true" />
                <span>深度回收</span>
              </button>
            </div>

            {snap.whitelist.length > 0 ? (
              <button
                type="button"
                className="link-btn"
                onClick={() => setShowWl((v) => !v)}
              >
                {showWl ? '收起白名单' : `白名单 (${snap.whitelist.length})`}
              </button>
            ) : null}
          </div>
        ) : null}

        {showWl && snap && snap.whitelist.length > 0 ? (
          <div className="boost-wl">
            {snap.whitelist.map((k) => (
              <span key={k} className="boost-wl-chip" title={k}>
                <span>{shortKeyLabel(k)}</span>
                <button
                  type="button"
                  aria-label={`移出白名单 ${shortKeyLabel(k)}`}
                  onClick={() => setWhitelist(k, false)}
                >
                  <Icon name="close" />
                </button>
              </span>
            ))}
          </div>
        ) : null}
      </div>

      <div className={isPopup ? 'boost-pop-list' : 'glass-sheet boost-list'}>
        {!snap && loading ? (
          <div className="boost-empty">正在读取运行中的软件、后台进程与监听端口…</div>
        ) : tab === 'ports' ? (
          userPorts.length === 0 && sysPorts.length === 0 ? (
            <div className="boost-empty">
              {q ? '没有匹配的监听端口' : '当前未检测到活跃的 TCP 监听端口'}
            </div>
          ) : (
            <>
              {userPorts.map((p, idx) => {
                const rk = `${p.protocol}:${p.localAddr}:${p.port}:${p.pid}:${p.created100ns}`;
                const asking = confirmPortKey === rk;
                const busy = busyPortKey === rk;
                const tileBg = palette[idx % palette.length];
                return (
                  <div
                    key={rk}
                    className="boost-port-row"
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      const pos = clampMenu(e.clientX, e.clientY, 250, 196);
                      setCtxMenu({ kind: 'port', port: p, ...pos });
                    }}
                  >
                    <AppAvatar iconData={p.iconData} name={p.name} bg={tileBg} />
                    <div className="boost-meta">
                      <div className="boost-title">
                        <code className="port-badge">:{p.port}</code>
                        <b title={p.name}>{p.name}</b>
                        <span className="boost-kind-pill">{p.scope}</span>
                      </div>
                      <div className="boost-exe" title={p.path || p.exeName}>
                        {p.localAddr}:{p.port} · {p.exeName} (PID {p.pid}) · {p.sizeText}
                        {p.parentName ? ` · 由 ${p.parentName} 启动` : ''}
                      </div>
                    </div>
                    <div className="port-acts">
                      {p.whitelisted ? (
                        <span className="tag mute">白名单</span>
                      ) : asking ? (
                        <>
                          <button
                            type="button"
                            className="mini-glass"
                            disabled={busy}
                            onClick={() => setConfirmPortKey(null)}
                          >
                            取消
                          </button>
                          <button
                            type="button"
                            className="mini-danger"
                            disabled={busy}
                            onClick={() => killPort(p, rk)}
                          >
                            {busy ? '结束中…' : '确认'}
                          </button>
                        </>
                      ) : (
                        <button
                          type="button"
                          className="mini-danger"
                          disabled={!!busyPortKey || boosting}
                          onClick={() => setConfirmPortKey(rk)}
                          title={`结束 ${p.exeName} (PID ${p.pid}) 并释放端口 :${p.port}`}
                        >
                          释放端口
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}

              {sysPorts.length > 0 ? (
                <div className="port-sys-wrap">
                  <button
                    type="button"
                    className="port-sys-toggle"
                    onClick={() => setShowSysPorts((v) => !v)}
                  >
                    <span>
                      系统与受保护端口（{sysPorts.length}，仅作查看防误杀）
                    </span>
                    <Icon name="chev" className={`diag-chev ${showSysPorts ? 'open' : ''}`} />
                  </button>
                  {showSysPorts
                    ? sysPorts.map((p, idx) => (
                        <div
                          key={`sys:${p.pid}:${p.port}`}
                          className="boost-port-row sys"
                          onContextMenu={(e) => {
                            e.preventDefault();
                            e.stopPropagation();
                            const pos = clampMenu(e.clientX, e.clientY, 250, 168);
                            setCtxMenu({ kind: 'port', port: p, ...pos });
                          }}
                        >
                          <AppAvatar
                            iconData={p.iconData}
                            name={p.name}
                            bg={palette[(idx + 3) % palette.length]}
                          />
                          <div className="boost-meta">
                            <div className="boost-title">
                              <code className="port-badge muted">:{p.port}</code>
                              <b title={p.name}>{p.name}</b>
                              <span className="boost-kind-pill">{p.scope}</span>
                            </div>
                            <div className="boost-exe">
                              {p.localAddr}:{p.port} · {p.exeName} (PID {p.pid})
                              {p.privateBytes > 0 ? ` · ${p.sizeText}` : ''}
                            </div>
                          </div>
                          <span className="tag mute">{p.protectedReason || '受保护'}</span>
                        </div>
                      ))
                    : null}
                </div>
              ) : null}
            </>
          )
        ) : currentGroups.length === 0 ? (
          <div className="boost-empty">
            {q
              ? '没有匹配的进程'
              : tab === 'apps'
                ? '暂无运行中的前台或托盘软件，可切到「后台」或「端口」查看'
                : '当前没有其他非系统后台进程'}
          </div>
        ) : (
          currentGroups.map((g, idx) => {
            const tileBg = palette[idx % palette.length];
            const hasChildren = g.childrenNames.length > 0;
            const showWinTitle =
              g.windowTitle &&
              g.windowTitle.toLowerCase() !== g.name.toLowerCase() &&
              !hasChildren;
            return (
              <div
                key={g.key}
                role="checkbox"
                aria-checked={g.checked}
                tabIndex={0}
                className={`boost-row ${g.checked ? 'on' : ''}`}
                onClick={() => toggleGroup(g)}
                onKeyDown={(e) => {
                  if (e.key === ' ' || e.key === 'Enter') {
                    e.preventDefault();
                    void toggleGroup(g);
                  }
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  const pos = clampMenu(e.clientX, e.clientY, 250, isPopup ? 220 : 256);
                  setCtxMenu({ kind: 'group', group: g, ...pos });
                }}
              >
                <span className={`cb ${g.checked ? 'checked' : ''}`} aria-hidden="true">
                  <Icon name="check" />
                </span>
                <AppAvatar iconData={g.iconData} name={g.name} bg={tileBg} />
                <div className="boost-meta">
                  <div className="boost-title">
                    <b title={g.windowTitle || g.name}>{g.name}</b>
                    {g.processCount > 1 ? <em>({g.processCount})</em> : null}
                    {g.kind === 'tray' ? <span className="boost-kind-pill">托盘</span> : null}
                    {g.ports.slice(0, isPopup ? 1 : 2).map((pt) => (
                      <code key={pt} className="port-mini" title={`正在监听端口 ${pt}`}>
                        :{pt}
                      </code>
                    ))}
                    {g.ports.length > (isPopup ? 1 : 2) ? (
                      <code
                        className="port-mini"
                        title={`共监听 ${g.ports.length} 个端口：${g.ports.map((x) => `:${x}`).join('、')}`}
                      >
                        +{g.ports.length - (isPopup ? 1 : 2)}
                      </code>
                    ) : null}
                  </div>
                  {hasChildren ? (
                    <div
                      className="boost-kids"
                      title={`连同结束：${g.childrenNames.join('、')}`}
                    >
                      连同结束：{g.childrenNames.join('、')}
                    </div>
                  ) : showWinTitle ? (
                    <div className="boost-exe" title={g.windowTitle}>
                      {g.windowTitle}
                    </div>
                  ) : (
                    <div className="boost-exe" title={g.path}>
                      {g.exeName}
                    </div>
                  )}
                </div>
                <span className="boost-size">{g.sizeText}</span>
              </div>
            );
          })
        )}
      </div>

      {report ? (
        <div className={`boost-report ${report.retainedGroups > 0 ? 'warn' : ''}`}>
          <span>{report.summary}</span>
          {report.beforePercent !== report.afterPercent ? (
            <b>
              {report.beforePercent}% → {report.afterPercent}%
            </b>
          ) : null}
        </div>
      ) : null}
      {popupNotice ? <div className="boost-notice">{popupNotice}</div> : null}

      <div className={isPopup ? 'boost-pop-foot' : 'glass-card boost-foot'}>
        <div className="boost-quick-row">
          <button
            type="button"
            className="boost-qbtn"
            onClick={() => launchTool('this_pc')}
          >
            <Icon name="harddrive" />
            <span>我的电脑</span>
          </button>
          <button
            type="button"
            className="boost-qbtn"
            onClick={() => launchTool('screenshot')}
          >
            <Icon name="camera" />
            <span>截图</span>
          </button>
        </div>

        <div className="boost-cta-row">
          <div className="boost-meter-box">
            <div className="boost-meter-top">
              <span>内存占用</span>
              <b>{pct}%</b>
            </div>
            <div className="meter">
              <i
                className={memTone === 'bad' || memTone === 'warn' ? 'warn' : ''}
                style={{ width: `${Math.min(100, pct)}%` }}
              />
            </div>
            {snap && !isPopup ? (
              <div className="boost-meter-sub">
                已用 {fmtBytes(snap.memory.usedBytes)} / 共 {fmtBytes(snap.memory.totalBytes)}
              </div>
            ) : null}
          </div>

          <LiquidButton
            variant="primary"
            size="md"
            disabled={boosting || !snap}
            onClick={executeBoost}
          >
            <Icon name="bolt" />
            {ctaLabel}
          </LiquidButton>
        </div>
      </div>

      {ctxMenu?.kind === 'group' ? (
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
            onClick={() => {
              const g = ctxMenu.group;
              setCtxMenu(null);
              void trimSingleGroup(g);
            }}
          >
            <Icon name="bolt" />
            <span>仅瘦身内存（不关闭程序）</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="ctx-item danger"
            onClick={() => {
              const g = ctxMenu.group;
              setCtxMenu(null);
              void killSingleGroup(g);
            }}
          >
            <Icon name="close" />
            <span>结束此项（先温和关闭）</span>
          </button>
          <div className="ctx-sep" />
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const g = ctxMenu.group;
              setCtxMenu(null);
              void setWhitelist(g.key, true, g.name);
            }}
          >
            <Icon name="shield" />
            <span>加入白名单（隐藏并保护）</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const p = ctxMenu.group.path;
              setCtxMenu(null);
              api.openInExplorer(p).catch((e) => notify(`打开失败：${String(e)}`));
            }}
          >
            <Icon name="folder" />
            <span>打开程序所在位置</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="ctx-item"
            onClick={() => {
              const p = ctxMenu.group.path;
              setCtxMenu(null);
              navigator.clipboard
                .writeText(p)
                .then(() => notify('已复制程序路径'))
                .catch(() => notify('复制失败'));
            }}
          >
            <Icon name="copy" />
            <span>复制程序路径</span>
          </button>
          {!isPopup ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item"
              onClick={() => {
                const g = ctxMenu.group;
                setCtxMenu(null);
                sendChat(
                  `我电脑里正在运行「${g.name}」（进程 ${g.exeName}，路径 ${g.path}，占用 ${g.sizeText}${g.ports.length ? `，监听端口 ${g.ports.map((x) => `:${x}`).join('、')}` : ''}），它是干什么用的？可以安全结束吗？`,
                );
              }}
            >
              <Icon name="spark" />
              <span>问 AI 这是什么 / 能否结束</span>
            </button>
          ) : null}
        </div>
      ) : null}

      {ctxMenu?.kind === 'port' ? (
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
            onClick={() => {
              const p = ctxMenu.port;
              setCtxMenu(null);
              navigator.clipboard
                .writeText(`${p.localAddr}:${p.port}`)
                .then(() => notify(`已复制 ${p.localAddr}:${p.port}`))
                .catch(() => notify('复制失败'));
            }}
          >
            <Icon name="copy" />
            <span>复制监听地址与端口</span>
          </button>
          {ctxMenu.port.path ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item"
              onClick={() => {
                const path = ctxMenu.port.path;
                setCtxMenu(null);
                api.openInExplorer(path).catch((e) => notify(`打开失败：${String(e)}`));
              }}
            >
              <Icon name="folder" />
              <span>打开程序所在位置</span>
            </button>
          ) : null}
          {ctxMenu.port.path && (!ctxMenu.port.protected || ctxMenu.port.whitelisted) ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item"
              onClick={() => {
                const p = ctxMenu.port;
                setCtxMenu(null);
                void setWhitelist(p.path, !p.whitelisted, p.name);
              }}
            >
              <Icon name="shield" />
              <span>{ctxMenu.port.whitelisted ? '移出白名单' : '加入白名单保护'}</span>
            </button>
          ) : null}
          {!isPopup ? (
            <button
              type="button"
              role="menuitem"
              className="ctx-item"
              onClick={() => {
                const p = ctxMenu.port;
                setCtxMenu(null);
                sendChat(
                  `我电脑上 ${p.localAddr}:${p.port} 端口正被「${p.name}」（${p.exeName}，PID ${p.pid}，占用 ${p.sizeText}${p.parentName ? `，由 ${p.parentName} 启动` : ''}）占用，这是什么服务？可以安全结束释放端口吗？`,
                );
              }}
            >
              <Icon name="spark" />
              <span>问 AI 这是什么服务</span>
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
