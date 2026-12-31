//! Windows 系统托盘（通知区域）支持。
//!
//! 这里直接调用 Win32 API，不引入额外依赖：
//!
//! 1. 创建一个隐藏的顶层窗口，作为托盘宿主，用来接收通知区域的回调消息；
//! 2. 用 `Shell_NotifyIconW` 把图标放进通知区域；
//! 3. 右键图标弹出菜单（显示主界面 / 暂停或启动保活 / 退出）。
//!
//! 菜单命令不在窗口过程里直接操作 GPUI——GPUI 的 `App` 内部是 `RefCell`，
//! 在消息分发期间借用会 panic。命令通过通道交给界面线程的定时器处理。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM, FALSE, TRUE,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    EnumWindows, GetCursorPos, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    LoadIconW, PostMessageW, RegisterClassW, SetForegroundWindow, ShowWindow, TrackPopupMenu,
    HMENU, IDI_APPLICATION, ICONINFO, MF_SEPARATOR, MF_STRING, SW_HIDE, SW_RESTORE, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

/// 托盘图标回调消息
const WM_TRAY: u32 = WM_APP + 1;
/// 通知区域中我们这个图标的 ID
const TRAY_ICON_ID: u32 = 1;

/// 菜单项 ID
const MENU_SHOW: u32 = 1001;
const MENU_TOGGLE: u32 = 1002;
const MENU_QUIT: u32 = 1003;

/// 托盘菜单要执行的动作
#[derive(Debug, Clone, Copy)]
pub enum TrayCommand {
    /// 显示并激活主窗口
    Show,
    /// 把主窗口收回托盘（隐藏）
    Hide,
    /// 切换自动保活的开关状态
    ToggleRunning,
    /// 退出程序
    Quit,
}

/// 托盘宿主窗口类名（进程内唯一即可）
const CLASS_NAME: PCWSTR = w!("KeepWindowsApOnTrayWindow");

/// 菜单命令的发送端
static SENDER: OnceLock<Sender<TrayCommand>> = OnceLock::new();
/// 托盘宿主窗口（HWND 不是 Send，用 usize 存放）
static TRAY_WINDOW: OnceLock<usize> = OnceLock::new();
/// 主窗口句柄（找到后缓存）
static MAIN_WINDOW: OnceLock<Mutex<Option<usize>>> = OnceLock::new();
/// 保活是否处于运行中（决定菜单项文案）
static RUNNING: AtomicBool = AtomicBool::new(true);
/// 托盘图标是否成功添加
static TRAY_READY: AtomicBool = AtomicBool::new(false);
/// 双击的第一下点击时，主窗口是否处于可见状态
static CLICK_WAS_VISIBLE: AtomicBool = AtomicBool::new(false);
/// 是否要忽略下一次单击（双击的第二下）
static SUPPRESS_NEXT_CLICK: AtomicBool = AtomicBool::new(false);
fn main_window_slot() -> &'static Mutex<Option<usize>> {
    MAIN_WINDOW.get_or_init(|| Mutex::new(None))
}

fn send(cmd: TrayCommand) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.send(cmd);
    }
}

// ---------------------------------------------------------------------------
// 对外接口
// ---------------------------------------------------------------------------

/// 初始化系统托盘。必须在主线程调用。
///
/// `sender` 用于把托盘菜单命令送回界面线程处理。
pub fn init(sender: Sender<TrayCommand>) -> Result<(), String> {
    if SENDER.set(sender).is_err() {
        return Err(crate::i18n::s(
            "托盘已经初始化过了",
            "The tray is already initialized",
        )
        .to_string());
    }

    unsafe {
        let module = GetModuleHandleW(PCWSTR::null())
            .map_err(|e| {
                if crate::i18n::is_zh() {
                    format!("获取模块句柄失败: {e}")
                } else {
                    format!("Failed to get module handle: {e}")
                }
            })?;
        let instance = HINSTANCE(module.0);

        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        // 类可能已经注册过（例如重复调用），忽略失败即可
        let _ = RegisterClassW(&class);

        let hwnd = CreateWindowExW(
            Default::default(),
            CLASS_NAME,
            w!("Keep-windows-ap-on tray"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| {
            if crate::i18n::is_zh() {
                format!("创建托盘宿主窗口失败: {e}")
            } else {
                format!("Failed to create tray host window: {e}")
            }
        })?;
        let _ = TRAY_WINDOW.set(hwnd.0 as usize);

        let icon = load_icon();
        let data = notify_data(hwnd, icon, &tooltip_for(RUNNING.load(Ordering::Relaxed)));
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            let code = GetLastError().0;
            // 错误码 5（拒绝访问）通常意味着当前进程的完整性级别低于
            // 桌面外壳（explorer），被 UIPI 拦下了。
            let hint = if code == 5 {
                crate::i18n::s(
                    "：当前进程权限低于桌面外壳，请以管理员身份运行",
                    ": the process runs at a lower integrity level than the desktop shell; run as administrator",
                )
            } else {
                ""
            };
            return Err(if crate::i18n::is_zh() {
                format!("添加托盘图标失败（错误码 {code}）{hint}")
            } else {
                format!("Failed to add tray icon (error code {code}){hint}")
            });
        }
        TRAY_READY.store(true, Ordering::Relaxed);
    }

    Ok(())
}

