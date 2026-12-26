//! What the overlay shows the user (the widgets, the tray menu, and the messages it exits with)
//! in English or Simplified Chinese. Command-line usage and option errors stay English.
use crate::{
    config::{Metric, WidgetId},
    names::Names,
    protocol::{Event, Phase},
};
use std::{
    borrow::Cow,
    fmt::Display,
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lang {
    English,
    SimplifiedChinese,
}

impl Lang {
    /// `--lang` values; the GUI passes the same codes.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Self::English),
            "zh-CN" => Some(Self::SimplifiedChinese),
            _ => None,
        }
    }

    /// The first supported language among `preferred` (BCP 47 tags, most preferred first), else
    /// English. Chinese counts as Simplified unless its script is Hant or, without a script, its
    /// region is TW, HK or MO. The GUI's `detectLocale` applies the same rule.
    pub fn detect<'a>(preferred: impl IntoIterator<Item = &'a str>) -> Self {
        for tag in preferred {
            let tag = tag.to_ascii_lowercase();
            let mut subtags = tag.split(['-', '_']);
            match subtags.next() {
                Some("en") => return Self::English,
                Some("zh") => {
                    let rest: Vec<&str> = subtags.collect();
                    let traditional = match rest.iter().find(|subtag| subtag.len() == 4) {
                        Some(script) => *script == "hant",
                        None => rest
                            .iter()
                            .any(|subtag| matches!(*subtag, "tw" | "hk" | "mo")),
                    };
                    if !traditional {
                        return Self::SimplifiedChinese;
                    }
                }
                _ => {}
            }
        }
        Self::English
    }
}

/// `Lang` as `u8`; English until `set_lang`.
static LANG: AtomicU8 = AtomicU8::new(Lang::English as u8);

/// Sets the language at startup and whenever the GUI switches it (`lang` on stdin); text built
/// afterwards uses it.
pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::SimplifiedChinese as u8 {
        Lang::SimplifiedChinese
    } else {
        Lang::English
    }
}

/// The user's Windows display languages, most preferred first; English if they are unavailable.
#[cfg(windows)]
pub fn system() -> Lang {
    use std::ptr::null_mut;
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut length) = (0u32, 0u32);
    // SAFETY: A null buffer asks for the length, in characters, of the NUL-separated list.
    if unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, null_mut(), &mut length)
    } == 0
    {
        return Lang::English;
    }
    let mut names = vec![0u16; length as usize];
    // SAFETY: `names` holds `length` characters.
    let filled = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            names.as_mut_ptr(),
            &mut length,
        )
    };
    if filled == 0 {
        return Lang::English;
    }
    let names = String::from_utf16_lossy(&names);
    Lang::detect(names.split('\0').filter(|name| !name.is_empty()))
}

/// Picks the text for the current language.
macro_rules! text {
    ($english:expr, $chinese:expr $(,)?) => {
        match lang() {
            Lang::English => $english,
            Lang::SimplifiedChinese => $chinese,
        }
    };
}

/// A face with Latin and, for Chinese, CJK glyphs; Wine/Proton prefixes have Microsoft YaHei too.
pub fn font_face() -> &'static str {
    text!("Segoe UI", "Microsoft YaHei")
}

pub fn damage() -> &'static str {
    text!("Damage", "伤害")
}

pub fn healing() -> &'static str {
    text!("Healing", "治疗")
}

pub fn damage_healing() -> &'static str {
    text!("Damage / Healing", "伤害 / 治疗")
}

pub fn damage_after(seconds: f64) -> String {
    text!(
        format!("Damage   {seconds:.0} s"),
        format!("伤害   {seconds:.0} 秒"),
    )
}

pub fn healing_after(seconds: f64) -> String {
    text!(
        format!("Healing   {seconds:.0} s"),
        format!("治疗   {seconds:.0} 秒"),
    )
}

pub fn damage_healing_after(seconds: f64) -> String {
    text!(
        format!("Damage / Healing   {seconds:.0} s"),
        format!("伤害 / 治疗   {seconds:.0} 秒"),
    )
}

pub fn estimated() -> &'static str {
    estimate_in(lang())
}

fn estimate_in(lang: Lang) -> &'static str {
    match lang {
        Lang::English => "Estimated",
        Lang::SimplifiedChinese => "估算",
    }
}

/// Mark the numbers on each independent widget.
pub fn qualify(line: &str, is_estimate: bool) -> Cow<'_, str> {
    if is_estimate {
        format!("{} · {line}", estimated()).into()
    } else {
        line.into()
    }
}

