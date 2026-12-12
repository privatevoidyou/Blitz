export type Risk = 'safe' | 'suggest' | 'caution' | 'ban';
export type ThemeId =
  | 'frost-light'
  | 'smoked-dark'
  | 'warm-sand'
  | 'glacier-dark'
  | 'glacier-light';
export type NavSection =
  | 'sys'
  | 'app'
  | 'reg'
  | 'lnk'
  | 'agent'
  | 'diagnose'
  | 'booster'
  | 'move'
  | 'big'
  | 'dup'
  | 'startup'
  | 'archive'
  | 'treemap';

export interface ScanItem {
  id: string;
  cat: string;
  name: string;
  tot: string;
  mb: number;
  files: number;
  risk: Risk;
  path: string;
  acc: string;
  lock: string;
  why: string;
  defaultOn: boolean;
  pending: boolean;
  source?: 'rule' | 'agent';
  samples?: string[];
}

export interface Category {
  id: string;
  name: string;
  icon: string;
  group: number;
  items: ScanItem[];
}

export interface ScanResult {
  categories: Category[];
  totalMb: number;
  defaultMb: number;
  elapsedMs: number;
  scannedPaths: number;
  truncated: boolean;
}

export interface ScanProgress {
  done: number;
  total: number;
  name: string;
}

export interface DiskInfo {
  drive: string;
  fs: string;
  totalGb: number;
  freeGb: number;
  usedGb: number;
}

export interface AppInfo {
  id: string;
  name: string;
  publisher: string;
  version?: string;
  location: string;
  sizeMb: number;
  sizeText: string;
  drive: string;
  canMove: boolean;
  canUninstall: boolean;
  uninstallHint?: string;
  reason: string;
  source: string;
  isJunction: boolean;
  estimated: boolean;
}

export interface DirMeasure {
  path: string;
  bytes: number;
  files: number;
  sizeMb: number;
  sizeText: string;
}

export interface AgentInfo {
  id: string;
  name: string;
  kind: string;
  found: boolean;
  detail: string;
  endpoint: string;
  models: string[];
}

export interface ModelInfo {
  id: string;
  label: string;
  tools: boolean;
  context: number;
  reasoning: boolean;
  reasoningLevels: string[];
}

export interface ProbeResult {
  ok: boolean;
  status: number;
  models: ModelInfo[];
  error: string;
}

export interface CustomRule {
  id: string;
  name: string;
  cat: 'sys' | 'app';
  risk: 'safe' | 'suggest' | 'caution';
  patterns: string[];
  olderThanDays: number;
  nameContains: string;
  why: string;
  enabled: boolean;
}

export type AiMode = 'auto' | 'codex' | 'claude' | 'ollama' | 'custom' | 'offline';
export type SettingsTab = 'appearance' | 'agent' | 'scan' | 'rules' | 'privacy' | 'history' | 'about';

export interface Settings {
  mode: AiMode;
  baseUrl: string;
  apiKey: string;
  model: string;
  reasoningEffort: string;
  deleteMode: 'permanent' | 'recycle';
  whitelist: string[];
  redactPaths: boolean;
  scanBigFiles: boolean;
  customRules: CustomRule[];
  theme: ThemeId;
  minimizeToTray?: boolean;
}

export interface ChatMsg {
  role: 'user' | 'assistant';
  content: string;
  images?: string[];
}

export interface Proposal {
  id: string;
  name: string;
  path: string;
  tot: string;
  mb: number;
  files: number;
  risk: Risk;
  why: string;
}

export interface UninstallProposal {
  appId: string;
  name: string;
  publisher: string;
  sizeText: string;
  source: string;
  location: string;
  canUninstall: boolean;
  uninstallHint?: string;
  reason: string;
}

export interface ChatReply {
  content: string;
  tools: string[];
  offline: boolean;
  model: string;
  provider?: string;
  proposals: Proposal[];
  uninstallProposals?: UninstallProposal[];
  updatedScan?: ScanResult;
}

export interface ExtractProposalsResult {
  proposals: Proposal[];
  rejectedCount: number;
  rejectedReasons?: string[];
  hasAppRoot?: boolean;
  message: string;
}

export interface ChatStreamEvent {
  requestId: string;
  kind: 'delta' | 'tool' | 'status' | 'done' | 'error';
  text: string;
  tool: string;
  model: string;
}

export interface JournalEntry {
  batchId: string;
  time: number;
  itemId: string;
  itemName: string;
  cat: string;
  files: number;
  bytes: number;
  skipped?: number;
  failed: number;
  elevated: boolean;
  deleteMode?: string;
  sample: string[];
}

export interface JobItem {
  id: string;
  name: string;
  cat: string;
  path: string;
}

