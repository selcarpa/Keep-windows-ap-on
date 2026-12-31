//! 中英双语支持。
//!
//! 界面、托盘菜单、状态消息与日志文案都通过这里按当前语言选择：
//! - 普通文案用 [`s`]（中文, English）；
//! - 需要格式化的文案用 [`tr_fmt!`] 宏（中文模板, English 模板, 参数...）。

use std::sync::atomic::{AtomicU8, Ordering};

/// 软件名称（中英文共用，不设中文名）
pub const APP_NAME: &str = "Keep-windows-ap-on";

/// 当前使用的界面语言
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// 当前界面语言
pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::Zh
    }
}

/// 是否中文
pub fn is_zh() -> bool {
    current() == Lang::Zh
}

/// 切换界面语言
pub fn set(lang: Lang) {
    CURRENT.store(
        match lang {
            Lang::Zh => 0,
            Lang::En => 1,
        },
        Ordering::Relaxed,
    );
}

/// 按当前语言在中文 / 英文文案之间选择
pub fn s(zh: &'static str, en: &'static str) -> &'static str {
    if is_zh() {
        zh
    } else {
        en
    }
}

/// 持久化用的语言代号
pub fn code(lang: Lang) -> &'static str {
    match lang {
        Lang::Zh => "zh",
        Lang::En => "en",
    }
}

/// 从持久化的语言代号解析语言
pub fn from_code(code: &str) -> Option<Lang> {
    match code.trim() {
        "zh" => Some(Lang::Zh),
        "en" => Some(Lang::En),
        _ => None,
    }
}

/// Windows 显示语言：中文系统用中文，其余用英文
pub fn detect_system() -> Lang {
    // 语言 ID 的低 10 位是主语言 ID，0x04 为中文
    const LANG_CHINESE: u16 = 0x04;
    let lang_id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    if lang_id & 0x3ff == LANG_CHINESE {
        Lang::Zh
    } else {
        Lang::En
    }
}

/// 按当前语言格式化一段文案。
///
/// 两种语言各给一个字面量模板，参数用位置占位符（`{}`）传入：
/// `tr_fmt!("重置 {} 次", "Resets: {}", n)`
#[macro_export]
macro_rules! tr_fmt {
    ($zh:literal, $en:literal $(,)?) => {
        $crate::i18n::s($zh, $en).to_string()
    };
    ($zh:literal, $en:literal, $($arg:tt)*) => {
        if $crate::i18n::is_zh() {
            format!($zh, $($arg)*)
        } else {
            format!($en, $($arg)*)
        }
    };
}