pub fn per_second(value: &str) -> String {
    text!(format!("{value}/s"), format!("{value}/秒"))
}

pub fn share() -> &'static str {
    text!("Share", "占比")
}

pub fn damage_share() -> &'static str {
    text!("Dmg %", "伤占比")
}

pub fn healing_share() -> &'static str {
    text!("Heal %", "疗占比")
}

pub fn dual_axis() -> &'static str {
    text!("DPS / HPS", "DPS / HPS 双轴")
}

pub fn copies_badge(count: usize) -> String {
    text!(format!("×{count} combined"), format!("×{count} 合并"))
}

/// The curve of all operators together.
pub fn total() -> &'static str {
    text!("Total", "合计")
}

pub fn metric(metric: Metric) -> &'static str {
    match metric {
        Metric::Dps => "DPS",
        Metric::Hps => "HPS",
        Metric::Damage => damage(),
    }
}

pub fn delayed() -> &'static str {
    text!("Waiting for fresh data", "正在等待新的采集数据")
}

/// The chart scales to the available samples. Its configured window is an upper bound.
pub fn seconds(seconds: u32) -> String {
    text!(format!("{seconds} s max"), format!("最多 {seconds} 秒"))
}

/// A widget's name, shown on it in edit mode; the GUI names it the same.
pub fn widget(id: WidgetId) -> &'static str {
    match id {
        WidgetId::Meter => text!("Damage meter", "伤害统计"),
        WidgetId::Status => text!("Status", "状态"),
        WidgetId::Curve => text!("Chart", "曲线图"),
    }
}

pub fn invalid_config(error: impl Display) -> String {
    text!(
        format!("Invalid overlay configuration: {error}"),
        format!("覆盖层配置无效：{error}"),
    )
}

pub fn starting_collector() -> &'static str {
    text!("Starting the collector.", "正在启动采集器。")
}

pub fn paused() -> &'static str {
    text!(
        "Display paused. Recording continues.",
        "已暂停显示，仍在记录。"
    )
}

pub fn phase(event: Event) -> &'static str {
    phase_in(lang(), event)
}

fn phase_in(lang: Lang, event: Event) -> &'static str {
    if lang == Lang::English {
        return event.message();
    }
    match event.phase {
        Phase::Preparing => "正在准备下一场战斗。",
        Phase::Starting => "战斗即将开始，正在等待干员统计。",
        Phase::Capturing => "正在记录你的战斗。",
        Phase::Settling if event.round_marker == 0 => "正在等待结算。",
        Phase::Settling => "你的战斗已结束，正在等待结算。",
        Phase::Spectating => "正在观战，保留你的上场统计。",
        Phase::Uncertain => "无法确认你的战区，正在等待本方视角。",
        Phase::Paused => "战斗已暂停。",
        Phase::Waiting => "正在等待下一阶段。",
        Phase::Restarting => "正在重新开始战斗。",
        Phase::Loading => "正在等待带有干员统计的战斗。",
        Phase::Rechecking => "本次读取未通过校验，没有写入记录。",
    }
}

/// Ordinary collector notices that retire the previous worker, and their Chinese text.
/// They carry no local battle identity and must never start a round.
pub fn disconnected_notice(line: &str) -> Option<&'static str> {
    Some(match line {
        "Waiting for the official Windows client." => "正在等待官方 Windows 客户端。",
        "Multiple game clients detected; not selecting one." => {
            "检测到多个游戏客户端，不会自行选择其中一个。"
        }
        "Client or data layout unsupported; waiting for a different process." => {
            "客户端或数据布局不受支持，正在等待其他进程。"
        }
        "Waiting for the authorized read-only worker." => "正在等待已授权的只读工作进程。",
        "Waiting for the authorized enhanced worker." => "正在等待已授权的增强工作进程。",
        _ => return None,
    })
}

/// Human diagnostics remain separate from typed lifecycle events; unknown lines (including
/// system error descriptions) are shown verbatim.
pub fn collector_line(line: &str) -> &str {
    if line == "uac_launch: consent cancelled (os error 1223)" {
        return text!(
            "Administrator approval was cancelled; capture did not start.",
            "已取消管理员授权，采集未启动。",
        );
    }
    if lang() == Lang::English {
        return line;
    }
    if let Some(notice) = disconnected_notice(line) {
        return notice;
    }
    match line {
        "single_instance: another collector is already running" => "已有另一个采集器在运行。",
        "check_integrity: this process runs below medium integrity, so capture did not start; its program file may carry a Low integrity label inherited from its folder, or whatever started it may run restricted" => {
            "采集器进程的完整性级别低于 Medium，采集未启动。程序文件可能继承了所在目录的 Low 完整性标签，也可能是启动环境限制了进程。"
        }
        _ => line,
    }
}

