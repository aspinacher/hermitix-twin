//! 应用日志汇聚（双窗口修复的配套件）。
//!
//! 背景：main.rs 声明 `windows_subsystem = "windows"` 后进程不再有控制台，
//! 原有 `tracing` stdout 输出在发布版不可见。本模块把 tracing 事件与 UI 状态
//! 消息统一汇入一条内存环形缓冲，供 UI 底部「日志面板」查看（默认折叠，
//! 用户可手动展开/收起）。
//!
//! 分层职责：
//! - `SinkLayer`（tracing Layer）：捕获全 crate 事件，级别取 `metadata.level()`；
//! - `push_ui`：UI 自身状态流转（阶段/失败/设置保存）显式入列，target="ui"；
//! - 缓冲区有界（`CAPACITY` 行），新行从尾部进、旧行从头部挤出，O(1) 摊销。

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// 日志面板保留的最大行数；更早的行被挤出（原型阶段排障够用，内存有界）。
pub const CAPACITY: usize = 500;

/// 日志级别（与 tracing 级别一一对应，Debug 兜底 trace/debug）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// 面板单行级别标签。
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }

    /// GTK TextTag 名（标签样式：错误红/告警橙/调试灰）。
    pub fn tag_name(self) -> &'static str {
        match self {
            LogLevel::Debug => "log-debug",
            LogLevel::Info => "log-info",
            LogLevel::Warn => "log-warn",
            LogLevel::Error => "log-error",
        }
    }

    /// 状态栏摘要用的级别短标记。
    pub fn badge(self) -> &'static str {
        match self {
            LogLevel::Debug => "·",
            LogLevel::Info => "",
            LogLevel::Warn => "⚠ ",
            LogLevel::Error => "✖ ",
        }
    }
}

/// 一条日志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Unix 毫秒（展示时转当日 HH:MM:SS，见 `clock`）。
    pub millis: u64,
    pub level: LogLevel,
    /// 来源：tracing target（如 `hermitix_capture::dxgi`）或 `"ui"`。
    pub target: String,
    pub message: String,
}

fn buffer() -> &'static Mutex<VecDeque<LogLine>> {
    static BUFFER: OnceLock<Mutex<VecDeque<LogLine>>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(VecDeque::with_capacity(CAPACITY)))
}

/// 当前 Unix 毫秒（时钟异常时退 0，面板显示 00:00:00 而非 panic）。
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 追加一行；超出 `CAPACITY` 从头部挤出。锁被污染时静默丢弃（日志不致命）。
pub fn push(level: LogLevel, target: &str, message: &str) {
    if let Ok(mut buf) = buffer().lock() {
        if buf.len() == CAPACITY {
            buf.pop_front();
        }
        buf.push_back(LogLine {
            millis: now_millis(),
            level,
            target: target.to_string(),
            message: message.to_string(),
        });
    }
}

/// UI 侧状态入列（target="ui"）。
pub fn push_ui(level: LogLevel, message: &str) {
    push(level, "ui", message);
}

/// 快照（旧 → 新）。
pub fn snapshot() -> Vec<LogLine> {
    buffer()
        .lock()
        .map(|buf| buf.iter().cloned().collect())
        .unwrap_or_default()
}

/// 清空（仅测试复位用；面板入口未接线前不计入 bin 表面积）。
#[cfg(test)]
pub fn clear() {
    if let Ok(mut buf) = buffer().lock() {
        buf.clear();
    }
}

/// 最近一行（状态栏摘要）。
pub fn latest() -> Option<LogLine> {
    buffer().lock().ok().and_then(|buf| buf.back().cloned())
}

/// 当日时钟 `HH:MM:SS`（跨天的日期不进缓冲，调日期无收益；调时刻足够）。
pub fn clock(millis: u64) -> String {
    let secs = (millis / 1000) % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// 面板单行文本：`12:00:01 INFO ui 主机 · 推流中（PC-2）`。
pub fn render(line: &LogLine) -> String {
    format!(
        "{} {} {} {}",
        clock(line.millis),
        line.level.label(),
        line.target,
        line.message
    )
}

/// 状态栏摘要文本：空缓冲给固定占位，避免空白状态栏。
pub fn latest_status() -> String {
    match latest() {
        Some(line) => format!(
            "{}{} {}",
            clock(line.millis),
            line.level.badge(),
            line.message
        ),
        None => "状态：就绪".to_string(),
    }
}

/// tracing 图层：事件 → 环形缓冲。字段收集只取 `message` 与具名字段，
/// 无 message 时退回 metadata name（如 `event!` 裸调用）。
pub struct SinkLayer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for SinkLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let level = match *event.metadata().level() {
            tracing::Level::ERROR => LogLevel::Error,
            tracing::Level::WARN => LogLevel::Warn,
            tracing::Level::INFO => LogLevel::Info,
            _ => LogLevel::Debug,
        };
        let target = event.metadata().target().to_string();
        let mut visitor = MsgVisitor::default();
        event.record(&mut visitor);
        let message = if visitor.message.is_empty() {
            if visitor.fields.is_empty() {
                event.metadata().name().to_string()
            } else {
                visitor.fields.join(" ")
            }
        } else if visitor.fields.is_empty() {
            visitor.message
        } else {
            format!("{} {}", visitor.message, visitor.fields.join(" "))
        };
        push(level, &target, &message);
    }
}

