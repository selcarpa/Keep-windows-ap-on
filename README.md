# Keep-windows-ap-on

**Keep the Windows mobile hotspot alive — GUI only, bilingual (English / 中文).**

> English version. 中文版本见 [README.zh-CN.md](README.zh-CN.md).

A small Windows utility that watches the built-in **Mobile hotspot** (移动热点) and repairs it
before — or right after — it drops. Written in Rust with a
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) interface, lives in the
system tray, no console window.

---

## 1. What problem does this solve?

The Windows mobile hotspot is built to *save power*, not to stay up — so it switches itself
off, and it breaks in ways the Settings app does not cover:

- It shuts down by itself after a few minutes, sometimes while a phone is still attached and
  actively using it — [Microsoft Q&A: "Mobile Hotspot keep turning off"](https://learn.microsoft.com/en-in/answers/questions/4127754/mobile-hotspot-keep-turning-off).
- The "power saving → turn off when no devices are connected" switch is missing in some builds,
  and **there is no timeout setting at all** — [Microsoft Q&A: 如何设置 windows11 的 wifi 热点无设备连接时，自动关闭的超时时间](https://learn.microsoft.com/zh-cn/answers/questions/1922089/windows11-wifi).
- Microsoft's own API docs state the rule: *"tethering turns off automatically in 5 minutes
  after the last peer of the tethering connection goes away"* —
  [`EnableNoConnectionsTimeout`](https://learn.microsoft.com/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager).
- Several independent mechanisms can kill it: idle timeout, Wi-Fi adapter power management,
  sleep / Modern Standby, driver resets — [Connectify: Windows 11 Mobile Hotspot Keeps Turning Off](https://connectify.me/blog/fix-internet/windows-11-mobile-hotspot-keeps-turning-off/).
- **The hotspot can also hang while still reporting "On".** On Windows 11 25H2 the ICS stack can
  break so badly that the toggle turns on but *no device can ever associate* — the network is
  visible, every connection attempt fails — [Microsoft Q&A: Mobile Hotspot Not Working on Windows 11 25H2](https://learn.microsoft.com/en-ca/answers/questions/5599045/mobile-hotspot-not-working-on-windows-11-25h2-os).
  In other cases the AP sticks in a "Disconnecting" state
  ([Microsoft Q&A: Mobile Hotspot won't work - 1803](https://learn.microsoft.com/en-us/answers/questions/3152818/mobile-hotspot-wont-work-1803))
  or the whole tethering API wedges and `StartTetheringAsync` keeps failing with `WiFiDeviceOff`
  ([argus](https://github.com/nothingness0db/argus)).
- Existing workarounds are registry hacks or scheduled tasks that must be installed per machine —
  e.g. [Mooncyer/AutoHotspot](https://github.com/Mooncyer/AutoHotspot).

> A related but *different* symptom: the client **does** connect and gets an IP, yet nothing
> loads ("Connected, no internet"), because the ICS DNS proxy stopped listening on
> `192.168.137.1:53` while DHCP keeps working — [Fix-Hotspot](https://github.com/Error-code22/Fix-Hotspot),
> [Connectify](https://connectify.me/blog/fix-internet/hotspot-connected-but-no-internet-fix/).
> The client count is **not** zero there, so the zero-client rule below does not apply; that one
> is fixed by restarting the ICS service.

A hotspot that dies mid-session is hard to notice and hard to diagnose: it looks like "the
network is just slow", not "the hotspot service is off".

**Keep-windows-ap-on** turns that into a supervised service: it *watches* the hotspot instead
of trusting one setting, *detects* both failure modes (hotspot off, and "on but zero clients" —
the state that usually precedes the drop), *repairs* the problem by escalating from a soft
re-start to a full adapter-level reset, and *reports* everything in an in-app log panel and a
rolling log file.

Because it polls and reacts, it does not depend on a specific Windows build exposing the
"power saving" toggle, and it still works when that toggle is already off but the hotspot dies
anyway (driver resets, sleep, stale Wi-Fi Direct adapters).

---

## 2. How to use it

1. Open **Releases** and download `keep-windows-ap-on.exe`:
   <https://github.com/selcarpa/Keep-windows-ap-on/releases>
2. Double-click it and accept the UAC prompt (administrator rights are only needed for the
   reset routine).
3. Check that the window shows the right things:
   - the **status bar** reads *Hotspot: On* (or *Off* if you have not turned it on yet) with
     your **SSID** and the **client count** of the devices attached to it;
   - the **log panel** below fills up with the periodic check messages, with no errors;
   - an **orange Wi-Fi icon** appears in the notification area;
   - the **buttons and settings** are there: *Check now*, *Reset now*, *Start/Pause keep-alive*,
     *Restart as admin*, check interval 5–600 s, zero-client threshold 1–100 checks.
4. That is it. Close the window and the app keeps running in the tray; use the tray menu →
   **Exit** to quit.

If the hotspot is off, turn it on in **Settings → Network & internet → Mobile hotspot** — the
app will notice on its next check and keep it alive from then on.

The UI, tray menu and log text are available in **English** and **中文**; the first launch
follows the Windows display language and can be changed under **Settings → Language**.

---

## 3. How does it work?

The hotspot is a public API, so a program can do exactly what the Settings app does — ask for
the state and switch it on:
[`NetworkOperatorTetheringManager`](https://learn.microsoft.com/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager)
gives `TetheringOperationalState()` (`On` / `Off`), `ClientCount()` and `StartTetheringAsync()`.
No UI automation, no scripting — just query and start.

**The keep-alive loop** runs on a background thread, every *N* seconds (default 20):

1. **Poll** the hotspot state and the number of connected clients.
2. If it is **off** → **start** it again (retry every 2 s).
3. If it is **on but zero clients** → that is the signature of a **wedged hotspot**: the API
   still says `On`, but the access point no longer works, so no device can associate and the
   client count stays at 0. Count it; after N consecutive checks (default 5) run a **full
   reset**, which is usually the only way out — the Settings app cannot recover from this,
   and people end up rebooting the PC.
4. If a client connects → the counter goes back to zero.

The full reset escalates to the driver level (2 s per step, retrying until it succeeds):
stop the hotspot → remove the Wi-Fi Direct virtual adapters → `pnputil /scan-devices` to
re-enumerate the hardware → start the hotspot again. Removing those adapters needs
administrator rights, which is why the app elevates itself on startup (`ShellExecuteW` +
`runas`); if the user declines, monitoring and logging still work and a **Restart as admin**
button is offered.

Everything the app does is written to a rolling log file (`keep-windows-ap-on.log` and
`keep-windows-ap-on.state`, in the first writable of `%PROGRAMDATA%`, `%LOCALAPPDATA%` or
`%TEMP%`) and shown in the log panel.

---

## 4. Project structure and build

```
src/
├── main.rs             entry point: language → elevation check → GPUI window
├── i18n.rs             English / 中文 strings, detection and switching
├── core.rs             hotspot queries, reset routine, keep-alive logic, logging, state
├── monitor.rs          background monitor thread + command channel
├── ui.rs               GPUI view: status bar, buttons, settings, log panel
├── tray.rs             notification-area icon, context menu, show/hide
├── elevate.rs          privilege check and UAC self-restart
├── device.rs           Wi-Fi Direct virtual adapter enumeration / removal / rescan
└── hotspot_client.rs   alternative client-count detection (WLAN API, netsh)
```

**Build:**

```bash
cargo build --release
```

The binary lands in `target\release\keep-windows-ap-on.exe`. Requirements: Windows 10 or newer,
administrator rights (only for the reset routine — the app requests them itself), Rust 1.96 or
newer to build.

> `vendor/gpui` is a local copy of `gpui 0.3.0` that replaces the unstable
> `std::mem::DropGuard` with an equivalent hand-written guard (`GpuiBorrowGuard`); the
> `[patch.crates-io]` entry points to it until the Rust toolchain supports `DropGuard`.

---

## License

See the repository for license information.

---

**中文说明：** 本文件是英文版主 README。中文版见 [README.zh-CN.md](README.zh-CN.md)。
