# Keep-windows-ap-on

Windows 移动热点自动保活工具（中文 / English 双语界面，软件名不设中文名称）。
**只有图形界面**——基于 [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) 构建（GPU 加速渲染，D3D11 后端），双击即可使用。

## 快速开始

```powershell
.\keep-windows-ap-on.exe
```

可执行文件为 Windows GUI 子系统，双击启动时**不会弹出黑色控制台窗口**；
运行日志请查看界面内的日志面板或日志文件。

启动时会自动请求管理员权限：

- 若当前进程**未提权**，程序通过 UAC（`ShellExecuteW` + `runas`）以管理员身份重新启动自身，原进程随即退出。
- 若用户取消 UAC，程序仍会以普通权限打开界面，此时只有检测与日志可用，重置功能不可用（可点「以管理员身份重启」补做提权）。
- 若进程**已经提权**（例如从管理员命令提示符启动），直接进入界面，不再重复提权。

> 界面内还有「以管理员身份重启」按钮，可在运行中补做提权。

## 界面

| 区域 | 内容 |
|------|------|
| 状态条 | 顶部一行彩色徽标：热点开关状态、SSID、已连接客户端数、重置次数、零客户端计数；补充信息（上次重置时间、错误、当前状态、提示）以小字列在下方 |
| 操作按钮 | 立即检查、立即重置、启动/暂停保活、**以管理员身份重启** |
| 设置 | 检测间隔（5~600 秒，步进 5 秒）、零客户端阈值（1~100 次，步进 1）、语言（中文 / English） |
| 日志面板 | 内存环形缓冲中的最近日志，可滚动查看，新日志自动跟随底部 |

界面采用深色主题，中文通过 DirectWrite 的 `Microsoft YaHei UI` 渲染。

### 语言

界面、托盘菜单、状态消息与日志都提供**中文**和**English** 两套文案：

- 首次启动跟随 Windows 显示语言：中文系统用中文，其他系统用英文；
- 可在「设置 → 语言 / Language」中随时通过「中文」/「English」按钮切换，立即生效；
- 选择保存在状态文件的 `lang=` 项中，下次启动沿用。

## 系统托盘

程序启动后会在任务栏右下角的**通知区域**放一个橙色 Wi-Fi 图标（主题色 `#d29922`）：

| 操作 | 结果 |
|------|------|
| 左键点击图标 | 主窗口收着时把它显示出来并带到前台 |
| 双击图标 | 把主窗口收回托盘（窗口已经收着时则重新显示） |
| 右键点击图标 | 弹出菜单：**显示主界面** / **暂停（启动）保活** / **退出** |
| 点击窗口的关闭按钮 | 窗口收进托盘，程序继续在后台运行 |

关闭主窗口不会结束程序——图标留在通知区域，随时可以左键把它叫回来；
要彻底退出请用托盘菜单里的「退出」。

> **为什么需要管理员权限**：通知区域由桌面外壳（explorer.exe）管理。
> 如果外壳运行在高完整性级别，而程序是普通权限，Windows 的 UIPI 会拦截两者的通信，
> `Shell_NotifyIcon` 直接返回错误码 5，托盘图标就加不进去。
> 本程序启动时会自动提权，因此正常情况下托盘一定可用。
> 万一用户取消了 UAC，界面顶部会提示「系统托盘不可用」，此时点击关闭按钮会直接退出程序。

## 工作原理

1. 每 N 秒检测一次热点状态（默认 20 秒，可在界面调整）
2. 若热点关闭 → 启动热点重试（每次间隔 2 秒），3 次失败后进入完整重置流程
3. 若热点已开启且客户端数为 0 → 累加计数器
4. 连续 N 次客户端为 0（默认 5 次，可在界面调整）→ 触发完整重置（持续重试直到成功）：
   - [步骤 1/4] 停止热点 → 等待 2 秒
   - [步骤 2/4] 枚举并卸载所有 Wi-Fi Direct 虚拟网卡 → 等待 2 秒
   - [步骤 3/4] 通过 `pnputil /scan-devices` 重新扫描硬件 → 等待 2 秒
   - [步骤 4/4] 重新启动热点 → 等待 2 秒 → 检查状态
5. 若有客户端接入 → 计数器清零

> 重置流程需要管理员权限（卸载 Wi-Fi Direct 虚拟网卡），这也是程序默认提权的原因。

## 日志与状态

程序按可写性依次尝试下列目录，取第一个可写的：

| 顺序 | 路径 |
|------|------|
| 1 | `%PROGRAMDATA%\keep-windows-ap-on` |
| 2 | `%LOCALAPPDATA%\keep-windows-ap-on` |
| 3 | `%TEMP%\keep-windows-ap-on` |

已提权时使用 `%PROGRAMDATA%\keep-windows-ap-on`；未提权时该目录通常只读，会自动回退到 `%LOCALAPPDATA%\keep-windows-ap-on`。
日志面板下方会显示当前实际使用的目录。

| 文件 | 说明 |
|------|------|
| `keep-windows-ap-on.log` | 运行日志，超过 1MB 时截半保留 |
| `keep-windows-ap-on.state` | 累计重置次数、最后重置时间与语言偏好 |

