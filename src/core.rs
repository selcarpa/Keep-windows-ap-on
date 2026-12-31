//! 业务核心逻辑。
//!
//! 这里包含热点状态查询、重置流程、保活检查、日志与持久化状态，
//! 由 GPUI 图形界面直接调用。

use std::collections::VecDeque;
use std::env;
use std::fs::{create_dir_all, read_to_string, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::sleep;
use std::time::Duration;

use chrono::Local;
use log::{Level, LevelFilter, Log, Metadata, Record, SetLoggerError};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringOperationalState,
};

/// 保活检查间隔（秒）
pub const CHECK_INTERVAL_SECS: u64 = 20;
/// 连续多少次检测到零客户端后触发重置
pub const ZERO_CLIENT_THRESHOLD: u32 = 5;

/// 内存中保留的最大日志行数。
///
/// 超过该行数时，最旧的日志会被丢弃（环形缓冲）。
pub const MAX_LOG_LINES: usize = 2000;

/// 数据目录名（与软件名一致）
const DATA_DIR_NAME: &str = "keep-windows-ap-on";
/// 日志文件名
const LOG_FILE_NAME: &str = "keep-windows-ap-on.log";
/// 状态文件名
const STATE_FILE_NAME: &str = "keep-windows-ap-on.state";

pub fn program_dir() -> PathBuf {
    let program_data = env::var("PROGRAMDATA").unwrap_or_else(|_| String::from("C:\\ProgramData"));
    PathBuf::from(program_data).join(DATA_DIR_NAME)
}

/// 实际用于存放日志与状态的目录。
///
/// `%PROGRAMDATA%\keep-windows-ap-on` 只有管理员可写；未提权运行时（例如从资源管理器
/// 双击图形界面）自动回退到 `%LOCALAPPDATA%\keep-windows-ap-on`，以免日志被静默丢弃。
pub fn storage_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let mut candidates = vec![program_dir()];
        if let Ok(local) = env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join(DATA_DIR_NAME));
        }
        if let Ok(temp) = env::var("TEMP") {
            candidates.push(PathBuf::from(temp).join(DATA_DIR_NAME));
        }

        for dir in &candidates {
            if !dir_is_writable(dir) {
                continue;
            }
            // 日志文件本身可能只授予只读权限，此时同样需要换目录。
            if !file_is_writable(&dir.join(LOG_FILE_NAME)) {
                continue;
            }
            return dir.clone();
        }

        // 全部不可写时退回到第一个候选，至少保证路径稳定。
        let fallback = candidates.first().cloned().unwrap_or_default();
        eprintln!(
            "{}",
            crate::tr_fmt!(
                "提示: 日志目录不可写，已回退到 {}（日志仅输出到控制台与界面）",
                "Note: log directory is not writable; falling back to {} (logs go to console and UI only)",
                fallback.display()
            )
        );
        fallback
    })
    .clone()
}

fn dir_is_writable(dir: &std::path::Path) -> bool {
    if create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-probe");
    match OpenOptions::new().create(true).append(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 检查日志文件本身是否可追加写入。
///
/// `%PROGRAMDATA%\keep-windows-ap-on` 目录允许普通用户新建文件，但已存在的日志文件
/// 可能只授予只读权限，此时同样需要回退。
fn file_is_writable(path: &std::path::Path) -> bool {
    if !path.exists() {
        return true;
    }
    OpenOptions::new().append(true).open(path).is_ok()
}

pub fn log_file() -> PathBuf {
    storage_dir().join(LOG_FILE_NAME)
}

pub fn state_file() -> PathBuf {
    storage_dir().join(STATE_FILE_NAME)
}

// ---------------------------------------------------------------------------
// 内存日志缓冲（供图形界面展示）
// ---------------------------------------------------------------------------

fn log_buffer() -> &'static Arc<Mutex<VecDeque<String>>> {
    static BUFFER: OnceLock<Arc<Mutex<VecDeque<String>>>> = OnceLock::new();
    BUFFER.get_or_init(|| Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES))))
}

/// 把一行日志写入内存缓冲（供 GUI 读取）
pub fn push_log_line(line: String) {
    if let Ok(mut buf) = log_buffer().lock() {
        while buf.len() >= MAX_LOG_LINES {
            buf.pop_front();
        }
        buf.push_back(line);
    }
}

