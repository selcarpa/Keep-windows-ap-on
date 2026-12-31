//! Keep-windows-ap-on —— Windows 移动热点自动保活工具（中文 / English 双语界面）。
//!
//! 本程序只有一个入口：GPUI 图形界面。启动时若未以管理员身份运行，
//! 会通过 UAC 以管理员身份重新拉起自身。

// 使用 Windows GUI 子系统，双击启动时不再弹出黑色控制台窗口。
// 注意：GUI 子系统没有控制台，println! 的输出无处可去，
// 运行日志请查看日志文件与界面内的日志面板。
#![windows_subsystem = "windows"]

mod core;
mod device;
mod elevate;
mod hotspot_client;
mod i18n;
mod monitor;
mod tray;
mod ui;

use std::env;

use elevate::{ElevateOutcome, NO_ELEVATE_FLAG};

fn main() {
    // 初始语言跟随 Windows 显示语言；界面模块随后会采用用户保存过的选择
    i18n::set(i18n::detect_system());

    // 启动参数 --no-elevate：跳过自动提权，以普通权限运行（仅用于调试界面）
    let skip_elevation = env::args().any(|a| a == NO_ELEVATE_FLAG);

    if !skip_elevation && !elevate::is_elevated() {
        match elevate::relaunch_elevated() {
            ElevateOutcome::Started => {
                // 提权实例已启动，本进程直接结束，避免出现两个窗口。
                return;
            }
            ElevateOutcome::Cancelled => {
                eprintln!(
                    "{}",
                    i18n::s(
                        "已取消提权，以普通权限继续运行（重置功能不可用）",
                        "Elevation cancelled; continuing without administrator rights (reset unavailable)"
                    )
                );
            }
            ElevateOutcome::Failed(msg) => {
                eprintln!(
                    "{}",
                    if i18n::is_zh() {
                        format!("提权失败：{msg}，以普通权限继续运行（重置功能不可用）")
                    } else {
                        format!("Elevation failed: {msg}; continuing without administrator rights (reset unavailable)")
                    }
                );
            }
        }
    }

    ui::run();
}