/// 字段收集器：`record_str("message")` 与 `record_debug(message=...)` 两条路径都覆盖
/// （tracing 宏对 `format_args!` 走 debug 记录）。
#[derive(Default)]
struct MsgVisitor {
    message: String,
    fields: Vec<String>,
}

impl tracing::field::Visit for MsgVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.take(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.take(field, value.to_string());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.take(field, value.to_string());
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.take(field, value.to_string());
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.take(field, value.to_string());
    }
}

impl MsgVisitor {
    fn take(&mut self, field: &tracing::field::Field, rendered: String) {
        let rendered = rendered.trim_matches('"').to_string();
        if field.name() == "message" {
            self.message = rendered;
        } else {
            self.fields.push(format!("{}={}", field.name(), rendered));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全局环形缓冲是进程级共享的：logsink 测试全部经这把锁串行，避免
    /// 并行线程互相 push/clear 导致计数竞态。
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn reset() -> std::sync::MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear();
        guard
    }

    #[test]
    fn clock_formats_hh_mm_ss_from_unix_millis() {
        // 1970-01-01 01:02:03.500 UTC = 3723.5s
        assert_eq!(clock(3_723_500), "01:02:03");
        assert_eq!(clock(0), "00:00:00");
        // 跨天只保留当日部分（86_400s 取模）
        assert_eq!(clock(86_400_000 + 61_000), "00:01:01");
    }

    #[test]
    fn render_line_has_clock_level_target_and_message() {
        let line = LogLine {
            millis: 3_723_500,
            level: LogLevel::Warn,
            target: "ui".into(),
            message: "保存配置失败".into(),
        };
        assert_eq!(render(&line), "01:02:03 WARN ui 保存配置失败");
    }

    #[test]
    fn push_trims_from_front_when_over_capacity() {
        let _guard = reset();
        clear();
        for i in 0..CAPACITY + 5 {
            push_ui(LogLevel::Info, &format!("line-{i}"));
        }
        let snap = snapshot();
        assert_eq!(snap.len(), CAPACITY);
        assert_eq!(snap.first().unwrap().message, "line-5");
        assert_eq!(
            snap.last().unwrap().message,
            format!("line-{}", CAPACITY + 4)
        );
        clear();
    }

    #[test]
    fn latest_status_matches_latest_push() {
        let _guard = reset();
        clear();
        push_ui(LogLevel::Info, "主机 · 等待连接");
        let latest_line = latest().expect("应有最近一行");
        assert_eq!(latest_line.target, "ui");
        assert_eq!(latest_line.level, LogLevel::Info);
        let status = latest_status();
        assert!(
            status.contains("主机 · 等待连接"),
            "状态栏摘要应含最新消息: {status}"
        );
        clear();
        assert_eq!(latest_status(), "状态：就绪");
    }

    #[test]
    fn level_labels_and_tags_are_stable() {
        assert_eq!(LogLevel::Error.label(), "ERROR");
        assert_eq!(LogLevel::Error.tag_name(), "log-error");
        assert_eq!(LogLevel::Warn.badge(), "⚠ ");
        assert_eq!(LogLevel::Info.badge(), "");
        assert_eq!(LogLevel::Debug.tag_name(), "log-debug");
    }

    #[test]
    fn sink_layer_writes_event_message_and_fields_into_buffer() {
        let _guard = reset();
        clear();
        use tracing_subscriber::layer::SubscriberExt;
        let subscriber = tracing_subscriber::registry().with(SinkLayer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("hello sink");
            tracing::warn!(frames = 7, "with fields");
            tracing::debug!("buffered without filter");
        });
        let snap = snapshot();
        assert!(
            snap.iter()
                .any(|l| l.message == "hello sink" && l.level == LogLevel::Info),
            "INFO 事件应入列: {snap:?}"
        );
        let warned = snap
            .iter()
            .find(|l| l.level == LogLevel::Warn)
            .expect("WARN 事件应入列");
        assert_eq!(warned.message, "with fields frames=7");
        assert!(snap.iter().any(|l| l.level == LogLevel::Debug));
        clear();
    }
}
