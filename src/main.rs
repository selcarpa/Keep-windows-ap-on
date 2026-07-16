mod device;
mod elevate;
mod eventlog;
mod service;

use std::env;
use std::fs::{create_dir_all, read_to_string, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use chrono::Local;
use log::{LevelFilter, Log, Metadata, Record, SetLoggerError};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::NetworkOperatorTetheringManager;
use windows::Networking::NetworkOperators::TetheringOperationalState;

const DEFAULT_CHECK_INTERVAL_SECS: u64 = 20;
const DEFAULT_ZERO_CLIENT_THRESHOLD: u32 = 5;

#[derive(Clone)]
struct Config {
    check_interval_secs: u64,
    zero_client_threshold: u32,
    mode: Mode,
}

#[derive(Clone, PartialEq)]
enum Mode {
    Service,
    Daemon,
    Check,
    Reset,
}

impl Config {
    fn from_args() -> Result<Self, String> {
        let mut cfg = Self {
            check_interval_secs: DEFAULT_CHECK_INTERVAL_SECS,
            zero_client_threshold: DEFAULT_ZERO_CLIENT_THRESHOLD,
            mode: Mode::Daemon,
        };

        let args: Vec<String> = env::args().skip(1).collect();
        if args.iter().any(|a| a == "--help" || a == "-h") {
            print_usage();
            std::process::exit(0);
        }

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--svc" | "--service" => {
                    cfg.mode = Mode::Service;
                }
                "--reset" => {
                    cfg.mode = Mode::Reset;
                }
                "--check" | "--once" => {
                    cfg.mode = Mode::Check;
                }
                "--interval" => {
                    i += 1;
                    let v = args.get(i).ok_or("--interval 缺少值")?;
                    cfg.check_interval_secs = v.parse().map_err(|_| "interval 应为整数")?;
                }
                "--threshold" => {
                    i += 1;
                    let v = args.get(i).ok_or("--threshold 缺少值")?;
                    cfg.zero_client_threshold = v.parse().map_err(|_| "threshold 应为整数")?;
                }
                other => {
                    return Err(format!("未知参数: {}", other));
                }
            }
            i += 1;
        }
        Ok(cfg)
    }
}

fn print_usage() {
    println!(
        "auto-wifi - Windows 热点自动保活\n\
         \n\
         用法:\n  \
           auto-wifi --svc                  作为 Windows 服务运行 (ServiceMain)\n  \
           auto-wifi                        前台守护模式 (循环检测)\n  \
           auto-wifi --check               单次检测后退出\n  \
           auto-wifi --reset               手动触发热点重置后退出\n  \
           auto-wifi --interval <秒>       自定义检测间隔 (默认 20)\n  \
           auto-wifi --threshold <次数>     零客户端触发阈值 (默认 5)\n  \
           auto-wifi --help                显示此帮助\n\
         \n\
         文件:\n  \
           日志: %PROGRAMDATA%\\auto-wifi\\auto-wifi.log\n  \
           状态: %PROGRAMDATA%\\auto-wifi\\auto-wifi.state\n\
         \n\
         需要管理员权限 (用于重置虚拟网卡)。"
    );
}

fn program_dir() -> PathBuf {
    let program_data = env::var("PROGRAMDATA").unwrap_or_else(|_| String::from("C:\\ProgramData"));
    PathBuf::from(&program_data).join("auto-wifi")
}

fn log_file() -> PathBuf {
    program_dir().join("auto-wifi.log")
}

fn state_file() -> PathBuf {
    program_dir().join("auto-wifi.state")
}

pub struct PersistentState {
    pub reset_count: u32,
    pub last_reset: String,
}

impl PersistentState {
    pub fn load_or_default() -> Self {
        let path = state_file();
        let mut state = Self {
            reset_count: 0,
            last_reset: String::new(),
        };
        if let Ok(content) = read_to_string(&path) {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("reset_count=") {
                    state.reset_count = val.parse().unwrap_or(0);
                } else if let Some(val) = line.strip_prefix("last_reset=") {
                    state.last_reset = val.to_string();
                }
            }
        }
        state
    }

    pub fn save(&self) {
        let _ = create_dir_all(&program_dir());
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&state_file())
        {
            let _ = writeln!(file, "reset_count={}", self.reset_count);
            let _ = writeln!(file, "last_reset={}", self.last_reset);
        }
    }
}

struct RollingFileLogger {
    event_log: Option<eventlog::EventLog>,
}

impl RollingFileLogger {
    fn new() -> Self {
        let event_log = unsafe { eventlog::EventLog::open() };
        if event_log.is_none() {
            eprintln!("无法打开 Windows 事件日志源 (需以管理员首次运行注册)");
        }
        Self { event_log }
    }
}

impl Log for RollingFileLogger {
    fn enabled(&self, _metadata: &Metadata) -> bool {
        true
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let msg = format!(
            "{} [{}] {}",
            Local::now().format("%Y-%m-%d %H:%M:%S"),
            record.level(),
            record.args()
        );
        let _ = create_dir_all(&program_dir());
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_file())
        {
            let _ = writeln!(file, "{}", msg);
        }
        println!("{}", msg);
        trim_log();

