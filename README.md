# Auto-WiFi

Windows 移动热点自动保活工具。持续运行，每 20 秒检测一次热点状态，若热点关闭则自动重启；若连续 5 次检测到无客户端连接，则自动卸载并重建 Wi-Fi Direct 虚拟网卡，彻底恢复热点功能。

## 工作原理

1. 无限循环，每 20 秒检测一次
2. 若热点关闭 → 通过 WinRT API 重新开启
3. 若热点已开启且客户端数为 0 → 累加计数器
4. 连续 5 次客户端为 0 → 触发重置：
   - 停止热点
   - 枚举所有 Wi-Fi Direct 虚拟网卡（含隐藏设备）
   - 通过 PnP API 逐个卸载
   - 重新启动热点，Windows 自动重建虚拟适配器
5. 若有客户端接入 → 计数器清零

## 命令行用法

```
auto-wifi                       后台守护模式
auto-wifi --check               单次检测，0 客户端时直接重置
auto-wifi --reset               手动触发一次完整重置后退出
auto-wifi --interval <秒>       自定义检测间隔 (默认 20)
auto-wifi --threshold <次数>    自定义零客户端触发阈值 (默认 5)
auto-wifi --help                显示帮助
```

> 所有模式均需管理员权限（用于重置虚拟网卡）。

## 日志与状态

| 文件 | 路径 | 说明 |
|------|------|------|
| 日志 | `%PROGRAMDATA%\auto-wifi\auto-wifi.log` | 运行日志，超 1MB 时截半 |
| 状态 | `%PROGRAMDATA%\auto-wifi\auto-wifi.state` | 重置次数与最后重置时间 |
| 事件 | Windows 事件查看器 → `应用程序` → 来源 `AutoWiFi` | 同步输出 (Info/Warn/Error) |

## 安装

### Windows 服务（推荐）

```powershell
sc create "AutoWiFi" binPath="C:\path\to\auto-wifi.exe" start=auto
sc start "AutoWiFi"
```

> 首次以管理员身份运行后会自动注册事件日志源 `AutoWiFi`。

### 管理员直接运行

```powershell
.\auto-wifi.exe
```

## 删除服务

```powershell
sc stop "AutoWiFi"
sc delete "AutoWiFi"
```

## 日志查看

```powershell
Get-Content "$env:PROGRAMDATA\auto-wifi\auto-wifi.log" -Tail 50 -Wait
```

## 构建

```bash
cargo build --release
```

## 要求

- Windows 10 或更高版本
- 管理员权限（PnP 设备卸载与事件日志源注册都需要）
