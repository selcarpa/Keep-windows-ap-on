# Auto-WiFi

Windows 热点自动保活工具。每 20 秒检测一次热点状态（共 15 次 / 5 分钟），若发现热点关闭则自动重新开启。配合定时任务每 6 分钟拉起，实现无间隙守护。

## 使用方法

### 1. 安装

下载 `auto-wifi.exe` 放到任意目录，例如 `C:\Users\用户名\portableApps\auto-wifi.exe`

### 2. 添加定时任务（管理员 PowerShell）

```powershell
schtasks /create /tn "AutoWifiHotspot" /tr "C:\Users\用户名\portableApps\auto-wifi.exe" /sc minute /mo 6 /ru SYSTEM /rl highest /f
```

- `/sc minute /mo 6` — 每 6 分钟执行一次
- `/ru SYSTEM` — 以 SYSTEM 账户运行（热点 API 需要）
- `/rl highest` — 最高权限

### 3. 删除定时任务

```powershell
schtasks /delete /tn "AutoWifiHotspot" /f
```

或图形界面：`Win + R` → `taskschd.msc` → 任务计划程序库 → 找到 `AutoWifiHotspot` → 右键删除

## 工作原理

1. 程序启动后循环 15 次，每次间隔 20 秒
2. 通过 WinRT API 检测当前网络热点状态
3. 若热点关闭则调用 API 重新开启
4. 5 分钟后程序自动退出
5. 定时任务每 6 分钟重新拉起，确保覆盖无间隙

## 构建

```bash
cargo build --release
```
