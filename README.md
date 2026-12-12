<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="84" alt="Cleara logo" />
</p>

<h1 align="center">Cleara</h1>

<p align="center">
  <b>AI 只读深度排查 × 安全核验注入 × 句柄级防误删执行</b><br/>
  清爽、无广告的 Windows 11 磁盘清理、C 盘体检、软件卸载搬家与常驻内存/端口加速工具
</p>

<p align="center">
  <sub>Tauri 2 · Rust · React 19 · TypeScript · 原生 Win32 API · 零后台广告与全家桶</sub>
</p>

---

## 为什么做 Cleara：传统清理工具的死角，交给「AI 安全注入闭环」

传统的清理工具（靠写死规则列表）有两个顽疾：**要么扫不全**（面对各种陌生软件残留、隐藏点目录、浏览器上百个旧站点数据库束手无策），**要么不敢清**（用户对着一堆英文文件夹完全不知道删了会不会崩系统）。

而直接把终端/删除权限交给 AI 又太危险——一次幻觉或路径拼接失误就可能毁掉整个盘。

**Cleara 的核心解法是「只读 AI 深度分析 + 后端严格核验注入 + 原生安全接口执行」**：

```mermaid
flowchart LR
  A["用户提问 / 粘贴截图<br/>(如 C 盘陌生目录、Edge 旧站点)"] --> B["只读 AI 助手<br/>(零配置复用 Codex / Claude / Ollama)"]
  B --> C["调用只读探测工具<br/>目录实测 / 磁盘占用 / 已装软件 / 启动项"]
  C --> D{"后端安全守卫实时核验<br/>禁止系统/个人库/软件本体/云盘"}
  D -->|合法清理目录| E["一键注入左侧「AI 推荐」<br/>(默认不勾选 · 实测大小与风险标签)"]
  D -->|真实已装软件| F["生成回复下方「官方卸载卡片」<br/>(严格匹配实时 appId)"]
  E --> G["句柄级 FileIdentity 核验清理<br/>(占用自动跳过 · 绝不跟随软链接)"]
  F --> H["二次确认后调用官方卸载程序<br/>或 Windows「已安装的应用」"]
```

### AI 注入能为你做什么？

1. **看懂「看不懂的 C 盘空间」，直接把能删的注入左侧清单**
   - 直接问 *“帮我深挖 C 盘还有哪些能删的”*，AI 会主动逐层探测 `C:\`、`<用户目录>` 隐藏点目录、`AppData\Local`、`AppData\Roaming`、`ProgramData`，核实每个目录的真实体积、用途与删后影响。
   - 确认可重建的缓存、旧安装包、日志与卸载残留，会通过 `propose_cleanup_items` **自动注入左侧「AI 推荐」分组**（或点消息底部按钮一键提取注入），默认**绝不自动勾选**，你扫一眼勾选即可原地安全清理。
2. **直接贴截图排查（多模态识图 + 真盘核验注入）**
   - 看到 Edge / Chrome 网站存储里几百个早就不用的旧网站，或者资源管理器里某个说不清来源的大文件夹？直接 **`Ctrl+V` 粘贴截图 / 拖入图片**发给 AI。
   - AI 读取截图中的站点域名或目录名后，自动调用带关键词筛选和最后修改时间的 `inspect_directory` 去磁盘上核对**真实存在的路径**（绝不凭空瞎编路径），把可安全清理的旧站点数据库（如按域名命名的 `IndexedDB` 目录）或弃用配置注入左侧「AI 推荐」；对于无法绕过内部索引的目录（如 `WebStorage` 桶），则坦诚引导去 `edge://settings/content/all` 处理。
3. **问完「这软件能卸吗」，直接出「官方安全卸载卡片」**
   - 遇到预装软件（如厂商文档包、陌生运行库、不认识的后台工具），右键点 **「问 AI」**。
   - AI 先调用 `list_installed_apps` 核对本机真实安装记录与卸载入口，再通过 `propose_uninstall_apps` 在回复下方直接渲染**一键官方卸载卡片**——无需再到处翻找卸载按钮，点两下二次确认，直接走后端白名单官方卸载接口（无官方入口的自动复制软件名并打开 Windows「已安装的应用」）。
4. **即开即用，不绑死任何厂商（且完全支持离线）**
   - 默认 `自动选择` 模式会按 **`Codex CLI → Claude Code → Ollama`** 顺位自动复用你电脑里已登录的本地 AI，零配置上手；也支持在设置中接入任意 OpenAI 兼容 HTTPS 接口（DeepSeek / OpenAI / 本地代理等）。
   - 关闭 AI 助手或断网状态下，全部磁盘清理、C 盘体检、卸载搬家与内存加速功能 **100% 离线可用**。
5. **铁律级 AI 隔离边界（绝不越权）**
   - **AI 零写权限**：后端根本不向模型暴露删除、移动或任意命令行工具。
   - **双端路径强守卫**：所有 AI 注入的清理条目在提案与生成冻结清理计划时均经过 `agent_path_allowed`、`exec::forbidden_reason`、`is_installed_app_root` 与用户白名单复检——彻底拦截系统盘根、个人库（桌面/文档/下载/照片/视频）、OneDrive 云同步目录、`Program Files` 及所有已安装软件本体子树、符号链接与目录联接。
   - **路径隐私脱敏**：默认开启用户名与个人路径脱敏（如 `<用户目录>`），仅在本地核验时还原。

---

## 其他核心模块