/// 托盘是否可用（图标是否已成功添加到通知区域）
pub fn available() -> bool {
    TRAY_READY.load(Ordering::Relaxed)
}

/// 更新托盘图标的提示文字（鼠标悬停时显示）
pub fn update_tooltip(text: &str) {
    let Some(hwnd) = TRAY_WINDOW.get() else {
        return;
    };
    unsafe {
        let hwnd = HWND(*hwnd as *mut std::ffi::c_void);
        let mut data = notify_data(hwnd, Default::default(), text);
        data.uFlags = NIF_TIP;
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

/// 按当前语言与保活状态生成托盘提示文字
pub fn tooltip_for(running: bool) -> String {
    let state = if running {
        crate::i18n::s("保活中", "Running")
    } else {
        crate::i18n::s("已暂停", "Paused")
    };
    format!("{} - {}", crate::i18n::APP_NAME, state)
}

/// 记录保活状态，供托盘菜单决定「暂停保活 / 启动保活」的文案
pub fn set_running(running: bool) {
    RUNNING.store(running, Ordering::Relaxed);
}

/// 移除托盘图标（退出前调用）
pub fn shutdown() {
    let Some(hwnd) = TRAY_WINDOW.get() else {
        return;
    };
    unsafe {
        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(*hwnd as *mut std::ffi::c_void),
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

/// 显示主窗口并把它带到前台
pub fn show_main_window() {
    if let Some(hwnd) = find_main_window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// 隐藏主窗口（用户点击关闭按钮时改为收进托盘）
pub fn hide_main_window() {
    match find_main_window() {
        Some(hwnd) => unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            log::info!(
                "{}",
                crate::i18n::s("主窗口已收进托盘", "Main window hidden to tray")
            );
        },
        None => log::warn!(
            "{}",
            crate::i18n::s(
                "隐藏主窗口失败：没有找到主窗口",
                "Failed to hide main window: main window not found"
            )
        ),
    }
}

/// 主窗口当前是否可见
pub fn main_window_visible() -> bool {
    find_main_window()
        .map(|h| unsafe { IsWindowVisible(h).as_bool() })
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// 查找主窗口
// ---------------------------------------------------------------------------

/// 在本进程的所有顶层窗口里找出主窗口（可见、有标题）。
fn find_main_window() -> Option<HWND> {
    // 已经缓存过就直接用
    if let Some(cached) = *main_window_slot().lock().unwrap_or_else(|e| e.into_inner()) {
        return Some(HWND(cached as *mut std::ffi::c_void));
    }

    let mut found: Option<usize> = None;
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut found as *mut Option<usize>) as isize),
        );
    }
    if let Some(hwnd) = found {
        *main_window_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(hwnd);
        return Some(HWND(hwnd as *mut std::ffi::c_void));
    }
    None
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let slot = lparam.0 as *mut Option<usize>;
    if slot.is_null() {
        return TRUE;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != GetCurrentProcessId() {
        return TRUE;
    }
    // 托盘宿主窗口不可见，排除
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    let mut buf = [0u16; 256];
    let len = GetWindowTextW(hwnd, &mut buf);
    if len > 0 {
        *slot = Some(hwnd.0 as usize);
        return FALSE; // 找到即停止枚举
    }
    TRUE
}

// ---------------------------------------------------------------------------
// 窗口过程与菜单
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam.0 as u32) & 0xFFFF;
            match event {
                WM_RBUTTONUP => show_context_menu(hwnd),
                WM_LBUTTONUP => {
                    // 双击的第二下要忽略，否则刚收回托盘又被立刻弹出来
                    if SUPPRESS_NEXT_CLICK.swap(false, Ordering::Relaxed) {
                        return LRESULT(0);
                    }
                    // 单击：窗口藏着的时候把它显示出来
                    let visible = main_window_visible();
                    CLICK_WAS_VISIBLE.store(visible, Ordering::Relaxed);
                    if !visible {
                        send(TrayCommand::Show);
                    }
                }
                WM_LBUTTONDBLCLK => {
                    // 双击：把主窗口收回托盘（原本就藏着则显示出来）
                    if CLICK_WAS_VISIBLE.load(Ordering::Relaxed) {
                        send(TrayCommand::Hide);
                    } else {
                        send(TrayCommand::Show);
                    }
                    SUPPRESS_NEXT_CLICK.store(true, Ordering::Relaxed);
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 构建托盘右键菜单
unsafe fn build_context_menu() -> Option<HMENU> {
    let menu = CreatePopupMenu().ok()?;

    // 动态文案必须自己补上 NUL 结尾，否则 AppendMenuW 会一路读到越界内存，
    // 菜单里就会出现乱码。
    let running = RUNNING.load(Ordering::Relaxed);
    let show_label = wide_with_nul(crate::i18n::s("显示主界面", "Show main window"));
    let toggle_label = wide_with_nul(crate::i18n::s(
        if running { "暂停保活" } else { "启动保活" },
        if running {
            "Pause keep-alive"
        } else {
            "Start keep-alive"
        },
    ));
    let quit_label = wide_with_nul(crate::i18n::s("退出", "Exit"));

    let _ = AppendMenuW(
        menu,
        MF_STRING,
        MENU_SHOW as usize,
        PCWSTR(show_label.as_ptr()),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        MENU_TOGGLE as usize,
        PCWSTR(toggle_label.as_ptr()),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        MENU_QUIT as usize,
        PCWSTR(quit_label.as_ptr()),
    );
    Some(menu)
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Some(menu) = build_context_menu() else {
        return;
    };

    let mut pos = POINT::default();
    let _ = GetCursorPos(&mut pos);

    // 先把自身置为前台，否则菜单在点击外部后不会自动消失
    let _ = SetForegroundWindow(hwnd);

    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pos.x,
        pos.y,
        None,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
    // 菜单关闭后通知窗口，避免系统认为窗口失去激活状态
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));

    match cmd.0 as u32 {
        MENU_SHOW => send(TrayCommand::Show),
        MENU_TOGGLE => send(TrayCommand::ToggleRunning),
        MENU_QUIT => send(TrayCommand::Quit),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 图标
// ---------------------------------------------------------------------------

/// 构造通知区域图标的数据
unsafe fn notify_data(
    hwnd: HWND,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    tip: &str,
) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        szTip: encode(tip),
        ..Default::default()
    }
}

/// 加载托盘图标：优先用程序自己画的图标，失败则回退到系统默认应用图标。
unsafe fn load_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    match draw_icon() {
        Some(icon) => icon,
        None => {
            log::warn!(
                "{}",
                crate::i18n::s(
                    "托盘图标绘制失败，改用系统默认图标",
                    "Failed to draw the tray icon; using the system default icon"
                )
            );
            LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
        }
    }
}

