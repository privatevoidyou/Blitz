import { create } from 'zustand';
import { api } from '../api';
import { applySkinToRoot, normalizeTheme, SKIN_ORDER, SKINS } from '../lib/skins';
import {
  fmtBytes,
  type AgentInfo,
  type AppInfo,
  type ChatMsg,
  type ChatStreamEvent,
  type CleanItemStat,
  type CleanProgress,
  type DiskDiagnoseResult,
  type DiskInfo,
  type JobItem,
  type JournalEntry,
  type LastCleanSummary,
  type MemStatus,
  type ModelInfo,
  type MoveProgress,
  type MoveRecord,
  type NavSection,
  type OrganizeProgress,
  type Plan,
  type Proposal,
  type ScanItem,
  type ScanProgress,
  type ScanResult,
  type Settings,
  type SettingsTab,
  type ThemeId,
  type UninstallProposal,
} from '../types';

export const OLLAMA_URL = 'http://127.0.0.1:11434/v1';

export interface ActiveProvider {
  id: 'codex' | 'claude' | 'ollama' | 'custom' | 'offline' | 'none';
  kind: 'http' | 'cli' | 'none';
  label: string;
  connected: boolean;
  endpoint: string;
}

/** 与后端 agents::resolve_provider 顺位一致：Codex CLI → Claude Code → Ollama */
export function resolveActiveProvider(
  settings: Pick<Settings, 'mode' | 'baseUrl'> | null,
  agents: AgentInfo[],
): ActiveProvider {
  const rawMode = (settings?.mode as string | undefined) ?? 'auto';
  const known = new Set(['auto', 'codex', 'claude', 'ollama', 'custom', 'offline']);
  const mode = known.has(rawMode) ? rawMode : settings?.baseUrl?.trim() ? 'custom' : 'auto';
  const has = (id: string) => !!agents.find((a) => a.id === id && a.found);
  if (mode === 'offline') {
    return { id: 'offline', kind: 'none', label: '已离线', connected: false, endpoint: '' };
  }
  if (mode === 'ollama') {
    const ep = settings?.baseUrl?.trim() || OLLAMA_URL;
    return { id: 'ollama', kind: 'http', label: 'Ollama', connected: has('ollama') || ep !== OLLAMA_URL, endpoint: ep };
  }
  if (mode === 'codex') {
    return { id: 'codex', kind: 'cli', label: 'Codex', connected: has('codex'), endpoint: '' };
  }
  if (mode === 'claude') {
    return { id: 'claude', kind: 'cli', label: 'Claude', connected: has('claude'), endpoint: '' };
  }
  if (mode === 'custom') {
    const ep = settings?.baseUrl?.trim() || '';
    return { id: 'custom', kind: 'http', label: '自定义接口', connected: !!ep, endpoint: ep };
  }
  if (has('codex')) {
    return { id: 'codex', kind: 'cli', label: 'Codex', connected: true, endpoint: '' };
  }
  if (has('claude')) {
    return { id: 'claude', kind: 'cli', label: 'Claude', connected: true, endpoint: '' };
  }
  if (has('ollama')) {
    return { id: 'ollama', kind: 'http', label: 'Ollama', connected: true, endpoint: OLLAMA_URL };
  }
  return { id: 'none', kind: 'none', label: '未连接', connected: false, endpoint: '' };
}

function recalcScanTotals(scan: ScanResult): ScanResult {
  const junkItems = scan.categories
    .filter((c) => c.group === 1 && !LOCKED_CATS.has(c.id))
    .flatMap((c) => c.items)
    .filter((it) => !it.pending);
  const totalMb = junkItems.reduce((s, it) => s + it.mb, 0);
  const defaultMb = junkItems.filter((it) => it.defaultOn).reduce((s, it) => s + it.mb, 0);
  return { ...scan, totalMb, defaultMb };
}

function mergeProposalsIntoScan(
  curScan: ScanResult | null,
  curChecked: Record<string, boolean>,
  proposals: Proposal[],
): { scan: ScanResult; checked: Record<string, boolean> } {
  const baseScan: ScanResult = curScan ?? {
    categories: [],
    totalMb: 0,
    defaultMb: 0,
    elapsedMs: 0,
    scannedPaths: 0,
    truncated: false,
  };
  const existing = baseScan.categories.find((c) => c.id === 'agent')?.items ?? [];
  const seen = new Set(existing.map((x) => x.path.toLowerCase()));
  const merged = [
    ...existing,
    ...proposals
      .filter((p) => !seen.has(p.path.toLowerCase()))
      .map((p) => ({
        id: p.id,
        cat: 'agent',
        name: p.name,
        tot: p.tot,
        mb: p.mb,
        files: p.files,
        risk: p.risk,
        path: p.path,
        acc: '—',
        lock: '展开后实时检测',
        why: p.why,
        defaultOn: false,
        pending: false,
        source: 'agent' as const,
      })),
  ];
  const agentCat = {
    id: 'agent',
    name: 'AI 推荐',
    icon: 'spark',
    group: 1,
    items: merged,
  };
  const rest = baseScan.categories.filter((c) => c.id !== 'agent');
  const idx = rest.findIndex((c) => c.group === 2);
  const categories =
    idx >= 0 ? [...rest.slice(0, idx), agentCat, ...rest.slice(idx)] : [...rest, agentCat];
  const checked = { ...curChecked };
  for (const p of proposals) delete checked[p.id];
  return { scan: recalcScanTotals({ ...baseScan, categories }), checked };
}

