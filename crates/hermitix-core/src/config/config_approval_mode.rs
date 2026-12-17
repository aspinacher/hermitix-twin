//! approval_mode 默认翻开（阶段2a ③，2026-12-17 用户裁决——主机审批列表为默认路径）与
//! approval_mode_ui 勾选态持久化（阶段2b 遗留②修复）专用断言：
//! config_tests.rs 并行任务在用、不碰，新断言落独立文件。
//!
//! 纯 serde 断言（无盘/无 env）：默认值 + 旧配置缺字段回兼容 + 显式值保留 + 序列化往返。

#[cfg(test)]
mod tests {
    // 与 config_tests 同纪律：测试对象在 config，显式 crate 路径最稳。
    use crate::config::*;

    /// 默认 true：Default::default() 即 approval_mode=true（主机审批列表为默认路径）。
    #[test]
    fn approval_mode_default_is_true() {
        assert!(
            Config::default().approval_mode,
            "默认应 approval_mode=true（2026-12-17 用户裁决）"
        );
    }

    /// 旧配置缺 approval_mode → serde 默认 true（升级路径不断：存量安装缺字段也进审批默认）。
    /// 注意：role/device_name 等是必填字段（无 serde 默认）——旧配置 JSON 须含它们，
    /// 与 twin tests_c 的 legacy_config 测试同款字段集。
    #[test]
    fn approval_mode_missing_field_reads_true() {
        let legacy =
            r#"{"device_name":"old-box","port":48010,"role":"Dual","fps":20,"jpeg_quality":72}"#;
        let cfg: Config = serde_json::from_str(legacy).unwrap();
        assert!(
            cfg.approval_mode,
            "旧配置缺 approval_mode 应按 serde 默认读 true"
        );
    }

    /// 显式值原样保留：false = PIN 回落流程原样（用户仍可关）；true = 主机审批。
    #[test]
    fn approval_mode_explicit_values_are_preserved() {
        let on: Config = serde_json::from_str(
            r#"{"device_name":"x","port":48010,"role":"Dual","fps":20,"jpeg_quality":72,"approval_mode":true}"#,
        )
        .unwrap();
        assert!(on.approval_mode);
        let off: Config = serde_json::from_str(
            r#"{"device_name":"x","port":48010,"role":"Dual","fps":20,"jpeg_quality":72,"approval_mode":false}"#,
        )
        .unwrap();
        assert!(
            !off.approval_mode,
            "显式 false = PIN 回落流程原样保留（用户仍可关）"
        );
    }

    /// 显式 false 必须能持久化（序列化往返）：PIN 回落不被静默翻回主机审批。
    #[test]
    fn approval_mode_explicit_false_roundtrips() {
        // 字面量 + ..Default（避开 clippy::field_reassign_with_default）。
        let cfg = Config {
            approval_mode: false,
            ..Default::default()
        };
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(
            text.contains("\"approval_mode\":false"),
            "显式 false 应进序列化产物：{text}"
        );
        let back: Config = serde_json::from_str(&text).unwrap();
        assert!(!back.approval_mode, "读回应保留显式 false");
    }

    /// approval_mode_ui（阶段2b 遗留②修复）：勾选态持久化。默认 false——PIN 流程为
    /// 默认，审批模式须用户显式勾选（配对码卡复选框）才进入。
    #[test]
    fn approval_mode_ui_default_is_false() {
        assert!(
            !Config::default().approval_mode_ui,
            "默认应 approval_mode_ui=false（审批模式须显式勾选）"
        );
    }

    /// 旧配置缺 approval_mode_ui → serde 默认 false（升级路径不断：存量安装保持 PIN 流程）。
    #[test]
    fn approval_mode_ui_missing_field_reads_false() {
        let legacy =
            r#"{"device_name":"old-box","port":48010,"role":"Dual","fps":20,"jpeg_quality":72}"#;
        let cfg: Config = serde_json::from_str(legacy).unwrap();
        assert!(
            !cfg.approval_mode_ui,
            "旧配置缺 approval_mode_ui 应按 serde 默认读 false"
        );
    }

    /// 显式勾选持久化（序列化往返）：重启后复选框据此恢复勾选（审批模式意图不丢）。
    #[test]
    fn approval_mode_ui_roundtrips() {
        let cfg = Config {
            approval_mode_ui: true,
            ..Default::default()
        };
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(
            text.contains("\"approval_mode_ui\":true"),
            "显式 true 应进序列化产物：{text}"
        );
        let back: Config = serde_json::from_str(&text).unwrap();
        assert!(back.approval_mode_ui, "读回应保留显式 true");
    }
}
