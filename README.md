# Auto-WiFi

Windows 移动热点自动保活工具。两种运行模式：

- **Windows 服务**（推荐）：以 `AutoWifiFix` 名义注册到 SCM，开机自启并热重启循环监测
- **前台模式**：直接运行，命令行触发（保留）

每 20 秒检测一次热点状态，若热点关闭则自动重启；若连续 5 次检测到无客户端连接，则自动卸载并重建 Wi-Fi Direct 虚拟网卡，彻底恢复热点功能。

## 工作原理

1. 每 20 秒检测一次
2. 若热点关闭 → 通过 WinRT API 重新开启
3. 若热点已开启且客户端数为 0 → 累加计数器
4. 连续 5 次客户端为 0 → 触发重置：
   - 停止热点
   - 枚举所有 Wi-Fi Direct 虚拟网卡
   - 通过 PnP API 逐个卸载
   - 重新启动热点，Windows 自动重建虚拟适配器
5. 若有客户端接入 → 计数器清零

## 命令行用法

```
auto-wifi --svc                  作为 Windows 服务 (ServiceMain)。sc.exe 调用此模式
auto-wifi                        前台守护模式 (循环检测)
auto-wifi --check               单次检测，0 客户端时直接重置
auto-wifi --reset               手动触发一次完整重置后退出
auto-wifi --interval <秒>       自定义检测间隔 (默认 20)
auto-wifi --threshold <次数>    自定义零客户端触发阈值 (默认 5)
auto-wifi --help                显示帮助
```

> 所有模式均需管理员权限 (用于重置虚拟网卡)。

## 日志与状态

| 文件 | 路径 | 说明 |
|------|------|------|
| 日志 | `%PROGRAMDATA%\auto-wifi\auto-wifi.log` | 运行日志，超 1MB 时截半 |
| 状态 | `%PROGRAMDATA%\auto-wifi\auto-wifi.state` | 重置次数与最后重置时间 |
| 事件 | Windows 事件查看器 → `应用程序` → 来源 `AutoWiFi` | 同步输出 (Info/Warn/Error) |

## 安装

### 1. Windows 服务（推荐 / 自启动）

将 `auto-wifi.exe` 拷贝到目标目录，例如 `C:\Tools\auto-wifi.exe`。

```powershell
# 1. 注册服务（注意 binPath 必须包含 --svc 标记，否则 SCM 启动会超时）
#    请将 <INSTALL_DIR> 替换为实际安装路径
sc.exe create "AutoWifiFix" binPath= '"<INSTALL_DIR>\auto-wifi.exe" --svc' start= auto displayname= "Auto-WiFi Hotspot Fixer"

# 2. 启动
sc.exe start "AutoWifiFix"

# 3. 验证状态（应为 RUNNING）
sc.exe query "AutoWifiFix"
```

服务模式下也支持自定义参数：

```powershell
sc.exe create "AutoWifiFix" binPath= '"<INSTALL_DIR>\auto-wifi.exe" --svc --interval 30 --threshold 3' start= auto
```

> 首次以管理员身份运行后会自动注册事件日志源 `AutoWiFi`。

### 2. 前台守护（直接运行）

```powershell
.\auto-wifi.exe
```

按 `Ctrl+C` 退出。

### 3. 手动操作

```powershell
.\auto-wifi.exe --check       # 检查一次后退出
.\auto-wifi.exe --reset       # 立即重置一次后退出
```

### 删除服务

```powershell
sc.exe stop "AutoWifiFix"
sc.exe delete "AutoWifiFix"
```

## 日志查看

```powershell
Get-Content "$env:PROGRAMDATA\auto-wifi\auto-wifi.log" -Tail 50 -Wait
```

事件日志：

```powershell
Get-EventLog -LogName Application -Source AutoWiFi -Newest 20
```

## 构建

```bash
cargo build --release
```

可执行文件位于 `target\release\auto-wifi.exe`。

## 要求

- Windows 10 或更高版本
- 管理员权限 (PnP 设备卸载与事件日志源注册都需要)