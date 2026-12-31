//! 基于 GPUI 的图形界面。

use std::time::Duration;
use std::time::Instant;

use gpui::prelude::*;
use gpui::{
    px, rgb, App, AsyncApp, Bounds, ClickEvent, Context, Entity, Hsla, Render, SharedString,
    ScrollHandle, TitlebarOptions, Window, WindowBounds, WindowOptions, div, size,
};

use crate::core;
use crate::i18n::{self, Lang};
use crate::monitor::Message;
use crate::monitor::{Command, Monitor, MonitorSnapshot};
use std::sync::OnceLock;

/// 托盘初始化失败的原因（用于在界面上给出提示）
static TRAY_ERROR: OnceLock<String> = OnceLock::new();

/// 日志面板中同时渲染的最大行数。
/// 内存缓冲会保留更多（见 `core::MAX_LOG_LINES`），
/// 但一次渲染上千个文本节点会明显拖慢界面。
const VISIBLE_LOG_LINES: usize = 500;

/// 临时提示在界面上的停留时间（秒）
const NOTICE_TTL_SECS: u64 = 6;

/// 错误提示在界面上的停留时间（秒）
const ERROR_TTL_SECS: u64 = 8;

/// 日志面板固定显示的行数（决定日志区高度）
const LOG_VISIBLE_ROWS: usize = 5;

/// 单行日志的高度（像素）
const LOG_ROW_HEIGHT: f32 = 19.;

/// 日志滚动区的高度：5 行文字 + 上下内边距
const LOG_SCROLL_HEIGHT: f32 = LOG_VISIBLE_ROWS as f32 * LOG_ROW_HEIGHT + 16.;

/// 日志面板总高度：标题行 + 目录行 + 日志区 + 内边距
const LOG_PANEL_HEIGHT: f32 = LOG_SCROLL_HEIGHT + 20. + 16. + 16. + 24.;

// ---------------------------------------------------------------------------
// 配色
// ---------------------------------------------------------------------------

fn c_bg() -> Hsla {
    rgb(0x0d1117).into()
}
fn c_card() -> Hsla {
    rgb(0x161b22).into()
}
/// 日志滚动区的背景色（比卡片略深，让日志区边界一开始就完整可见）
fn c_log_bg() -> Hsla {
    rgb(0x0a0e13).into()
}
fn c_border() -> Hsla {
    rgb(0x2b333d).into()
}
fn c_text() -> Hsla {
    rgb(0xe6edf3).into()
}
fn c_muted() -> Hsla {
    rgb(0x8b949e).into()
}
fn c_accent() -> Hsla {
    rgb(0x2f81f7).into()
}
fn c_ok() -> Hsla {
    rgb(0x3fb950).into()
}
fn c_warn() -> Hsla {
    rgb(0xd29922).into()
}
fn c_err() -> Hsla {
    rgb(0xf85149).into()
}

// ---------------------------------------------------------------------------
// 通用小组件
// ---------------------------------------------------------------------------