static NAMES: OnceLock<Names> = OnceLock::new();

/// Sets the operator name table once, at startup; until then every operator shows its codename.
pub fn init_names(names: Names) {
    let _ = NAMES.set(names);
}

/// An operator's name in the current language. One missing from the name table, such as an
/// operator newer than the table, shows its codename (`char_143_ghost` → `ghost`).
pub fn operator(key: &str) -> &str {
    match NAMES.get().and_then(|names| names.get(key)) {
        Some((chinese, english)) => text!(english, chinese),
        None => key.splitn(3, '_').nth(2).unwrap_or(key),
    }
}

pub fn collector_fallback_notice(code: Option<i32>) -> &'static str {
    match code {
        Some(crate::protocol::EXIT_HOOK_DENIED) => text!(
            "Enhanced collector permission/hook denied; fell back to read-only mode.",
            "增强采集器权限或 Hook 被拦截，已自动切回只读模式。",
        ),
        _ => text!(
            "Enhanced collector does not support this client; fell back to read-only mode.",
            "增强采集器暂不支持当前客户端，已自动切回只读模式。",
        ),
    }
}

pub fn collector_exited(code: Option<i32>, status: &str) -> String {
    match code {
        Some(code) => text!(
            format!("Collector exited ({code}): {status}"),
            format!("采集器已退出（{code}）：{status}"),
        ),
        None => text!(
            format!("Collector exited: {status}"),
            format!("采集器已退出：{status}"),
        ),
    }
}

pub fn cannot_read(path: &Path, error: impl Display) -> String {
    text!(
        format!("Cannot read {}: {error}", path.display()),
        format!("无法读取 {}：{error}", path.display()),
    )
}

pub fn cannot_read_capture(error: impl Display) -> String {
    text!(
        format!("Cannot read the live capture stream: {error}"),
        format!("无法读取实时采集数据流：{error}"),
    )
}

pub fn cannot_control_collector(error: impl Display) -> String {
    text!(
        format!("Cannot send a command to the collector: {error}"),
        format!("无法将命令发送至采集器：{error}"),
    )
}

pub fn collector_stop_timeout() -> &'static str {
    text!(
        "The collector did not finish shutting down; the recording may be incomplete.",
        "采集器未能及时退出；记录可能不完整。",
    )
}

pub fn cannot_create_camera_link(error: impl Display) -> String {
    text!(
        format!("Cannot create shared memory for camera updates: {error}"),
        format!("无法为相机更新创建共享内存：{error}"),
    )
}

pub fn cannot_start(program: &Path, error: impl Display) -> String {
    text!(
        format!("Cannot start {}: {error}", program.display()),
        format!("无法启动 {}：{error}", program.display()),
    )
}

pub fn cannot_locate_program(error: impl Display) -> String {
    text!(
        format!("Cannot locate this program: {error}"),
        format!("无法确定本程序的位置：{error}"),
    )
}

pub fn no_local_app_data() -> &'static str {
    text!(
        "LOCALAPPDATA is unavailable; pass --output-dir",
        "LOCALAPPDATA 不可用；请传入 --output-dir",
    )
}

pub fn cannot_register_widgets(error: impl Display) -> String {
    text!(
        format!("Cannot register the widget windows: {error}"),
        format!("无法注册组件窗口：{error}"),
    )
}

pub fn cannot_create_widget(error: impl Display) -> String {
    text!(
        format!("Cannot create a widget window: {error}"),
        format!("无法创建组件窗口：{error}"),
    )
}

pub fn cannot_draw_widget(error: impl Display) -> String {
    text!(
        format!("Cannot draw a widget: {error}"),
        format!("无法绘制组件：{error}"),
    )
}

pub fn cannot_create_tray(error: impl Display) -> String {
    text!(
        format!("Cannot create the tray window: {error}"),
        format!("无法创建托盘窗口：{error}"),
    )
}

pub fn cannot_create_mutex(error: impl Display) -> String {
    text!(
        format!("Cannot create the instance mutex: {error}"),
        format!("无法创建单实例互斥量：{error}"),
    )
}

pub fn already_running() -> &'static str {
    text!("The overlay is already running.", "覆盖层已在运行。")
}