export interface SkipEntry {
  path: string;
  reason: string;
  kind: 'in_use' | 'no_permission' | 'changed';
}

export interface CleanProgress {
  phase: 'elevating' | 'recycle' | 'cleaning' | 'locks' | 'done';
  itemId: string;
  itemName: string;
  itemDoneFiles: number;
  itemTotalFiles: number;
  itemFreedBytes: number;
  completedIds: string[];
  doneFiles: number;
  totalFiles: number;
  freedBytes: number;
  skippedFiles: number;
  currentFile: string;
}

export interface CleanItemStat {
  freedBytes: number;
  doneFiles: number;
  totalFiles: number;
}

export interface LastCleanSummary {
  freedBytes: number;
  deletedFiles: number;
  deleteMode?: 'permanent' | 'recycle';
  failedCount?: number;
  skippedCount?: number;
  at: number;
}

export interface JobResult {
  batchId: string;
  entries: JournalEntry[];
  deletedFiles: number;
  deletedBytes: number;
  skippedInUse: number;
  skippedNoPermission: number;
  skippedChanged: number;
  skippedItems: SkipEntry[];
  failed: [string, string][];
  lockedBy: string[];
  elevated: boolean;
  error: string;
}

export interface Plan {
  planId: string;
  deleteMode: 'permanent' | 'recycle';
  files: number;
  bytes: number;
  needsAdmin: boolean;
  requiresAck: boolean;
  bigCount: number;
  dupCount: number;
  blocked: [string, string][];
  unsupported: string[];
}

export interface MovePreflight {
  ok: boolean;
  appName: string;
  sourcePath: string;
  targetPath: string;
  targetDrive: string;
  targetFs: string;
  sourceBytes: number;
  sourceFiles: number;
  requiredBytes: number;
  freeBytes: number;
  needsAdmin: boolean;
  isAlreadyJunction: boolean;
  lockedBy: string[];
  blockers: string[];
  warnings: string[];
}

export interface MoveRecord {
  id: string;
  appName: string;
  sourcePath: string;
  targetPath: string;
  backupPath: string;
  bytes: number;
  files: number;
  movedAt: number;
  status: 'observing' | 'completed' | 'reverted';
  backupExists: boolean;
  junctionValid: boolean;
  elevated: boolean;
  sampleHashes: number;
  targetVolumeSerial?: number;
  targetFileIndex?: number;
  revertedBackupPath?: string;
  revertNote?: string;
}

export interface MoveProgress {
  step: number;
  totalSteps: number;
  label: string;
  doneBytes: number;
  totalBytes: number;
  doneFiles: number;
  totalFiles: number;
}

export interface OrganizeProgress {
  kind: 'dup' | 'tree';
  phase: string;
  done: number;
  total: number;
  detail: string;
}

export interface DupFile {
  path: string;
  name: string;
  dir: string;
  modified: string;
  modifiedTs: number;
  keepSuggested: boolean;
}

export interface DupGroup {
  hash: string;
  sizeBytes: number;
  sizeText: string;
  wastedBytes: number;
  files: DupFile[];
}

export interface DupScanResult {
  roots: string[];
  minMb: number;
  groups: DupGroup[];
  totalGroups: number;
  duplicateFiles: number;
  wastedBytes: number;
  scannedFiles: number;
  skippedHardlinks?: number;
  elapsedMs: number;
  truncated: boolean;
}

export interface StartupItem {
  id: string;
  name: string;
  command: string;
  location: string;
  scope: 'user' | 'machine';
  kind: 'registry' | 'folder';
  enabled: boolean;
  needsAdmin: boolean;
  targetExists: boolean;
}

export interface OrganizeMove {
  name: string;
  from: string;
  to: string;
  group: string;
  bytes: number;
  sizeText: string;
}

export interface OrganizeGroupSummary {
  name: string;
  count: number;
  bytes: number;
  sizeText: string;
}

export interface OrganizePlan {
  planId: string;
  target: string;
  targetPath: string;
  strategy: 'type' | 'month';
  totalFiles: number;
  totalBytes: number;
  skippedCount: number;
  groups: OrganizeGroupSummary[];
  entries: OrganizeMove[];
}

export interface OrganizeBatch {
  batchId: string;
  time: number;
  targetPath: string;
  strategy: string;
  movedCount: number;
  totalBytes: number;
  undone: boolean;
  createdDirs?: string[];
  entries: OrganizeMove[];
}

export interface UndoResult {
  restored: number;
  skipped: number;
  remaining: number;
  message: string;
}

export interface DiskNode {
  name: string;
  path: string;
  bytes: number;
  sizeText: string;
  files: number;
  isDir: boolean;
  share: number;
  children: DiskNode[];
}