- **一键垃圾清理（手动优先、原地动画清理）**
  - 打开保持安静待机，绝不偷偷后台扫盘；先点「扫描」再点「清理」。
  - 覆盖系统与应用专用临时目录（自动校验非个人/工作目录）、缩略图与显卡着色器缓存、Windows 更新缓存、主流浏览器纯网页缓存、微信/QQ/钉钉/飞书/WPS/网易云/剪映/Steam/Epic 等纯运行缓存；系统回收站（Win32 `SHQueryRecycleBinW` / `SHEmptyRecycleBinW`）与 COM 核验无效快捷方式默认不勾选，勾选时需单独核对确认。
  - **绝不触碰红线**：彻底排除聊天记录/原图/视频/数据库、浏览器 Cookie/密码/书签/登录态、剪映草稿工程、`Windows\Panther`/`Installer` 与 `pnpm\store` 硬链接仓。
  - 永久删除采用独占句柄打开 + 同句柄 `GetFileInformationByHandle` 核验后 `SetFileInformationByHandle(FileDispositionInfo)` 解除链接，消除 TOCTOU 窗口；正在占用的文件安全跳过，绝不强关软件。
- **C 盘体检（查清空间被谁慢慢蚕食）**
  - 8 线程只读互斥拆解 C 盘空间去向：虚拟内存与休眠（直读内核锁定的 `pagefile.sys` / `hiberfil.sys` / `swapfile.sys`）、社交与浏览器离线数据、隐藏点目录与应用数据、系统更新/驱动库/卷影还原点（`vssadmin` 兼容中英文 OEM 编码）、已安装软件目录、个人文件库。
  - 自动跳过云占位文件并单列 WinSxS 硬链接虚胖提示；追踪近 7 天 / 30 天修改文件占用并留存本地轻量快照对比「谁在悄悄涨」，给出按需评估的官方恢复指引。
- **常驻托盘内存与端口加速**
  - 启动即驻留系统托盘（支持单实例防双开）；左键点击托盘秒弹磨砂悬浮小窗，与主界面「内存加速」页面实时同步。
  - 三栏视图：**应用**（前台 + 托盘程序，自动识别真实 `.exe` 图标、PE `FileDescription` 与监听端口）、**后台**（全部非系统后台进程分组）、**端口**（原生 `GetExtendedTcpTable` 枚举本机 TCP4/TCP6 监听端口，支持二次确认精准释放）。
  - 严格保护系统关键进程、Windows 目录与内置能力、声卡/音频/蓝牙/显卡/触控板驱动、输入法、安全软件、自身进程树、跨会话服务与用户白名单；整理后台自动跳过前台/托盘应用子进程与 WASAPI 实时放音会话且不降级内存优先级，「深度回收」仅安全清理低优先级备用缓存页（Standby List），绝不打断音频播放；所有结束与释放前均校验 `PID + created_100ns` 防 PID 复用误杀；带可见窗口程序先发 `WM_CLOSE` 并等待进程真实退出，保留弹出保存框的程序。
- **软件卸载与无损搬家（NTFS Junction）**
  - 统一列出 Windows 已安装软件、Steam 游戏与 Epic 游戏，支持右键菜单、软件详情弹窗与官方安全卸载（自动修正 MSI `/I` 为 `/X`，拦截脚本解释器，失败可一键跳转系统应用页）。
  - 五步事务无损搬家（全树预检 → 独占暂存复制 → `blake3` 完整性校验 → 切流前二次占用锁检测 → 建立 Junction 并保留旧备份观察期），支持**零破坏一键还原**，自动拦截内核反作弊（AntiCheatExpert、Riot Vanguard、EasyAntiCheat、BattlEye 等）。
- **实用整理工具箱 & 五套纯正毛玻璃皮肤**
  - 三阶段精确重复文件查重（每组强制保留至少一份原件）、与任务管理器同步的开机启动项管理、下载/桌面可撤销文件归档、多线程空间分布 Treemap。
  - 内置 5 套克制磨砂皮肤：**晨雾瓷白**（默认）、**曜石烟熏**、**暖沙纸雾**、**冰川暗雾**、**冰川浅雾**。

---

## 权限与安全架构说明

- **一次性管理员权限**：Release 构建通过 `src-tauri/build.rs` 嵌入 `requireAdministrator` 清单，避免清理系统缓存、查询卷影副本、深度回收内存与无损搬家时反复弹 UAC；开发模式（`debug`）保持 `asInvoker`。
- **单实例常驻**：开启「关闭主窗口时隐藏到系统托盘」后，重复启动会通过 Win32 命名互斥锁与事件直接唤醒已有主窗口，防止多实例并发写入配置。
- **严格 WebView2 CSP**：正式包默认启用受限 Content Security Policy，阻断远端脚本注入，仅允许本地资源与经魔数校验的 Data URL 图标/截图。

---

## 本地开发与构建

### 环境要求

- Windows 10 / 11（64 位）
- Node.js 20+
- Rust 1.77+（`stable-x86_64-pc-windows-msvc`）
- WebView2 Runtime（Windows 11 默认内置）

### 常用命令

```powershell
# 安装前端依赖
npm install

# 前端类型检查与构建
npm run build

# 运行前端单元测试
npm test

# 运行 Rust 后端单元测试（单线程以隔离文件/环境变量用例）
Set-Location src-tauri
cargo test -- --test-threads=1

# 启动桌面开发模式（若遇 WebView2 沙箱白屏，可先设置环境变量 WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox）
Set-Location ..
npm run tauri dev

# 构建 Release 便携版（产物位于 src-tauri\target\release\cleara.exe）
npm run tauri build
```

## License

[MIT](./LICENSE)