export interface ChatEntry {
  id: string;
  role: 'me' | 'ai';
  content: string;
  images?: string[];
  /** 离线/不支持图片的提供商或切换端点前的截图，绝不自动转发给后续新端点 */
  noForwardImages?: boolean;
  tools?: string[];
  model?: string;
  proposals?: Proposal[];
  uninstallProposals?: UninstallProposal[];
  extractNote?: string;
  extractReasons?: string[];
  suggestMover?: boolean;
  streaming?: boolean;
  error?: boolean;
}

interface State {
  scene: 'idle' | 'scan' | 'result' | 'settings';
  settingsTab: SettingsTab;
  cat: NavSection;
  scan: ScanResult | null;
  progress: ScanProgress;
  scanning: boolean;
  checked: Record<string, boolean>;
  open: Record<string, boolean>;
  settings: Settings | null;
  theme: ThemeId;
  agents: AgentInfo[];
  models: ModelInfo[];
  disks: DiskInfo[];
  mem: MemStatus | null;
  apps: AppInfo[];
  moveRecords: MoveRecord[];
  moveProgress: MoveProgress | null;
  organizeProgress: OrganizeProgress | null;
  diagnose: DiskDiagnoseResult | null;
  diagnosing: boolean;
  diagnoseProgress: ScanProgress | null;
  diagnoseError: string | null;
  chat: ChatEntry[];
  sending: boolean;
  extractingMsgId: string | null;
  activeTool: string | null;
  unreadProposals: number;
  sheet: boolean;
  pendingQueuedItems: ScanItem[] | null;
  customJobItems: JobItem[] | null;
  onCustomCleanDone: (() => void) | null;
  planning: boolean;
  plan: Plan | null;
  cleaning: boolean;
  cleanProgress: CleanProgress | null;
  cleanQueuedIds: string[];
  cleanActiveId: string | null;
  cleanDoneIds: string[];
  cleanItemStats: Record<string, CleanItemStat>;
  lastClean: LastCleanSummary | null;
  isElevated: boolean;
  journal: JournalEntry[];
  toast: string | null;
  error: string | null;

  init: () => Promise<void>;
  relaunchAdmin: () => Promise<void>;
  refreshDisks: () => Promise<void>;
  refreshMem: () => Promise<void>;
  refreshAppsAndMoves: () => Promise<void>;
  runDiagnose: () => Promise<void>;
  startScan: () => Promise<void>;
  setCat: (c: NavSection) => void;
  toggle: (id: string) => void;
  toggleAllInCat: (catId: string, on: boolean) => void;
  toggleOpen: (id: string) => void;
  resetDefault: () => void;
  setSheet: (v: boolean) => void;
  openConfirm: () => Promise<void>;
  openConfirmCustom: (items: JobItem[], onDone?: () => void) => Promise<void>;
  handleCleanProgress: (p: CleanProgress) => void;
  startClean: (acknowledged: boolean) => Promise<void>;
  loadJournal: () => Promise<void>;
  clearJournal: () => Promise<void>;
  showSettings: (v: boolean, tab?: SettingsTab) => void;
  handleStreamEvent: (ev: ChatStreamEvent) => void;
  sendChat: (text: string, images?: string[]) => Promise<void>;
  clearChat: () => void;
  extractProposalsForMessage: (msgId: string) => Promise<void>;
  clearAgentProposals: () => void;
  saveSettings: (s: Settings) => Promise<string>;
  setTheme: (t: ThemeId) => Promise<void>;
  cycleTheme: () => Promise<void>;
  refreshAgents: () => Promise<void>;
  refreshModels: () => Promise<void>;
  setModel: (id: string) => Promise<void>;
  setEffort: (e: string) => Promise<void>;
  toast_: (t: string) => void;
}

export const LOCKED_CATS = new Set(['move', 'reg']);
export const CLEAN_LIST_CATS = new Set<NavSection>(['sys', 'app', 'lnk', 'agent', 'big']);
const TOOL_CATS = new Set<NavSection>(['diagnose', 'booster', 'move', 'dup', 'startup', 'archive', 'treemap']);

/** 计算清理动画中单个条目已消减的展示体积（MB），保证条目与顶部数字平滑同步递减 */
export function itemCleanedMb(
  item: ScanItem,
  doneSet: Set<string>,
  stat?: CleanItemStat,
): number {
  if (doneSet.has(item.id)) return item.mb;
  if (!stat) return 0;
  const byBytes = stat.freedBytes / 1_048_576;
  const byRatio = stat.totalFiles > 0 ? item.mb * (stat.doneFiles / stat.totalFiles) : 0;
  return Math.min(item.mb, Math.max(byBytes, byRatio));
}

const ROW_EXIT_MS = 380;
const CAT_FOLLOW_DELAY_MS = 260;

