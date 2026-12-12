import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  AgentInfo,
  AppInfo,
  BoosterConfig,
  BoosterSnapshot,
  BoostReport,
  ChatMsg,
  ChatReply,
  ChatStreamEvent,
  CleanProgress,
  DirMeasure,
  DiskDiagnoseResult,
  DiskInfo,
  DiskTreeResult,
  DupScanResult,
  ExtractProposalsResult,
  JobItem,
  JobResult,
  JournalEntry,
  MemStatus,
  MovePreflight,
  MoveProgress,
  MoveRecord,
  OrganizeBatch,
  OrganizePlan,
  OrganizeProgress,
  Plan,
  ProbeResult,
  ScanProgress,
  ScanResult,
  Settings,
  StartupItem,
  UndoResult,
} from './types';

export const isTauriRuntime = () =>
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

// ======================= 仅纯浏览器预览模式的演示数据 =======================
let previewSettings: Settings = {
  mode: 'auto',
  baseUrl: '',
  apiKey: '',
  model: 'claude-sonnet-4',
  reasoningEffort: 'medium',
  deleteMode: 'permanent',
  whitelist: [],
  redactPaths: true,
  scanBigFiles: true,
  customRules: [],
  theme: 'frost-light',
  minimizeToTray: true,
};

const GB_PREVIEW = 1073741824;
let previewBoosterCfg: BoosterConfig = {
  checked: [],
  whitelist: ['obs64.exe'],
  trimMemory: true,
  killTree: true,
  deepTrim: false,
};
let previewMemPct = 76;

let previewMoves: MoveRecord[] = [
  {
    id: 'mv_demo_1',
    appName: 'Blender 4.3',
    sourcePath: 'C:\\Program Files\\Blender Foundation\\Blender 4.3',
    targetPath: 'D:\\CleanerApps\\Blender 4.3',
    backupPath: 'C:\\Program Files\\Blender Foundation\\Blender 4.3.cleaner-old-1765350000',
    bytes: 1_240_000_000,
    files: 4820,
    movedAt: Math.floor(Date.now() / 1000) - 86400 * 2,
    status: 'observing',
    backupExists: true,
    junctionValid: true,
    elevated: true,
    sampleHashes: 48,
  },
];

let previewStartup: StartupItem[] = [
  {
    id: 'reg:hkcu:Steam',
    name: 'Steam',
    command: '"D:\\Steam\\steam.exe" -silent',
    location: 'HKCU\\...\\Run',
    scope: 'user',
    kind: 'registry',
    enabled: false,
    needsAdmin: false,
    targetExists: true,
  },
  {
    id: 'reg:hkcu:WeChat',
    name: 'WeChat',
    command: '"C:\\Program Files\\Tencent\\Weixin\\Weixin.exe"',
    location: 'HKCU\\...\\Run',
    scope: 'user',
    kind: 'registry',
    enabled: true,
    needsAdmin: false,
    targetExists: true,
  },
  {
    id: 'reg:hklm:SecurityHealth',
    name: 'Windows Security Notification',
    command: '%windir%\\system32\\SecurityHealthSystray.exe',
    location: 'HKLM\\...\\Run',
    scope: 'machine',
    kind: 'registry',
    enabled: true,
    needsAdmin: true,
    targetExists: true,
  },
  {
    id: 'reg:hkcu:Discord',
    name: 'Discord',
    command: '"C:\\Users\\demo\\AppData\\Local\\Discord\\Update.exe" --processStart Discord.exe',
    location: 'HKCU\\...\\Run',
    scope: 'user',
    kind: 'registry',
    enabled: true,
    needsAdmin: false,
    targetExists: true,
  },
];

const previewStreamListeners = new Set<(e: ChatStreamEvent) => void>();
const previewCleanListeners = new Set<(p: CleanProgress) => void>();

const PREVIEW_SCAN: ScanResult = {
  totalMb: 5258.0,
  defaultMb: 4639.6,
  elapsedMs: 3820,
  scannedPaths: 19,
  truncated: false,
  categories: [
    {
      id: 'sys',
      name: '系统垃圾',
      icon: 'sys',
      group: 1,
      items: [
        {
          id: 'sys_recycle',
          cat: 'sys',
          name: '回收站垃圾',
          tot: '1.26 GB',
          mb: 1290.2,
          files: 48,
          risk: 'safe',
          path: '系统回收站（全部磁盘）',
          acc: '—',
          lock: '—',
          why: '你之前删进回收站的文件，清空后立即释放空间',
          defaultOn: true,
          pending: false,
        },
        {
          id: 'sys_temp',
          cat: 'sys',
          name: '系统与软件临时文件',
          tot: '842.0 MB',
          mb: 842.0,
          files: 1246,
          risk: 'safe',
          path: 'C:\\Users\\User\\AppData\\Local\\Temp',
          acc: '今天',
          lock: '展开后实时检测',
          why: '软件安装和运行留下的临时文件（自动跳过最近 2 小时内新建项与正在使用的文件）',
          defaultOn: true,
          pending: false,
          samples: ['C:\\Users\\User\\AppData\\Local\\Temp', 'C:\\Windows\\Temp'],
        },
        {
          id: 'sys_shader',
          cat: 'sys',
          name: '显卡着色器缓存',
          tot: '312.5 MB',
          mb: 312.5,
          files: 412,
          risk: 'safe',
          path: 'C:\\Users\\User\\AppData\\Local\\NVIDIA\\DXCache',
          acc: '今天',
          lock: '展开后实时检测',
          why: 'DirectX / NVIDIA / AMD / Intel 显卡渲染缓存，清理后运行游戏时会自动重建',
          defaultOn: true,
          pending: false,
        },
        {
          id: 'sys_thumb',
          cat: 'sys',
          name: '图片缩略图缓存',
          tot: '64.5 MB',
          mb: 64.5,
          files: 28,
          risk: 'safe',
          path: 'C:\\Users\\User\\AppData\\Local\\Microsoft\\Windows\\Explorer',
          acc: '今天',
          lock: '展开后实时检测',
          why: '文件夹预览图缓存，清理后打开文件夹会自动重新生成',
          defaultOn: true,
          pending: false,
        },
        {
          id: 'sys_wu',
          cat: 'sys',
          name: 'Windows 更新缓存',
          tot: '1.16 GB',
          mb: 1187.8,
          files: 329,
          risk: 'suggest',
          path: 'C:\\Windows\\SoftwareDistribution\\Download',
          acc: '6 天前',
          lock: '展开后实时检测',
          why: '系统已下载的更新安装包缓存，清理后不影响已安装的更新',
          defaultOn: true,
          pending: false,
        },
      ],
    },
    {
      id: 'app',
      name: '软件缓存',
      icon: 'app',
      group: 1,
      items: [
        {
          id: 'app_chrome',
          cat: 'app',
          name: 'Chrome 缓存',
          tot: '942.6 MB',
          mb: 942.6,
          files: 4320,
          risk: 'safe',
          path: 'C:\\Users\\demo\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Cache',
          acc: '今天',
          lock: '展开后实时检测',
          why: '仅缓存目录，不含登录态与书签',
          defaultOn: true,
          pending: false,
        },
        {
          id: 'app_wechat_cache',
          cat: 'app',
          name: '微信 · 运行缓存',
          tot: '618.4 MB',
          mb: 618.4,
          files: 684,
          risk: 'caution',
          path: 'C:\\Users\\demo\\Documents\\WeChat Files\\wxid_demo\\cache',
          acc: '今天',
          lock: '展开后实时检测',
          why: '仅限账号 cache 目录 · 聊天图片、视频、附件与数据库已彻底排除（默认不勾选）',
          defaultOn: false,
          pending: false,
        },
      ],
    },
    {
      id: 'reg',
      name: '注册表残留',
      icon: 'reg',
      group: 1,
      items: [
        {
          id: 'reg_leftover',
          cat: 'reg',
          name: '卸载残留项',
          tot: '4 项',
          mb: 0,
          files: 4,
          risk: 'caution',
          path: 'OldApp 2.0 → C:\\Program Files\\OldApp',
          acc: '—',
          lock: '—',
          why: '规则 R-040 · 注册表记录的安装路径已不存在（只读报告）',
          defaultOn: false,
          pending: false,
          samples: ['OldApp 2.0 → C:\\Program Files\\OldApp', 'LegacySDK → C:\\SDK\\Legacy'],
        },
      ],
    },
    {
      id: 'lnk',
      name: '快捷方式',
      icon: 'lnk',
      group: 1,
      items: [],
    },
    {
      id: 'move',
      name: '软件搬家',
      icon: 'move',
      group: 2,
      items: [
        {
          id: 'move_0',
          cat: 'move',
          name: 'Android Studio',
          tot: '3.62 GB',
          mb: 3706,
          files: 0,
          risk: 'suggest',
          path: 'C:\\Program Files\\Android\\Android Studio',
          acc: '—',
          lock: '—',
          why: '可无感迁移到其他 NTFS 分区',
          defaultOn: false,
          pending: false,
        },
        {
          id: 'move_1',
          cat: 'move',
          name: 'Figma Desktop',
          tot: '842.0 MB',
          mb: 842,
          files: 0,
          risk: 'suggest',
          path: 'C:\\Users\\User\\AppData\\Local\\Figma',
          acc: '—',
          lock: '—',
          why: '可无感迁移到其他 NTFS 分区',
          defaultOn: false,
          pending: false,
        },
      ],
    },
    {
      id: 'big',
      name: '大文件',
      icon: 'big',
      group: 2,
      items: [
        {
          id: 'big_0',
          cat: 'big',
          name: 'Win11_24H2_Chinese_Simplified_x64.iso',
          tot: '5.42 GB',
          mb: 5550.1,
          files: 1,
          risk: 'caution',
          path: 'C:\\Users\\User\\Downloads\\Win11_24H2_Chinese_Simplified_x64.iso',
          acc: '3 个月前',
          lock: '展开后实时检测',
          why: '规则 R-061 · 超过 500 MB 的文件，需你确认用途后手动勾选',
          defaultOn: false,
          pending: false,
        },
        {
          id: 'big_1',
          cat: 'big',
          name: 'demo-capture-raw.mkv',
          tot: '1.76 GB',
          mb: 1802.2,
          files: 1,
          risk: 'caution',
          path: 'C:\\Users\\User\\Videos\\demo-capture-raw.mkv',
          acc: '19 天前',
          lock: '展开后实时检测',
          why: '规则 R-061 · 超过 500 MB 的文件，需你确认用途后手动勾选',
          defaultOn: false,
          pending: false,
        },
      ],
    },
  ],
};