界面内的运行日志保存在内存环形缓冲中，**最多保留 2000 行**（`core::MAX_LOG_LINES`），
超过后最旧的日志自动被丢弃。日志面板一次渲染其中最新的 **500 行**，
标题右侧的标签显示当前渲染的行数，面板下方一行小字显示实际使用的日志目录。

用鼠标滚轮可以上下翻阅日志；**只要有新日志到达，面板就始终自动滚动到最新一条**。

## 代码结构

```
src/
├── main.rs        程序入口：初始语言 → 提权判定 → 启动 GPUI 界面
├── i18n.rs        中英双语支持：语言切换、语言探测与文案选择
├── core.rs        业务核心：热点状态查询、重置流程、保活检查、日志、持久化状态
├── monitor.rs     后台监控线程 + 命令通道（耗时操作全在后台，界面不卡顿）
├── ui.rs          GPUI 视图：顶部状态条、操作按钮、设置步进器、语言切换、日志面板
├── tray.rs        系统托盘：通知区域图标、右键菜单、窗口显示与隐藏
├── elevate.rs     权限判定与 UAC 提权重启
├── device.rs      Wi-Fi Direct 虚拟网卡的枚举 / 卸载 / 重扫
└── hotspot_client.rs  客户端数量的备选检测方案
```

## 构建

```bash
cargo build --release
```

可执行文件位于 `target\release\keep-windows-ap-on.exe`。

> 启动参数 `--no-elevate` 可跳过启动时的 UAC 提权，用于在无管理员权限的环境下调试界面。

### 关于 vendor/gpui

`gpui 0.3.0` 使用了尚未稳定的 `std::mem::DropGuard`，在当前 Rust 1.96 工具链下无法编译。
仓库内因此附带了一份 `vendor/gpui` 副本，并通过 `[patch.crates-io]` 指向它；
唯一改动是把 `GpuiBorrow` 里的 `DropGuard` 换成等价的自实现 guard（`GpuiBorrowGuard`），
行为完全一致。升级 Rust 工具链到支持 `DropGuard` 的版本后即可移除该 patch。

## 要求

- Windows 10 或更高版本
- 管理员权限（仅重置流程需要；程序会自动请求）
- Rust 1.96 或更高版本（构建）

---

## English

**Keep-windows-ap-on** is a Windows utility that keeps a mobile hotspot alive. It has a GUI only,
built with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), and ships with
**Chinese and English** UI, tray menu, status messages and log text.

### Quick start

```powershell
.\keep-windows-ap-on.exe
```

The executable uses the Windows GUI subsystem, so it opens without a console window. The app
requests administrator rights on startup via UAC; if you cancel, it keeps running with limited
functionality (monitoring and logs) and offers a "Restart as admin" button.

### Interface

- **Status bar**: a row of badges — hotspot state, SSID, connected clients, reset count and
  zero-client count. Extra details (last reset time, errors, current status, notices) appear below
  in small text.
- **Actions**: Check now, Reset now, Pause/Start keep-alive, Restart as admin.
- **Settings**: check interval (5–600 s, step 5), zero-client threshold (1–100, step 1), and
  language (中文 / English).
- **Logs**: recent log lines in a scrollable panel; new lines are followed automatically.

### Language

The first launch follows the Windows display language (Chinese systems use Chinese, everything
else uses English). You can switch between 中文 and English at any time under
**Settings → Language**; the choice is stored in the state file and restored on the next launch.

### Tray

An orange Wi-Fi icon (#d29922) is placed in the notification area. Left-click shows the main
window when hidden; double-click hides the window to the tray (or shows it again); right-click
opens the menu **Show main window / Pause (Start) keep-alive / Exit**. The close button hides the
window to the tray; use the tray menu's **Exit** to quit.

### How it works

1. Every N seconds (default 20 s) the hotspot state is checked.
2. If the hotspot is off, it is started (retry every 2 s); three failures trigger a full reset.
3. If the hotspot is on but reports zero clients, a counter is incremented.
4. After N consecutive zero-client checks (default 5), a full reset runs: stop the hotspot, remove
   all Wi-Fi Direct virtual adapters, rescan hardware with `pnputil /scan-devices`, then start the
   hotspot again. A client connecting resets the counter to zero.

### Logs and state

The first writable directory among `%PROGRAMDATA%\keep-windows-ap-on`,
`%LOCALAPPDATA%\keep-windows-ap-on` and `%TEMP%\keep-windows-ap-on` is used.
It holds `keep-windows-ap-on.log` (trimmed to half when over 1 MB) and `keep-windows-ap-on.state`
(reset count, last reset time, language preference). The in-memory log keeps the newest 2000 lines;
the panel renders the newest 500.

### Build

```bash
cargo build --release
```

The binary is `target\release\keep-windows-ap-on.exe`. Pass `--no-elevate` to skip the UAC
elevation on startup (for debugging the UI without administrator rights).

> `vendor/gpui` is a local copy of `gpui 0.3.0` that replaces the unstable `std::mem::DropGuard`
> with an equivalent guard (`GpuiBorrowGuard`); the `[patch.crates-io]` entry points to it until the
> Rust toolchain supports `DropGuard`.
