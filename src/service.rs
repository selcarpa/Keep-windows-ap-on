use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    ENUM_SERVICE_TYPE, LPSERVICE_MAIN_FUNCTIONW, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE,
    SERVICE_TABLE_ENTRYW,
};

use crate::Config;

const SERVICE_NAME: &str = "AutoWifiFix";
const SERVICE_DISPLAY_NAME: &str = "Auto-WiFi Hotspot Fixer";

const SERVICE_START_PENDING: u32 = 2;
const SERVICE_RUNNING: u32 = 4;
const SERVICE_STOP_PENDING: u32 = 3;
const SERVICE_STOPPED: u32 = 1;

const SERVICE_ACCEPT_STOP: u32 = 1;
const SERVICE_ACCEPT_SHUTDOWN: u32 = 4;

const SERVICE_CONTROL_STOP: u32 = 1;
const SERVICE_CONTROL_INTERROGATE: u32 = 4;
const SERVICE_CONTROL_SHUTDOWN: u32 = 5;

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static mut SERVICE_STATUS_HANDLE: Option<windows::Win32::System::Services::SERVICE_STATUS_HANDLE> =
    None;
static mut INTERVAL_SECS: u64 = 20;
static mut ZERO_CLIENT_THRESHOLD: u32 = 5;

fn report_status(state: u32, controls: u32, checkpoint: u32, wait_hint: u32) {
    unsafe {
        let Some(handle) = SERVICE_STATUS_HANDLE else {
            return;
        };
        let status = SERVICE_STATUS {
            dwServiceType: ENUM_SERVICE_TYPE(0x10),
            dwCurrentState: SERVICE_STATUS_CURRENT_STATE(state),
            dwControlsAccepted: controls,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: checkpoint,
            dwWaitHint: wait_hint,
        };
        let _ = SetServiceStatus(handle, &status);
    }
}

unsafe extern "system" fn handler(
    dwcontrol: u32,
    _dweventtype: u32,
    _lpeventdata: *mut core::ffi::c_void,
    _lpcontext: *mut core::ffi::c_void,
) -> u32 {
    match dwcontrol {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP_REQUESTED.store(true, Ordering::SeqCst);
            report_status(SERVICE_STOP_PENDING, 0, 1, 5000);
        }
        SERVICE_CONTROL_INTERROGATE => {
            report_status(
                SERVICE_RUNNING,
                SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
                0,
                0,
            );
        }
        _ => {}
    }
    0
}

fn install_handler() {
    let wide = HSTRING::from(SERVICE_NAME);
    let result = unsafe {
        RegisterServiceCtrlHandlerExW(PCWSTR::from_raw(wide.as_ptr()), Some(handler), None)
    };
    match result {
        Ok(handle) => unsafe {
            SERVICE_STATUS_HANDLE = Some(handle);
        },
        Err(e) => log::error!("RegisterServiceCtrlHandlerExW 失败: {:?}", e),
    }
}

#[allow(dead_code)]
pub fn is_stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::SeqCst)
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    log::info!("ServiceMain 进入 ({})", SERVICE_DISPLAY_NAME);

    install_handler();

    report_status(SERVICE_START_PENDING, 0, 1, 1000);

    thread::spawn(|| {
        report_status(
            SERVICE_RUNNING,
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            0,
            0,
        );
        log::info!("ServiceMain: 工作线程启动");
        run_daemon_work();
        log::info!("ServiceMain: 工作线程结束");

        STOP_REQUESTED.store(false, Ordering::SeqCst);
        report_status(SERVICE_STOPPED, 0, 0, 0);
        log::warn!("服务已停止 ({})", SERVICE_DISPLAY_NAME);
    });
}

fn run_daemon_work() {
    let count = crate::PersistentState::load_or_default().reset_count;
    let (interval_secs, threshold) = unsafe { (INTERVAL_SECS, ZERO_CLIENT_THRESHOLD) };
    log::warn!(
        "auto-wifi 服务运行中 (总计已重置 {} 次, 间隔={}s, 阈值={})",
        count,
        interval_secs,
        threshold
    );

    let mut state = crate::PersistentState::load_or_default();
    let mut zero_client_count: u32 = 0;
    let mut iteration: u64 = 0;

    loop {
        if STOP_REQUESTED.load(Ordering::SeqCst) {
            log::warn!("收到停止请求，退出守护循环");
            break;
        }
        iteration += 1;
        log::info!("#{} 检查热点状态", iteration);

        crate::do_check(&mut state, &mut zero_client_count, threshold);

        for _ in 0..interval_secs {
            if STOP_REQUESTED.load(Ordering::SeqCst) {
                return;
            }
            thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

pub fn run_service(cfg: &Config) -> windows::core::Result<()> {
    let _ = crate::init_logger();

    unsafe {
        INTERVAL_SECS = cfg.check_interval_secs;
        ZERO_CLIENT_THRESHOLD = cfg.zero_client_threshold;
    }

    let wide = HSTRING::from(SERVICE_NAME);
    let entry = SERVICE_TABLE_ENTRYW {
        lpServiceName: PWSTR::from_raw(wide.as_ptr() as *mut u16),
        lpServiceProc: LPSERVICE_MAIN_FUNCTIONW::Some(service_main),
    };

    unsafe {
        StartServiceCtrlDispatcherW(&entry).map_err(|e| {
            eprintln!("StartServiceCtrlDispatcherW 失败: {:?}", e);
            e
        })?;
    }

    Ok(())
}