        if let Some(el) = &self.event_log {
            let text = record.args().to_string();
            match record.level() {
                log::Level::Error => el.error(&text),
                log::Level::Warn => el.warn(&text),
                _ => {}
            }
        }
    }

    fn flush(&self) {}
}

fn trim_log() {
    let path = log_file();
    const MAX_BYTES: u64 = 1024 * 1024;
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_BYTES {
            if let Ok(content) = read_to_string(&path) {
                let bytes = content.as_bytes();
                let half = MAX_BYTES as usize / 2;
                let cut = if half < bytes.len() { half } else { 0 };
                let start = bytes[cut..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|p| cut + p + 1)
                    .unwrap_or(cut);
                if start < bytes.len() {
                    if let Ok(mut file) = OpenOptions::new().write(true).truncate(true).open(&path)
                    {
                        let _ = write!(file, "{}", &content[start..]);
                    }
                }
            }
        }
    }
}

pub fn init_logger() -> Result<(), SetLoggerError> {
    static LOGGER: once_cell::sync::OnceCell<RollingFileLogger> = once_cell::sync::OnceCell::new();
    let logger = LOGGER.get_or_init(RollingFileLogger::new);
    log::set_logger(logger).map(|()| log::set_max_level(LevelFilter::Info))
}

fn try_get_manager() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

fn reset_hotspot(manager: &NetworkOperatorTetheringManager, state: &mut PersistentState) -> bool {
    eventlog::report_critical("==== 开始重置移动热点 ====");

    if let Ok(cfg) = manager.GetCurrentAccessPointConfiguration() {
        if let Ok(ssid) = cfg.Ssid() {
            log::info!("当前 SSID: {}", ssid);
        }
    }
    if let Ok(count) = manager.ClientCount() {
        if let Ok(max) = manager.MaxClientCount() {
            log::info!("当前客户端数: {}/{}", count, max);
        }
    }

    let adapters = device::find_and_log_adapters();

    log::info!("正在停止热点...");
    if let Ok(result) = manager.StopTetheringAsync() {
        if let Ok(status) = result.get() {
            log::info!("已停止热点 (status={:?})", status);
        }
    }
    sleep(Duration::from_secs(1));

    device::uninstall_adapters(&adapters);
    sleep(Duration::from_secs(1));

    device::rescan_hardware();
    sleep(Duration::from_secs(2));

    log::info!("正在启动热点...");
    if let Ok(result) = manager.StartTetheringAsync() {
        if let Ok(status) = result.get() {
            log::info!("StartTetheringAsync 返回: {:?}", status);
        }
    }

    sleep(Duration::from_secs(2));

    let success = if let Ok(actual_state) = manager.TetheringOperationalState() {
        if actual_state == TetheringOperationalState::On {
            log::info!("热点已确认开启");
            true
        } else {
            log::error!("热点启动后状态异常: {:?}", actual_state);
            eventlog::report_critical(&format!("热点启动失败，当前状态: {:?}", actual_state));
            false
        }
    } else {
        log::error!("无法获取热点状态");
        eventlog::report_critical("热点启动失败，无法获取状态");
        false
    };

    state.reset_count += 1;
    state.last_reset = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    state.save();

    eventlog::report_critical(&format!(
        "==== 重置完成 (总计已重置 {} 次, 结果:{}) ====",
        state.reset_count,
        if success { "成功" } else { "失败" }
    ));

    success
}

fn try_start_hotspot_with_retry(manager: &NetworkOperatorTetheringManager, state: &mut PersistentState) -> bool {
    const MAX_RETRIES: u32 = 3;
    const RETRY_DELAY_MS: u64 = 2000;

    for attempt in 1..=MAX_RETRIES {
        log::info!("尝试 #{} 启动热点 (等待 {}ms)...", attempt, RETRY_DELAY_MS);
        sleep(Duration::from_millis(RETRY_DELAY_MS));

        if let Ok(result) = manager.StartTetheringAsync() {
            if let Ok(status) = result.get() {
                log::info!("StartTetheringAsync 返回: {:?}", status);
            }
        }

        if let Ok(actual_state) = manager.TetheringOperationalState() {
            if actual_state == TetheringOperationalState::On {
                log::info!("热点启动成功");
                return true;
            }
            log::warn!("尝试 #{} 启动失败，当前状态: {:?}", attempt, actual_state);
        } else {
            log::warn!("尝试 #{} 无法获取热点状态", attempt);
        }

        if attempt < MAX_RETRIES {
            log::info!("等待 {}ms 后重试...", RETRY_DELAY_MS);
        }
    }

    log::warn!("连续 {} 次启动失败，执行完整重置流程", MAX_RETRIES);
    reset_hotspot(manager, state);
    false
}