export interface DiskTreeResult {
  root: string;
  totalBytes: number;
  totalText: string;
  totalFiles: number;
  elapsedMs: number;
  truncated: boolean;
  children: DiskNode[];
}

export interface DiagnoseEntry {
  name: string;
  path: string;
  bytes: number;
  sizeText: string;
  recent7dBytes: number;
  recent30dBytes: number;
  deltaBytes?: number | null;
  tag: string;
  note: string;
  canOpen: boolean;
  locked: boolean;
  hardlinkNote: boolean;
  groupId: string;
}

export interface DiagnoseGroup {
  id: string;
  name: string;
  summary: string;
  bytes: number;
  sizeText: string;
  share: number;
  recent30dBytes: number;
  deltaBytes?: number | null;
  items: DiagnoseEntry[];
}

export interface DiagnoseAction {
  id: string;
  title: string;
  priorityLabel: string;
  priority: 'high' | 'medium' | 'low';
  estimateText: string;
  estimateBytes: number;
  why: string;
  steps: string[];
  actionKind:
    | 'virtual_memory'
    | 'system_protection'
    | 'cleanmgr'
    | 'storage_sense'
    | 'installed_apps'
    | 'nav'
    | 'open_path'
    | 'ask_ai'
    | 'none';
  actionLabel: string;
  actionTarget: string;
  command: string;
  commandHint: string;
}

export interface SnapshotDiffSummary {
  baselineTime: number;
  baselineLabel: string;
  baselineUsedBytes: number;
  usedDeltaBytes: number;
  growers: DiagnoseEntry[];
}

export interface DiskDiagnoseResult {
  drive: string;
  scannedAt: number;
  elapsedMs: number;
  elevated: boolean;
  truncated: boolean;
  totalBytes: number;
  usedBytes: number;
  freeBytes: number;
  accountedBytes: number;
  otherBytes: number;
  pagefileBytes: number;
  hiberfilBytes: number;
  bestAltDrive: string;
  bestAltFreeGb: number;
  snapshotCount: number;
  shadowReadable: boolean;
  caveats: string[];
  groups: DiagnoseGroup[];
  recentGrowers: DiagnoseEntry[];
  vsPrev?: SnapshotDiffSummary | null;
  vsFirst?: SnapshotDiffSummary | null;
  actions: DiagnoseAction[];
}

export interface BoosterConfig {
  checked: string[];
  whitelist: string[];
  trimMemory: boolean;
  killTree: boolean;
  deepTrim: boolean;
}

export interface MemStatus {
  percent: number;
  totalBytes: number;
  usedBytes: number;
  availBytes: number;
}

export interface BoosterGroup {
  key: string;
  name: string;
  windowTitle: string;
  exeName: string;
  path: string;
  kind: 'foreground' | 'tray' | 'background';
  iconData: string;
  processCount: number;
  privateBytes: number;
  workingSetBytes: number;
  sizeText: string;
  childrenNames: string[];
  ports: number[];
  checked: boolean;
}

export interface ListeningPort {
  pid: number;
  created100ns: string;
  port: number;
  protocol: string;
  localAddr: string;
  scope: string;
  name: string;
  exeName: string;
  path: string;
  parentName: string;
  iconData: string;
  privateBytes: number;
  sizeText: string;
  protected: boolean;
  protectedReason: string;
  whitelisted: boolean;
}

export interface BoosterSnapshot {
  memory: MemStatus;
  elevated: boolean;
  appCount: number;
  bgCount: number;
  bgGroupCount: number;
  portCount: number;
  groups: BoosterGroup[];
  ports: ListeningPort[];
  whitelist: string[];
  config: BoosterConfig;
}

export interface BoostReport {
  closedGroups: number;
  closedProcs: number;
  closedBytes: number;
  retainedGroups: number;
  trimmedProcs: number;
  trimmedBytes: number;
  deepTrimmed: boolean;
  deniedCount: number;
  realAvailGain: number;
  beforePercent: number;
  afterPercent: number;
  summary: string;
}

export const RISK_LABEL: Record<Risk, string> = {
  safe: '安全',
  suggest: '建议清理',
  caution: '谨慎清理',
  ban: '禁止',
};

export function fmtGB(mb: number): string {
  return (mb / 1024).toFixed(2);
}

export function fmtSize(mb: number): string {
  if (mb >= 1024) return `${(mb / 1024).toFixed(2)} GB`;
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  if (mb > 0) return `${(mb * 1024).toFixed(1)} KB`;
  return '0 B';
}

export function fmtBytes(n: number): string {
  if (n >= 1073741824) return `${(n / 1073741824).toFixed(2)} GB`;
  if (n >= 1048576) return `${(n / 1048576).toFixed(1)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${n} B`;
}