/// 用像素运算画一个 32×32 的托盘图标：橙色圆角方块 + 白色 Wi-Fi 波纹。
///
/// 直接往 32bpp 的 DIB 里写像素，避免依赖 GDI 的绘图 API。两个要点：
///
/// 1. `CreateIconIndirect` 还要求提供一张 1bpp 的 AND 掩码，缺了它会直接失败；
/// 2. 颜色位图保持完全不透明，透明度完全交给 AND 掩码，
///    这样不依赖系统对 32bpp 图标 alpha 通道的解释方式。
unsafe fn draw_icon() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    const SIZE: i32 = 32;
    const SS: i32 = 4; // 每个像素的超采样边长，用来抗锯齿

    let screen = GetDC(None);
    let mem = CreateCompatibleDC(Some(screen));
    let _ = ReleaseDC(None, screen);
    if mem.is_invalid() {
        return None;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // 负数表示像素自上而下排列
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
    let color = match CreateDIBSection(
        Some(mem),
        &bmi as *const BITMAPINFO,
        DIB_RGB_COLORS,
        &mut bits,
        None,
        0,
    ) {
        Ok(h) => h,
        Err(e) => {
            log::warn!(
                "{}",
                crate::tr_fmt!(
                    "托盘图标：CreateDIBSection 失败 {}",
                    "Tray icon: CreateDIBSection failed: {}",
                    e
                )
            );
            let _ = DeleteDC(mem);
            return None;
        }
    };

    if bits.is_null() {
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteDC(mem);
        return None;
    }

    // 1bpp 的 AND 掩码：位为 1 表示该处透明
    let mask_stride = ((SIZE as usize + 31) / 32) * 4;
    let mut mask_bits = vec![0u8; mask_stride * SIZE as usize];

    let pixels = bits as *mut u32;
    let total = (SS * SS) as f32;
    for py in 0..SIZE {
        for px in 0..SIZE {
            let (mut hit_bg, mut hit_fg) = (0u32, 0u32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    if !inside_rounded_rect(x, y, SIZE as f32) {
                        continue;
                    }
                    hit_bg += 1;
                    if inside_wifi(x, y, SIZE as f32) {
                        hit_fg += 1;
                    }
                }
            }

            let a = hit_bg as f32 / total; // 背景覆盖率
            let f = hit_fg as f32 / total; // 前景（白色波纹）覆盖率

            // 颜色：橙色底 + 白色波纹，前景按覆盖率与背景混合
            let t = if a > 0.0 { (f / a).min(1.0) } else { 0.0 };
            let r = 210.0 + (255.0 - 210.0) * t;
            let g = 153.0 + (255.0 - 153.0) * t;
            let b = 34.0 + (255.0 - 34.0) * t;

            // 颜色位图保持完全不透明，透明度完全交给下面的 AND 掩码，
            // 这样不依赖系统对 32bpp 图标 alpha 通道的解释方式。
            *pixels.add((py * SIZE + px) as usize) = pack_bgra(b, g, r, 255.0);

            if a < 0.5 {
                let bit = px as usize % 8;
                mask_bits[py as usize * mask_stride + px as usize / 8] |= 0x80 >> bit;
            }
        }
    }

    let mask = CreateBitmap(
        SIZE,
        SIZE,
        1,
        1,
        Some(mask_bits.as_ptr() as *const core::ffi::c_void),
    );
    if mask.is_invalid() {
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteDC(mem);
        return None;
    }

    let icon_info = ICONINFO {
        fIcon: TRUE,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let icon = match CreateIconIndirect(&icon_info) {
        Ok(i) => i,
        Err(e) => {
            log::warn!(
                "{}",
                crate::tr_fmt!(
                    "托盘图标：CreateIconIndirect 失败 {}",
                    "Tray icon: CreateIconIndirect failed: {}",
                    e
                )
            );
            let _ = DeleteObject(HGDIOBJ(mask.0));
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteDC(mem);
            return None;
        }
    };

    // 图标已经复制了位图内容，可以释放临时资源
    let _ = DeleteObject(HGDIOBJ(mask.0));
    let _ = DeleteObject(HGDIOBJ(color.0));
    let _ = DeleteDC(mem);
    Some(icon)
}

