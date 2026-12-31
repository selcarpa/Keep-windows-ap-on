//! 后台监控线程。
//!
//! 所有耗时操作（检测、重置、卸载网卡）都在这个后台线程里执行，
//! 图形界面只读取共享状态，不会被阻塞。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::core::{self, HotspotSnapshot, PersistentState};

/// 工作线程轮询间隔
const TICK: Duration = Duration::from_millis(400);

/// 界面顶部「当前状态」显示的消息（保存为结构化数据，切换语言后立即生效）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Message {
    #[default]
    Running,
    Paused,
    Checking,
    CheckDone,
    Resetting,
    NeedsElevation,
    NoManager,
    ResetDone,
    Interval(u64),
    Threshold(u32),
}

/// 界面可以下发给监控线程的命令
#[derive(Debug, Clone, Copy)]
pub enum Command {
    /// 立即执行一次检查
    Check,
    /// 立即执行一次重置
    Reset,
    /// 开启/暂停自动保活
    SetRunning(bool),
    /// 修改检测间隔（秒）
    SetInterval(u64),
    /// 修改零客户端阈值
    SetThreshold(u32),
}

/// 供界面读取的共享状态
#[derive(Debug, Clone, Default)]
pub struct MonitorSnapshot {
    pub running: bool,
    pub busy: bool,
    pub interval_secs: u64,
    pub threshold: u32,
    pub zero_client_count: u32,
    pub reset_count: u32,
    pub last_reset: String,
    pub status: HotspotSnapshot,
    pub message: Message,
}

/// 线程安全的共享状态
#[derive(Debug, Default)]
pub struct MonitorState {
    running: AtomicBool,
    busy: AtomicBool,
    interval_secs: AtomicU64,
    threshold: AtomicU32,
    zero_client_count: AtomicU32,
    reset_count: AtomicU32,
    last_reset: Mutex<String>,
    status: Mutex<HotspotSnapshot>,
    message: Mutex<Message>,
}

impl MonitorState {
    pub fn snapshot(&self) -> MonitorSnapshot {
        MonitorSnapshot {
            running: self.running.load(Ordering::SeqCst),
            busy: self.busy.load(Ordering::SeqCst),
            interval_secs: self.interval_secs.load(Ordering::SeqCst),
            threshold: self.threshold.load(Ordering::SeqCst),
            zero_client_count: self.zero_client_count.load(Ordering::SeqCst),
            reset_count: self.reset_count.load(Ordering::SeqCst),
            last_reset: lock_str(&self.last_reset),
            status: lock_status(&self.status),
            message: *self.message.lock().unwrap_or_else(|e| e.into_inner()),
        }
    }
}

