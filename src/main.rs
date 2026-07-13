mod device;
mod elevate;
mod eventlog;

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

struct Config {
    check_interval_secs: u64,
    zero_client_threshold: u32,
    once_check: bool,
    once_reset: bool,
}

impl Config {
    fn from_args() -> Result<Self, String> {
        let mut cfg = Self {
            check_interval_secs: DEFAULT_CHECK_INTERVAL_SECS,
            zero_client_threshold: DEFAULT_ZERO_CLIENT_THRESHOLD,
            once_check: false,
            once_reset: false,
        };

        let args: Vec<String> = env::args().skip(1).collect();
        if args.iter().any(|a| a == "--help" || a == "-h") {
            print_usage();
            std::process::exit(0);
        }

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--reset" => {
                    cfg.once_reset = true;
                }
                "--check" | "--once" => {
                    cfg.once_check = true;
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
           auto-wifi                        后台守护模式 (循环检测)\n  \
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

struct PersistentState {
    reset_count: u32,
    last_reset: String,
}

impl PersistentState {
    fn load_or_default() -> Self {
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

    fn save(&self) {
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
                _ => el.info(&text),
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

fn init_logger() -> Result<(), SetLoggerError> {
    static LOGGER: once_cell::sync::OnceCell<RollingFileLogger> = once_cell::sync::OnceCell::new();
    let logger = LOGGER.get_or_init(RollingFileLogger::new);
    log::set_logger(logger).map(|()| log::set_max_level(LevelFilter::Info))
}

fn try_get_manager() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

fn reset_hotspot(manager: &NetworkOperatorTetheringManager, state: &mut PersistentState) {
    log::warn!("==== 开始重置移动热点 ====");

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
    sleep(Duration::from_secs(2));

    log::info!("正在启动热点...");
    if let Ok(result) = manager.StartTetheringAsync() {
        if let Ok(status) = result.get() {
            log::info!("热点已重新开启 (status={:?})", status);
        }
    }

    state.reset_count += 1;
    state.last_reset = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    state.save();

    log::warn!("==== 重置完成 (总计已重置 {} 次) ====", state.reset_count);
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
                log::info!("热点已开启 | 客户端数: {}/{}", count, max);

                if count == 0 {
                    log::warn!("检测到客户端为0 (单次模式下立即触发重置)");
                    reset_hotspot(mgr, &mut state);
                }
            }
            Ok(_) => {
                log::info!("热点未开启，正在开启...");
                if let Ok(result) = mgr.StartTetheringAsync() {
                    if let Ok(_) = result.get() {
                        log::info!("热点已开启");
                    }
                }
            }
            Err(e) => {
                log::error!("获取热点状态失败: {:?}", e);
            }
        }
    } else {
        log::warn!("无法获取 InternetConnectionProfile");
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

fn run_daemon(cfg: &Config) -> windows::core::Result<()> {
    let _ = init_logger();
    log::warn!(
        "auto-wifi 守护启动 (总计已重置 {} 次)",
        PersistentState::load_or_default().reset_count
    );

    let mut state = PersistentState::load_or_default();
    let mut zero_client_count: u32 = 0;
    let mut iteration: u64 = 0;

    loop {
        iteration += 1;
        log::info!("#{} 检查热点状态", iteration);

        let manager = try_get_manager();
        if let Some(ref mgr) = manager {
            match mgr.TetheringOperationalState() {
                Ok(TetheringOperationalState::On) => {
                    let count = mgr.ClientCount().unwrap_or(0);
                    let max = mgr.MaxClientCount().unwrap_or(0);
                    log::info!("热点已开启 | 客户端数: {}/{}", count, max);

                    if count == 0 {
                        zero_client_count += 1;
                        log::warn!(
                            "检测到客户端为0 (第{}/{}次)",
                            zero_client_count,
                            cfg.zero_client_threshold
                        );

                        if zero_client_count >= cfg.zero_client_threshold {
                            log::warn!("连续 {} 次客户端为0，触发重置", cfg.zero_client_threshold);
                            reset_hotspot(mgr, &mut state);
                            zero_client_count = 0;
                        }
                    } else {
                        if zero_client_count > 0 {
                            log::info!("有客户端接入，重置计数器清零");
                            zero_client_count = 0;
                        }
                    }
                }
                Ok(_) => {
                    log::info!("热点未开启，正在开启...");
                    if let Ok(result) = mgr.StartTetheringAsync() {
                        if let Ok(_) = result.get() {
                            log::info!("热点已开启");
                        }
                    }
                }
                Err(e) => {
                    log::error!("获取热点状态失败: {:?}", e);
                }
            }
        } else {
            log::warn!("无法获取 InternetConnectionProfile");
        }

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

    if cfg.once_reset {
        if let Err(e) = run_once_reset() {
            eprintln!("重置失败: {:?}", e);
            return ExitCode::FAILURE;
        }
    } else if cfg.once_check {
        if let Err(e) = run_once_check(&cfg) {
            eprintln!("检查失败: {:?}", e);
            return ExitCode::FAILURE;
        }
    } else {
        if let Err(e) = run_daemon(&cfg) {
            eprintln!("守护失败: {:?}", e);
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
