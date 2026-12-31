//! 管理员权限相关：查询当前是否已提权、以 UAC 方式重新拉起自身。
//!
//! 重置流程需要卸载 Wi-Fi Direct 虚拟网卡，必须以管理员身份运行。
//! 本模块提供两种提权方式：
//!
//! - 启动时提权：应用启动发现未提权时，用 `ShellExecuteW` + `runas` 动词
//!   以管理员身份重新启动自己，原进程随即退出。
//! - 运行中提权：界面上的「以管理员身份重启」按钮调用同一套逻辑。

use windows::core::HSTRING;
use windows::Win32::Foundation::{GetLastError, ERROR_CANCELLED};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// `ShellExecuteW` 自身无法执行时的错误码（windows crate 未导出该常量）
const ERROR_SHELLEXECUTE_FAILED: u32 = 1155;

/// 当前进程是否以管理员身份运行
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = windows::Win32::Foundation::HANDLE(std::ptr::null_mut());
        let opened = windows::Win32::System::Threading::OpenProcessToken(
            windows::Win32::System::Threading::GetCurrentProcess(),
            windows::Win32::Security::TOKEN_QUERY,
            &mut token,
        );
        if opened.is_err() || token.0.is_null() {
            return false;
        }

        let mut elev: windows::Win32::Security::TOKEN_ELEVATION = std::mem::zeroed();
        let mut needed = 0u32;

        let ok = windows::Win32::Security::GetTokenInformation(
            token,
            windows::Win32::Security::TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<windows::Win32::Security::TOKEN_ELEVATION>() as u32,
            &mut needed,
        );
        let _ = windows::Win32::Foundation::CloseHandle(token).ok();

        ok.is_ok() && elev.TokenIsElevated != 0
    }
}

/// 提权操作的结果
#[derive(Debug)]
pub enum ElevateOutcome {
    /// 提权后的新实例已启动，调用方应退出当前进程
    Started,
    /// 用户在 UAC 提示中选择了「否」
    Cancelled,
    /// 提权失败
    Failed(String),
}

/// 以管理员身份重新启动当前程序。
///
/// 使用 `ShellExecuteW` 的 `runas` 动词触发 UAC 提示。
/// 原始命令行参数会一并传递给新实例（`--no-elevate` 除外）。
pub fn relaunch_elevated() -> ElevateOutcome {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            return ElevateOutcome::Failed(if crate::i18n::is_zh() {
                format!("无法获取程序路径: {e}")
            } else {
                format!("Failed to get executable path: {e}")
            })
        }
    };

    // 透传原始参数，但排除 `--no-elevate`，避免提权循环。
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != NO_ELEVATE_FLAG)
        .collect();
    let params = args.join(" ");

    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    let verb = HSTRING::from("runas");
    let file = HSTRING::from(exe.to_string_lossy().as_ref());
    let params_h = HSTRING::from(params.as_str());
    let dir_h = HSTRING::from(cwd.as_str());

    unsafe {
        let instance = ShellExecuteW(
            None,
            &verb,
            &file,
            &params_h,
            &dir_h,
            SW_SHOWNORMAL,
        );

        // 返回值小于 32 表示失败，此时应检查 GetLastError。
        if (instance.0 as isize) >= 32 {
            return ElevateOutcome::Started;
        }

        let code = GetLastError().0;
        if code == ERROR_CANCELLED.0 {
            ElevateOutcome::Cancelled
        } else if code == ERROR_SHELLEXECUTE_FAILED {
            ElevateOutcome::Failed(if crate::i18n::is_zh() {
                format!("ShellExecuteW 执行失败 ({code})")
            } else {
                format!("ShellExecuteW call failed ({code})")
            })
        } else {
            ElevateOutcome::Failed(if crate::i18n::is_zh() {
                format!("ShellExecuteW 失败，错误码 {code}")
            } else {
                format!("ShellExecuteW failed with error code {code}")
            })
        }
    }
}

/// 启动参数：跳过启动时提权，以普通权限运行（用于调试界面）
pub const NO_ELEVATE_FLAG: &str = "--no-elevate";