const PREVIEW_APPS: AppInfo[] = [
  {
    id: 'steam:730',
    name: 'Counter-Strike 2',
    publisher: 'Steam',
    version: '',
    location: 'C:\\Program Files (x86)\\Steam\\steamapps\\common\\Counter-Strike Global Offensive',
    sizeMb: 38912,
    sizeText: '38.00 GB',
    drive: 'C:',
    canMove: true,
    canUninstall: true,
    uninstallHint: '将调用 Steam 官方卸载窗口',
    reason: 'Steam 游戏 · 搬家前请确认未在更新',
    source: 'steam',
    isJunction: false,
    estimated: false,
  },
  {
    id: 'reg:hklm:Blender',
    name: 'Blender 4.3',
    publisher: 'Blender Foundation',
    version: '4.3.2',
    location: 'C:\\Program Files\\Blender Foundation\\Blender 4.3',
    sizeMb: 1182,
    sizeText: '1.15 GB',
    drive: 'C:',
    canMove: false,
    canUninstall: true,
    uninstallHint: '将启动该软件自带的官方卸载程序',
    reason: '已搬家到其他盘',
    source: 'registry',
    isJunction: true,
    estimated: false,
  },
  {
    id: 'reg:hkcu:Figma',
    name: 'Figma Desktop',
    publisher: 'Figma, Inc.',
    version: '124.7.4',
    location: 'C:\\Users\\User\\AppData\\Local\\Figma',
    sizeMb: 842,
    sizeText: '842.0 MB',
    drive: 'C:',
    canMove: true,
    canUninstall: true,
    uninstallHint: '将启动该软件自带的官方卸载程序',
    reason: '可无损搬家到其他硬盘分区',
    source: 'registry',
    isJunction: false,
    estimated: true,
  },
  {
    id: 'reg:hklm:PotPlayer',
    name: 'PotPlayer 64 bit',
    publisher: 'Kakao Corp.',
    version: '24.12',
    location: 'C:\\Program Files\\DAUM\\PotPlayer',
    sizeMb: 118,
    sizeText: '118.0 MB',
    drive: 'C:',
    canMove: false,
    canUninstall: true,
    uninstallHint: '将启动该软件自带的官方卸载程序',
    reason: '占用较小，通常无需搬家',
    source: 'registry',
    isJunction: false,
    estimated: true,
  },
];

const PREVIEW_DISKS: DiskInfo[] = [
  { drive: 'C:', fs: 'NTFS', totalGb: 248.5, freeGb: 67.9, usedGb: 180.6 },
  { drive: 'D:', fs: 'NTFS', totalGb: 203.9, freeGb: 80.9, usedGb: 123.0 },
  { drive: 'E:', fs: 'NTFS', totalGb: 250.0, freeGb: 104.7, usedGb: 145.3 },
  { drive: 'F:', fs: 'NTFS', totalGb: 250.0, freeGb: 119.4, usedGb: 130.6 },
];