pub fn do_check(state: &mut PersistentState, zero_client_count: &mut u32, threshold: u32) {
    let manager = try_get_manager();
    if let Some(ref mgr) = manager {
        match mgr.TetheringOperationalState() {
            Ok(TetheringOperationalState::On) => {
                let count = mgr.ClientCount().unwrap_or(0);
                let max = mgr.MaxClientCount().unwrap_or(0);

                if count == 0 {
                    log::warn!("热点已开启但客户端数为0，状态可能不可靠",);
                    *zero_client_count += 1;
                    if *zero_client_count >= threshold {
                        log::warn!("连续 {} 次客户端为0，触发重置", threshold);
                        reset_hotspot(mgr, state);
                        *zero_client_count = 0;
                    }
                } else {
                    log::info!("热点已开启 | 客户端数: {}/{}", count, max);
                    *zero_client_count = 0;
                }
            }
            Ok(TetheringOperationalState::InTransition) => {
                log::warn!("热点正在切换状态中，等待下一轮检查");
            }
            Ok(TetheringOperationalState::Off) | Ok(TetheringOperationalState::Unknown) => {
                log::info!("热点未开启，正在开启...");
                try_start_hotspot_with_retry(mgr, state);
            }
            Ok(state) => {
                log::warn!("未知热点状态: {:?}", state);
            }
            Err(e) => {
                log::error!("获取热点状态失败: {:?}", e);
            }
        }
    } else {
        log::error!("无法获取 InternetConnectionProfile");
    }
}

fn run_once_check(_cfg: &Config) -> windows::core::Result<()> {
    let _ = init_logger();
    if let Err(_) = elevate::ensure_elevated() {
        log::error!("权限不足，需要以管理员身份运行");
        return Err(windows::core::Error::from(windows::core::HRESULT(
            0x80070005u32 as i32,
        )));
    }
    log::info!("单次检查模式");

    let mut state = PersistentState::load_or_default();
    let manager = try_get_manager();

    if let Some(ref mgr) = manager {
        match mgr.TetheringOperationalState() {
            Ok(TetheringOperationalState::On) => {
                let count = mgr.ClientCount().unwrap_or(0);
                let max = mgr.MaxClientCount().unwrap_or(0);
                if count == 0 {
                    eventlog::report_critical("单次检测: 客户端为0，立即触发重置");
                    reset_hotspot(mgr, &mut state);
                } else {
                    log::info!("热点已开启 | 客户端数: {}/{}", count, max);
                }
            }
            Ok(TetheringOperationalState::InTransition) => {
                log::warn!("热点正在切换状态中");
            }
            Ok(TetheringOperationalState::Off) | Ok(TetheringOperationalState::Unknown) => {
                log::info!("热点未开启，正在开启...");
                try_start_hotspot_with_retry(mgr, &mut state);
            }
            Ok(state) => {
                log::warn!("未知热点状态: {:?}", state);
            }
            Err(e) => {
                log::error!("获取热点状态失败: {:?}", e);
            }
        }
    } else {
        log::error!("无法获取 InternetConnectionProfile");
    }
    Ok(())
}

fn run_once_reset() -> windows::core::Result<()> {
    let _ = init_logger();
    if let Err(_) = elevate::ensure_elevated() {
        log::error!("权限不足，需要以管理员身份运行");
        return Err(windows::core::Error::from(windows::core::HRESULT(
            0x80070005u32 as i32,
        )));
    }
    log::info!("手动重置模式");

    let mut state = PersistentState::load_or_default();
    let manager = try_get_manager();
    if let Some(ref mgr) = manager {
        reset_hotspot(mgr, &mut state);
    } else {
        log::error!("无法获取热点管理器");
        return Err(windows::core::Error::from(windows::core::HRESULT(
            0x80004005u32 as i32,
        )));
    }
    Ok(())
}

fn run_foreground_daemon(cfg: &Config) {
    let _ = init_logger();
    log::warn!(
        "auto-wifi 前台守护启动 (总计已重置 {} 次)",
        PersistentState::load_or_default().reset_count
    );

    let mut state = PersistentState::load_or_default();
    let mut zero_client_count: u32 = 0;
    let mut iteration: u64 = 0;

    loop {
        iteration += 1;
        log::info!("#{} 检查热点状态", iteration);

        do_check(
            &mut state,
            &mut zero_client_count,
            cfg.zero_client_threshold,
        );

        sleep(Duration::from_secs(cfg.check_interval_secs));
    }
}

fn main() -> ExitCode {
    let cfg = match Config::from_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("参数错误: {}", e);
            print_usage();
            return ExitCode::from(2);
        }
    };

    match cfg.mode {
        Mode::Service => {
            if let Err(e) = service::run_service(&cfg) {
                eprintln!("服务启动失败: {:?}", e);
                return ExitCode::FAILURE;
            }
        }
        Mode::Reset => {
            if let Err(e) = run_once_reset() {
                eprintln!("重置失败: {:?}", e);
                return ExitCode::FAILURE;
            }
        }
        Mode::Check => {
            if let Err(e) = run_once_check(&cfg) {
                eprintln!("检查失败: {:?}", e);
                return ExitCode::FAILURE;
            }
        }
        Mode::Daemon => {
            run_foreground_daemon(&cfg);
        }
    }
    ExitCode::SUCCESS
}
