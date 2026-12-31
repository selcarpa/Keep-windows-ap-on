# Keep-windows-ap-on

**让 Windows 移动热点保持在线 —— 纯图形界面，双语（中文 / English）。**

> 中文版本。英文版主 README 见 [README.md](README.md)。

一个小巧的 Windows 工具：持续监视系统自带的**移动热点**，在它掉线之前、或掉线之后第一时间修复它。
用 Rust + [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) 编写图形界面，常驻系统托盘，
不会出现黑色控制台窗口。

---

## 一、它解决了什么问题？

Windows 移动热点的设计目标是**省电**而非常开，所以它会自己关掉，也会以设置界面无法覆盖的方式坏掉：

- 开着开着自己就关了，常常手机明明还连着、正在使用 —— [Microsoft Q&A：Mobile Hotspot keep turning off](https://learn.microsoft.com/en-in/answers/questions/4127754/mobile-hotspot-keep-turning-off)。
- 「节能 → 未连接任何设备时自动关闭」这个开关只在部分版本里存在，而且**根本没有超时时间设置** ——
  [Microsoft Q&A：如何设置 windows11 的 wifi 热点无设备连接时，自动关闭的超时时间](https://learn.microsoft.com/zh-cn/answers/questions/1922089/windows11-wifi)。
- 微软自己的 API 文档写得很明确：*「tethering turns off automatically in 5 minutes after the last peer of the
  tethering connection goes away」* ——
  [`EnableNoConnectionsTimeout`](https://learn.microsoft.com/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager)。
- 实际有多套彼此独立的机制会弄死热点：空闲超时、无线网卡电源管理、睡眠 / Modern Standby、驱动重置 ——
  [Connectify：Windows 11 Mobile Hotspot Keeps Turning Off](https://connectify.me/blog/fix-internet/windows-11-mobile-hotspot-keeps-turning-off/)。
- **热点还会在「明明显示开着」的情况下卡死。** 在 Windows 11 25H2 上，ICS 栈会坏到这种程度：
  开关能打开，但**没有任何设备能真正连上** —— 网络看得见，每次连接都失败 ——
  [Microsoft Q&A：Mobile Hotspot Not Working on Windows 11 25H2](https://learn.microsoft.com/en-ca/answers/questions/5599045/mobile-hotspot-not-working-on-windows-11-25h2-os)。
  还有些情况是热点卡在「正在断开」状态
  （[Microsoft Q&A：Mobile Hotspot won't work - 1803](https://learn.microsoft.com/en-us/answers/questions/3152818/mobile-hotspot-wont-work-1803)），
  或者整个 tethering API 卡死、`StartTetheringAsync` 一直返回 `WiFiDeviceOff`
  （[argus](https://github.com/nothingness0db/argus)）。
- 现有变通办法多是注册表魔改或计划任务，而且往往每台机器都要单独装一套工具 —— 例如
  [Mooncyer/AutoHotspot](https://github.com/Mooncyer/AutoHotspot)。

> 有一个症状相近但**并不相同**：客户端**确实连上了**、也拿到了 IP，却什么都打不开
>（提示「已连接，无 Internet」），原因是 ICS 的 DNS 代理不再监听 `192.168.137.1:53`，
> 而 DHCP 还在正常工作 —— [Fix-Hotspot](https://github.com/Error-code22/Fix-Hotspot)、
> [Connectify](https://connectify.me/blog/fix-internet/hotspot-connected-but-no-internet-fix/)。
> 这种情况下客户端数**不是**零，所以下面的「零客户端」规则管不到它，需要重启 ICS 服务来修复。

会话进行到一半热点掉线是很难察觉、也很难排查的：它的表现看起来像「网速慢」，而不是「热点服务已经停了」。

**Keep-windows-ap-on** 把这件事变成一个有人值守的服务：持续**监视**热点而不是指望某个开关一直生效，
**识别**两种失效形态（热点已关闭，以及「开着但零客户端」——后者通常就是掉线前兆），
出问题时**修复**（从软重启一路升级到网卡层面的完整重置），并把一切**记录**在界面日志面板和循环裁剪的日志文件里。

因为它是轮询 + 响应，所以不依赖某个 Windows 版本是否提供「节能开关」；
即便开关已经关掉、热点仍因驱动重置 / 睡眠 / 残留虚拟网卡而掉线，它也能兜住。

---

## 二、怎么用

1. 打开 **Releases** 下载 `keep-windows-ap-on.exe`：
   <https://github.com/selcarpa/Keep-windows-ap-on/releases>
2. 双击运行，在 UAC 弹窗里点「是」（只有重置流程需要管理员权限）。
3. 确认界面上显示的内容是对的：
   - **状态条**显示 *热点：开*（如果你还没开热点则显示 *关*），并且 **SSID**、**已连接客户端数**
     与实际情况一致；
   - 下方**日志面板**不断刷出检测记录，没有报错；
   - 任务栏通知区域出现一个**橙色 Wi-Fi 图标**；
   - **按钮和设置项**齐全：立即检查、立即重置、启动/暂停保活、以管理员身份重启，
     检测间隔 5~600 秒、零客户端阈值 1~100 次。
4. 到这里就结束了。关掉窗口后程序继续在托盘运行；要退出用托盘菜单里的「退出」。

如果热点当前是关的，去 **设置 → 网络和 Internet → 移动热点** 把它打开，
程序下一次检测时就会发现，并从此帮你保持住。

界面、托盘菜单与日志文案均提供**中文**和 **English**：首次启动跟随 Windows 显示语言，
可在「设置 → 语言」中切换。

---

## 三、项目原理

热点是一个公开 API，所以程序可以像设置界面那样直接操作它：
[`NetworkOperatorTetheringManager`](https://learn.microsoft.com/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager)
提供了 `TetheringOperationalState()`（`On` / `Off`）、`ClientCount()` 和 `StartTetheringAsync()`。
不需要 UI 自动化，也不需要脚本 —— 就是**查状态**和**启动**两件事。

**保活循环**跑在后台线程上，每 *N* 秒执行一次（默认 20 秒）：

1. **轮询**热点状态和已连接客户端数。
2. 热点**关闭** → **启动**它（每 2 秒重试一次）。
3. 热点**开着但客户端数为 0** → 这正是**热点假死**的特征：API 仍然说 `On`，
   但 AP 已经不工作了，所以没有设备能关联上，客户端数一直是 0。
   计数；连续 N 次（默认 5 次）后触发**完整重置** —— 通常这是唯一的出路，
   设置界面自己恢复不了，用户最后只能重启电脑。
4. 有客户端接入 → 计数器清零。

完整重置会下沉到驱动层（每步 2 秒，一直重试直到成功）：
停止热点 → 卸载 Wi-Fi Direct 虚拟网卡 → 用 `pnputil /scan-devices` 重新扫描硬件 → 再次启动热点。
卸载虚拟网卡需要管理员权限，所以程序启动时会自动提权（`ShellExecuteW` + `runas`）；
若用户取消，监视与日志仍然可用，界面上提供「以管理员身份重启」按钮。

程序做过的每一步都会写进日志文件（`keep-windows-ap-on.log` 与 `keep-windows-ap-on.state`，
放在 `%PROGRAMDATA%`、`%LOCALAPPDATA%`、`%TEMP%` 中第一个可写的目录下），并显示在日志面板里。

---

## 四、项目结构与构建

```
src/
├── main.rs             程序入口：初始语言 → 提权判定 → 启动 GPUI 界面
├── i18n.rs             中英双语支持：语言切换、语言探测与文案选择
├── core.rs             业务核心：热点状态查询、重置流程、保活检查、日志、状态持久化
├── monitor.rs          后台监控线程 + 命令通道
├── ui.rs               GPUI 视图：状态条、操作按钮、设置步进器、日志面板
├── tray.rs             系统托盘：通知区域图标、右键菜单、窗口显示与隐藏
├── elevate.rs          权限判定与 UAC 提权重启
├── device.rs           Wi-Fi Direct 虚拟网卡的枚举 / 卸载 / 重扫
└── hotspot_client.rs   客户端数量的备选检测方案（WLAN API、netsh）
```

**构建：**

```bash
cargo build --release
```

可执行文件位于 `target\release\keep-windows-ap-on.exe`。环境要求：Windows 10 或更高版本；
管理员权限（仅重置流程需要，程序会自动请求）；Rust 1.96 或更高版本（构建用）。

> `vendor/gpui` 是 `gpui 0.3.0` 的本地副本，把尚未稳定的 `std::mem::DropGuard`
> 换成了等价的自实现 guard（`GpuiBorrowGuard`）；在 Rust 工具链支持 `DropGuard` 之前，
> `[patch.crates-io]` 指向该副本。

---

## 许可证

详见仓库中的许可证信息。

---

**English:** 本文件是中文版。英文版主 README 见 [README.md](README.md)。