fn lock_str(m: &Mutex<String>) -> String {
    m.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn lock_status(m: &Mutex<HotspotSnapshot>) -> HotspotSnapshot {
    m.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 监控器句柄，可克隆，方便在界面与后台线程之间共享
#[derive(Clone)]
pub struct Monitor {
    state: Arc<MonitorState>,
    tx: Sender<Command>,
}

impl Monitor {
    /// 启动监控线程
    pub fn start() -> Self {
        let state = Arc::new(MonitorState {
            running: AtomicBool::new(true),
            busy: AtomicBool::new(false),
            interval_secs: AtomicU64::new(core::CHECK_INTERVAL_SECS),
            threshold: AtomicU32::new(core::ZERO_CLIENT_THRESHOLD),
            zero_client_count: AtomicU32::new(0),
            reset_count: AtomicU32::new(0),
            last_reset: Mutex::new(String::new()),
            status: Mutex::new(HotspotSnapshot::default()),
            message: Mutex::new(Message::Running),
        });

        // 从持久化状态恢复重置计数
        let persisted = PersistentState::load_or_default();
        state
            .reset_count
            .store(persisted.reset_count, Ordering::SeqCst);
        *state.last_reset.lock().unwrap_or_else(|e| e.into_inner()) = persisted.last_reset;

        let (tx, rx) = channel::<Command>();
        let worker_state = state.clone();
        thread::Builder::new()
            .name("keep-windows-ap-on-monitor".to_string())
            .spawn(move || worker(worker_state, rx))
            .expect(crate::i18n::s(
                "无法启动监控线程",
                "Failed to start the monitor thread",
            ));

        Self { state, tx }
    }

    pub fn snapshot(&self) -> MonitorSnapshot {
        self.state.snapshot()
    }

    /// 向监控线程发送命令
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

fn set_message(state: &MonitorState, msg: Message) {
    *state.message.lock().unwrap_or_else(|e| e.into_inner()) = msg;
}

fn worker(state: Arc<MonitorState>, rx: Receiver<Command>) {
    let mut last_check = Instant::now()
        .checked_sub(Duration::from_secs(3600))
        .unwrap_or_else(Instant::now);

    loop {
        match rx.recv_timeout(TICK) {
            Ok(Command::Check) => {
                run_check(&state);
                last_check = Instant::now();
            }
            Ok(Command::Reset) => {
                run_reset(&state);
                last_check = Instant::now();
            }
            Ok(Command::SetRunning(v)) => {
                state.running.store(v, Ordering::SeqCst);
                if v {
                    set_message(&state, Message::Running);
                    log::info!(
                        "{}",
                        crate::i18n::s("界面：已启动自动保活", "UI: keep-alive started")
                    );
                } else {
                    set_message(&state, Message::Paused);
                    log::info!(
                        "{}",
                        crate::i18n::s("界面：已暂停自动保活", "UI: keep-alive paused")
                    );
                }
            }
            Ok(Command::SetInterval(v)) => {
                state.interval_secs.store(v, Ordering::SeqCst);
                set_message(&state, Message::Interval(v));
            }
            Ok(Command::SetThreshold(v)) => {
                state.threshold.store(v, Ordering::SeqCst);
                set_message(&state, Message::Threshold(v));
            }
            Err(RecvTimeoutError::Timeout) => {
                let interval = state.interval_secs.load(Ordering::SeqCst).max(1);
                if state.running.load(Ordering::SeqCst)
                    && last_check.elapsed() >= Duration::from_secs(interval)
                {
                    run_check(&state);
                    last_check = Instant::now();
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn run_check(state: &Arc<MonitorState>) {
    state.busy.store(true, Ordering::SeqCst);
    set_message(state, Message::Checking);

    let mut pstate = PersistentState::load_or_default();
    let mut zero_client_count = state.zero_client_count.load(Ordering::SeqCst);
    let threshold = state.threshold.load(Ordering::SeqCst).max(1);

    core::do_check(&mut pstate, &mut zero_client_count, threshold);

    state.zero_client_count.store(zero_client_count, Ordering::SeqCst);
    state.reset_count.store(pstate.reset_count, Ordering::SeqCst);
    *state.last_reset.lock().unwrap_or_else(|e| e.into_inner()) = pstate.last_reset.clone();
    *state.status.lock().unwrap_or_else(|e| e.into_inner()) = core::query_status();
    set_message(state, Message::CheckDone);
    state.busy.store(false, Ordering::SeqCst);
}

fn run_reset(state: &Arc<MonitorState>) {
    state.busy.store(true, Ordering::SeqCst);
    set_message(state, Message::Resetting);

    if !crate::elevate::is_elevated() {
        log::error!(
            "{}",
            crate::i18n::s(
                "权限不足：重置移动热点需要管理员权限",
                "Insufficient privileges: administrator rights are required to reset the hotspot"
            )
        );
        set_message(state, Message::NeedsElevation);
        state.busy.store(false, Ordering::SeqCst);
        return;
    }

    let mut pstate = PersistentState::load_or_default();
    match core::try_get_manager() {
        Some(mgr) => {
            core::reset_hotspot(&mgr, &mut pstate, 3);
        }
        None => {
            core::report_critical(crate::i18n::s(
                "无法获取热点管理器，重置未执行",
                "Cannot get hotspot manager; reset was not performed",
            ));
            set_message(state, Message::NoManager);
        }
    }

    state.reset_count.store(pstate.reset_count, Ordering::SeqCst);
    *state.last_reset.lock().unwrap_or_else(|e| e.into_inner()) = pstate.last_reset.clone();
    *state.status.lock().unwrap_or_else(|e| e.into_inner()) = core::query_status();
    set_message(state, Message::ResetDone);
    state.busy.store(false, Ordering::SeqCst);
}
