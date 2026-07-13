use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE(std::ptr::null_mut());
        let opened = OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token);
        if opened.is_err() || token.0.is_null() {
            return false;
        }

        let mut elev: TOKEN_ELEVATION = std::mem::zeroed();
        let mut needed = 0u32;

        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut needed,
        );
        let _ = windows::Win32::Foundation::CloseHandle(token).ok();

        ok.is_ok() && elev.TokenIsElevated != 0
    }
}

/// 用于在 CLI 命令中产生清晰的错误输出
pub struct NotElevated;

pub fn ensure_elevated() -> Result<(), NotElevated> {
    if is_elevated() {
        Ok(())
    } else {
        Err(NotElevated)
    }
}