export const api = {
  log: (msg: string) =>
    isTauriRuntime() ? invoke<void>('frontend_log', { msg }).catch(() => {}) : Promise.resolve(),

  isElevated: () =>
    isTauriRuntime() ? invoke<boolean>('is_elevated').catch(() => false) : Promise.resolve(true),

  relaunchAsAdmin: () =>
    isTauriRuntime()
      ? invoke<void>('relaunch_as_admin')
      : Promise.resolve(),

  scanAll: () =>
    isTauriRuntime() ? invoke<ScanResult>('scan_all') : Promise.resolve(structuredClone(PREVIEW_SCAN)),

  lastScan: () =>
    isTauriRuntime() ? invoke<ScanResult | null>('get_last_scan') : Promise.resolve(structuredClone(PREVIEW_SCAN)),

  disks: () =>
    isTauriRuntime() ? invoke<DiskInfo[]>('list_disks') : Promise.resolve(PREVIEW_DISKS),

  listInstalledApps: () =>
    isTauriRuntime() ? invoke<AppInfo[]>('list_installed_apps') : Promise.resolve(PREVIEW_APPS),

  uninstallApp: (appId: string) =>
    isTauriRuntime()
      ? invoke<string>('uninstall_app', { appId })
      : Promise.resolve('预览模式：真实桌面版会在此启动该软件的官方卸载向导。'),

  measureDir: (path: string) =>
    isTauriRuntime()
      ? invoke<DirMeasure>('measure_dir', { path })
      : Promise.resolve({ path, bytes: 1_520_000_000, files: 3420, sizeMb: 1449.6, sizeText: '1.42 GB' }),

  openInExplorer: (path: string) =>
    isTauriRuntime() ? invoke<void>('open_in_explorer', { path }) : Promise.resolve(),

  detectAgents: () =>
    isTauriRuntime()
      ? invoke<AgentInfo[]>('detect_agents')
      : Promise.resolve([
          {
            id: 'codex',
            name: 'Codex CLI',
            kind: 'cli',
            found: true,
            detail: '已就绪 · 直接复用本机登录（只读模式）',
            endpoint: '',
            models: [],
          },
          {
            id: 'claude',
            name: 'Claude Code',
            kind: 'cli',
            found: false,
            detail: '未安装 · 安装并登录后可直接使用',
            endpoint: '',
            models: [],
          },
          {
            id: 'ollama',
            name: 'Ollama',
            kind: 'local',
            found: true,
            detail: '运行中 · 4 个本地模型',
            endpoint: 'http://127.0.0.1:11434/v1',
            models: ['qwen3:14b', 'llama3.3:8b'],
          },
        ]),

  probe: (baseUrl: string, apiKey: string) =>
    isTauriRuntime()
      ? invoke<ProbeResult>('probe_endpoint', { baseUrl, apiKey })
      : Promise.resolve({
          ok: true,
          status: 200,
          error: '',
          models: [
            {
              id: 'claude-sonnet-4',
              label: 'Claude Sonnet 4',
              tools: true,
              context: 200000,
              reasoning: true,
              reasoningLevels: ['minimal', 'low', 'medium', 'high', 'xhigh'],
            },
            {
              id: 'gpt-5.2',
              label: 'GPT-5.2',
              tools: true,
              context: 400000,
              reasoning: true,
              reasoningLevels: ['low', 'medium', 'high', 'ultra'],
            },
            {
              id: 'gemini-3-pro',
              label: 'Gemini 3 Pro',
              tools: true,
              context: 1000000,
              reasoning: true,
              reasoningLevels: ['low', 'medium', 'high'],
            },
          ],
        }),

  getSettings: () =>
    isTauriRuntime() ? invoke<Settings>('get_settings') : Promise.resolve({ ...previewSettings }),

  settingsPath: () =>
    isTauriRuntime()
      ? invoke<string>('settings_path')
      : Promise.resolve('C:\\Users\\User\\AppData\\Roaming\\cleaner\\settings.json'),

  saveSettings: (settings: Settings) => {
    if (!isTauriRuntime()) {
      previewSettings = { ...settings };
      return Promise.resolve('C:\\Users\\User\\AppData\\Roaming\\cleaner\\settings.json');
    }
    return invoke<string>('save_settings', { s: settings });
  },

  patchUiPrefs: (patch: { theme?: Settings['theme']; model?: string; reasoningEffort?: string }) => {
    if (!isTauriRuntime()) {
      previewSettings = { ...previewSettings, ...patch };
      return Promise.resolve({ ...previewSettings });
    }
    return invoke<Settings>('patch_ui_prefs', {
      theme: patch.theme ?? null,
      model: patch.model ?? null,
      reasoningEffort: patch.reasoningEffort ?? null,
    });
  },

  clearAgentProposals: () =>
    isTauriRuntime() ? invoke<void>('clear_agent_proposals').catch(() => {}) : Promise.resolve(),

  chatStream: async (requestId: string, messages: ChatMsg[]): Promise<ChatReply> => {
    if (isTauriRuntime()) {
      return invoke<ChatReply>('chat_send_stream', { requestId, messages });
    }
    const lastMsg = messages[messages.length - 1];
    const last = lastMsg?.content ?? '';
    const imgCount = lastMsg?.images?.length ?? 0;
    const emit = (e: ChatStreamEvent) => previewStreamListeners.forEach((fn) => fn(e));
    emit({ requestId, kind: 'tool', text: '', tool: imgCount > 0 ? 'inspect_directory' : 'get_scan_summary', model: previewSettings.model });
    await new Promise((r) => setTimeout(r, 260));
    const reply =
      imgCount > 0
        ? `已收到你发送的 **${imgCount} 张截图**，并已核对本地对应目录（预览模式演示）：\n\n• 真实桌面版会识别截图里的文件夹名或站点域名，再用目录排查核实本机真实路径与最后修改时间。\n• 对 Edge 中按域名命名的旧站点数据库目录（例如 \`IndexedDB\` 下的站点文件夹）或弃用配置文件，核实后会直接加入左侧 **「AI 推荐」**（默认不勾选，清理前请先关闭浏览器）。`
        : `结合当前扫描结果，C 盘已用 180.6 / 248.5 GB（剩余 67.9 GB）。\n\n• 可放心优先清理：**回收站垃圾**（1.26 GB）、**系统临时文件**（842.0 MB）、**显卡着色器缓存**（312.5 MB）、**Chrome 缓存**（942.6 MB）。\n• 微信数据目录已自动识别，聊天记录与媒体文件已彻底排除。\n• 若想立刻大幅释放 C 盘，建议到「卸载与搬家」把大型应用或 Steam 游戏无损迁到 D 盘。`;
    for (let i = 0; i < reply.length; i += 10) {
      emit({ requestId, kind: 'delta', text: reply.slice(i, i + 10), tool: '', model: previewSettings.model });
      await new Promise((r) => setTimeout(r, 18));
    }
    emit({ requestId, kind: 'done', text: '', tool: '', model: previewSettings.model });
    const wantProposal = last.includes('建议') || last.includes('propose_cleanup_items');
    const wantUninstall = last.includes('卸载') || last.toLowerCase().includes('hp documentation');
    return {
      content: wantUninstall
        ? '平时不用可以安全卸载。这是厂商预装的本地电子文档包，卸载只移除离线手册与查看入口，需要时随时可在[厂商支持官网](https://support.hp.com/cn-zh)查阅。\n\n已核对本机登记的官方卸载入口，直接在下方确认即可启动：'
        : reply,
      tools: wantUninstall
        ? ['list_installed_apps', 'propose_uninstall_apps']
        : wantProposal
          ? ['get_scan_summary', 'disk_usage', 'propose_cleanup_items']
          : ['get_scan_summary'],
      offline: false,
      model: previewSettings.model,
      uninstallProposals: wantUninstall
        ? [
            {
              appId: 'reg:hkcu:Figma',
              name: 'HP Documentation',
              publisher: 'HP Inc.',
              sizeText: '未知',
              source: 'registry',
              location: '',
              canUninstall: true,
              uninstallHint: '将启动该软件自带的官方卸载程序',
              reason: '厂商预装电子文档包，平时不用可安全移除',
            },
          ]
        : [],
      proposals: wantProposal && !wantUninstall
        ? [
            {
              id: 'agent_preview_1',
              name: 'VS Code 历史缓存',
              path: 'C:\\Users\\User\\AppData\\Roaming\\Code\\CachedData',
              tot: '418.2 MB',
              mb: 418.2,
              files: 96,
              risk: 'suggest',
              why: 'AI 推荐 · 旧版本 V8 编译字节码缓存，删除后自动重建',
            },
          ]
        : [],
    };
  },

  extractChatProposals: async (replyText: string): Promise<ExtractProposalsResult> => {
    if (isTauriRuntime()) {
      return invoke<ExtractProposalsResult>('extract_chat_proposals', { replyText });
    }
    await new Promise((r) => setTimeout(r, 240));
    return {
      proposals: [
        {
          id: `agent_preview_${Date.now().toString(36)}`,
          name: 'VS Code 历史缓存',
          path: 'C:\\Users\\User\\AppData\\Roaming\\Code\\CachedData',
          tot: '418.2 MB',
          mb: 418.2,
          files: 96,
          risk: 'suggest',
          why: 'AI 推荐 · 旧版本缓存，删除后会自动重建',
        },
      ],
      rejectedCount: 0,
      rejectedReasons: [],
      hasAppRoot: false,
      message: '已加入左侧「AI 推荐」（1 项，默认未勾选）',
    };
  },

  planCleanup: async (items: JobItem[]) => {
    if (isTauriRuntime()) {
      return invoke<Plan>('plan_cleanup', { items });
    }
    await new Promise((r) => setTimeout(r, 180));
    const bigCount = items.filter((i) => i.cat === 'big').length;
    const dupCount = items.filter((i) => i.cat === 'dup').length;
    return {
      planId: `pl_preview_${Date.now()}`,
      deleteMode: previewSettings.deleteMode,
      files: items.length * 320,
      bytes: items.length * 640_000_000,
      needsAdmin: false,
      requiresAck: bigCount > 0 || dupCount > 0,
      bigCount,
      dupCount,
      blocked: [],
      unsupported: [],
    };
  },

  runCleanup: async (planId: string, acknowledged: boolean): Promise<JobResult> => {
    if (isTauriRuntime()) {
      return invoke<JobResult>('run_cleanup', { planId, acknowledged });
    }
    const emit = (p: CleanProgress) => previewCleanListeners.forEach((fn) => fn(p));
    const planItems = [
      { id: 'sys_recycle', name: '回收站垃圾', files: 48, bytes: 1_352_876_032, sample: 'old-archive.zip', phase: 'recycle' as const },
      { id: 'sys_temp', name: '系统与软件临时文件', files: 1246, bytes: 882_900_992, sample: 'cab_8412_3.tmp', phase: 'cleaning' as const },
      { id: 'sys_shader', name: '显卡着色器缓存', files: 412, bytes: 327_680_000, sample: 'd3d_pipeline_09.bin', phase: 'cleaning' as const },
      { id: 'sys_thumb', name: '图片缩略图缓存', files: 28, bytes: 67_633_152, sample: 'thumbcache_256.db', phase: 'cleaning' as const },
      { id: 'sys_wu', name: 'Windows 更新缓存', files: 329, bytes: 1_245_495_296, sample: 'Windows11.0-KB504.cab', phase: 'cleaning' as const },
      { id: 'app_chrome', name: 'Chrome 缓存', files: 4320, bytes: 988_387_737, sample: 'f_004a91', phase: 'cleaning' as const },
    ];
    const totalFiles = planItems.reduce((s, x) => s + x.files, 0);
    const completedIds: string[] = [];
    let doneFiles = 0;
    let freedBytes = 0;
    for (const it of planItems) {
      const midFiles = Math.max(1, Math.floor(it.files * 0.55));
      const midBytes = Math.floor(it.bytes * 0.55);
      emit({
        phase: it.phase,
        itemId: it.id,
        itemName: it.name,
        itemDoneFiles: midFiles,
        itemTotalFiles: it.files,
        itemFreedBytes: midBytes,
        completedIds: [...completedIds],
        doneFiles: doneFiles + midFiles,
        totalFiles,
        freedBytes: freedBytes + midBytes,
        skippedFiles: 0,
        currentFile: it.sample,
      });
      await new Promise((r) => setTimeout(r, 260));
      doneFiles += it.files;
      freedBytes += it.bytes;
      completedIds.push(it.id);
      emit({
        phase: 'cleaning',
        itemId: it.id,
        itemName: it.name,
        itemDoneFiles: it.files,
        itemTotalFiles: it.files,
        itemFreedBytes: it.bytes,
        completedIds: [...completedIds],
        doneFiles,
        totalFiles,
        freedBytes,
        skippedFiles: 0,
        currentFile: '',
      });
      await new Promise((r) => setTimeout(r, 150));
    }
    return {
      batchId: String(Math.floor(Date.now() / 1000)),
      entries: [],
      deletedFiles: totalFiles - 12,
      deletedBytes: freedBytes - 8_400_000,
      skippedInUse: 10,
      skippedNoPermission: 2,
      skippedChanged: 0,
      skippedItems: [],
      failed: [],
      lockedBy: [],
      elevated: true,
      error: '',
    };
  },

  listJournal: () =>
    isTauriRuntime() ? invoke<JournalEntry[]>('list_journal') : Promise.resolve([]),

  clearJournal: () =>
    isTauriRuntime() ? invoke<void>('clear_journal') : Promise.resolve(),

  journalPath: () =>
    isTauriRuntime()
      ? invoke<string>('journal_path')
      : Promise.resolve('C:\\Users\\User\\AppData\\Roaming\\cleaner\\journal.jsonl'),

  openRecycleBin: () =>
    isTauriRuntime() ? invoke<void>('open_recycle_bin') : Promise.resolve(),

  locksForItem: (id: string, cat: string, path: string) =>
    isTauriRuntime() ? invoke<string[]>('locks_for_item', { id, cat, path }) : Promise.resolve([]),

  // 软件搬家
  preflightMove: (appName: string, sourcePath: string, targetDrive: string) =>
    isTauriRuntime()
      ? invoke<MovePreflight>('preflight_move', { appName, sourcePath, targetDrive })
      : Promise.resolve({
          ok: true,
          appName,
          sourcePath,
          targetPath: `${targetDrive}\\CleanerApps\\${sourcePath.split('\\').pop()}`,
          targetDrive,
          targetFs: 'NTFS',
          sourceBytes: 3_886_000_000,
          sourceFiles: 9120,
          requiredBytes: 4_797_000_000,
          freeBytes: 128_200_000_000,
          needsAdmin: sourcePath.toLowerCase().includes('program files'),
          isAlreadyJunction: false,
          lockedBy: [],
          blockers: [],
          warnings: [
            '搬家完成后会保留 .cleaner-old 备份目录进入 7 天观察期；确认软件运行正常后点击「清理旧备份」即可真正释放 C 盘空间。',
          ],
        }),

  executeMove: (appName: string, sourcePath: string, targetDrive: string) =>
    isTauriRuntime()
      ? invoke<MoveRecord>('execute_move', { appName, sourcePath, targetDrive })
      : Promise.resolve().then(() => {
          const rec: MoveRecord = {
            id: `mv_${Date.now()}`,
            appName,
            sourcePath,
            targetPath: `${targetDrive}\\CleanerApps\\${sourcePath.split('\\').pop()}`,
            backupPath: `${sourcePath}.cleaner-old-${Math.floor(Date.now() / 1000)}`,
            bytes: 3_886_000_000,
            files: 9120,
            movedAt: Math.floor(Date.now() / 1000),
            status: 'observing',
            backupExists: true,
            junctionValid: true,
            elevated: false,
            sampleHashes: 48,
          };
          previewMoves = [rec, ...previewMoves];
          return rec;
        }),

  listMoveRecords: () =>
    isTauriRuntime() ? invoke<MoveRecord[]>('list_move_records') : Promise.resolve([...previewMoves]),

  purgeMoveBackup: (id: string) => {
    if (!isTauriRuntime()) {
      previewMoves = previewMoves.map((m) =>
        m.id === id ? { ...m, backupExists: false, status: 'completed' } : m,
      );
      return Promise.resolve(1_240_000_000);
    }
    return invoke<number>('purge_move_backup', { id });
  },

  revertMove: (id: string) => {
    if (!isTauriRuntime()) {
      const target = previewMoves.find((m) => m.id === id)!;
      const archive = `${target.targetPath}.cleaner-reverted-${Math.floor(Date.now() / 1000)}`;
      const next: MoveRecord = {
        ...target,
        backupExists: false,
        junctionValid: false,
        status: 'reverted',
        revertedBackupPath: archive,
        revertNote: `目标副本已安全改名保留至 ${archive}（未自动删除）。`,
      };
      previewMoves = previewMoves.map((m) => (m.id === id ? next : m));
      return Promise.resolve(next);
    }
    return invoke<MoveRecord>('revert_move', { id });
  },

  // 智能整理
  defaultDupRoots: () =>
    isTauriRuntime()
      ? invoke<string[]>('default_dup_roots')
      : Promise.resolve(['C:\\Users\\User\\Downloads', 'C:\\Users\\User\\Desktop', 'C:\\Users\\User\\Documents']),

  scanDuplicates: (roots: string[], minMb: number) =>
    isTauriRuntime()
      ? invoke<DupScanResult>('scan_duplicates', { roots, minMb })
      : Promise.resolve({
          roots,
          minMb,
          totalGroups: 2,
          duplicateFiles: 3,
          wastedBytes: 428_000_000,
          scannedFiles: 1840,
          skippedHardlinks: 0,
          elapsedMs: 1240,
          truncated: false,
          groups: [
            {
              hash: '8f3c91a4b20e7712',
              sizeBytes: 186_000_000,
              sizeText: '177.4 MB',
              wastedBytes: 372_000_000,
              files: [
                {
                  path: 'C:\\Users\\User\\Downloads\\installer_v2.4.exe',
                  name: 'installer_v2.4.exe',
                  dir: 'C:\\Users\\User\\Downloads',
                  modified: '22 天前',
                  modifiedTs: 1,
                  keepSuggested: true,
                },
                {
                  path: 'C:\\Users\\User\\Downloads\\installer_v2.4 (1).exe',
                  name: 'installer_v2.4 (1).exe',
                  dir: 'C:\\Users\\User\\Downloads',
                  modified: '10 天前',
                  modifiedTs: 2,
                  keepSuggested: false,
                },
              ],
            },
          ],
        }),

  listStartupItems: () =>
    isTauriRuntime() ? invoke<StartupItem[]>('list_startup_items') : Promise.resolve([...previewStartup]),

  setStartupEnabled: (id: string, enabled: boolean) => {
    if (!isTauriRuntime()) {
      previewStartup = previewStartup.map((s) => (s.id === id ? { ...s, enabled } : s));
      return Promise.resolve(previewStartup.find((s) => s.id === id)!);
    }
    return invoke<StartupItem>('set_startup_enabled', { id, enabled });
  },

  previewOrganize: (target: string, strategy: 'type' | 'month') =>
    isTauriRuntime()
      ? invoke<OrganizePlan>('preview_organize', { target, strategy })
      : Promise.resolve({
          planId: `op_preview_${Date.now()}`,
          target,
          targetPath: target === 'desktop' ? 'C:\\Users\\demo\\Desktop' : 'C:\\Users\\demo\\Downloads',
          strategy,
          totalFiles: 14,
          totalBytes: 612_000_000,
          skippedCount: 6,
          groups: [
            { name: '图片', count: 6, bytes: 24_000_000, sizeText: '22.9 MB' },
            { name: '安装包', count: 3, bytes: 420_000_000, sizeText: '400.5 MB' },
            { name: '文档', count: 5, bytes: 168_000_000, sizeText: '160.2 MB' },
          ],
          entries: [
            {
              name: 'UI截图_01.png',
              from: 'C:\\Users\\User\\Downloads\\UI截图_01.png',
              to: 'C:\\Users\\User\\Downloads\\图片\\UI截图_01.png',
              group: '图片',
              bytes: 4_200_000,
              sizeText: '4.0 MB',
            },
            {
              name: '产品规格书.pdf',
              from: 'C:\\Users\\User\\Downloads\\产品规格书.pdf',
              to: 'C:\\Users\\User\\Downloads\\文档\\产品规格书.pdf',
              group: '文档',
              bytes: 18_400_000,
              sizeText: '17.5 MB',
            },
            {
              name: 'node-v22-x64.msi',
              from: 'C:\\Users\\User\\Downloads\\node-v22-x64.msi',
              to: 'C:\\Users\\User\\Downloads\\安装包\\node-v22-x64.msi',
              group: '安装包',
              bytes: 31_200_000,
              sizeText: '29.8 MB',
            },
          ],
        }),

  applyOrganize: (planId: string, selectedGroups: string[]) =>
    isTauriRuntime()
      ? invoke<OrganizeBatch>('apply_organize', { planId, selectedGroups })
      : Promise.resolve({
          batchId: `org_${Date.now()}`,
          time: Math.floor(Date.now() / 1000),
          targetPath: 'C:\\Users\\demo\\Downloads',
          strategy: 'type',
          movedCount: selectedGroups.length * 2,
          totalBytes: selectedGroups.length * 16_000_000,
          undone: false,
          createdDirs: [],
          entries: [],
        }),

  listOrganizeBatches: () =>
    isTauriRuntime() ? invoke<OrganizeBatch[]>('list_organize_batches') : Promise.resolve([]),

  undoOrganize: (batchId: string): Promise<UndoResult> =>
    isTauriRuntime()
      ? invoke<UndoResult>('undo_organize', { batchId })
      : Promise.resolve({
          restored: 3,
          skipped: 0,
          remaining: 0,
          message: '已全部撤销并还原 3 个文件',
        }),

  scanDiskTree: (root: string) =>
    isTauriRuntime()
      ? invoke<DiskTreeResult>('scan_disk_tree', { root })
      : Promise.resolve({
          root,
          totalBytes: 172_000_000_000,
          totalText: '160.19 GB',
          totalFiles: 312400,
          elapsedMs: 2150,
          truncated: false,
          children: [
            { name: 'Users', path: 'C:\\Users', bytes: 74_000_000_000, sizeText: '68.92 GB', files: 142000, isDir: true, share: 0.43, children: [] },
            { name: 'Windows', path: 'C:\\Windows', bytes: 36_000_000_000, sizeText: '33.53 GB', files: 98000, isDir: true, share: 0.21, children: [] },
            { name: 'Program Files', path: 'C:\\Program Files', bytes: 29_000_000_000, sizeText: '27.01 GB', files: 41000, isDir: true, share: 0.17, children: [] },
            { name: 'Program Files (x86)', path: 'C:\\Program Files (x86)', bytes: 19_000_000_000, sizeText: '17.69 GB', files: 19200, isDir: true, share: 0.11, children: [] },
            { name: 'ProgramData', path: 'C:\\ProgramData', bytes: 14_000_000_000, sizeText: '13.04 GB', files: 12200, isDir: true, share: 0.08, children: [] },
          ],
        }),

  diagnoseCDrive: (): Promise<DiskDiagnoseResult> => {
    if (isTauriRuntime()) {
      return invoke<DiskDiagnoseResult>('diagnose_c_drive');
    }
    const GB = 1073741824;
    const now = Math.floor(Date.now() / 1000);
    const sampleGrowers = [
      {
        name: 'Microsoft Edge 浏览器数据',
        path: 'C:\\Users\\User\\AppData\\Local\\Microsoft\\Edge\\User Data',
        bytes: Math.round(6.9 * GB),
        sizeText: '6.90 GB',
        recent7dBytes: Math.round(1.1 * GB),
        recent30dBytes: Math.round(3.4 * GB),
        deltaBytes: Math.round(1.25 * GB),
        tag: '浏览器数据',
        note: '明细：网页离线存储 2.28 GB · 离线服务缓存 2.19 GB · 网页数据库 2.06 GB。常规缓存已进一键清理，大站离线数据可在 Edge 设置按站点清理。',
        canOpen: true,
        locked: false,
        hardlinkNote: false,
        groupId: 'chat_browser',
      },
      {
        name: '.cache',
        path: 'C:\\Users\\User\\.cache',
        bytes: Math.round(4.6 * GB),
        sizeText: '4.60 GB',
        recent7dBytes: Math.round(0.9 * GB),
        recent30dBytes: Math.round(2.8 * GB),
        deltaBytes: Math.round(0.86 * GB),
        tag: '隐藏工具目录',
        note: '软件或工具在用户根目录沉淀的隐藏缓存与历史版本，可点「问 AI」核对哪些子目录能安全清理。',
        canOpen: true,
        locked: false,
        hardlinkNote: false,
        groupId: 'user_app',
      },
      {
        name: '微信 4.x 组件与更新数据',
        path: 'C:\\Users\\User\\AppData\\Roaming\\Tencent\\xwechat',
        bytes: Math.round(5.13 * GB),
        sizeText: '5.13 GB',
        recent7dBytes: Math.round(0.45 * GB),
        recent30dBytes: Math.round(1.62 * GB),
        deltaBytes: Math.round(0.52 * GB),
        tag: '社交应用',
        note: '明细：运行组件 3.08 GB · 更新包 1.29 GB · 插件 737.3 MB。更新包可直接用一键清理释放。',
        canOpen: true,
        locked: false,
        hardlinkNote: false,
        groupId: 'chat_browser',
      },
      {
        name: '下载（Downloads）',
        path: 'C:\\Users\\User\\Downloads',
        bytes: Math.round(8.4 * GB),
        sizeText: '8.40 GB',
        recent7dBytes: Math.round(0.62 * GB),
        recent30dBytes: Math.round(1.48 * GB),
        deltaBytes: Math.round(0.41 * GB),
        tag: '个人文件',
        note: '安装包、压缩包与浏览器下载最容易堆积，定期清理即可腾出大量空间。',
        canOpen: true,
        locked: false,
        hardlinkNote: false,
        groupId: 'personal',
      },
    ];
    return Promise.resolve({
      drive: 'C:',
      scannedAt: now,
      elapsedMs: 1820,
      elevated: true,
      truncated: false,
      totalBytes: Math.round(248.5 * GB),
      usedBytes: Math.round(183.0 * GB),
      freeBytes: Math.round(65.5 * GB),
      accountedBytes: Math.round(126.4 * GB),
      otherBytes: Math.round(56.6 * GB),
      pagefileBytes: Math.round(24.87 * GB),
      hiberfilBytes: 0,
      bestAltDrive: 'F:',
      bestAltFreeGb: 119.4,
      snapshotCount: 3,
      shadowReadable: true,
      caveats: [
        'Windows 组件库（WinSxS，表观约 11.40 GB）含大量系统硬链接共享文件，为避免重复夸大，未直接叠加进顶部占比条。',
        'OneDrive 等仅在云端的占位文件与已无损搬家的目录已自动排除，不虚增 C 盘占用。',
      ],
      groups: [
        {
          id: 'mem',
          name: '虚拟内存与休眠',
          summary: '系统按内存需求动态预留的大文件，迁移或关闭休眠通常立省最多空间',
          bytes: Math.round(25.14 * GB),
          sizeText: '25.14 GB',
          share: 25.14 / 248.5,
          recent30dBytes: 0,
          deltaBytes: Math.round(2.4 * GB),
          items: [
            {
              name: '虚拟内存文件（pagefile.sys）',
              path: 'C:\\pagefile.sys',
              bytes: Math.round(24.87 * GB),
              sizeText: '24.87 GB',
              recent7dBytes: 0,
              recent30dBytes: 0,
              deltaBytes: null,
              tag: '动态伸缩',
              note: '物理内存不足时 Windows 会把暂存数据写入这里，随负载自动膨胀，迁移到其他盘重启即可回收。',
              canOpen: false,
              locked: true,
              hardlinkNote: false,
              groupId: 'mem',
            },
          ],
        },
        {
          id: 'user_app',
          name: '隐藏目录与应用数据',
          summary: '用户根目录隐藏文件夹与各类软件沉淀的缓存、历史记录，最容易越用越大',
          bytes: Math.round(28.2 * GB),
          sizeText: '28.20 GB',
          share: 28.2 / 248.5,
          recent30dBytes: Math.round(5.2 * GB),
          deltaBytes: Math.round(1.65 * GB),
          items: [sampleGrowers[1]],
        },
        {
          id: 'apps',
          name: '已安装软件目录',
          summary: 'Program Files 等目录中的软件本体，建议前往「卸载与搬家」统一处理',
          bytes: Math.round(26.8 * GB),
          sizeText: '26.80 GB',
          share: 26.8 / 248.5,
          recent30dBytes: 0,
          deltaBytes: null,
          items: [
            {
              name: 'Microsoft Office',
              path: 'C:\\Program Files\\Microsoft Office',
              bytes: Math.round(4.3 * GB),
              sizeText: '4.30 GB',
              recent7dBytes: 0,
              recent30dBytes: 0,
              deltaBytes: null,
              tag: '64 位软件',
              note: '软件安装本体目录，请前往左侧「卸载与搬家」统一处理。',
              canOpen: true,
              locked: false,
              hardlinkNote: false,
              groupId: 'apps',
            },
          ],
        },
        {
          id: 'sys_grow',
          name: '系统更新、驱动与还原点',
          summary: 'Windows 历史更新、驱动备份与系统保护快照，请通过系统自带工具安全瘦身',
          bytes: Math.round(20.6 * GB),
          sizeText: '20.60 GB',
          share: 20.6 / 248.5,
          recent30dBytes: 0,
          deltaBytes: null,
          items: [
            {
              name: '历史硬件驱动包库',
              path: 'C:\\Windows\\System32\\DriverStore',
              bytes: Math.round(14.92 * GB),
              sizeText: '14.92 GB',
              recent7dBytes: 0,
              recent30dBytes: 0,
              deltaBytes: null,
              tag: '系统组件',
              note: '显卡与主板更新后会保留旧版驱动副本，请用 Windows 磁盘清理「设备驱动程序包」清理。',
              canOpen: true,
              locked: false,
              hardlinkNote: false,
              groupId: 'sys_grow',
            },
            {
              name: 'Windows 更新组件库',
              path: 'C:\\Windows\\WinSxS',
              bytes: Math.round(11.4 * GB),
              sizeText: '11.40 GB',
              recent7dBytes: 0,
              recent30dBytes: 0,
              deltaBytes: null,
              tag: '含硬链接共享',
              note: '系统补丁仓库，含硬链接共享文件，切勿手动删除。',
              canOpen: true,
              locked: false,
              hardlinkNote: true,
              groupId: 'sys_grow',
            },
          ],
        },
        {
          id: 'chat_browser',
          name: '社交软件与浏览器',
          summary: '微信、QQ、剪映及浏览器的离线缓存与媒体文件，默认不随垃圾清理误删',
          bytes: Math.round(15.9 * GB),
          sizeText: '15.90 GB',
          share: 15.9 / 248.5,
          recent30dBytes: Math.round(5.02 * GB),
          deltaBytes: Math.round(1.77 * GB),
          items: [sampleGrowers[0], sampleGrowers[2]],
        },
        {
          id: 'personal',
          name: '个人文件库',
          summary: '下载、桌面、文档、视频与图片（已剔除上方单独列出的聊天目录）',
          bytes: Math.round(9.76 * GB),
          sizeText: '9.76 GB',
          share: 9.76 / 248.5,
          recent30dBytes: Math.round(1.48 * GB),
          deltaBytes: Math.round(0.41 * GB),
          items: [sampleGrowers[3]],
        },
      ],
      recentGrowers: sampleGrowers,
      vsPrev: {
        baselineTime: now - 3 * 86400,
        baselineLabel: '3 天前',
        baselineUsedBytes: Math.round(179.2 * GB),
        usedDeltaBytes: Math.round(3.8 * GB),
        growers: sampleGrowers,
      },
      vsFirst: {
        baselineTime: now - 14 * 86400,
        baselineLabel: '14 天前',
        baselineUsedBytes: Math.round(168.4 * GB),
        usedDeltaBytes: Math.round(14.6 * GB),
        growers: sampleGrowers,
      },
      actions: [
        {
          id: 'act_pagefile',
          title: '将虚拟内存迁移到 F: 盘',
          priorityLabel: '最划算',
          priority: 'high',
          estimateText: '预计可省约 23.87 GB',
          estimateBytes: Math.round(23.87 * GB),
          why: '当前 C:\\pagefile.sys 单独占用了 24.87 GB，当你同时开很多网页、软件或大项目时它会自动涨大。',
          steps: [
            '点击下方按钮打开「性能选项」，切到「高级」页并点击虚拟内存「更改」',
            '取消勾选「自动管理所有驱动器的分页文件大小」；选中 C 盘设为「无分页文件」（或自定义 1024 MB）并点「设置」',
            '选中 F: 盘（当前剩余 119.4 GB），设为「系统管理的大小」并点「设置」→ 确定，重启电脑即生效',
          ],
          actionKind: 'virtual_memory',
          actionLabel: '打开虚拟内存设置',
          actionTarget: 'virtual_memory',
          command: '',
          commandHint: '',
        },
        {
          id: 'act_win_update',
          title: '用系统自带工具清理旧更新与旧驱动',
          priorityLabel: '推荐',
          priority: 'medium',
          estimateText: '通常可省 1～5 GB',
          estimateBytes: Math.round(2 * GB),
          why: 'Windows 长期累积的系统更新旧副本与历史驱动包不会随普通缓存清理消失，建议定期用官方工具回收。',
          steps: [
            '点击下方按钮启动 Windows 磁盘清理，点击弹窗左下角「清理系统文件」',
            '勾选「以前的 Windows 安装」「Windows 更新清理」「设备驱动程序包」后确定',
          ],
          actionKind: 'cleanmgr',
          actionLabel: '打开系统磁盘清理',
          actionTarget: 'cleanmgr',
          command: 'Dism /Online /Cleanup-Image /StartComponentCleanup',
          commandHint: '进阶可选：在「终端（管理员）」执行该官方命令回收旧补丁副本（约需几分钟）',
        },
        {
          id: 'act_user_hidden',
          title: '排查持续涨大的应用与隐藏数据目录',
          priorityLabel: '慢涨元凶',
          priority: 'medium',
          estimateText: '该类共占 28.20 GB',
          estimateBytes: Math.round(7 * GB),
          why: '占比靠前：.cache（4.60 GB）。这类目录会随日常使用不断沉淀旧日志、离线缓存和历史版本。',
          steps: [
            '切到「谁在悄悄涨」或「空间去哪了 → 隐藏目录与应用数据」查看具体目录',
            '点下方按钮让右侧只读 AI 逐层查看子目录，再把确认安全的缓存加入左侧「AI 推荐」',
          ],
          actionKind: 'ask_ai',
          actionLabel: '让 AI 深度排查',
          actionTarget: '请帮我分析 C 盘近期涨得最快的隐藏和应用目录，哪些子目录可以安全清理？',
          command: '',
          commandHint: '',
        },
        {
          id: 'act_move_apps',
          title: '卸载不用软件或无损搬家到 F: 盘',
          priorityLabel: '按需',
          priority: 'low',
          estimateText: '软件目录共 26.80 GB',
          estimateBytes: Math.round(5.3 * GB),
          why: '大型软件与游戏留在 C 盘会长期挤压剩余空间；支持无损搬家的程序迁走后桌面快捷方式仍照常使用。',
          steps: [
            '前往左侧「卸载与搬家」，直接卸载不再使用的软件',
            '把体积较大的独立软件或游戏一键搬到 F: 盘',
          ],
          actionKind: 'nav',
          actionLabel: '去卸载与搬家',
          actionTarget: 'move',
          command: '',
          commandHint: '',
        },
      ],
    });
  },

  openSystemTool: (toolId: string) =>
    isTauriRuntime()
      ? invoke<string>('open_system_tool', { toolId })
      : Promise.resolve(
          toolId === 'this_pc'
            ? '预览模式：真实桌面版会打开「此电脑」。'
            : toolId === 'screenshot'
              ? '预览模式：真实桌面版会唤起系统截图工具。'
              : '预览模式：真实桌面版会在此打开对应的 Windows 官方设置窗口。',
        ),

  openExternalUrl: (url: string) => {
    if (isTauriRuntime()) {
      return invoke<void>('open_external_url', { url });
    }
    if (/^https?:\/\//i.test(url)) {
      window.open(url, '_blank', 'noopener,noreferrer');
    }
    return Promise.resolve();
  },

  boosterMem: (): Promise<MemStatus> =>
    isTauriRuntime()
      ? invoke<MemStatus>('booster_mem')
      : Promise.resolve({
          percent: previewMemPct,
          totalBytes: 32 * GB_PREVIEW,
          usedBytes: Math.round((32 * previewMemPct) / 100 * GB_PREVIEW),
          availBytes: Math.round((32 * (100 - previewMemPct)) / 100 * GB_PREVIEW),
        }),

  boosterScan: (): Promise<BoosterSnapshot> => {
    if (isTauriRuntime()) {
      return invoke<BoosterSnapshot>('booster_scan');
    }
    const baseGroups: Omit<BoosterSnapshot['groups'][number], 'checked'>[] = [
      {
        key: 'c:\\program files\\google\\chrome\\application\\chrome.exe',
        name: 'Google Chrome',
        windowTitle: 'Cleara 预览 - Google Chrome',
        exeName: 'chrome.exe',
        path: 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
        kind: 'foreground',
        iconData: '',
        processCount: 11,
        privateBytes: Math.round(1.94 * GB_PREVIEW),
        workingSetBytes: Math.round(1.52 * GB_PREVIEW),
        sizeText: '1.94 GB',
        childrenNames: ['crashpad_handler'],
        ports: [],
      },
      {
        key: 'c:\\program files\\tencent\\weixin\\weixin.exe',
        name: '微信',
        windowTitle: '微信',
        exeName: 'Weixin.exe',
        path: 'C:\\Program Files\\Tencent\\Weixin\\Weixin.exe',
        kind: 'foreground',
        iconData: '',
        processCount: 16,
        privateBytes: Math.round(1.41 * GB_PREVIEW),
        workingSetBytes: Math.round(1.08 * GB_PREVIEW),
        sizeText: '1.41 GB',
        childrenNames: ['WeChatAppEx', 'crashpad_handler'],
        ports: [],
      },
      {
        key: 'c:\\users\\user\\appdata\\local\\flclash\\flclash.exe',
        name: 'FlClash 代理客户端',
        windowTitle: 'FlClash',
        exeName: 'FlClash.exe',
        path: 'C:\\Users\\User\\AppData\\Local\\FlClash\\FlClash.exe',
        kind: 'tray',
        iconData: '',
        processCount: 2,
        privateBytes: Math.round(0.24 * GB_PREVIEW),
        workingSetBytes: Math.round(0.18 * GB_PREVIEW),
        sizeText: '245.8 MB',
        childrenNames: ['mihomo'],
        ports: [7890],
      },
      {
        key: 'c:\\program files\\nodejs\\node.exe',
        name: 'Node.js JavaScript Runtime',
        windowTitle: '',
        exeName: 'node.exe',
        path: 'C:\\Program Files\\nodejs\\node.exe',
        kind: 'background',
        iconData: '',
        processCount: 6,
        privateBytes: Math.round(0.68 * GB_PREVIEW),
        workingSetBytes: Math.round(0.55 * GB_PREVIEW),
        sizeText: '696.3 MB',
        childrenNames: [],
        ports: [5173, 3000],
      },
      {
        key: 'c:\\users\\user\\appdata\\local\\python\\python.exe',
        name: 'Python',
        windowTitle: '',
        exeName: 'python.exe',
        path: 'C:\\Users\\User\\AppData\\Local\\Python\\python.exe',
        kind: 'background',
        iconData: '',
        processCount: 3,
        privateBytes: Math.round(0.32 * GB_PREVIEW),
        workingSetBytes: Math.round(0.26 * GB_PREVIEW),
        sizeText: '327.7 MB',
        childrenNames: [],
        ports: [8000],
      },
    ];
    const groups = baseGroups
      .filter(
        (g) =>
          !previewBoosterCfg.whitelist.includes(g.key) &&
          !previewBoosterCfg.whitelist.includes(g.exeName.toLowerCase()),
      )
      .map((g) => ({
        ...g,
        childrenNames: previewBoosterCfg.killTree ? g.childrenNames : [],
        checked: previewBoosterCfg.checked.includes(g.key),
      }));
    const ports: BoosterSnapshot['ports'] = [
      {
        pid: 14820,
        created100ns: '134125768912345671',
        port: 3000,
        protocol: 'TCP',
        localAddr: '127.0.0.1',
        scope: '仅本机',
        name: 'Node.js JavaScript Runtime',
        exeName: 'node.exe',
        path: 'C:\\Program Files\\nodejs\\node.exe',
        parentName: 'Visual Studio Code',
        iconData: '',
        privateBytes: 214_000_000,
        sizeText: '204.1 MB',
        protected: false,
        protectedReason: '',
        whitelisted: false,
      },
      {
        pid: 19304,
        created100ns: '134125768912345672',
        port: 5173,
        protocol: 'TCP',
        localAddr: '127.0.0.1',
        scope: '仅本机',
        name: 'Node.js JavaScript Runtime',
        exeName: 'node.exe',
        path: 'C:\\Program Files\\nodejs\\node.exe',
        parentName: 'Windows Terminal',
        iconData: '',
        privateBytes: 162_000_000,
        sizeText: '154.5 MB',
        protected: false,
        protectedReason: '',
        whitelisted: false,
      },
      {
        pid: 22018,
        created100ns: '134125768912345673',
        port: 8000,
        protocol: 'TCP',
        localAddr: '0.0.0.0',
        scope: '全网卡',
        name: 'Python',
        exeName: 'python.exe',
        path: 'C:\\Users\\User\\AppData\\Local\\Python\\python.exe',
        parentName: 'Windows Terminal',
        iconData: '',
        privateBytes: 138_000_000,
        sizeText: '131.6 MB',
        protected: false,
        protectedReason: '',
        whitelisted: false,
      },
      {
        pid: 884,
        created100ns: '134125768912345674',
        port: 135,
        protocol: 'TCP',
        localAddr: '0.0.0.0',
        scope: '全网卡',
        name: 'Windows 服务宿主',
        exeName: 'svchost.exe',
        path: 'C:\\Windows\\System32\\svchost.exe',
        parentName: '',
        iconData: '',
        privateBytes: 28_000_000,
        sizeText: '26.7 MB',
        protected: true,
        protectedReason: '系统保护进程',
        whitelisted: false,
      },
    ];
    return Promise.resolve({
      memory: {
        percent: previewMemPct,
        totalBytes: 32 * GB_PREVIEW,
        usedBytes: Math.round(((32 * previewMemPct) / 100) * GB_PREVIEW),
        availBytes: Math.round(((32 * (100 - previewMemPct)) / 100) * GB_PREVIEW),
      },
      elevated: true,
      appCount: groups.filter((g) => g.kind !== 'background').length,
      bgCount: 24,
      bgGroupCount: groups.filter((g) => g.kind === 'background').length,
      portCount: ports.length,
      groups,
      ports,
      whitelist: [...previewBoosterCfg.whitelist],
      config: { ...previewBoosterCfg },
    });
  },

  getTheme: (): Promise<string> =>
    isTauriRuntime() ? invoke<string>('get_theme') : Promise.resolve(previewSettings.theme),

  boosterTrimGroup: (key: string): Promise<string> =>
    isTauriRuntime()
      ? invoke<string>('booster_trim_group', { key })
      : Promise.resolve('预览模式：已整理该进程组工作集内存，回收约 186.4 MB'),

  boosterKillPort: (
    pid: number,
    created100ns: string,
    port: number,
    killChildren: boolean,
  ): Promise<string> =>
    isTauriRuntime()
      ? invoke<string>('booster_kill_port', { pid, created100ns, port, killChildren })
      : Promise.resolve(`预览模式：已释放端口 :${port} 并结束进程 PID ${pid}`),

  boosterSetChecked: (key: string, checked: boolean): Promise<BoosterConfig> => {
    if (isTauriRuntime()) {
      return invoke<BoosterConfig>('booster_set_checked', { key, checked });
    }
    const k = key.toLowerCase();
    previewBoosterCfg = {
      ...previewBoosterCfg,
      checked: checked
        ? Array.from(new Set([...previewBoosterCfg.checked, k]))
        : previewBoosterCfg.checked.filter((x) => x !== k),
    };
    return Promise.resolve({ ...previewBoosterCfg });
  },

  boosterUpdateWhitelist: (key: string, add: boolean): Promise<BoosterConfig> => {
    if (isTauriRuntime()) {
      return invoke<BoosterConfig>('booster_update_whitelist', { key, add });
    }
    const k = key.toLowerCase();
    previewBoosterCfg = {
      ...previewBoosterCfg,
      whitelist: add
        ? Array.from(new Set([...previewBoosterCfg.whitelist, k]))
        : previewBoosterCfg.whitelist.filter((x) => x !== k),
      checked: add ? previewBoosterCfg.checked.filter((x) => x !== k) : previewBoosterCfg.checked,
    };
    return Promise.resolve({ ...previewBoosterCfg });
  },

  boosterSaveConfig: (cfg: BoosterConfig): Promise<BoosterConfig> => {
    if (isTauriRuntime()) {
      return invoke<BoosterConfig>('booster_save_config', { cfg });
    }
    previewBoosterCfg = { ...cfg };
    return Promise.resolve({ ...previewBoosterCfg });
  },

  boosterPatchOptions: (
    trimMemory: boolean,
    killTree: boolean,
    deepTrim: boolean,
  ): Promise<BoosterConfig> => {
    if (isTauriRuntime()) {
      return invoke<BoosterConfig>('booster_patch_options', { trimMemory, killTree, deepTrim });
    }
    previewBoosterCfg = { ...previewBoosterCfg, trimMemory, killTree, deepTrim };
    return Promise.resolve({ ...previewBoosterCfg });
  },

  boosterRun: (
    selectedKeys: string[] | null,
    trimBg: boolean,
    killTree: boolean,
    deepTrim: boolean,
  ): Promise<BoostReport> => {
    if (isTauriRuntime()) {
      return invoke<BoostReport>('booster_run', { selectedKeys, trimBg, killTree, deepTrim });
    }
    const before = previewMemPct;
    const count = selectedKeys ? selectedKeys.length : previewBoosterCfg.checked.length;
    previewMemPct = Math.max(42, before - count * 5 - (trimBg ? 4 : 0) - (deepTrim ? 4 : 0));
    const trimmed = trimBg ? 24 : 0;
    const parts: string[] = [];
    if (count > 0) parts.push(`已温和关闭 ${count} 个应用（约 ${(count * 0.95).toFixed(2)} GB）`);
    if (trimBg) parts.push(`整理 ${trimmed} 个后台进程，回收约 418.4 MB`);
    if (deepTrim) parts.push('已完成深度内存回收');
    return Promise.resolve({
      closedGroups: count,
      closedProcs: count * 4,
      closedBytes: Math.round(count * 0.95 * GB_PREVIEW),
      retainedGroups: 0,
      trimmedProcs: trimmed,
      trimmedBytes: trimBg ? 438_724_000 : 0,
      deepTrimmed: deepTrim,
      deniedCount: 0,
      realAvailGain: Math.round(((before - previewMemPct) * 32 * GB_PREVIEW) / 100),
      beforePercent: before,
      afterPercent: previewMemPct,
      summary: parts.join('；') || '当前内存状态较清爽',
    });
  },

  toggleBoosterPopup: () =>
    isTauriRuntime() ? invoke<void>('toggle_booster_popup') : Promise.resolve(),

  showMainWindow: () =>
    isTauriRuntime() ? invoke<void>('show_main_window') : Promise.resolve(),

  quitApp: () =>
    isTauriRuntime() ? invoke<void>('quit_app') : Promise.resolve(),

  // 事件订阅
  onProgress: (cb: (p: ScanProgress) => void) =>
    isTauriRuntime()
      ? listen<ScanProgress>('scan-progress', (e) => cb(e.payload))
      : Promise.resolve(() => {}),

  onChatStream: (cb: (e: ChatStreamEvent) => void) => {
    if (!isTauriRuntime()) {
      previewStreamListeners.add(cb);
      return Promise.resolve(() => previewStreamListeners.delete(cb));
    }
    return listen<ChatStreamEvent>('chat-stream', (e) => cb(e.payload));
  },

  onCleanProgress: (cb: (p: CleanProgress) => void) => {
    if (!isTauriRuntime()) {
      previewCleanListeners.add(cb);
      return Promise.resolve(() => previewCleanListeners.delete(cb));
    }
    return listen<CleanProgress>('clean-progress', (e) => cb(e.payload));
  },

  onMoveProgress: (cb: (p: MoveProgress) => void) =>
    isTauriRuntime()
      ? listen<MoveProgress>('move-progress', (e) => cb(e.payload))
      : Promise.resolve(() => {}),

  onOrganizeProgress: (cb: (p: OrganizeProgress) => void) =>
    isTauriRuntime()
      ? listen<OrganizeProgress>('organize-progress', (e) => cb(e.payload))
      : Promise.resolve(() => {}),

  onDiagnoseProgress: (cb: (p: ScanProgress) => void) =>
    isTauriRuntime()
      ? listen<ScanProgress>('diagnose-progress', (e) => cb(e.payload))
      : Promise.resolve(() => {}),

  onBoosterOpened: (cb: () => void) =>
    isTauriRuntime() ? listen<void>('booster-opened', () => cb()) : Promise.resolve(() => {}),

  onBoosterChanged: (cb: () => void) =>
    isTauriRuntime() ? listen<void>('booster-changed', () => cb()) : Promise.resolve(() => {}),

  onThemeChanged: (cb: (theme: string) => void) =>
    isTauriRuntime()
      ? listen<string>('theme-changed', (e) => cb(e.payload))
      : Promise.resolve(() => {}),
};