/// 判断点是否落在圆角方块内
fn inside_rounded_rect(x: f32, y: f32, size: f32) -> bool {
    let radius = size * 0.22;
    if !(x >= 0.0 && y >= 0.0 && x < size && y < size) {
        return false;
    }
    // 到“内部矩形”的距离：只有落在四个角上时才会大于 0
    let dx = (radius - x).max(x - (size - radius)).max(0.0);
    let dy = (radius - y).max(y - (size - radius)).max(0.0);
    dx * dx + dy * dy <= radius * radius
}

/// 判断点是否落在 Wi-Fi 波纹（同心弧 + 圆点）上
fn inside_wifi(x: f32, y: f32, size: f32) -> bool {
    let cx = size / 2.0;
    let cy = size * 0.80;
    let thickness = size * 0.085;

    let dx = x - cx;
    let dy = y - cy;
    let dist = (dx * dx + dy * dy).sqrt();

    // 圆点
    if dist <= size * 0.075 {
        return true;
    }
    // 只画上半圆弧
    if dy > 0.0 {
        return false;
    }
    for radius in [0.52f32, 0.36, 0.20] {
        let r = size * radius;
        if dist >= r - thickness / 2.0 && dist <= r + thickness / 2.0 {
            return true;
        }
    }
    false
}

/// 把四个 0–255 的通道打包成 BGRA 像素
fn pack_bgra(b: f32, g: f32, r: f32, a: f32) -> u32 {
    let cl = |v: f32| (v.clamp(0.0, 255.0) + 0.5) as u32;
    cl(b) | (cl(g) << 8) | (cl(r) << 16) | (cl(a) << 24)
}

// ---------------------------------------------------------------------------
// 工具
// ---------------------------------------------------------------------------

/// 把字符串转成以 NUL 结尾的 UTF-16 数组（定长 128，匹配 NOTIFYICONDATAW.szTip）
fn encode(text: &str) -> [u16; 128] {
    let mut buf = [0u16; 128];
    for (i, ch) in text.encode_utf16().take(127).enumerate() {
        buf[i] = ch;
    }
    buf
}

/// 把字符串转成以 NUL 结尾的 UTF-16 序列（供需要运行时拼接的 Win32 文本使用）
fn wide_with_nul(text: &str) -> Vec<u16> {
    let mut buf: Vec<u16> = text.encode_utf16().collect();
    buf.push(0);
    buf
}

