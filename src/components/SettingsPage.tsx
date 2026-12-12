import { useEffect, useMemo, useState } from 'react';
import { api } from '../api';
import { normalizeTheme, SKIN_ORDER, SKINS } from '../lib/skins';
import { OLLAMA_URL, resolveActiveProvider, useStore } from '../state/store';
import {
  fmtBytes,
  type AiMode,
  type CustomRule,
  type JournalEntry,
  type ModelInfo,
  type Settings,
  type SettingsTab as Tab,
} from '../types';
import { EffortControl } from './EffortControl';
import { Icon } from './Icons';
import { LiquidButton, LiquidSegmented, LiquidSwitch } from './LiquidKit';
import { ModelPicker } from './ModelPicker';

const DEFAULTS: Settings = {
  mode: 'auto',
  baseUrl: '',
  apiKey: '',
  model: '',
  reasoningEffort: '',
  deleteMode: 'permanent',
  whitelist: [],
  redactPaths: true,
  scanBigFiles: true,
  customRules: [],
  theme: 'frost-light',
  minimizeToTray: true,
};

const TABS: { id: Tab; name: string; icon: string }[] = [
  { id: 'appearance', name: '外观主题', icon: 'palette' },
  { id: 'scan', name: '清理与白名单', icon: 'trash' },
  { id: 'rules', name: '自定义规则', icon: 'plus' },
  { id: 'agent', name: 'AI 助手', icon: 'spark' },
  { id: 'privacy', name: '隐私与安全', icon: 'shield' },
  { id: 'history', name: '清理记录', icon: 'archive' },
  { id: 'about', name: '关于软件', icon: 'harddrive' },
];

interface BatchGroup {
  batchId: string;
  time: number;
  totalBytes: number;
  totalFiles: number;
  totalFailed: number;
  elevated: boolean;
  deleteMode: string;
  entries: JournalEntry[];
}