/// 取得最近的若干条日志（最新的在最后）
pub fn recent_logs(max: usize) -> Vec<String> {
    match log_buffer().lock() {
        Ok(buf) => {
            let skip = buf.len().saturating_sub(max);
            buf.iter().skip(skip).cloned().collect()
        }
        Err(_) => Vec::new(),
    }
}

/// 输出关键信息：同时写文件、写内存缓冲、打印到控制台
pub fn report_critical(msg: &str) {
    let msg_ts = format!(
        "{} [{}] {}",
        Local::now().format("%Y-%m-%d %H:%M:%S"),
        "Error",
        msg
    );
    let _ = create_dir_all(&storage_dir());
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file())
    {
        let _ = writeln!(file, "{}", msg_ts);
    }
    push_log_line(msg_ts.clone());
    println!("{}", msg_ts);
}

// ---------------------------------------------------------------------------
// 持久化状态
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct PersistentState {
    pub reset_count: u32,
    pub last_reset: String,
    /// 用户选择的界面语言（"zh" / "en"；空表示跟随系统）
    pub lang: String,
}

impl PersistentState {
    pub fn load_or_default() -> Self {
        let mut state = Self::default();

        // 语言偏好只认当前存储目录里的状态文件
        if let Ok(content) = read_to_string(&state_file()) {
            if let Some(val) = content.lines().find_map(|line| line.strip_prefix("lang=")) {
                state.lang = val.trim().to_string();
            }
        }

        // 未提权时当前存储目录是 LOCALAPPDATA，但仍尝试读取 ProgramData
        // 下的历史状态，以便延续累计重置次数。
        let mut paths = vec![state_file()];
        let shared = program_dir().join(STATE_FILE_NAME);
        if shared != paths[0] {
            paths.push(shared);
        }
        for path in paths {
            if let Ok(content) = read_to_string(&path) {
                for line in content.lines() {
                    if let Some(val) = line.strip_prefix("reset_count=") {
                        state.reset_count = val.parse().unwrap_or(0);
                    } else if let Some(val) = line.strip_prefix("last_reset=") {
                        state.last_reset = val.to_string();
                    }
                }
            }
            if state.reset_count > 0 || !state.last_reset.is_empty() {
                break;
            }
        }
        state
    }