/// 圆角小标签
fn badge(text: &str, color: Hsla) -> gpui::Div {
    div()
        .px_2()
        .py_1()
        .rounded_full()
        .bg(color.opacity(0.16))
        .child(div().text_xs().text_color(color).child(text.to_string()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Primary,
    Secondary,
    Danger,
}

/// 按钮
fn button(
    id: &'static str,
    label: &str,
    kind: ButtonKind,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (bg, fg, border) = match kind {
        ButtonKind::Primary => (c_accent(), rgb(0xffffff).into(), c_accent()),
        ButtonKind::Secondary => (c_card(), c_text(), c_border()),
        ButtonKind::Danger => (c_err().opacity(0.18), c_err(), c_err().opacity(0.5)),
    };

    let mut el = div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(div().text_sm().text_color(fg).child(label.to_string()));

    if disabled {
        el = el.opacity(0.4).cursor_default();
    } else {
        el = el.cursor_pointer().hover(|s| s.bg(bg.opacity(0.82)));
        el = el.on_click(on_click);
    }
    el
}

/// 小号圆形按钮（用于数值增减）
fn step_button(
    id: &'static str,
    label: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let el = div()
        .id(SharedString::from(id))
        .size_6()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(c_card())
        .border_1()
        .border_color(c_border())
        .cursor_pointer()
        .hover(|s| s.bg(c_accent().opacity(0.25)))
        .child(div().text_sm().text_color(c_text()).child(label.to_string()));
    el.on_click(on_click)
}

// ---------------------------------------------------------------------------
// 主视图
// ---------------------------------------------------------------------------

/// 把后台线程发来的状态消息按当前语言渲染成文字
fn message_text(msg: Message) -> String {
    match msg {
        Message::Running => i18n::s("自动保活运行中", "Keep-alive running").to_string(),
        Message::Paused => i18n::s("自动保活已暂停", "Keep-alive paused").to_string(),
        Message::Checking => i18n::s("正在检查热点状态...", "Checking hotspot state...").to_string(),
        Message::CheckDone => i18n::s("检查完成", "Check complete").to_string(),
        Message::Resetting => {
            i18n::s("正在重置移动热点，请稍候...", "Resetting hotspot, please wait...").to_string()
        }
        Message::NeedsElevation => i18n::s(
            "权限不足：重置需要以管理员身份运行",
            "Insufficient privileges: run as administrator to reset",
        )
        .to_string(),
        Message::NoManager => {
            i18n::s("无法获取热点管理器", "Cannot get hotspot manager").to_string()
        }
        Message::ResetDone => i18n::s("重置流程结束", "Reset finished").to_string(),
        Message::Interval(v) => crate::tr_fmt!(
            "检测间隔已设为 {} 秒",
            "Check interval set to {} seconds",
            v
        ),
        Message::Threshold(v) => crate::tr_fmt!(
            "零客户端阈值已设为 {}",
            "Zero-client threshold set to {}",
            v
        ),
    }
}

/// 判断状态消息是否为「临时消息」：临时消息显示一段时间后回落到常态文案
fn is_transient_message(msg: Message) -> bool {
    !matches!(msg, Message::Running | Message::Paused)
}

pub struct AppView {
    monitor: Monitor,
    snapshot: MonitorSnapshot,
    logs: Vec<String>,
    /// 界面内提示（如提权结果）
    notice: String,
    /// 临时提示的到期时刻（None 表示常驻提示，不自动消失）
    notice_expire: Option<Instant>,
    /// 临时错误提示，到期后自动消失
    error_text: String,
    /// 错误提示的到期时刻
    error_expire: Option<Instant>,
    /// 最近一次看到的错误原文（用于判断错误是否变化，避免反复重新计时）
    last_error: String,
    /// 最近一次收到的状态消息原文（用于判断消息是否变化）
    last_message: Message,
    /// 状态消息的到期时刻（到期后回落到常态显示）
    message_expire: Option<Instant>,
    /// 日志面板的滚动状态
    log_scroll: ScrollHandle,
}

impl AppView {
    fn new(monitor: Monitor) -> Self {
        let snapshot = monitor.snapshot();
        let logs = core::recent_logs(VISIBLE_LOG_LINES);
        Self {
            monitor,
            snapshot,
            logs,
            notice: match TRAY_ERROR.get() {
                Some(msg) => crate::tr_fmt!(
                    "系统托盘不可用：{}。关闭窗口将直接退出程序。",
                    "System tray unavailable: {}. Closing the window will exit the app.",
                    msg
                ),
                None => String::new(),
            },
            notice_expire: None,
            error_text: String::new(),
            error_expire: None,
            last_error: String::new(),
            last_message: Message::Running,
            message_expire: None,
            log_scroll: ScrollHandle::new(),
        }
    }

    /// 显示一条临时提示，一段时间后自动消失
    fn set_notice(&mut self, text: String) {
        self.notice = text;
        self.notice_expire = Some(Instant::now() + Duration::from_secs(NOTICE_TTL_SECS));
    }

    /// 显示一条临时错误提示，一段时间后自动消失
    fn set_error(&mut self, text: String) {
        self.error_text = text;
        self.error_expire = Some(Instant::now() + Duration::from_secs(ERROR_TTL_SECS));
    }

    /// 切换界面语言并保存选择
    fn set_language(&mut self, lang: Lang) {
        if i18n::current() == lang {
            return;
        }
        i18n::set(lang);
        let mut persisted = core::PersistentState::load_or_default();
        persisted.lang = i18n::code(lang).to_string();
        persisted.save();
        crate::tray::update_tooltip(&crate::tray::tooltip_for(self.snapshot.running));
    }

    /// 从后台线程的最新状态刷新界面数据
    fn refresh(&mut self) {
        let prev_last = self.logs.last().cloned();
        self.snapshot = self.monitor.snapshot();
        self.logs = core::recent_logs(VISIBLE_LOG_LINES);

        // 错误提示：内容发生变化时重新计时，到期后自动隐藏
        let err = self.snapshot.status.error.clone().unwrap_or_default();
        if err != self.last_error {
            self.last_error = err.clone();
            if err.is_empty() {
                self.error_text.clear();
                self.error_expire = None;
            } else {
                self.set_error(err);
            }
        }

        // 到期的提示与错误自动消失
        let now = Instant::now();
        if let Some(expire) = self.notice_expire {
            if now >= expire {
                self.notice.clear();
                self.notice_expire = None;
            }
        }
        if let Some(expire) = self.error_expire {
            if now >= expire {
                self.error_text.clear();
                self.error_expire = None;
            }
        }

        // 状态消息：临时消息（检测完成、重置中等）到期后回落到常态显示
        if self.snapshot.message != self.last_message {
            self.last_message = self.snapshot.message;
            self.message_expire = if is_transient_message(self.snapshot.message) {
                Some(now + Duration::from_secs(NOTICE_TTL_SECS))
            } else {
                None
            };
        }
        // 临时消息到期：清掉计时器，显示自动回落到「运行中 / 已暂停」
        if let Some(expire) = self.message_expire {
            if now >= expire {
                self.message_expire = None;
            }
        }

        // 只要有新日志，就始终滚动到最新一条
        // （不再区分用户当前是否停在底部）。
        if self.logs.last().cloned() != prev_last {
            self.log_scroll.scroll_to_bottom();
        }
    }

    /// 当前应当显示的状态消息（过期的临时消息回落到运行 / 暂停）
    fn current_message(&self) -> Message {
        if self.message_expire.is_some() {
            self.snapshot.message
        } else if self.snapshot.running {
            Message::Running
        } else {
            Message::Paused
        }
    }

    /// 渲染顶部状态条：一排彩色小徽标，条件信息放在下方小字里
    fn render_status_card(&self) -> gpui::Div {
        let snap = &self.snapshot;
        let status = &snap.status;

        let (state_text, state_color) = match status.state {
            core::HotspotState::On => (i18n::s("开启", "On"), c_ok()),
            core::HotspotState::Off => (i18n::s("关闭", "Off"), c_err()),
            core::HotspotState::InTransition => (i18n::s("切换中", "Switching"), c_warn()),
            core::HotspotState::Unknown => (i18n::s("未知", "Unknown"), c_muted()),
        };

        let ssid = if status.ssid.is_empty() {
            "-".to_string()
        } else {
            status.ssid.clone()
        };

        let badges = vec![
            badge(state_text, state_color),
            badge(&format!("SSID {ssid}"), c_text()),
            badge(
                &crate::tr_fmt!(
                    "客户端 {} / {}",
                    "Clients {} / {}",
                    status.client_count,
                    status.max_client_count
                ),
                c_text(),
            ),
            badge(
                &crate::tr_fmt!("重置 {} 次", "Resets: {}", snap.reset_count),
                c_text(),
            ),
            badge(
                &crate::tr_fmt!(
                    "零客户端 {} / {}",
                    "Zero clients {} / {}",
                    snap.zero_client_count,
                    snap.threshold
                ),
                c_muted(),
            ),
        ];

        // 徽标之外的补充信息，用小字列在下方
        let mut notes: Vec<gpui::Div> = Vec::new();
        if !snap.last_reset.is_empty() {
            notes.push(
                div()
                    .text_xs()
                    .text_color(c_muted())
                    .child(crate::tr_fmt!(
                        "上次重置：{}",
                        "Last reset: {}",
                        snap.last_reset
                    )),
            );
        }
        if !self.error_text.is_empty() {
            notes.push(
                div()
                    .text_xs()
                    .text_color(c_err())
                    .child(crate::tr_fmt!("错误：{}", "Error: {}", self.error_text)),
            );
        }
        notes.push(
            div()
                .text_xs()
                .text_color(c_accent())
                .child(crate::tr_fmt!(
                    "当前状态：{}",
                    "Status: {}",
                    message_text(self.current_message())
                )),
        );
        if !self.notice.is_empty() {
            notes.push(
                div()
                    .text_xs()
                    .text_color(c_warn())
                    .child(crate::tr_fmt!("提示：{}", "Notice: {}", self.notice)),
            );
        }

        div()
            .mx_6()
            .px_4()
            .py_3()
            .rounded_md()
            .bg(c_card())
            .border_1()
            .border_color(c_border())
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(c_muted())
                            .child(i18n::s("状态", "Status")),
                    )
                    .children(badges),
            )
            .children(notes)
    }

    /// 渲染操作按钮区
    fn render_actions(&self, cx: &mut Context<Self>) -> gpui::Div {
        let busy = self.snapshot.busy;
        let running = self.snapshot.running;
        let elevated = crate::elevate::is_elevated();

        let on_check = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            this.monitor.send(Command::Check);
        });
        let on_reset = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            this.monitor.send(Command::Reset);
        });
        let on_toggle = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            let next = !this.snapshot.running;
            this.monitor.send(Command::SetRunning(next));
            crate::tray::set_running(next);
            crate::tray::update_tooltip(&crate::tray::tooltip_for(next));
        });
        let on_elevate = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            match crate::elevate::relaunch_elevated() {
                crate::elevate::ElevateOutcome::Started => {
                    // 提权实例已启动，本进程退出以免出现两个窗口。
                    std::process::exit(0);
                }
                crate::elevate::ElevateOutcome::Cancelled => {
                    this.set_notice(i18n::s(
                        "已取消提权，仍以普通权限运行。",
                        "Elevation cancelled; still running without administrator rights.",
                    )
                    .to_string());
                }
                crate::elevate::ElevateOutcome::Failed(msg) => {
                    this.set_notice(crate::tr_fmt!(
                        "提权失败：{}",
                        "Elevation failed: {}",
                        msg
                    ));
                }
            }
            // 注意：此处不能调用 cx.notify()——事件分发期间 App 已被可变借用，
            // 再次借用会 panic。界面由后台的定时刷新（约 800ms）自动重绘。
        });

        div()
            .mx_6()
            .flex()
            .gap_2()
            .child(button(
                "btn-check",
                i18n::s(
                    if busy { "检测中..." } else { "立即检查" },
                    if busy { "Checking..." } else { "Check now" },
                ),
                ButtonKind::Primary,
                busy,
                on_check,
            ))
            .child(button(
                "btn-reset",
                i18n::s(
                    if busy { "重置中..." } else { "立即重置" },
                    if busy { "Resetting..." } else { "Reset now" },
                ),
                ButtonKind::Danger,
                busy,
                on_reset,
            ))
            .child(button(
                "btn-toggle",
                i18n::s(
                    if running { "暂停保活" } else { "启动保活" },
                    if running { "Pause keep-alive" } else { "Start keep-alive" },
                ),
                ButtonKind::Secondary,
                false,
                on_toggle,
            ))
            .child(button(
                "btn-elevate",
                i18n::s(
                    if elevated { "已提权" } else { "以管理员身份重启" },
                    if elevated { "Administrator" } else { "Restart as admin" },
                ),
                ButtonKind::Secondary,
                elevated,
                on_elevate,
            ))
    }

    /// 渲染设置区
    fn render_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        let interval = self.snapshot.interval_secs;
        let threshold = self.snapshot.threshold;

        let on_interval_down = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            let next = this.snapshot.interval_secs.saturating_sub(5).max(5);
            this.monitor.send(Command::SetInterval(next));
        });
        let on_interval_up = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            let next = this.snapshot.interval_secs.saturating_add(5).min(600);
            this.monitor.send(Command::SetInterval(next));
        });
        let on_threshold_down = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            let next = this.snapshot.threshold.saturating_sub(1).max(1);
            this.monitor.send(Command::SetThreshold(next));
        });
        let on_threshold_up = cx.listener(|this: &mut AppView, _e, _w, _cx| {
            let next = this.snapshot.threshold.saturating_add(1).min(100);
            this.monitor.send(Command::SetThreshold(next));
        });
        let on_lang_zh = cx.listener(|this: &mut AppView, _e, _w, cx| {
            this.set_language(Lang::Zh);
            cx.notify();
        });
        let on_lang_en = cx.listener(|this: &mut AppView, _e, _w, cx| {
            this.set_language(Lang::En);
            cx.notify();
        });
        let zh_active = i18n::current() == Lang::Zh;

        div()
            .mx_6()
            .p_4()
            .rounded_md()
            .bg(c_card())
            .border_1()
            .border_color(c_border())
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(c_muted())
                    .child(i18n::s("设置", "Settings")),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(c_text())
                            .child(i18n::s("检测间隔（秒）", "Check interval (s)")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(step_button(
                                "btn-interval-down",
                                "-",
                                on_interval_down,
                            ))
                            .child(
                                div()
                                    .w(px(48.))
                                    .text_center()
                                    .text_sm()
                                    .text_color(c_text())
                                    .child(interval.to_string()),
                            )
                            .child(step_button("btn-interval-up", "+", on_interval_up)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(c_text())
                            .child(i18n::s(
                                "零客户端阈值（次）",
                                "Zero-client threshold (checks)",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(step_button(
                                "btn-threshold-down",
                                "-",
                                on_threshold_down,
                            ))
                            .child(
                                div()
                                    .w(px(48.))
                                    .text_center()
                                    .text_sm()
                                    .text_color(c_text())
                                    .child(threshold.to_string()),
                            )
                            .child(step_button("btn-threshold-up", "+", on_threshold_up)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(c_text())
                            .child(i18n::s("语言", "Language")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(button(
                                "btn-lang-zh",
                                "中文",
                                if zh_active {
                                    ButtonKind::Primary
                                } else {
                                    ButtonKind::Secondary
                                },
                                false,
                                on_lang_zh,
                            ))
                            .child(button(
                                "btn-lang-en",
                                "English",
                                if zh_active {
                                    ButtonKind::Secondary
                                } else {
                                    ButtonKind::Primary
                                },
                                false,
                                on_lang_en,
                            )),
                    ),
            )
    }

    /// 渲染日志区
    fn render_logs(&self) -> gpui::Div {
        let lines: Vec<gpui::Div> = self
            .logs
            .iter()
            .map(|line| {
                div()
                    // 不允许收缩：默认的 flex-shrink 会把每一行压缩进容器高度，
                    // 导致内容永远不溢出、滚动范围为 0。
                    .flex_none()
                    .text_xs()
                    .font_family("Consolas")
                    .text_color(c_muted())
                    .child(line.clone())
            })
            .collect();

        div()
            .mx_6()
            .mb_6()
            // 日志面板高度固定：标题行 + 目录行 + 5 行日志。
            // 固定高度而不是 flex_1，窗口底部就不会留下大片空白。
            .h(px(LOG_PANEL_HEIGHT))
            .p_3()
            .rounded_md()
            .bg(c_card())
            .border_1()
            .border_color(c_border())
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(c_muted())
                            .child(i18n::s("运行日志", "Logs")),
                    )
                    .child(badge(
                        &crate::tr_fmt!("{} 行", "{} lines", self.logs.len()),
                        c_muted(),
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(c_muted())
                    .child(crate::tr_fmt!(
                        "日志目录：{}",
                        "Log folder: {}",
                        core::storage_dir().display()
                    )),
            )
            .child(
                div()
                    .id("log-scroll")
                    // 显式高度 + 最小高度归零：gpui/taffy 默认的 min-height:auto
                    // 会让滚动容器被内容撑高，滚动范围就变成 0。
                    .h(px(LOG_SCROLL_HEIGHT))
                    .min_h(px(0.))
                    // 日志区背景从面板顶部就开始铺满整块高度，
                    // 不管当前有几行日志都不会留下半截空白。
                    .bg(c_log_bg())
                    .rounded_sm()
                    .p_2()
                    // gpui 的 div 默认是横向排列，必须显式改成纵向，
                    // 否则所有日志行会排成一行，垂直方向不溢出、滚轮无位移。
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.log_scroll)
                    .children(lines),
            )
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.snapshot.running;

        div()
            .size_full()
            .bg(c_bg())
            .text_color(c_text())
            .flex_col()
            .child(
                div()
                    .px_6()
                    .pt_5()
                    .pb_4()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xl()
                                    .text_color(c_text())
                                    .child(i18n::APP_NAME),
                            )
                            .child(badge(
                                i18n::s(
                                    if running { "保活中" } else { "已暂停" },
                                    if running { "Running" } else { "Paused" },
                                ),
                                if running { c_ok() } else { c_muted() },
                            )),
                    ),
            )
            .child(self.render_status_card())
            .child(div().h(px(12.)))
            .child(self.render_actions(cx))
            .child(div().h(px(12.)))
            .child(self.render_settings(cx))
            .child(div().h(px(12.)))
            .child(self.render_logs())
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 启动图形界面
pub fn run() {
    // 语言：优先上次保存的选择，否则沿用 main 里检测到的系统语言
    let persisted = core::PersistentState::load_or_default();
    if let Some(lang) = i18n::from_code(&persisted.lang) {
        i18n::set(lang);
    }

    let _ = core::init_logger();
    log::info!(
        "{}: {}",
        i18n::s("日志与状态目录", "Log and state directory"),
        core::storage_dir().display()
    );

    let monitor = Monitor::start();

    log::info!(
        "{}",
        i18n::s(
            "Keep-windows-ap-on 图形界面启动",
            "Keep-windows-ap-on started"
        )
    );

    gpui_platform::application()
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            let monitor = monitor.clone();
            let monitor_for_tray = monitor.clone();
            // 日志面板改为固定 5 行高度后，界面总高度是确定的，
            // 窗口按内容收紧，底部不再留出大片空白。
            // 实测：日志卡片底部到窗口顶 637px（含标题栏 31px），
            // 再加 24px 下边距刚好贴合内容，底部不留空白。
            let bounds = Bounds::centered(None, size(px(680.), px(632.)), cx);

            // 系统托盘：菜单命令通过通道传回界面线程处理
            let (tray_tx, tray_rx) = std::sync::mpsc::channel::<crate::tray::TrayCommand>();
            match crate::tray::init(tray_tx) {
                Ok(()) => log::info!("{}", i18n::s("系统托盘已就绪", "System tray ready")),
                Err(msg) => {
                    log::warn!(
                        "{}",
                        crate::tr_fmt!(
                            "系统托盘初始化失败：{}",
                            "System tray initialization failed: {}",
                            msg
                        )
                    );
                    let _ = TRAY_ERROR.set(msg);
                }
            }

            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(i18n::APP_NAME.into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(size(px(560.), px(520.))),
                    ..Default::default()
                },
                move |window, cx: &mut App| {
                    let view: Entity<AppView> = cx.new(|_| AppView::new(monitor.clone()));
                    let weak = view.downgrade();

                    // 每秒从后台线程拉取一次最新状态并刷新界面
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        loop {
                            let timer = cx.background_executor().timer(Duration::from_millis(800));
                            timer.await;
                            // 窗口收进托盘后不再重绘，省下 CPU
                            if !crate::tray::main_window_visible() {
                                continue;
                            }
                            // gpui 的 App 内部是 RefCell：若本定时器恰好在鼠标
                            // 事件分发期间被轮询，重新借用 App 会 panic。
                            // 这里捕获该 panic 并跳过本次刷新，下一拍再试。
                            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.refresh();
                                    cx.notify();
                                });
                            }));
                            if result.is_err() {
                                log::debug!(
                                    "{}",
                                    i18n::s(
                                        "界面刷新时 App 正在被占用，跳过本次刷新",
                                        "UI refresh skipped: the app is currently borrowed"
                                    )
                                );
                            }
                        }
                    })
                    .detach();

                    // 关闭按钮不退出程序，而是把窗口收进系统托盘
                    window.on_window_should_close(cx, |_window, _cx| {
                        if crate::tray::available() {
                            crate::tray::hide_main_window();
                            false
                        } else {
                            // 托盘不可用时不能把窗口藏起来，否则用户无法再打开
                            true
                        }
                    });

                    view
                },
            )
            .detach_and_log_err(cx);

            // 轮询托盘菜单命令
            cx.spawn(async move |cx: &mut AsyncApp| {
                loop {
                    let timer = cx.background_executor().timer(Duration::from_millis(200));
                    timer.await;
                    while let Ok(cmd) = tray_rx.try_recv() {
                        match cmd {
                            crate::tray::TrayCommand::Show => {
                                crate::tray::show_main_window();
                            }
                            crate::tray::TrayCommand::Hide => {
                                crate::tray::hide_main_window();
                            }
                            crate::tray::TrayCommand::ToggleRunning => {
                                let running = monitor_for_tray.snapshot().running;
                                monitor_for_tray.send(Command::SetRunning(!running));
                                crate::tray::set_running(!running);
                                crate::tray::update_tooltip(&crate::tray::tooltip_for(!running));
                            }
                            crate::tray::TrayCommand::Quit => {
                                crate::tray::shutdown();
                                cx.update(|app| app.quit());
                                return;
                            }
                        }
                    }
                }
            })
            .detach();

            cx.activate(true);
        });
}