export function SettingsPage() {
  const {
    scene,
    settingsTab,
    showSettings,
    settings,
    theme,
    agents,
    models,
    disks,
    journal,
    saveSettings,
    setTheme,
    refreshAgents,
    loadJournal,
    clearJournal,
    toast_,
  } = useStore();
  const on = scene === 'settings';
  const [tab, setTab] = useState<Tab>('appearance');
  const [form, setForm] = useState<Settings>(settings ?? DEFAULTS);
  const [probe, setProbe] = useState<{ ok: boolean; text: string } | null>(null);
  const [probedModels, setProbedModels] = useState<ModelInfo[] | null>(null);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [cfgPath, setCfgPath] = useState('');
  const [jPath, setJPath] = useState('');
  const [wlInput, setWlInput] = useState('');
  const [openBatch, setOpenBatch] = useState<Record<string, boolean>>({});

  const [rName, setRName] = useState('');
  const [rPattern, setRPattern] = useState('');
  const [rCat, setRCat] = useState<'sys' | 'app'>('app');
  const [rRisk, setRRisk] = useState<'safe' | 'suggest' | 'caution'>('caution');
  const [rDays, setRDays] = useState('0');
  const [rContains, setRContains] = useState('');
  const [rWhy, setRWhy] = useState('');

  useEffect(() => {
    if (!on) return;
    if (settings) {
      setForm({
        ...DEFAULTS,
        ...settings,
        theme: normalizeTheme(settings.theme),
        minimizeToTray: settings.minimizeToTray ?? true,
        customRules: settings.customRules ?? [],
      });
    }
    setProbe(null);
    setProbedModels(null);
    // 仅在打开设置弹窗时初始化表单，避免切换皮肤时冲掉尚未保存的其他改动
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [on]);

  useEffect(() => {
    if (!on) return;
    setForm((f) => (f.theme === theme ? f : { ...f, theme }));
  }, [on, theme]);

  useEffect(() => {
    if (!on) return;
    setTab(settingsTab);
    refreshAgents();
    api.settingsPath().then(setCfgPath).catch(() => {});
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (document.querySelector('.mp-pop, .ec-pop')) return;
      showSettings(false);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [on, settingsTab, refreshAgents, showSettings]);

  useEffect(() => {
    if (!on || tab !== 'history') return;
    loadJournal();
    api.journalPath().then(setJPath).catch(() => {});
  }, [on, tab, loadJournal]);

  const set = <K extends keyof Settings>(k: K, v: Settings[K]) =>
    setForm((f) => ({ ...f, [k]: v }));

  const addWhitelist = () => {
    const v = wlInput.trim().replace(/^"|"$/g, '');
    if (!v || form.whitelist.some((x) => x.toLowerCase() === v.toLowerCase())) return;
    set('whitelist', [...form.whitelist, v]);
    setWlInput('');
  };

  const addCustomRule = () => {
    const name = rName.trim();
    const patterns = rPattern
      .split(/[;\n]+/)
      .map((s) => s.trim().replace(/^"|"$/g, ''))
      .filter(Boolean);
    if (!name || patterns.length === 0) {
      toast_('请填写规则名称与至少一条路径模式');
      return;
    }
    const rule: CustomRule = {
      id: `custom_${Date.now()}`,
      name,
      cat: rCat,
      risk: rRisk,
      patterns,
      olderThanDays: Math.max(0, Number.parseInt(rDays, 10) || 0),
      nameContains: rContains.trim(),
      why: rWhy.trim(),
      enabled: true,
    };
    set('customRules', [...form.customRules, rule]);
    setRName('');
    setRPattern('');
    setRDays('0');
    setRContains('');
    setRWhy('');
    toast_('已加入规则列表，点击右上角「保存」并重新扫描生效');
  };

  const test = async () => {
    setTesting(true);
    setProbe(null);
    try {
      const r = await api.probe(form.baseUrl, form.apiKey);
      if (r.ok) {
        setProbedModels(r.models);
        const withTools = r.models.filter((m) => m.tools).length;
        setProbe({
          ok: true,
          text: `连接成功 · ${r.models.length} 个模型，其中 ${withTools} 个支持工具调用`,
        });
      } else {
        setProbedModels([]);
        setProbe({ ok: false, text: r.error || `连接失败（HTTP ${r.status}）` });
      }
    } catch (e) {
      setProbe({ ok: false, text: `测试失败：${String(e)}` });
    } finally {
      setTesting(false);
    }
  };

  const save = async () => {
    if (saving) return;
    setSaving(true);
    try {
      const p = await saveSettings(form);
      setCfgPath(p);
      setProbedModels(null);
      toast_('设置已保存');
    } catch (e) {
      toast_(`保存失败：${String(e)}`);
    } finally {
      setSaving(false);
    }
  };

  const batches = useMemo<BatchGroup[]>(() => {
    const map = new Map<string, BatchGroup>();
    for (const e of journal) {
      const mode = e.deleteMode || 'permanent';
      const cur = map.get(e.batchId) ?? {
        batchId: e.batchId,
        time: e.time,
        totalBytes: 0,
        totalFiles: 0,
        totalFailed: 0,
        elevated: e.elevated,
        deleteMode: mode,
        entries: [],
      };
      if (cur.deleteMode !== mode) {
        cur.deleteMode = 'mixed';
      }
      cur.totalBytes += e.bytes;
      cur.totalFiles += e.files;
      cur.totalFailed += e.failed;
      cur.elevated = cur.elevated || e.elevated;
      cur.time = Math.max(cur.time, e.time);
      cur.entries.push(e);
      map.set(e.batchId, cur);
    }
    return Array.from(map.values()).sort((a, b) => b.time - a.time);
  }, [journal]);

  if (!on) return null;

  return (
    <div className="modal-mask" onClick={() => showSettings(false)}>
      <div className="settings-frame popover-surface" onClick={(e) => e.stopPropagation()}>
        <div className="shead">
          <div className="stitle">
            <h2>设置</h2>
          </div>
          <div className="shead-acts">
            <LiquidButton variant="glass" size="sm" onClick={() => showSettings(false)}>
              关闭
            </LiquidButton>
            <LiquidButton variant="primary" size="sm" onClick={save}>
              保存
            </LiquidButton>
          </div>
        </div>

        <div className="sbody">
          <div className="stabs">
            {TABS.map((t) => (
              <button
                key={t.id}
                type="button"
                className={tab === t.id ? 'on' : ''}
                onClick={() => setTab(t.id)}
              >
                <Icon name={t.icon} />
                <span>{t.name}</span>
              </button>
            ))}
          </div>

          <div className="spage" key={tab}>
            {tab === 'appearance' ? (
              <section className="ssec glass-sheet">
                <h3>毛玻璃外观</h3>
                <p className="desc">
                  默认「晨雾瓷白」。以下 5 套纯正磨砂主题点击即刻生效并自动保存到配置文件。
                </p>
                <div className="skin-grid">
                  {SKIN_ORDER.map((id) => {
                    const sk = SKINS[id];
                    const active = theme === id;
                    return (
                      <button
                        key={id}
                        type="button"
                        className={`skin-thumb ${active ? 'on' : ''}`}
                        onClick={() => {
                          set('theme', id);
                          setTheme(id);
                        }}
                      >
                        <div className="skin-stage" style={{ background: sk.previewBg }}>
                          <div
                            className="skin-mini-win"
                            style={{
                              background: sk.previewWinBg,
                              border: `1px solid ${sk.previewBorder}`,
                            }}
                          >
                            <div
                              style={{
                                background: sk.previewSideBg,
                                borderRight: `1px solid ${sk.previewLine}`,
                                padding: 7,
                              }}
                            >
                              <div
                                style={{
                                  height: 6,
                                  borderRadius: 2,
                                  background: sk.previewMainBg,
                                  marginBottom: 4,
                                }}
                              />
                              <div
                                style={{
                                  height: 4,
                                  width: '72%',
                                  borderRadius: 2,
                                  background: sk.previewLine,
                                  marginBottom: 3,
                                }}
                              />
                              <div
                                style={{
                                  height: 4,
                                  width: '58%',
                                  borderRadius: 2,
                                  background: sk.previewLine,
                                }}
                              />
                            </div>
                            <div style={{ background: sk.previewMainBg, padding: 7 }}>
                              <div
                                style={{
                                  display: 'flex',
                                  justifyContent: 'space-between',
                                  marginBottom: 6,
                                }}
                              >
                                <div
                                  style={{
                                    height: 8,
                                    width: '36%',
                                    borderRadius: 2,
                                    background: sk.previewAccent,
                                  }}
                                />
                                <div
                                  style={{
                                    height: 8,
                                    width: '26%',
                                    borderRadius: 3,
                                    background: sk.previewAccent,
                                  }}
                                />
                              </div>
                              <div
                                style={{
                                  height: 36,
                                  borderRadius: 4,
                                  border: `1px solid ${sk.previewLine}`,
                                }}
                              />
                            </div>
                            <div
                              style={{
                                background: sk.previewSideBg,
                                borderLeft: `1px solid ${sk.previewLine}`,
                              }}
                            />
                          </div>
                        </div>
                        <div className="skin-meta">
                          <div className="skin-meta-top">
                            <b>
                              {sk.code} · {sk.name}
                            </b>
                            {active ? <em>当前</em> : null}
                          </div>
                          <span>{sk.desc}</span>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </section>
            ) : null}

            {tab === 'appearance' ? (
              <section className="ssec glass-sheet">
                <div className="switch-row">
                  <div>
                    <b>关闭主窗口时隐藏到系统托盘</b>
                    <span>保持「内存加速」常驻任务栏托盘，左键托盘秒弹悬浮加速小窗，右键可彻底退出</span>
                  </div>
                  <LiquidSwitch
                    label="关闭主窗口时隐藏到系统托盘"
                    checked={form.minimizeToTray ?? true}
                    onChange={(v) => setForm({ ...form, minimizeToTray: v })}
                  />
                </div>
              </section>
            ) : null}

            {tab === 'agent' ? (
              (() => {
                const autoTarget = resolveActiveProvider({ mode: 'auto', baseUrl: '' }, agents);
                const formActive = resolveActiveProvider(form, agents);
                const visibleAgents = agents;
                const pickMode = (mode: AiMode) => {
                  setProbe(null);
                  setProbedModels(null);
                  setForm((f) => ({
                    ...f,
                    mode,
                    baseUrl: mode === 'ollama' ? OLLAMA_URL : f.baseUrl,
                    model: mode === f.mode ? f.model : '',
                  }));
                };
                return (
                  <>
                    <section className="ssec glass-sheet">
                      <h3>选择 AI 来源（即开即用）</h3>
                      <p className="desc">
                        默认自动复用你电脑里已安装的本地 AI，无需手动填接口；AI 始终只读，不会自动删改任何文件。点选后点击右上角「保存」生效。
                      </p>
                      <div className="agents">
                        <button
                          type="button"
                          className={`acard span2 ${autoTarget.connected ? 'found' : ''} ${form.mode === 'auto' ? 'selected' : ''}`}
                          onClick={() => pickMode('auto')}
                        >
                          <div className="t">
                            <i />
                            <span>自动选择（推荐）</span>
                            {form.mode === 'auto' ? <em>当前</em> : null}
                          </div>
                          <div className="d">
                            {autoTarget.connected
                              ? `当前自动使用：${autoTarget.label}（有可用的 Codex / Claude / Ollama 会自动接上）`
                              : '暂未检测到本机可用的 Codex、Claude Code 或 Ollama，可选下方「自定义接口」'}
                          </div>
                        </button>

                        {visibleAgents.map((a) => {
                          const selected = form.mode === a.id;
                          return (
                            <button
                              key={a.id}
                              type="button"
                              className={`acard ${a.found ? 'found' : ''} ${selected ? 'selected' : ''}`}
                              onClick={() => pickMode(a.id as AiMode)}
                            >
                              <div className="t">
                                <i />
                                <span>{a.name}</span>
                                {selected ? <em>当前</em> : null}
                              </div>
                              <div className="d">{a.detail}</div>
                            </button>
                          );
                        })}

                        <button
                          type="button"
                          className={`acard ${form.mode === 'custom' && form.baseUrl.trim() ? 'found' : ''} ${form.mode === 'custom' ? 'selected' : ''}`}
                          onClick={() => pickMode('custom')}
                        >
                          <div className="t">
                            <i />
                            <span>自定义接口</span>
                            {form.mode === 'custom' ? <em>当前</em> : null}
                          </div>
                          <div className="d">接入 DeepSeek、Kimi、OpenAI 等兼容接口</div>
                        </button>

                        <button
                          type="button"
                          className={`acard ${form.mode === 'offline' ? 'selected' : ''}`}
                          onClick={() => pickMode('offline')}
                        >
                          <div className="t">
                            <i />
                            <span>关闭 AI 助手</span>
                            {form.mode === 'offline' ? <em>当前</em> : null}
                          </div>
                          <div className="d">纯本地离线使用，清理与卸载搬家不受影响</div>
                        </button>
                      </div>
                    </section>

                    {form.mode !== 'custom' && formActive.kind === 'http' && models.length > 0 ? (
                      <section className="ssec glass-sheet">
                        <h3>默认模型与推理强度</h3>
                        <p className="desc">留空则由 {formActive.label} 自动挑选合适模型。</p>
                        <div className="modelrow">
                          <ModelPicker
                            value={form.model}
                            models={models}
                            onChange={(id) => set('model', id)}
                          />
                          {(() => {
                            const cur = form.model
                              ? models.find((m) => m.id === form.model)
                              : (models.find((m) => m.reasoning && m.reasoningLevels.length > 0) ??
                                models[0]);
                            return cur && cur.reasoning && cur.reasoningLevels.length > 0 ? (
                              <EffortControl
                                levels={cur.reasoningLevels}
                                value={form.reasoningEffort}
                                modelLabel={cur.label}
                                onChange={(e) => set('reasoningEffort', e)}
                              />
                            ) : null;
                          })()}
                        </div>
                      </section>
                    ) : null}

                    {form.mode === 'custom' ? (
                      <section className="ssec glass-sheet">
                        <h3>自定义接口配置</h3>
                        <p className="desc">填写兼容 OpenAI 格式的接口地址与密钥（远程地址需使用 HTTPS）。</p>
                        <div className="field">
                          <label>接口地址</label>
                          <input
                            className="finp"
                            value={form.baseUrl}
                            onChange={(e) => {
                              const nextUrl = e.target.value;
                              let hostChanged = false;
                              try {
                                const oldOrigin = new URL(form.baseUrl.trim()).origin.toLowerCase();
                                const newOrigin = new URL(nextUrl.trim()).origin.toLowerCase();
                                hostChanged = oldOrigin !== newOrigin;
                              } catch {
                                /* 用户尚在输入不完整地址时不误清 */
                              }
                              setForm((f) => ({
                                ...f,
                                baseUrl: nextUrl,
                                apiKey: hostChanged && f.apiKey ? '' : f.apiKey,
                              }));
                              if (hostChanged && form.apiKey) {
                                setProbe(null);
                                setProbedModels(null);
                                toast_('接口域名已变更，为防止密钥误发已自动清空旧 API Key');
                              }
                            }}
                            placeholder="例如 https://api.deepseek.com/v1"
                          />
                        </div>
                        <div className="field">
                          <label>API Key（密钥）</label>
                          <input
                            className="finp"
                            type="password"
                            value={form.apiKey}
                            onChange={(e) => set('apiKey', e.target.value)}
                            placeholder="填入服务商提供的密钥，本机服务可留空"
                          />
                        </div>
                        <div className="field">
                          <label>默认模型与推理强度</label>
                          <div className="modelrow">
                            <ModelPicker
                              value={form.model}
                              models={probedModels ?? (settings?.mode === 'custom' ? models : [])}
                              onChange={(id) => set('model', id)}
                            />
                            {(() => {
                              const avail = probedModels ?? (settings?.mode === 'custom' ? models : []);
                              const cur = form.model
                                ? avail.find((m) => m.id === form.model)
                                : (avail.find((m) => m.reasoning && m.reasoningLevels.length > 0) ??
                                  avail[0]);
                              return cur && cur.reasoning && cur.reasoningLevels.length > 0 ? (
                                <EffortControl
                                  levels={cur.reasoningLevels}
                                  value={form.reasoningEffort}
                                  modelLabel={cur.label}
                                  onChange={(e) => set('reasoningEffort', e)}
                                />
                              ) : null;
                            })()}
                          </div>
                        </div>
                        <div className="probe">
                          <LiquidButton variant="glass" size="sm" onClick={test} disabled={testing}>
                            <Icon name="plug" />
                            {testing ? '测试中…' : '测试连接'}
                          </LiquidButton>
                          {probe ? (
                            <span className={probe.ok ? 'ok' : 'bad'}>{probe.text}</span>
                          ) : (
                            <span>保存前可先测试连通性并拉取可用模型</span>
                          )}
                        </div>
                      </section>
                    ) : null}
                  </>
                );
              })()
            ) : null}

            {tab === 'scan' ? (
              <>
                <section className="ssec glass-sheet">
                  <h3>删除方式</h3>
                  <p className="desc">
                    彻底删除会立即释放空间但不可还原；移入回收站可在清空前自行找回。
                  </p>
                  <div style={{ maxWidth: 280 }}>
                    <LiquidSegmented
                      height={32}
                      value={form.deleteMode}
                      onChange={(m) => set('deleteMode', m)}
                      options={[
                        { value: 'permanent', label: '彻底删除' },
                        { value: 'recycle', label: '移入回收站' },
                      ]}
                    />
                  </div>
                </section>

                <section className="ssec glass-sheet">
                  <h3>扫描范围</h3>
                  <div className="switch-row">
                    <div>
                      <b>顺便找出超过 500 MB 的大文件</b>
                      <span>帮助你快速发现遗忘的大安装包、压缩包和视频（仅展示，不会自动勾选）。</span>
                    </div>
                    <LiquidSwitch
                      checked={form.scanBigFiles}
                      onChange={(v) => set('scanBigFiles', v)}
                      label="扫描大文件"
                    />
                  </div>
                </section>

                <section className="ssec glass-sheet">
                  <h3>路径白名单</h3>
                  <p className="desc">命中白名单的目录与文件永不被扫描、查重或删除。</p>
                  <div className="inline-row">
                    <input
                      className="finp sm"
                      value={wlInput}
                      onChange={(e) => setWlInput(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') addWhitelist();
                      }}
                      placeholder="例如 D:\重要资料"
                    />
                    <LiquidButton variant="glass" size="sm" onClick={addWhitelist}>
                      添加
                    </LiquidButton>
                  </div>
                  <div className="wl-list">
                    {form.whitelist.length === 0 ? (
                      <span className="muted-txt">暂无白名单路径</span>
                    ) : (
                      form.whitelist.map((w) => (
                        <div className="wlitem" key={w}>
                          <code>{w}</code>
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() => set('whitelist', form.whitelist.filter((x) => x !== w))}
                          >
                            移除
                          </button>
                        </div>
                      ))
                    )}
                  </div>
                </section>
              </>
            ) : null}

            {tab === 'rules' ? (
              <>
                <section className="ssec glass-sheet">
                  <h3>添加自定义清理目录</h3>
                  <p className="desc">
                    如果你有常用软件的固定缓存目录，可以在这里补充。为防误删，不允许添加盘符根目录或桌面、文档、下载等个人目录，且添加后默认不会自动勾选。
                  </p>
                  <div className="rule-grid">
                    <div className="rule-field">
                      <label>规则名称</label>
                      <input
                        className="finp sm"
                        value={rName}
                        onChange={(e) => setRName(e.target.value)}
                        placeholder="例如 某播放器缓存"
                      />
                    </div>
                    <div className="rule-field">
                      <label>所属分类</label>
                      <select
                        className="finp sm"
                        value={rCat}
                        onChange={(e) => setRCat(e.target.value as 'sys' | 'app')}
                      >
                        <option value="app">软件缓存</option>
                        <option value="sys">系统垃圾</option>
                      </select>
                    </div>
                    <div className="rule-field">
                      <label>提醒等级</label>
                      <select
                        className="finp sm"
                        value={rRisk === 'suggest' ? 'suggest' : 'caution'}
                        onChange={(e) => setRRisk(e.target.value as 'suggest' | 'caution')}
                      >
                        <option value="caution">谨慎清理</option>
                        <option value="suggest">建议清理</option>
                      </select>
                    </div>
                  </div>
                  <div className="field" style={{ marginTop: 10 }}>
                    <label>文件夹路径（多条用分号或换行隔开）</label>
                    <input
                      className="finp sm"
                      value={rPattern}
                      onChange={(e) => setRPattern(e.target.value)}
                      placeholder="例如 D:\DownloadCache\temp"
                    />
                  </div>
                  <div className="rule-grid" style={{ marginTop: 10 }}>
                    <div className="rule-field">
                      <label>仅清理几天前（0 表示不限）</label>
                      <input
                        className="finp sm"
                        type="number"
                        min={0}
                        value={rDays}
                        onChange={(e) => setRDays(e.target.value)}
                        placeholder="0"
                      />
                    </div>
                    <div className="rule-field">
                      <label>文件名包含（可选）</label>
                      <input
                        className="finp sm"
                        value={rContains}
                        onChange={(e) => setRContains(e.target.value)}
                        placeholder="例如 .log 或 .tmp"
                      />
                    </div>
                    <div className="rule-field">
                      <label>备注说明（可选）</label>
                      <input
                        className="finp sm"
                        value={rWhy}
                        onChange={(e) => setRWhy(e.target.value)}
                        placeholder="例如 播放留下的临时缓冲"
                      />
                    </div>
                  </div>
                  <div style={{ marginTop: 14 }}>
                    <LiquidButton variant="glass" size="sm" onClick={addCustomRule}>
                      <Icon name="plus" />
                      加入规则列表
                    </LiquidButton>
                  </div>
                </section>

                <section className="ssec glass-sheet">
                  <h3>已添加规则（{form.customRules.length}）</h3>
                  {form.customRules.length === 0 ? (
                    <span className="muted-txt">暂未添加自定义规则，当前使用内置清理规则。</span>
                  ) : (
                    <div className="wl-list">
                      {form.customRules.map((r) => (
                        <div className="wlitem" key={r.id}>
                          <div className="rule-meta">
                            <b>{r.name}</b>
                            <code>{r.patterns.join(' ; ')}</code>
                          </div>
                          <div className="row-btns">
                            <LiquidSwitch
                              checked={r.enabled}
                              onChange={(v) =>
                                set(
                                  'customRules',
                                  form.customRules.map((x) =>
                                    x.id === r.id ? { ...x, enabled: v } : x,
                                  ),
                                )
                              }
                              label={r.name}
                            />
                            <button
                              type="button"
                              className="mini-btn"
                              onClick={() =>
                                set(
                                  'customRules',
                                  form.customRules.filter((x) => x.id !== r.id),
                                )
                              }
                            >
                              删除
                            </button>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </section>
              </>
            ) : null}

            {tab === 'privacy' ? (
              <>
                <section className="ssec glass-sheet">
                  <h3>隐私保护</h3>
                  <div className="switch-row">
                    <div>
                      <b>隐藏电脑用户名</b>
                      <span>向 AI 助手提问时，自动把文件路径里的 Windows 用户名替换为「用户」。</span>
                    </div>
                    <LiquidSwitch
                      checked={form.redactPaths}
                      onChange={(v) => set('redactPaths', v)}
                      label="隐藏电脑用户名"
                    />
                  </div>
                </section>
                <section className="ssec glass-sheet">
                  <h3>安全保护说明</h3>
                  <ul className="note-list">
                    <li>
                      <Icon name="shield" />
                      <span>
                        <b>绝不误删聊天记录与重要资料</b>：默认只清理可重新生成的系统垃圾、回收站和软件缓存，彻底跳过微信/QQ 聊天记录、图片、视频、接收文件以及浏览器登录密码。
                      </span>
                    </li>
                    <li>
                      <Icon name="shield" />
                      <span>
                        <b>逐个文件核对，不乱删整个文件夹</b>：清理前锁定每个文件，删除时再次核验是否被修改或占用；自动跳过 Windows 系统核心目录与云盘同步目录。
                      </span>
                    </li>
                    <li>
                      <Icon name="shield" />
                      <span>
                        <b>软件卸载走官方流程，搬家随时可还原</b>：卸载只调用软件自带的官方卸载向导；搬家会先核对文件完整并保留备份，还原时若检测到新数据绝不覆盖丢失。
                      </span>
                    </li>
                    <li>
                      <Icon name="shield" />
                      <span>
                        <b>AI 助手只提建议不动手</b>：助手没有任何删除或移动文件的权限，给出的建议默认不会勾选，所有清理都必须由你点确认。
                      </span>
                    </li>
                  </ul>
                </section>
              </>
            ) : null}

            {tab === 'history' ? (
              <section className="ssec glass-sheet">
                <div className="hist-head">
                  <div>
                    <h3>清理历史（按批次聚合）</h3>
                    <p className="desc">
                      <code>{jPath || '读取中…'}</code>
                    </p>
                  </div>
                  <div className="row-btns">
                    <LiquidButton
                      variant="glass"
                      size="sm"
                      onClick={() => api.openRecycleBin().catch(() => {})}
                    >
                      打开回收站
                    </LiquidButton>
                    <LiquidButton
                      variant="danger"
                      size="sm"
                      disabled={journal.length === 0}
                      onClick={() => clearJournal()}
                    >
                      清空日志
                    </LiquidButton>
                  </div>
                </div>
                {batches.length === 0 ? (
                  <span className="muted-txt">暂无清理记录。</span>
                ) : (
                  <div className="batch-list">
                    {batches.map((b) => {
                      const expanded = !!openBatch[b.batchId];
                      return (
                        <div className="batch-card" key={b.batchId}>
                          <button
                            type="button"
                            className="batch-head"
                            onClick={() =>
                              setOpenBatch((p) => ({ ...p, [b.batchId]: !expanded }))
                            }
                          >
                            <div>
                              <b>{new Date(b.time * 1000).toLocaleString('zh-CN')}</b>
                              <span>
                                批次 #{b.batchId} · {b.entries.length} 条目 · {b.totalFiles} 文件
                                {b.totalFailed > 0 ? ` · 失败 ${b.totalFailed}` : ''}
                              </span>
                            </div>
                            <div className="row-btns">
                              <span
                                className={`tag ${
                                  b.deleteMode === 'recycle'
                                    ? 'safe'
                                    : b.deleteMode === 'mixed'
                                      ? 'suggest'
                                      : 'caution'
                                }`}
                              >
                                {b.deleteMode === 'recycle'
                                  ? '回收站'
                                  : b.deleteMode === 'mixed'
                                    ? '混合模式'
                                    : '彻底删除'}
                              </span>
                              <b>{fmtBytes(b.totalBytes)}</b>
                            </div>
                          </button>
                          {expanded ? (
                            <div className="batch-body">
                              {b.entries.map((e, idx) => (
                                <div className="jitem" key={idx}>
                                  <div className="jt">
                                    <b>{e.itemName}</b>
                                    <span>
                                      {b.deleteMode === 'mixed'
                                        ? `${e.deleteMode === 'recycle' ? '回收站' : '彻底删除'} · `
                                        : ''}
                                      {e.files} 文件 · {fmtBytes(e.bytes)}
                                      {e.skipped ? ` · 跳过 ${e.skipped}` : ''}
                                      {e.failed ? ` · 异常 ${e.failed}` : ''}
                                    </span>
                                  </div>
                                  {e.sample.slice(0, 3).map((s) => (
                                    <code key={s}>{s}</code>
                                  ))}
                                </div>
                              ))}
                            </div>
                          ) : null}
                        </div>
                      );
                    })}
                  </div>
                )}
              </section>
            ) : null}

            {tab === 'about' ? (
              <>
                <section className="ssec glass-sheet">
                  <h3>关于 Cleara</h3>
                  <div className="kv">
                    <span>版本</span>
                    <b>0.4.1</b>
                  </div>
                  <div className="kv">
                    <span>定位</span>
                    <span>清爽无广告的 Windows 磁盘清理、软件卸载搬家与内存加速工具</span>
                  </div>
                  <div className="kv">
                    <span>配置文件</span>
                    <code>{cfgPath || '读取中…'}</code>
                  </div>
                </section>
                <section className="ssec glass-sheet">
                  <h3>固定磁盘</h3>
                  <div className="disk-list">
                    {disks.map((d) => {
                      const pct = d.totalGb > 0 ? (d.usedGb / d.totalGb) * 100 : 0;
                      return (
                        <div className="disk-item" key={d.drive}>
                          <div className="disk-card-row">
                            <span>
                              {d.drive} <em className="muted-txt">{d.fs || '未知'}</em>
                            </span>
                            <span>
                              已用 {d.usedGb} GB / {d.totalGb} GB · 可用 {d.freeGb} GB
                            </span>
                          </div>
                          <div className="meter">
                            <i className={pct > 85 ? 'warn' : ''} style={{ width: `${pct.toFixed(1)}%` }} />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </section>
              </>
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}