pub fn game_closed() -> &'static str {
    text!("The game window closed.", "游戏窗口已关闭。")
}

pub fn no_game_window() -> &'static str {
    text!(
        "No game window appeared within a minute.",
        "一分钟内没有出现游戏窗口。",
    )
}

pub fn show_overlay() -> &'static str {
    text!("Show overlay", "显示覆盖层")
}

pub fn hide_overlay() -> &'static str {
    text!("Hide overlay", "隐藏覆盖层")
}

/// Why a name table is passed over, after `cannot_read`'s path.
pub fn no_operators() -> &'static str {
    text!("it names no operator", "其中没有任何干员")
}

/// Why a name table is passed over, after `cannot_read`'s path.
pub fn operators_too_large() -> &'static str {
    text!("it is larger than 8 MiB", "文件超过 8 MiB")
}

pub fn closed_from_tray() -> &'static str {
    text!("Closed from the tray menu.", "已从托盘菜单退出。")
}

pub fn exit() -> &'static str {
    text!("Exit", "退出")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_first_supported_system_language_and_falls_back_to_english() {
        assert_eq!(Lang::detect(["zh-CN"]), Lang::SimplifiedChinese);
        assert_eq!(Lang::detect(["zh"]), Lang::SimplifiedChinese);
        assert_eq!(Lang::detect(["zh-SG"]), Lang::SimplifiedChinese);
        assert_eq!(Lang::detect(["zh-Hans-HK"]), Lang::SimplifiedChinese);
        assert_eq!(Lang::detect(["en-GB", "zh-CN"]), Lang::English);
        assert_eq!(Lang::detect(["ja-JP", "zh-CN"]), Lang::SimplifiedChinese);
        // Traditional Chinese has no translation and falls through to the next language.
        assert_eq!(Lang::detect(["zh-TW", "zh-CN"]), Lang::SimplifiedChinese);
        assert_eq!(Lang::detect(["zh-HK"]), Lang::English);
        assert_eq!(Lang::detect(["zh-Hant-CN"]), Lang::English);
        assert_eq!(Lang::detect(["ja-JP", "fr"]), Lang::English);
        assert_eq!(Lang::detect([]), Lang::English);
    }

    #[test]
    fn the_lifecycle_and_estimate_badge_are_distinct_in_both_languages() {
        for (phase, en, zh) in [
            (
                Phase::Preparing,
                "Preparing for the next battle.",
                "正在准备下一场战斗。",
            ),
            (
                Phase::Starting,
                "Battle starting; waiting for operator counters.",
                "战斗即将开始，正在等待干员统计。",
            ),
            (
                Phase::Capturing,
                "Recording your battle.",
                "正在记录你的战斗。",
            ),
            (
                Phase::Settling,
                "Your battle has ended; waiting for settlement.",
                "你的战斗已结束，正在等待结算。",
            ),
            (
                Phase::Spectating,
                "Spectating; keeping your last totals.",
                "正在观战，保留你的上场统计。",
            ),
        ] {
            let event = crate::capture::fixture::event(1, 1, phase);
            assert_eq!(phase_in(Lang::English, event), en);
            assert_eq!(phase_in(Lang::SimplifiedChinese, event), zh);
        }
        let spectator = crate::capture::fixture::event(2, 0, Phase::Settling);
        assert_eq!(
            phase_in(Lang::English, spectator),
            "Waiting for settlement."
        );
        assert_eq!(
            phase_in(Lang::SimplifiedChinese, spectator),
            "正在等待结算。"
        );
        assert_eq!(estimate_in(Lang::English), "Estimated");
        assert_eq!(estimate_in(Lang::SimplifiedChinese), "估算");
    }

    #[test]
    fn chart_duration_is_a_limit_even_with_a_partial_window() {
        assert!(matches!(seconds(60).as_str(), "60 s max" | "最多 60 秒"));
    }

    #[test]
    fn accepts_only_the_codes_the_gui_passes() {
        assert_eq!(Lang::from_code("en"), Some(Lang::English));
        assert_eq!(Lang::from_code("zh-CN"), Some(Lang::SimplifiedChinese));
        assert_eq!(Lang::from_code("zh"), None);
        assert_eq!(Lang::from_code("system"), None);
    }

    #[test]
    fn operators_missing_from_the_name_table_show_their_codename() {
        // Tests never set the name table, so every operator falls back to its codename.
        assert_eq!(operator("char_143_ghost"), "ghost");
        assert_eq!(operator("char_1001_amiya2"), "amiya2");
        assert_eq!(operator("odd"), "odd");
    }
}