function defaultChecked(scan: ScanResult | null): Record<string, boolean> {
  const m: Record<string, boolean> = {};
  if (!scan) return m;
  for (const c of scan.categories) {
    if (LOCKED_CATS.has(c.id)) continue;
    for (const i of c.items) {
      if (i.defaultOn && !i.pending) m[i.id] = true;
    }
  }
  return m;
}

function collectCheckedItems(s: {
  scan: ScanResult | null;
  checked: Record<string, boolean>;
}): ScanItem[] {
  const out: ScanItem[] = [];
  if (!s.scan) return out;
  for (const c of s.scan.categories) {
    if (LOCKED_CATS.has(c.id)) continue;
    for (const i of c.items) {
      if (s.checked[i.id] && !i.pending) {
        out.push(i);
      }
    }
  }
  return out;
}

/** 勾选了回收站、大文件、重复文件、AI 推荐、谨慎项或非默认推荐项（含自定义规则）时必须弹确认窗 */
function itemRequiresConfirm(item: ScanItem): boolean {
  return (
    item.id === 'sys_recycle' ||
    item.cat === 'big' ||
    item.cat === 'dup' ||
    item.cat === 'agent' ||
    item.source === 'agent' ||
    item.risk === 'caution' ||
    item.risk === 'ban' ||
    !item.defaultOn
  );
}

let toastTimer: number | undefined;
let catFollowTimer: number | undefined;
let scanSeq = 0;
let agentGen = 0;
let planSeq = 0;
let cleanSeq = 0;
let cleaningLock = false;
let userPickedCatDuringClean = false;

const WELCOME_CHAT: ChatEntry = {
  id: 'welcome',
  role: 'ai',
  content:
    '你好！我可以帮你看哪些缓存放心删、为什么 C 盘满了，或者哪些软件能卸载和搬家。我只提供建议，不会自动删改你电脑里的文件。',
};