    pub fn save(&self) {
        let _ = create_dir_all(&storage_dir());
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&state_file())
        {
            let _ = writeln!(file, "reset_count={}", self.reset_count);
            let _ = writeln!(file, "last_reset={}", self.last_reset);
            if !self.lang.is_empty() {
                let _ = writeln!(file, "lang={}", self.lang);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 日志
// ---------------------------------------------------------------------------

struct RollingFileLogger;

impl Log for RollingFileLogger {
    fn enabled(&self, _metadata: &Metadata) -> bool {
        true
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // 第三方库（gpui）的 INFO 级日志属于实现细节（字体、GPU 初始化等），
        // 对使用者没有意义，不写进日志文件与界面面板；警告和错误仍然保留。
        if record.target().starts_with("gpui") && record.level() >= Level::Info {
            return;
        }
        let msg = format!(
            "{} [{}] {}",
            Local::now().format("%Y-%m-%d %H:%M:%S"),
            record.level(),
            record.args()
        );
        let _ = create_dir_all(&storage_dir());
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_file())
        {
            let _ = writeln!(file, "{}", msg);
        } else {
            // 目录不可写时只输出到控制台 / 内存缓冲，界面仍可看到日志。
            warn_once(&crate::tr_fmt!(
                "无法写入日志文件: {}",
                "Cannot write log file: {}",
                log_file().display()
            ));
        }
        push_log_line(msg.clone());
        println!("{}", msg);
        trim_log();
    }

    fn flush(&self) {}
}

/// 只提示一次的警告，避免刷屏。
fn warn_once(msg: &str) {
    static WARNED: OnceLock<Mutex<bool>> = OnceLock::new();
    let flag = WARNED.get_or_init(|| Mutex::new(false));
    let mut guard = flag.lock().unwrap_or_else(|e| e.into_inner());
    if !*guard {
        *guard = true;
        eprintln!("{}", msg);
    }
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
    static LOGGER: OnceLock<RollingFileLogger> = OnceLock::new();
    let logger = LOGGER.get_or_init(|| RollingFileLogger);
    log::set_logger(logger).map(|()| log::set_max_level(LevelFilter::Info))
}

// ---------------------------------------------------------------------------
// 热点操作
// ---------------------------------------------------------------------------

pub fn try_get_manager() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

/// 热点运行状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HotspotState {
    On,
    Off,
    InTransition,
    #[default]
    Unknown,
}

/// 图形界面使用的一次性状态快照
#[derive(Debug, Clone, Default)]
pub struct HotspotSnapshot {
    pub state: HotspotState,
    pub ssid: String,
    pub client_count: u32,
    pub max_client_count: u32,
    pub error: Option<String>,
}

/// 查询当前热点状态（只读，不做任何修改）
pub fn query_status() -> HotspotSnapshot {
    let mut snap = HotspotSnapshot::default();

    let Some(mgr) = try_get_manager() else {
        snap.error = Some(crate::i18n::s(
            "无法获取 InternetConnectionProfile",
            "Cannot get InternetConnectionProfile",
        )
        .to_string());
        return snap;
    };

    match mgr.TetheringOperationalState() {
        Ok(s) => {
            snap.state = if s == TetheringOperationalState::On {
                HotspotState::On
            } else if s == TetheringOperationalState::Off {
                HotspotState::Off
            } else if s == TetheringOperationalState::InTransition {
                HotspotState::InTransition
            } else {
                HotspotState::Unknown
            };
        }
        Err(e) => {
            snap.error = Some(crate::tr_fmt!(
                "获取热点状态失败: {:?}",
                "Failed to query hotspot state: {:?}",
                e
            ));
        }
    }

    if let Ok(cfg) = mgr.GetCurrentAccessPointConfiguration() {
        if let Ok(ssid) = cfg.Ssid() {
            snap.ssid = ssid.to_string();
        }
    }
    snap.client_count = mgr.ClientCount().unwrap_or(0);
    snap.max_client_count = mgr.MaxClientCount().unwrap_or(0);
    snap
}

/// 完整的热点重置流程。
///
/// `max_attempts` 为最大尝试次数，`u32::MAX` 表示一直重试。
pub fn reset_hotspot(
    manager: &NetworkOperatorTetheringManager,
    state: &mut PersistentState,
    max_attempts: u32,
) -> bool {
    const STEP_DELAY_SECS: u64 = 2;
    let mut attempt: u32 = 0;

    report_critical(&crate::tr_fmt!(
        "==== 开始重置移动热点 ====",
        "==== Starting hotspot reset ===="
    ));

    if let Ok(cfg) = manager.GetCurrentAccessPointConfiguration() {
        if let Ok(ssid) = cfg.Ssid() {
            log::info!(
                "{}",
                crate::tr_fmt!("当前 SSID: {}", "Current SSID: {}", ssid)
            );
        }
    }
    if let Ok(count) = manager.ClientCount() {
        if let Ok(max) = manager.MaxClientCount() {
            log::info!(
                "{}",
                crate::tr_fmt!(
                    "当前客户端数: {}/{}",
                    "Current client count: {}/{}",
                    count,
                    max
                )
            );
        }
    }

    loop {
        attempt += 1;
        log::info!(
            "{}",
            crate::tr_fmt!("===== 重置尝试 #{} =====", "===== Reset attempt #{} =====", attempt)
        );

        let adapters = crate::device::find_and_log_adapters();

        log::info!(
            "{}",
            crate::i18n::s(
                "[步骤1/4] 正在停止热点...",
                "[Step 1/4] Stopping hotspot..."
            )
        );
        if let Ok(result) = manager.StopTetheringAsync() {
            if let Ok(status) = result.join() {
                log::info!(
                    "{}",
                    crate::tr_fmt!(
                        "  已停止热点 (status={:?})",
                        "  Hotspot stopped (status={:?})",
                        status
                    )
                );
            }
        }
        sleep(Duration::from_secs(STEP_DELAY_SECS));

        log::info!(
            "{}",
            crate::tr_fmt!(
                "[步骤2/4] 正在卸载 {} 个虚拟网卡...",
                "[Step 2/4] Removing {} virtual adapter(s)...",
                adapters.len()
            )
        );
        crate::device::uninstall_adapters(&adapters);
        sleep(Duration::from_secs(STEP_DELAY_SECS));

        log::info!(
            "{}",
            crate::i18n::s(
                "[步骤3/4] 正在扫描硬件改动...",
                "[Step 3/4] Scanning for hardware changes..."
            )
        );
        crate::device::rescan_hardware();
        sleep(Duration::from_secs(STEP_DELAY_SECS));

        log::info!(
            "{}",
            crate::i18n::s(
                "[步骤4/4] 正在启动热点...",
                "[Step 4/4] Starting hotspot..."
            )
        );
        if let Ok(result) = manager.StartTetheringAsync() {
            if let Ok(status) = result.join() {
                log::info!(
                    "{}",
                    crate::tr_fmt!(
                        "  StartTetheringAsync 返回: {:?}",
                        "  StartTetheringAsync returned: {:?}",
                        status
                    )
                );
            }
        }

        sleep(Duration::from_secs(STEP_DELAY_SECS));

        if let Ok(actual_state) = manager.TetheringOperationalState() {
            if actual_state == TetheringOperationalState::On {
                log::info!(
                    "{}",
                    crate::i18n::s("热点已确认开启", "Hotspot confirmed on")
                );
                state.reset_count += 1;
                state.last_reset = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                state.save();
                report_critical(&crate::tr_fmt!(
                    "==== 重置完成 (总计已重置 {} 次, 结果:成功) ====",
                    "==== Reset complete (total resets: {}, result: success) ====",
                    state.reset_count
                ));
                return true;
            } else {
                log::error!(
                    "{}",
                    crate::tr_fmt!(
                        "热点启动后状态异常: {:?}",
                        "Unexpected hotspot state after start: {:?}",
                        actual_state
                    )
                );
            }
        } else {
            log::error!(
                "{}",
                crate::i18n::s("无法获取热点状态", "Cannot get hotspot state")
            );
        }

        if attempt >= max_attempts {
            report_critical(&crate::tr_fmt!(
                "==== 重置失败 (已尝试 {} 次) ====",
                "==== Reset failed (attempts: {}) ====",
                attempt
            ));
            return false;
        }

        log::warn!(
            "{}",
            crate::tr_fmt!(
                "重置尝试 #{} 失败，{} 秒后进行下一次尝试...",
                "Reset attempt #{} failed; retrying in {} seconds...",
                attempt,
                STEP_DELAY_SECS
            )
        );
        sleep(Duration::from_secs(STEP_DELAY_SECS));
    }
}

/// 尝试启动热点，失败后转入完整重置流程
pub fn try_start_hotspot_with_retry(
    manager: &NetworkOperatorTetheringManager,
    state: &mut PersistentState,
) -> bool {
    const MAX_RETRIES: u32 = 3;
    const RETRY_DELAY_MS: u64 = 2000;

    for attempt in 1..=MAX_RETRIES {
        log::info!(
            "{}",
            crate::tr_fmt!(
                "尝试 #{} 启动热点 (等待 {}ms)...",
                "Starting hotspot, attempt #{} (waiting {}ms)...",
                attempt,
                RETRY_DELAY_MS
            )
        );
        sleep(Duration::from_millis(RETRY_DELAY_MS));

        if let Ok(result) = manager.StartTetheringAsync() {
            if let Ok(status) = result.join() {
                log::info!(
                    "{}",
                    crate::tr_fmt!(
                        "StartTetheringAsync 返回: {:?}",
                        "StartTetheringAsync returned: {:?}",
                        status
                    )
                );
            }
        }

        sleep(Duration::from_secs(1));

        if let Ok(actual_state) = manager.TetheringOperationalState() {
            if actual_state == TetheringOperationalState::On {
                log::info!("{}", crate::i18n::s("热点启动成功", "Hotspot started"));
                return true;
            }
            log::warn!(
                "{}",
                crate::tr_fmt!(
                    "尝试 #{} 启动失败，当前状态: {:?}",
                    "Start attempt #{} failed; current state: {:?}",
                    attempt,
                    actual_state
                )
            );
        } else {
            log::warn!(
                "{}",
                crate::tr_fmt!(
                    "尝试 #{} 无法获取热点状态",
                    "Start attempt #{} could not get hotspot state",
                    attempt
                )
            );
        }

        if attempt < MAX_RETRIES {
            log::info!(
                "{}",
                crate::tr_fmt!(
                    "等待 {}ms 后重试...",
                    "Retrying in {}ms...",
                    RETRY_DELAY_MS
                )
            );
        }
    }

    log::warn!(
        "{}",
        crate::tr_fmt!(
            "连续 {} 次启动失败，执行完整重置流程",
            "{} consecutive start failures; running full reset",
            MAX_RETRIES
        )
    );
    reset_hotspot(manager, state, u32::MAX);
    false
}

/// 状态变化时才记录一行，避免每轮检测都往日志里写同样的内容。
fn log_state_if_changed(line: &str) {
    static LAST: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    let slot = LAST.get_or_init(|| Mutex::new(None));
    {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_deref() == Some(line) {
            return;
        }
        *guard = Some(line.to_string());
    }
    log::info!("{}", line);
}

/// 一轮保活检查
pub fn do_check(state: &mut PersistentState, zero_client_count: &mut u32, threshold: u32) {
    let manager = try_get_manager();
    if let Some(ref mgr) = manager {
        match mgr.TetheringOperationalState() {
            Ok(TetheringOperationalState::On) => {
                let count = mgr.ClientCount().unwrap_or(0);
                let max = mgr.MaxClientCount().unwrap_or(0);

                if count == 0 {
                    if let Some(actual) = crate::hotspot_client::get_actual_client_count() {
                        if actual > 0 {
                            log_state_if_changed(&crate::tr_fmt!(
                                "通过备选方案检测到客户端数: {}",
                                "Clients detected via fallback: {}",
                                actual
                            ));
                            *zero_client_count = 0;
                        } else {
                            *zero_client_count += 1;
                            if *zero_client_count >= threshold {
                                log::warn!(
                                    "{}",
                                    crate::tr_fmt!(
                                        "连续 {} 次客户端为0，触发重置",
                                        "{} consecutive zero-client checks; triggering reset",
                                        threshold
                                    )
                                );
                                reset_hotspot(mgr, state, u32::MAX);
                                *zero_client_count = 0;
                            }
                        }
                    } else {
                        log_state_if_changed(crate::i18n::s(
                            "热点已开启但客户端数为0，状态可能不可靠",
                            "Hotspot on but client count is 0; state may be unreliable",
                        ));
                        *zero_client_count += 1;
                        if *zero_client_count >= threshold {
                            log::warn!(
                                "{}",
                                crate::tr_fmt!(
                                    "连续 {} 次客户端为0，触发重置",
                                    "{} consecutive zero-client checks; triggering reset",
                                    threshold
                                )
                            );
                            reset_hotspot(mgr, state, u32::MAX);
                            *zero_client_count = 0;
                        }
                    }
                } else {
                    log_state_if_changed(&crate::tr_fmt!(
                        "热点已开启 | 客户端数: {}/{}",
                        "Hotspot on | clients: {}/{}",
                        count,
                        max
                    ));
                    *zero_client_count = 0;
                }
            }
            Ok(TetheringOperationalState::InTransition) => {
                log_state_if_changed(crate::i18n::s(
                    "热点正在切换状态中，等待下一轮检查",
                    "Hotspot is switching state; waiting for the next check",
                ));
            }
            Ok(TetheringOperationalState::Off) | Ok(TetheringOperationalState::Unknown) => {
                log_state_if_changed(crate::i18n::s(
                    "热点未开启，正在开启...",
                    "Hotspot is off; starting it...",
                ));
                try_start_hotspot_with_retry(mgr, state);
            }
            Ok(s) => {
                log::warn!(
                    "{}",
                    crate::tr_fmt!("未知热点状态: {:?}", "Unknown hotspot state: {:?}", s)
                );
            }
            Err(e) => {
                log::error!(
                    "{}",
                    crate::tr_fmt!(
                        "获取热点状态失败: {:?}",
                        "Failed to query hotspot state: {:?}",
                        e
                    )
                );
            }
        }
    } else {
        log::error!(
            "{}",
            crate::i18n::s(
                "无法获取 InternetConnectionProfile",
                "Cannot get InternetConnectionProfile"
            )
        );
    }
}
