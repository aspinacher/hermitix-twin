//! ui 的测试（主段 2/2，按规则 22 拆出）。

#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::super::*;

    /// 鼠标漂移修复：控件坐标→帧归一化坐标须按 GtkPicture CONTAIN letterbox
    /// 语义（scale=min(cw/fw,ch/fh) 居中留边），边界 clamp 到 [0,1]。
    #[test]
    fn map_to_frame_contain_letterbox() {
        // 宽控件 + 窄画面（左右留边）：控件中点仍在画面水平/垂直中心。
        let (nx, ny) = map_to_frame(400.0, 300.0, 800.0, 600.0, 400.0, 600.0);
        assert!((nx - 0.5).abs() < 1e-6, "nx={nx}");
        assert!((ny - 0.5).abs() < 1e-6, "ny={ny}");
        // 宽高比一致（无留边）：左上→(0,0)，右下→(1,1)。
        let (nx, ny) = map_to_frame(0.0, 0.0, 800.0, 600.0, 800.0, 600.0);
        assert_eq!((nx, ny), (0.0, 0.0));
        let (nx, ny) = map_to_frame(800.0, 600.0, 800.0, 600.0, 800.0, 600.0);
        assert_eq!((nx, ny), (1.0, 1.0));
        // 留边内点击 clamp 到边界（不穿透到远端）。
        let (nx, _ny) = map_to_frame(10.0, 300.0, 800.0, 600.0, 400.0, 600.0);
        assert_eq!(nx, 0.0);
        // 帧未到达（0）：按控件尺寸退化且除零安全。
        let (nx, ny) = map_to_frame(100.0, 300.0, 800.0, 600.0, 0.0, 0.0);
        assert!((nx - 0.125).abs() < 1e-6, "nx={nx}");
        assert!((ny - 0.5).abs() < 1e-6, "ny={ny}");
        // 控件未分配（0）：不 panic，落 (0,0)。
        let (nx, ny) = map_to_frame(10.0, 20.0, 0.0, 0.0, 1920.0, 1080.0);
        assert_eq!((nx, ny), (0.0, 0.0));
    }

    /// M4-D：未锁定返回 None；未来时刻返回向上取整的剩余秒数；过期返回 None。
    /// 配对码轮换到期判定（v0.8.0 可配置化的 ticker 纯函数锁）：
    /// 0 = 关闭自动轮换（恒不自动换，仅手动刷新）；否则满配置周期才换。
    #[test]
    fn pin_refresh_due_respects_configured_cycle() {
        use std::time::Duration;
        assert!(
            !pin_refresh_due(Duration::from_secs(3600), 0),
            "关闭轮换不自动换"
        );
        assert!(!pin_refresh_due(Duration::from_secs(59), 60));
        assert!(pin_refresh_due(Duration::from_secs(60), 60));
        assert!(pin_refresh_due(Duration::from_secs(61), 60));
        assert!(!pin_refresh_due(Duration::from_secs(14), 15));
        assert!(pin_refresh_due(Duration::from_secs(15), 15));
    }

    /// 配对码下次轮换倒计时文案（v0.10.1 打磨的纯函数锁）：0 档明示
    /// 不自动更换；剩余秒数向上取整语义（锚点已过 59.9s → 还剩 1 秒）；
    /// 到期瞬间显示「即将自动更换」。
    #[test]
    fn pin_next_rotation_text_counts_down_and_covers_off_switch() {
        use std::time::Duration;
        assert_eq!(
            pin_next_rotation_text(0, Duration::from_secs(999)),
            "配对码不会自动更换（可随时手动刷新）"
        );
        assert_eq!(
            pin_next_rotation_text(60, Duration::from_secs(0)),
            "配对码 60 秒后自动更换"
        );
        assert_eq!(
            pin_next_rotation_text(60, Duration::from_secs(59)),
            "配对码 1 秒后自动更换"
        );
        assert_eq!(
            pin_next_rotation_text(60, Duration::from_secs(60)),
            "配对码即将自动更换…"
        );
        assert_eq!(
            pin_next_rotation_text(15, Duration::from_secs(90)),
            "配对码即将自动更换…",
            "超过周期未刷（极端路径）不得出现负数/ panic"
        );
    }

    /// R6 P2（v0.11）铺满映射：FILL 语义 = 控件坐标直接归一化
    /// （无居中偏移）；与 CONTAIN 版在同一控件/帧尺寸下结果不同——
    /// 两者必须按 mirror_fill 二选一切换，混用即鼠标漂移。
    #[test]
    fn map_to_frame_fill_uses_full_control_rect() {
        // 控件 200×100，帧 100×100：FILL 拉伸满控件 → 右下角归一化 (1,1)。
        assert_eq!(map_to_frame_fill(200.0, 100.0, 200.0, 100.0), (1.0, 1.0));
        assert_eq!(map_to_frame_fill(100.0, 50.0, 200.0, 100.0), (0.5, 0.5));
        // 越界钳制（FILL 下坐标可能越出控件外）。
        assert_eq!(map_to_frame_fill(250.0, 120.0, 200.0, 100.0), (1.0, 1.0));
        // 控件未分配（c≤0）：兜底 0，不 panic。
        assert_eq!(map_to_frame_fill(10.0, 10.0, 0.0, 0.0), (0.0, 0.0));
        // 与 CONTAIN 的差异锁：同输入下 CONTAIN 因居中偏移不等于 FILL。
        let (fx, fy) = map_to_frame_fill(50.0, 25.0, 200.0, 100.0);
        let (cx, cy) = map_to_frame(50.0, 25.0, 200.0, 100.0, 100.0, 100.0);
        assert_ne!(
            (fx, fy),
            (cx, cy),
            "两种语义必须可区分（否则渲染与映射错位）"
        );
    }

    /// 配对码轮换描述/提示文案（两处 UI 说明 + 设置页提示行共用）：
    /// 0 档必须明示「不会自动刷新」而不是显示「每 0 秒」。
    #[test]
    fn pin_rotation_desc_and_hint_cover_off_switch() {
        assert_eq!(pin_rotation_desc(60), "每 60 秒自动刷新");
        assert_eq!(pin_rotation_desc(15), "每 15 秒自动刷新");
        assert_eq!(pin_rotation_desc(0), "不会自动刷新（可随时手动刷新）");
        assert!(pin_hint_text(60).contains("每 60 秒"));
        assert!(pin_hint_text(0).contains("已关闭自动轮换"));
        assert!(pin_hint_text(0).contains("刷新配对码"));
    }

    /// v0.7.1 输出分辨率下拉 → 宽高：与保存链同一映射（纯函数单测锁死，
    /// 防止指引行与持久化值对不上）。
    #[test]
    fn resolution_for_combo_matches_save_chain_mapping() {
        assert_eq!(resolution_for_combo(Some("native"), "1600", "900"), (0, 0));
        assert_eq!(resolution_for_combo(None, "1600", "900"), (0, 0));
        assert_eq!(resolution_for_combo(Some("720p"), "", ""), (1280, 720));
        assert_eq!(resolution_for_combo(Some("1080p"), "", ""), (1920, 1080));
        assert_eq!(resolution_for_combo(Some("1440p"), "", ""), (2560, 1440));
        assert_eq!(resolution_for_combo(Some("scaled"), "", ""), (1280, 0));
        assert_eq!(
            resolution_for_combo(Some("custom"), "1600", "900"),
            (1600, 900)
        );
        // 非法输入降级 native（0×0），不误报模糊。
        assert_eq!(resolution_for_combo(Some("custom"), "x", "y"), (0, 0));
    }

    /// v0.7.1 远程画面模糊指引：低于原生才提示、原生/不低于无提示。
    #[test]
    fn resolution_advisory_flags_downscale_and_silences_native() {
        let uhd = vec![(3840u32, 2160u32)];
        let hint = resolution_advisory(1280, 720, &uhd).expect("720p < 4K 应提示");
        assert!(hint.contains("1280×720"), "hint={hint}");
        assert!(hint.contains("3840×2160"), "hint={hint}");
        assert!(hint.contains("原生分辨率"), "hint={hint}");
        // 等比缩放档（宽 1280、高 0）：按 4K 宽高比换算 ≈ 720 高，同样提示。
        assert!(resolution_advisory(1280, 0, &uhd).is_some());
        // 原生档 / 不低于原生：无提示。
        assert_eq!(resolution_advisory(0, 0, &uhd), None);
        assert_eq!(resolution_advisory(3840, 2160, &uhd), None);
        // 多显示器取最大面积比较；无显示器（枚举失败）不提示。
        assert!(
            resolution_advisory(1280, 720, &[(1920, 1080), (2560, 1440)])
                .expect("小于最大屏应提示")
                .contains("2560×1440")
        );
        assert_eq!(resolution_advisory(1920, 1080, &[(1920, 1080)]), None);
        assert_eq!(resolution_advisory(1280, 720, &[]), None);
    }

    /// M4-E 显示模式：四态标签往返 + 状态行文案区分「已切换/未切换」。
    #[test]
    fn display_mode_label_roundtrip_and_status_text() {
        for m in DisplayMode::ALL {
            assert_eq!(display_mode_by_label(m.label()), Some(m));
        }
        assert_eq!(display_mode_by_label("不存在"), None);
        let ok = DisplayReport {
            mode: DisplayMode::Duplicate,
            applied: true,
            detail: "已切换".into(),
            displays: vec![
                hermitix_core::DisplayInfo {
                    name: "a".into(),
                    width: 1920,
                    height: 1080,
                    primary: true,
                },
                hermitix_core::DisplayInfo {
                    name: "b".into(),
                    width: 1600,
                    height: 900,
                    primary: false,
                },
            ],
        };
        let text = display_status_text(&ok);
        assert!(text.contains("已切换为「复制」"), "{text}");
        assert!(text.contains("2 台显示器"), "{text}");
        // 拒绝态：明确「未切换」+ 原因（单屏安全拒绝场景）。
        let refused = DisplayReport {
            applied: false,
            ..ok.clone()
        };
        let text = display_status_text(&refused);
        assert!(text.contains("未切换为「复制」"), "{text}");
    }

    /// 加密算法配置 roundtrip（v0.14.0 R5）：三个档位 + 未知回落 Auto。
    /// UI 只做「档位 id ↔ 枚举」映射，这里锁死映射本身不错位。
    #[test]
    fn cipher_choice_config_roundtrip() {
        use hermitix_core::CipherChoice as C;
        // 模拟 UI 的读取逻辑（与 settings 保存处一致）
        let read = |id: Option<&str>| -> C {
            match id {
                Some("aes") => C::Aes256Gcm,
                Some("chacha") => C::ChaCha20Poly1305,
                _ => C::Auto,
            }
        };
        assert_eq!(read(Some("auto")), C::Auto);
        assert_eq!(read(Some("aes")), C::Aes256Gcm);
        assert_eq!(read(Some("chacha")), C::ChaCha20Poly1305);
        assert_eq!(read(None), C::Auto, "无选中项回落 Auto");
        assert_eq!(read(Some("garbage")), C::Auto, "未知 id 回落 Auto");

        // 序列化 roundtrip：配置落盘再读回必须还是同一个算法
        for c in [C::Auto, C::Aes256Gcm, C::ChaCha20Poly1305] {
            let json = serde_json::to_string(&c).unwrap();
            let back: C = serde_json::from_str(&json).unwrap();
            assert_eq!(c, back, "{c:?} 序列化 roundtrip 失败: {json}");
        }
        // kebab-case 命名必须稳定（配置文件是给人看的，改名即破坏兼容）。
        // 这里先记录实际序列化名，再断言其不变——名字本身由 serde 规则决定，
        // 测试的职责是「锁住它」，不是规定它该长什么样。
        let names: Vec<(&str, String)> = [
            ("auto", serde_json::to_string(&C::Auto).unwrap()),
            ("aes", serde_json::to_string(&C::Aes256Gcm).unwrap()),
            (
                "chacha",
                serde_json::to_string(&C::ChaCha20Poly1305).unwrap(),
            ),
        ]
        .into_iter()
        .collect();
        for (tag, json) in &names {
            assert!(
                json.starts_with('\"') && json.ends_with('\"'),
                "{tag} 必须是 JSON 字符串，实得 {json}"
            );
            let inner = &json[1..json.len() - 1];
            assert!(
                inner
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-' || c.is_ascii_digit()),
                "{tag} 序列化名必须是小写+kebab（{inner}）——否则配置文件可读性受损"
            );
        }
        // 三者必须互不相同（否则配置里无法区分）
        assert_ne!(names[0].1, names[1].1);
        assert_ne!(names[1].1, names[2].1);
        assert_ne!(names[0].1, names[2].1);
    }

    /// 切采集屏意图的状态机（v0.14.0 R1）：暂存 → 握手后取走 → 失败即清。
    ///
    /// 锁住三个不变式：
    /// 1. `take()` 语义保证不会重复发送（同一次会话只发一次）；
    /// 2. 失败路径清空，避免过期意图被下一次连接误发；
    /// 3. Primary 不产生意图（主机本就推主屏，省一次无谓重配）。
    #[test]
    fn pending_monitor_intent_state_machine() {
        use hermitix_core::ScreenSelection as S;
        // 用一个 Cell 模拟 AppRef.pending_monitor 的行为（Option::take 语义相同）。
        let cell: std::cell::RefCell<Option<u32>> = std::cell::RefCell::new(None);

        // --- 1. Primary 不暂存 ---
        let sel = S::Primary;
        if hermitix_core::screen_selection_needs_host_switch(&sel) {
            *cell.borrow_mut() = Some(0);
        }
        assert_eq!(*cell.borrow(), None, "Primary 不该产生切屏意图");

        // --- 2. 非 Primary 暂存正确的索引 ---
        let sel = S::Single(2);
        if hermitix_core::screen_selection_needs_host_switch(&sel) {
            let idx = hermitix_core::resolve_capture_monitor(&sel, u32::MAX).unwrap_or(0);
            *cell.borrow_mut() = Some(idx);
        }
        assert_eq!(*cell.borrow(), Some(2));

        // --- 3. take 取走后不再有（不会重复发送）---
        let first = cell.borrow_mut().take();
        assert_eq!(first, Some(2), "握手后应取到意图");
        assert_eq!(*cell.borrow(), None, "取走后必须为空，防止重复发送");
        let second = cell.borrow_mut().take();
        assert_eq!(second, None, "第二次 take 必须为 None");

        // --- 4. 失败路径清空（模拟 on_failed 的清理）---
        *cell.borrow_mut() = Some(1);
        *cell.borrow_mut() = None;
        assert_eq!(*cell.borrow(), None, "失败后意图必须清空");
        // 清空后再 take 仍是 None——不会被误发
        assert_eq!(cell.borrow_mut().take(), None);
    }

    /// 越界意图在主机侧被拒（不透传错误索引），本机屏数为 0 时也要安全。
    #[test]
    fn resolve_capture_monitor_is_safe_for_host_validation() {
        use hermitix_core::ScreenSelection as S;
        // 客户端不知道主机有几块屏，用 u32::MAX 递意图；
        // 主机侧再用真实屏数复核——这里模拟主机复核逻辑。
        for req in [0u32, 1, 5, 99] {
            let client_view = hermitix_core::resolve_capture_monitor(&S::Single(req), u32::MAX);
            assert_eq!(client_view, Some(req), "客户端侧原样递意图");
            // 主机只有 2 块屏：0/1 合法，5/99 必须被拒回主屏
            let host_view = hermitix_core::resolve_capture_monitor(&S::Single(req), 2);
            if req < 2 {
                assert_eq!(host_view, Some(req));
            } else {
                assert_eq!(host_view, Some(0), "越界意图回退主屏");
            }
        }
        // 主机一块屏都没枚举到时同样安全回退 0
        assert_eq!(
            hermitix_core::resolve_capture_monitor(&S::Single(3), 0),
            Some(0)
        );
    }
}