export const useStore = create<State>((set, get) => ({
  scene: 'idle',
  settingsTab: 'appearance',
  cat: 'sys',
  scan: null,
  progress: { done: 0, total: 1, name: '' },
  scanning: false,
  checked: {},
  open: {},
  settings: null,
  theme: 'frost-light',
  agents: [],
  models: [],
  disks: [],
  mem: null,
  apps: [],
  moveRecords: [],
  moveProgress: null,
  organizeProgress: null,
  diagnose: null,
  diagnosing: false,
  diagnoseProgress: null,
  diagnoseError: null,
  chat: [WELCOME_CHAT],
  sending: false,
  extractingMsgId: null,
  activeTool: null,
  unreadProposals: 0,
  sheet: false,
  pendingQueuedItems: null,
  customJobItems: null,
  onCustomCleanDone: null,
  planning: false,
  plan: null,
  cleaning: false,
  cleanProgress: null,
  cleanQueuedIds: [],
  cleanActiveId: null,
  cleanDoneIds: [],
  cleanItemStats: {},
  lastClean: null,
  isElevated: false,
  journal: [],
  toast: null,
  error: null,

  async init() {
    const [settings, disks, isElevated] = await Promise.all([
      api.getSettings(),
      api.disks(),
      api.isElevated(),
    ]);
    const theme = normalizeTheme(settings.theme);
    applySkinToRoot(theme);
    set({
      settings: {
        ...settings,
        customRules: settings.customRules ?? [],
        theme,
      },
      theme,
      disks,
      isElevated,
    });
    api
      .detectAgents()
      .then((agents) => {
        set({ agents });
        void get().refreshModels();
      })
      .catch(() => {});
    api.listMoveRecords().then((moveRecords) => set({ moveRecords })).catch(() => {});
    api.listInstalledApps().then((apps) => set({ apps })).catch(() => {});
  },

  async relaunchAdmin() {
    try {
      await api.relaunchAsAdmin();
    } catch (e) {
      const msg = String(e);
      get().toast_(msg.includes('开发模式') ? msg : '已取消管理员授权');
    }
  },

  async refreshDisks() {
    try {
      set({ disks: await api.disks() });
    } catch {
      /* ignore */
    }
  },

  async refreshAppsAndMoves() {
    try {
      const [apps, moveRecords, disks] = await Promise.all([
        api.listInstalledApps(),
        api.listMoveRecords(),
        api.disks(),
      ]);
      set({ apps, moveRecords, disks });
    } catch {
      /* ignore */
    }
  },

  async startScan() {
    if (get().cleaning || get().planning) return;
    const myScanSeq = ++scanSeq;
    const myAgentGen = agentGen;
    const prevAgentCat = get().scan?.categories.find((c) => c.id === 'agent');
    const curCat = get().cat;
    set({
      scene: 'scan',
      scanning: true,
      lastClean: null,
      error: null,
      cat: TOOL_CATS.has(curCat) ? curCat : 'sys',
      progress: { done: 0, total: 1, name: '准备中' },
    });
    try {
      const scan = await api.scanAll();
      if (myScanSeq !== scanSeq) return;
      if (myAgentGen === agentGen && prevAgentCat && prevAgentCat.items.length > 0) {
        const idx = scan.categories.findIndex((c) => c.group === 2);
        scan.categories =
          idx >= 0
            ? [...scan.categories.slice(0, idx), prevAgentCat, ...scan.categories.slice(idx)]
            : [...scan.categories, prevAgentCat];
      }
      const finalScan = recalcScanTotals(scan);
      const nowCat = get().cat;
      let nextCat: NavSection = nowCat;
      if (!TOOL_CATS.has(nowCat)) {
        const firstNonEmpty = (['sys', 'app', 'lnk'] as NavSection[]).find(
          (id) => (finalScan.categories.find((c) => c.id === id)?.items.length ?? 0) > 0,
        );
        nextCat = firstNonEmpty ?? 'sys';
      }
      set({
        scan: finalScan,
        scanning: false,
        scene: 'result',
        checked: defaultChecked(finalScan),
        open: {},
        cat: nextCat,
      });
      get().refreshDisks();
    } catch (e) {
      if (myScanSeq !== scanSeq) return;
      api.log(`scan failed: ${String(e)}`);
      set({ scanning: false, error: String(e), scene: get().scan ? 'result' : 'idle' });
    }
  },

  setCat(c) {
    if (get().cleaning) {
      userPickedCatDuringClean = true;
      window.clearTimeout(catFollowTimer);
    }
    if (c === get().cat) return;
    set({
      cat: c,
      unreadProposals: c === 'agent' ? 0 : get().unreadProposals,
    });
  },

  toggle(id) {
    const checked = { ...get().checked };
    if (checked[id]) delete checked[id];
    else checked[id] = true;
    set({ checked });
  },

  toggleAllInCat(catId, on) {
    if (LOCKED_CATS.has(catId)) return;
    const cat = get().scan?.categories.find((c) => c.id === catId);
    if (!cat) return;
    const checked = { ...get().checked };
    for (const item of cat.items) {
      if (item.pending) continue;
      if (on) checked[item.id] = true;
      else delete checked[item.id];
    }
    set({ checked });
  },

  toggleOpen(id) {
    const open = { ...get().open };
    if (open[id]) delete open[id];
    else open[id] = true;
    set({ open });
  },

  resetDefault() {
    set({ checked: defaultChecked(get().scan) });
    get().toast_('已恢复默认推荐勾选（不影响聊天记录与重要文件）');
  },

  setSheet(v) {
    if (!v) planSeq++;
    set({
      sheet: v,
      planning: v ? get().planning : false,
      plan: v ? get().plan : null,
      pendingQueuedItems: v ? get().pendingQueuedItems : null,
      customJobItems: v ? get().customJobItems : null,
      onCustomCleanDone: v ? get().onCustomCleanDone : null,
    });
  },

  async openConfirm() {
    if (get().planning || get().cleaning || get().scanning) return;
    const selected = collectCheckedItems(get());
    if (selected.length === 0) return;
    const items: JobItem[] = selected.map((i) => ({
      id: i.id,
      name: i.name,
      cat: i.cat,
      path: i.path,
    }));
    const hasRiskySelected = selected.some(itemRequiresConfirm);
    const mySeq = ++planSeq;
    set({
      sheet: false,
      pendingQueuedItems: selected,
      customJobItems: null,
      onCustomCleanDone: null,
      planning: true,
      plan: null,
      error: null,
    });
    try {
      const plan = await api.planCleanup(items);
      if (mySeq !== planSeq) return;
      if (plan.files === 0 || !plan.planId) {
        set({ planning: false, plan: null, pendingQueuedItems: null });
        const reason = plan.blocked.length > 0 ? plan.blocked[0][1] : '所选项目当前已无需清理';
        get().toast_(reason);
        return;
      }
      const mustConfirm =
        hasRiskySelected || plan.requiresAck || plan.bigCount > 0 || plan.dupCount > 0;
      if (mustConfirm) {
        set({ plan, planning: false, sheet: true });
      } else {
        set({ plan, planning: false, sheet: false });
        void get().startClean(false);
      }
    } catch (e) {
      if (mySeq !== planSeq) return;
      set({ planning: false, plan: null, pendingQueuedItems: null });
      get().toast_(`核对失败：${String(e)}`);
    }
  },

  async openConfirmCustom(items, onDone) {
    if (items.length === 0 || get().planning || get().cleaning || get().scanning) return;
    const mySeq = ++planSeq;
    set({
      sheet: false,
      pendingQueuedItems: null,
      customJobItems: items,
      onCustomCleanDone: onDone ?? null,
      planning: true,
      plan: null,
      error: null,
    });
    try {
      const plan = await api.planCleanup(items);
      if (mySeq !== planSeq) return;
      if (plan.files === 0 || !plan.planId) {
        set({ planning: false, plan: null, customJobItems: null, onCustomCleanDone: null });
        const reason = plan.blocked.length > 0 ? plan.blocked[0][1] : '所选项目当前已无需清理';
        get().toast_(reason);
        return;
      }
      set({ plan, planning: false, sheet: true });
    } catch (e) {
      if (mySeq !== planSeq) return;
      set({ planning: false, plan: null, customJobItems: null, onCustomCleanDone: null });
      get().toast_(`核对失败：${String(e)}`);
    }
  },

  handleCleanProgress(p) {
    const st = get();
    if (!st.cleaning) return;
    const mergedDone = Array.from(new Set([...st.cleanDoneIds, ...(p.completedIds ?? [])]));
    const doneSet = new Set(mergedDone);
    const nextStats = { ...st.cleanItemStats };
    if (p.itemId) {
      nextStats[p.itemId] = {
        freedBytes: p.itemFreedBytes ?? 0,
        doneFiles: p.itemDoneFiles ?? 0,
        totalFiles: p.itemTotalFiles ?? 0,
      };
    }
    const nextActive = p.itemId && !doneSet.has(p.itemId) ? p.itemId : null;
    set({
      cleanProgress: p,
      cleanDoneIds: mergedDone,
      cleanActiveId: nextActive,
      cleanItemStats: nextStats,
    });

    // 若用户未手动切走，当前分类的待清行全部收起后平滑跟随切换到下一个正在清理的分类
    if (!userPickedCatDuringClean && !st.customJobItems && nextActive && st.scan) {
      const targetCat = st.scan.categories.find((c) =>
        c.items.some((it) => it.id === nextActive),
      )?.id as NavSection | undefined;
      if (targetCat && targetCat !== st.cat && CLEAN_LIST_CATS.has(targetCat)) {
        const queuedSet = new Set(st.cleanQueuedIds);
        const curItems = st.scan.categories.find((c) => c.id === st.cat)?.items ?? [];
        const curRemaining = curItems.some((it) => queuedSet.has(it.id) && !doneSet.has(it.id));
        if (!curRemaining) {
          const myClean = cleanSeq;
          window.clearTimeout(catFollowTimer);
          catFollowTimer = window.setTimeout(() => {
            const latest = get();
            if (myClean === cleanSeq && latest.cleaning && !userPickedCatDuringClean) {
              set({ cat: targetCat });
            }
          }, CAT_FOLLOW_DELAY_MS);
        }
      }
    }
  },

  async startClean(acknowledged) {
    const plan = get().plan;
    if (!plan || !plan.planId || cleaningLock || get().cleaning) return;
    cleaningLock = true;
    const myClean = ++cleanSeq;
    window.clearTimeout(catFollowTimer);
    userPickedCatDuringClean = false;

    const queued = get().pendingQueuedItems ?? [];
    const queuedIds = queued.map((i) => i.id);
    const cb = get().onCustomCleanDone;
    const wasCustom = get().customJobItems !== null;
    const needUac = plan.needsAdmin && !get().isElevated;
    const firstCat = !wasCustom && queued.length > 0 ? (queued[0].cat as NavSection) : get().cat;

    set({
      sheet: false,
      open: {},
      cleaning: true,
      lastClean: null,
      cat: firstCat,
      cleanQueuedIds: queuedIds,
      cleanActiveId: needUac ? null : (queuedIds[0] ?? null),
      cleanDoneIds: [],
      cleanItemStats: {},
      cleanProgress: {
        phase: needUac ? 'elevating' : 'cleaning',
        itemId: queuedIds[0] ?? '',
        itemName: needUac ? '等待管理员授权' : (queued[0]?.name ?? '准备清理'),
        itemDoneFiles: 0,
        itemTotalFiles: queued[0]?.files ?? 0,
        itemFreedBytes: 0,
        completedIds: [],
        doneFiles: 0,
        totalFiles: plan.files,
        freedBytes: 0,
        skippedFiles: 0,
        currentFile: needUac ? '请在系统弹窗中点击「是」继续清理' : '',
      },
    });

    const resetInline = () => {
      window.clearTimeout(catFollowTimer);
      set({
        cleaning: false,
        plan: null,
        pendingQueuedItems: null,
        customJobItems: null,
        onCustomCleanDone: null,
        cleanProgress: null,
        cleanQueuedIds: [],
        cleanActiveId: null,
        cleanDoneIds: [],
        cleanItemStats: {},
      });
    };

    try {
      const result = await api.runCleanup(plan.planId, acknowledged);
      if (result.error) {
        resetInline();
        get().toast_(result.error);
        return;
      }

      const failedCount = result.failed.length;
      const skippedCount =
        result.skippedInUse + result.skippedNoPermission + result.skippedChanged;
      const failedItemIds = new Set(
        result.entries.filter((e) => e.failed > 0).map((e) => e.itemId),
      );
      const completedQueuedIds = queuedIds.filter((id) => !failedItemIds.has(id));

      if (wasCustom) {
        resetInline();
        if (cb) cb();
        get().toast_(
          failedCount > 0
            ? `清理完成：已处理 ${result.deletedFiles} 个，另有 ${failedCount} 个失败（详见清理记录）`
            : result.deletedFiles > 0
              ? plan.deleteMode === 'recycle'
                ? `已将 ${result.deletedFiles} 个文件移入回收站（${fmtBytes(result.deletedBytes)}）`
                : `清理完成，已释放 ${fmtBytes(result.deletedBytes)}`
              : skippedCount > 0
                ? '所选文件正被占用或受保护，已安全跳过'
                : '清理完成',
        );
        void get().loadJournal();
        void get().refreshDisks();
        return;
      }

      // 将本轮已成功执行的条目置为完成状态，失败条目保留在列表中便于重试
      set({
        cleanActiveId: null,
        cleanDoneIds: completedQueuedIds,
        cleanProgress: {
          phase: 'done',
          itemId: '',
          itemName: failedCount > 0 ? '部分清理完成' : '清理完成',
          itemDoneFiles: 0,
          itemTotalFiles: 0,
          itemFreedBytes: 0,
          completedIds: completedQueuedIds,
          doneFiles: plan.files,
          totalFiles: plan.files,
          freedBytes: result.deletedBytes,
          skippedFiles: skippedCount,
          currentFile: '',
        },
      });
      await new Promise((r) => window.setTimeout(r, ROW_EXIT_MS));
      if (myClean !== cleanSeq) return;

      const curScan = get().scan;
      const removedSet = new Set(completedQueuedIds);
      const nextChecked = { ...get().checked };
      for (const id of completedQueuedIds) delete nextChecked[id];

      let nextScan = curScan;
      if (curScan) {
        const categories = curScan.categories.map((c) =>
          LOCKED_CATS.has(c.id)
            ? c
            : { ...c, items: c.items.filter((it) => !removedSet.has(it.id)) },
        );
        const junkItems = categories
          .filter((c) => c.group === 1 && !LOCKED_CATS.has(c.id))
          .flatMap((c) => c.items)
          .filter((it) => !it.pending);
        const totalMb = junkItems.reduce((s, it) => s + it.mb, 0);
        const defaultMb = junkItems.filter((it) => it.defaultOn).reduce((s, it) => s + it.mb, 0);
        nextScan = { ...curScan, categories, totalMb, defaultMb };
      }

      window.clearTimeout(catFollowTimer);
      const nextCat =
        !userPickedCatDuringClean &&
        (nextScan?.categories.find((c) => c.id === 'sys')?.items.length ?? 0) === 0
          ? ('sys' as NavSection)
          : get().cat;
      set({
        scan: nextScan,
        checked: nextChecked,
        cat: nextCat,
        cleaning: false,
        plan: null,
        pendingQueuedItems: null,
        customJobItems: null,
        onCustomCleanDone: null,
        cleanProgress: null,
        cleanQueuedIds: [],
        cleanActiveId: null,
        cleanDoneIds: [],
        cleanItemStats: {},
        lastClean: {
          freedBytes: result.deletedBytes,
          deletedFiles: result.deletedFiles,
          deleteMode: plan.deleteMode,
          failedCount,
          skippedCount,
          at: Date.now(),
        },
      });
      if (failedCount > 0) {
        get().toast_(`有 ${failedCount} 个文件清理失败，失败条目已保留，详情见「设置 → 清理记录」`);
      }
      void get().loadJournal();
      void get().refreshDisks();
    } catch (e) {
      resetInline();
      get().toast_(String(e));
    } finally {
      cleaningLock = false;
    }
  },

  async loadJournal() {
    try {
      set({ journal: await api.listJournal() });
    } catch {
      set({ journal: [] });
    }
  },

  async clearJournal() {
    await api.clearJournal();
    set({ journal: [] });
    get().toast_('事务日志已清空');
  },

  showSettings(v, tab) {
    set({
      scene: v ? 'settings' : get().scanning ? 'scan' : get().scan ? 'result' : 'idle',
      settingsTab: tab ?? get().settingsTab,
    });
  },

  handleStreamEvent(ev) {
    if (ev.kind === 'tool') {
      set((st) => ({
        activeTool: ev.tool,
        chat: st.chat.map((m) =>
          m.id === ev.requestId
            ? { ...m, tools: [...(m.tools ?? []), ev.tool], model: ev.model || m.model }
            : m,
        ),
      }));
    } else if (ev.kind === 'delta' && ev.text) {
      set((st) => ({
        activeTool: null,
        chat: st.chat.map((m) =>
          m.id === ev.requestId
            ? { ...m, content: m.content + ev.text, model: ev.model || m.model }
            : m,
        ),
      }));
    } else if (ev.kind === 'done') {
      set({ activeTool: null });
    }
  },

  async sendChat(text, images = []) {
    const imgs = images.filter((u) => typeof u === 'string' && u.startsWith('data:image/')).slice(0, 4);
    const t =
      text.trim() ||
      (imgs.length > 0
        ? '请分析这些截图里哪些目录或网站数据可以安全清理，核实真实路径后帮我加入左侧「AI 推荐」。'
        : '');
    if ((!t && imgs.length === 0) || get().sending) return;

    const activeProv = resolveActiveProvider(get().settings, get().agents);
    const curSupportsImages = activeProv.connected && activeProv.id !== 'claude';

    const validEntries = get().chat.filter(
      (c) => !c.error && !c.streaming && (c.content.trim().length > 0 || (c.images?.length ?? 0) > 0),
    );
    // 含本条消息在内，仅透传最近 2 条允许转发的带图用户消息，且绝不跨端点重发离线/旧端点截图
    let remainingImgSlots = imgs.length > 0 ? 1 : 2;
    const keepImgIds = new Set<string>();
    if (curSupportsImages) {
      for (let i = validEntries.length - 1; i >= 0 && remainingImgSlots > 0; i -= 1) {
        const e = validEntries[i];
        if (e.role === 'me' && !e.noForwardImages && e.images && e.images.length > 0) {
          keepImgIds.add(e.id);
          remainingImgSlots -= 1;
        }
      }
    }
    const history: ChatMsg[] = validEntries.map((c) =>
      c.role === 'me' && keepImgIds.has(c.id) && c.images?.length
        ? { role: 'user', content: c.content, images: c.images }
        : { role: c.role === 'me' ? 'user' : 'assistant', content: c.content },
    );

    const reqId = `req_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
    set({
      chat: [
        ...get().chat,
        {
          id: `u_${reqId}`,
          role: 'me',
          content: t,
          images: imgs.length > 0 ? imgs : undefined,
          noForwardImages: imgs.length > 0 && !curSupportsImages,
        },
        { id: reqId, role: 'ai', content: '', tools: [], streaming: true },
      ],
      sending: true,
      activeTool: null,
    });

    try {
      const curMsg: ChatMsg = imgs.length > 0 ? { role: 'user', content: t, images: imgs } : { role: 'user', content: t };
      const r = await api.chatStream(reqId, [...history, curMsg]);
      const proposals = r.proposals ?? [];
      const uninstallProposals = r.uninstallProposals ?? [];
      set((st) => {
        let nextScan = st.scan;
        let nextChecked = st.checked;
        let nextScene = st.scene;
        let nextCat = st.cat;
        let nextLastClean = st.lastClean;

        if (r.updatedScan) {
          const prevAgentCat = st.scan?.categories.find((c) => c.id === 'agent');
          const fresh: ScanResult = { ...r.updatedScan, categories: [...r.updatedScan.categories] };
          if (prevAgentCat && prevAgentCat.items.length > 0) {
            const idx = fresh.categories.findIndex((c) => c.group === 2);
            fresh.categories =
              idx >= 0
                ? [...fresh.categories.slice(0, idx), prevAgentCat, ...fresh.categories.slice(idx)]
                : [...fresh.categories, prevAgentCat];
          }
          nextScan = recalcScanTotals(fresh);
          const freshChecked = defaultChecked(nextScan);
          // 若此前已存在扫描结果，保留用户的显式取消勾选记录，避免 AI 触发重扫覆盖用户选择
          if (st.scan) {
            const prevIds = new Set(st.scan.categories.flatMap((c) => c.items.map((it) => it.id)));
            for (const id of prevIds) {
              if (!st.checked[id]) {
                delete freshChecked[id];
              }
            }
          }
          nextChecked = freshChecked;
          nextLastClean = null;
          if (nextScene === 'idle' || nextScene === 'scan') nextScene = 'result';
          if (!TOOL_CATS.has(nextCat) && nextCat !== 'agent') {
            const firstNonEmpty = (['sys', 'app', 'lnk'] as NavSection[]).find(
              (id) => (fresh.categories.find((c) => c.id === id)?.items.length ?? 0) > 0,
            );
            nextCat = firstNonEmpty ?? 'sys';
          }
        }

        let unread = st.unreadProposals;
        if (proposals.length > 0) {
          const merged = mergeProposalsIntoScan(nextScan, nextChecked, proposals);
          nextScan = merged.scan;
          nextChecked = merged.checked;
          if (nextScene === 'idle') nextScene = 'result';
          unread = nextCat === 'agent' ? 0 : unread + proposals.length;
        }

        return {
          scan: nextScan,
          checked: nextChecked,
          scene: nextScene,
          cat: nextCat,
          lastClean: nextLastClean,
          unreadProposals: unread,
          chat: st.chat.map((m) =>
            m.id === reqId
              ? {
                  ...m,
                  content: r.content,
                  tools: r.tools,
                  model: r.model,
                  proposals,
                  uninstallProposals,
                  streaming: false,
                }
              : m,
          ),
          sending: false,
          activeTool: null,
        };
      });

      if (r.updatedScan) {
        void get().refreshDisks();
      }
      if (proposals.length > 0) {
        get().toast_(`AI 助手已加入 ${proposals.length} 条推荐（默认未勾选）`);
      }
    } catch (e) {
      set((st) => ({
        chat: st.chat.map((m) =>
          m.id === reqId
            ? { ...m, content: `出错了：${String(e)}`, error: true, streaming: false }
            : m.id === `u_${reqId}`
              ? { ...m, error: true }
              : m,
        ),
        sending: false,
        activeTool: null,
      }));
    }
  },

  clearChat() {
    if (get().sending) return;
    set({ chat: [WELCOME_CHAT], activeTool: null });
    get().toast_('对话记录已清空');
  },

  async extractProposalsForMessage(msgId) {
    if (get().extractingMsgId || get().sending) return;
    const msg = get().chat.find((m) => m.id === msgId);
    if (!msg || !msg.content.trim()) return;
    set((st) => ({
      extractingMsgId: msgId,
      chat: st.chat.map((m) =>
        m.id === msgId
          ? { ...m, extractNote: undefined, extractReasons: undefined, suggestMover: false }
          : m,
      ),
    }));
    try {
      const res = await api.extractChatProposals(msg.content);
      const proposals = res.proposals ?? [];
      if (proposals.length > 0) {
        set((st) => {
          const { scan, checked } = mergeProposalsIntoScan(st.scan, st.checked, proposals);
          return {
            scan,
            scene: st.scene === 'idle' ? 'result' : st.scene,
            checked,
            cat: 'agent',
            unreadProposals: 0,
            extractingMsgId: null,
            chat: st.chat.map((m) =>
              m.id === msgId
                ? { ...m, proposals, extractNote: undefined, extractReasons: undefined, suggestMover: false }
                : m,
            ),
          };
        });
      } else {
        set((st) => ({
          extractingMsgId: null,
          chat: st.chat.map((m) =>
            m.id === msgId
              ? {
                  ...m,
                  extractNote: res.message,
                  extractReasons: res.rejectedReasons ?? [],
                  suggestMover: !!res.hasAppRoot,
                }
              : m,
          ),
        }));
      }
      get().toast_(res.message);
    } catch (e) {
      const errText = `提取失败：${String(e)}`;
      set((st) => ({
        extractingMsgId: null,
        chat: st.chat.map((m) => (m.id === msgId ? { ...m, extractNote: errText } : m)),
      }));
      get().toast_(errText);
    }
  },

  clearAgentProposals() {
    agentGen++;
    api.clearAgentProposals();
    const scan = get().scan;
    if (!scan) return;
    const checked = { ...get().checked };
    for (const item of scan.categories.find((c) => c.id === 'agent')?.items ?? []) {
      delete checked[item.id];
    }
    set((st) => ({
      scan: recalcScanTotals({ ...scan, categories: scan.categories.filter((c) => c.id !== 'agent') }),
      checked,
      unreadProposals: 0,
      cat: st.cat === 'agent' ? 'sys' : st.cat,
      chat: st.chat.map((m) => (m.proposals?.length ? { ...m, proposals: undefined } : m)),
    }));
    get().toast_('已清空 AI 推荐列表');
  },

  async saveSettings(s) {
    const prev = get().settings;
    const providerChanged =
      !!prev &&
      (prev.mode !== s.mode ||
        (prev.baseUrl ?? '').trim().toLowerCase() !== (s.baseUrl ?? '').trim().toLowerCase());
    const path = await api.saveSettings(s);
    applySkinToRoot(s.theme);
    set((st) => ({
      settings: s,
      theme: s.theme,
      // 切换 AI 来源或接口地址时冻结历史截图转发，防止离线/旧端点图片被自动发给新服务商
      chat: providerChanged
        ? st.chat.map((m) => (m.images?.length ? { ...m, noForwardImages: true } : m))
        : st.chat,
    }));
    get().refreshModels();
    return path;
  },

  async setTheme(t) {
    applySkinToRoot(t);
    set({ theme: t });
    const s = get().settings;
    if (s) {
      set({ settings: { ...s, theme: t } });
      api
        .patchUiPrefs({ theme: t })
        .then((fresh) => set({ settings: { ...fresh, theme: normalizeTheme(fresh.theme) } }))
        .catch(() => {});
    }
  },

  async cycleTheme() {
    const cur = normalizeTheme(get().theme);
    const next = SKIN_ORDER[(SKIN_ORDER.indexOf(cur) + 1) % SKIN_ORDER.length];
    await get().setTheme(next);
    get().toast_(`已切换皮肤：${SKINS[next].short}`);
  },

  async refreshAgents() {
    const agents = await api.detectAgents();
    set({ agents });
    await get().refreshModels();
  },

  async refreshModels() {
    const { settings, agents } = get();
    const active = resolveActiveProvider(settings, agents);
    if (active.kind !== 'http' || !active.endpoint) {
      set({ models: [] });
      return;
    }
    try {
      const key = settings?.mode === 'custom' ? (settings.apiKey ?? '') : '';
      const r = await api.probe(active.endpoint, key);
      set({ models: r.ok ? r.models : [] });
    } catch {
      set({ models: [] });
    }
  },

  async setModel(id) {
    const s = get().settings;
    if (!s) return;
    const fresh = await api.patchUiPrefs({ model: id });
    set({ settings: { ...fresh, theme: normalizeTheme(fresh.theme) } });
    const m = get().models.find((x) => x.id === id);
    get().toast_(`已切换模型：${m ? m.label : '自动选择'}`);
  },

  async setEffort(eff) {
    const s = get().settings;
    if (!s) return;
    const fresh = await api.patchUiPrefs({ reasoningEffort: eff });
    set({ settings: { ...fresh, theme: normalizeTheme(fresh.theme) } });
  },

  toast_(t) {
    set({ toast: t });
    window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => set({ toast: null }), 3800);
  },

  async refreshMem() {
    try {
      const mem = await api.boosterMem();
      set({ mem });
    } catch {
      /* ignore */
    }
  },

  async runDiagnose() {
    if (get().diagnosing) return;
    set({
      diagnosing: true,
      diagnoseError: null,
      diagnoseProgress: { done: 0, total: 100, name: '正在准备体检…' },
    });
    try {
      const res = await api.diagnoseCDrive();
      set({ diagnose: res, diagnosing: false, diagnoseProgress: null });
      get().refreshDisks();
    } catch (e) {
      const msg = String(e);
      set({
        diagnosing: false,
        diagnoseProgress: null,
        diagnoseError: msg,
      });
      get().toast_(`体检失败：${msg}`);
    }
  },
}));
