//! model.rs 的单元测试（规则 22 拆出：母件 ≤800 行）。
//!
//! 覆盖：枚举序列化、Rekey 载荷/Ack 往返、HostCommand 变体、错误码结构。

use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{
        negotiate_version, FRAME_META_MAGIC, PROTOCOL_VERSION, PROTOCOL_VERSION_LEGACY,
    };

    #[test]
    fn rekey_control_messages_roundtrip_json() {
        let cmd = HostCommand::Rekey {
            payload_hex: "00".repeat(44),
        };
        let json = serde_json::to_string(&cmd).expect("序列化");
        let back: HostCommand = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, cmd, "REKEY 请求必须原样往返");

        let ack = RekeyAck {
            new_pub: [5u8; 32],
            switch_at_seq: 987_654,
        };
        let json = serde_json::to_string(&ack).expect("序列化");
        let back: RekeyAck = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, ack, "REKEY 确认必须原样往返");
    }

    #[test]
    fn rekey_control_messages_reject_bad_payload() {
        assert!(serde_json::from_str::<HostCommand>(r#"{"rekey":{}}"#).is_err());
        assert!(serde_json::from_str::<HostCommand>(r#"{"unknown_cmd":1}"#).is_err());
        assert!(serde_json::from_str::<RekeyAck>(r#"{"new_pub":[1,2,3]}"#).is_err());
    }
    /// 修饰键状态机（D3）：入集、重复幂等、分离清除、失焦清空、快照时序。
    #[test]
    fn mod_state_tracks_and_snapshots_modifiers() {
        let mut st = ModState::new();
        assert!(st.snapshot().is_empty());
        // 非修饰键按下不改变集合（快照即空修饰组合）
        assert_eq!(st.press("a"), Mods::default());
        // ctrl 后 shift 入集
        assert_eq!(st.press("ctrl"), Mods::CTRL);
        assert_eq!(st.press("shift"), Mods::CTRL.union(Mods::SHIFT));
        // 重复键入幂等
        assert_eq!(st.press("ctrl"), Mods::CTRL.union(Mods::SHIFT));
        // 松开单个修饰只清该位
        assert_eq!(st.release("ctrl"), Mods::SHIFT);
        // 非修饰键松开无副作用
        assert_eq!(st.release("a"), Mods::SHIFT);
        // 非修饰键名不识别为修饰
        assert_eq!(modifier_for_key("enter"), None);
        assert_eq!(modifier_for_key("KeyA"), None);
        assert_eq!(modifier_for_key("win"), Some(Mods::WIN));
        // 失焦清空防粘滞
        st.press("ctrl");
        st.clear();
        assert!(st.snapshot().is_empty());
    }

    /// Chord 序列化往返：修饰位、裸修饰（key=None）、Tap 相位无损。
    #[test]
    fn chord_roundtrip() {
        let ev = InputEvent::Chord {
            mods: Mods::CTRL.union(Mods::ALT),
            key: Some("KeyF1".into()),
            phase: Phase::Tap,
        };
        let json = serde_json::to_string(&ev).unwrap();
        let back: InputEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ev);
        // 裸修饰事件（key=None，持/放）
        let bare = InputEvent::Chord {
            mods: Mods::SHIFT,
            key: None,
            phase: Phase::Down,
        };
        let back: InputEvent =
            serde_json::from_str(&serde_json::to_string(&bare).unwrap()).unwrap();
        assert_eq!(back, bare);
    }

    /// Key ≡ Chord 等价转换（D1）：既有 Key 事件可无损映射为空修饰 Chord。
    #[test]
    fn key_chord_equivalence() {
        for (key, down) in [("a", true), ("F5", false), ("kp_1", true)] {
            let k = InputEvent::Key {
                key: key.into(),
                down,
            };
            let c = InputEvent::chord_from_key(key, down);
            match (&k, &c) {
                (
                    InputEvent::Key { key: k1, down: d1 },
                    InputEvent::Chord {
                        mods,
                        key: k2,
                        phase,
                    },
                ) => {
                    assert_eq!(k1, k2.as_deref().unwrap());
                    assert!(mods.is_empty());
                    assert_eq!(*d1, *phase == Phase::Down);
                }
                _ => panic!("形态不符"),
            }
        }
    }

    #[test]
    fn nack_code_field_is_backward_compatible() {
        let ev = InputEvent::Nack {
            seq: 7,
            reason: "无权限".into(),
            code: 0xA002,
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains("40962"), "载荷应带稳定错误码：{json}");
        // 旧端载荷（无 code 字段）→ 反序列化为 0（未细分），不得解析失败。
        let legacy: InputEvent =
            serde_json::from_str(r#"{"Nack":{"seq":7,"reason":"旧端"}}"#).expect("旧载荷应可解析");
        assert_eq!(
            legacy,
            InputEvent::Nack {
                seq: 7,
                reason: "旧端".into(),
                code: 0,
            }
        );
    }

    #[test]
    fn host_command_report_carries_code() {
        let report =
            HostCommandReport::with_code(HostCommandOutcome::Unsupported, "未获授管理权限", 0xA002);
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("40962"), "回执应带码：{json}");
        let back: HostCommandReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.code, 0xA002);
        // 旧端载荷（无 code 字段）→ 0。
        let legacy: HostCommandReport =
            serde_json::from_str(r#"{"outcome":"unsupported","detail":"旧端"}"#)
                .expect("旧回执应可解析");
        assert_eq!(legacy.code, 0);
    }

    /// ②b：ListApps 线形态锁定 + 回执 payload 域往返（无 payload 的回执
    /// 不得新增字段——旧端 JSON 形态不变）。
    #[test]
    fn list_apps_command_and_report_payload_roundtrip() {
        // 指令形状：无载荷单元变体 = 裸字符串；枚举 rename_all="lowercase"
        // （连写小写，与 "reboot"/"setcapturemonitor" 同口径）→ "listapps"。
        assert_eq!(
            serde_json::to_string(&HostCommand::ListApps).unwrap(),
            "\"listapps\""
        );
        let back: HostCommand = serde_json::from_str("\"listapps\"").unwrap();
        assert_eq!(back, HostCommand::ListApps);
        // 带 payload 回执往返。
        let mut report = HostCommandReport::new(HostCommandOutcome::Accepted, "应用目录已回传");
        report.payload = Some("[{\"id\":\"app-1\"}]".into());
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("payload"), "带载荷回执必须带字段：{json}");
        let back: HostCommandReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.payload.as_deref(), Some("[{\"id\":\"app-1\"}]"));
        // 无 payload 回执：字段不落（旧端线形态）。
        let plain =
            serde_json::to_string(&HostCommandReport::new(HostCommandOutcome::Accepted, "ok"))
                .unwrap();
        assert!(!plain.contains("payload"), "无载荷回执不得带字段：{plain}");
        // 旧端回执（无 payload 字段）→ None。
        let legacy: HostCommandReport =
            serde_json::from_str(r#"{"outcome":"accepted","detail":"ok"}"#).unwrap();
        assert_eq!(legacy.payload, None);
    }

    /// ②c：CaptureTarget 线形态锁定——带载荷结构体变体（外部标签）：
    /// `{"capturetarget":{"app_id":"…"}}`（变体名 lowercase 全连写，
    /// 与 "listapps"/"setcapturemonitor" 同口径）。
    #[test]
    fn capture_target_command_wire_shape() {
        let cmd = HostCommand::CaptureTarget {
            app_id: "app-1".into(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert_eq!(json, r#"{"capturetarget":{"app_id":"app-1"}}"#);
        let back: HostCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cmd, "CaptureTarget 必须原样往返");
        // 保留 id「desktop」是普通字符串值（无专门线形态，主机侧解释语义）。
        let desk = serde_json::to_string(&HostCommand::CaptureTarget {
            app_id: CAPTURE_TARGET_DESKTOP.into(),
        })
        .unwrap();
        assert!(
            desk.contains("\"desktop\""),
            "desktop id 必须原样出现：{desk}"
        );
        // 未知 app_id 值不校验（校验归主机目录查询；线层只保形状）。
        let empty =
            serde_json::from_str::<HostCommand>(r#"{"capturetarget":{"app_id":""}}"#).unwrap();
        assert_eq!(
            empty,
            HostCommand::CaptureTarget {
                app_id: String::new()
            }
        );
    }
    /// Touch 事件序列化往返（R3）：指 id、相位、归一化坐标、压感。
    #[test]
    fn touch_roundtrip() {
        let ev = InputEvent::Touch {
            id: 2,
            phase: TouchPhase::Move,
            nx: 0.5,
            ny: 0.25,
            pressure: 0.75,
        };
        let back: InputEvent = serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(back, ev);
    }

    /// 旧端兼容：反序列化旧 JSON 仍成功（新变体不破坏旧变体）。
    #[test]
    fn legacy_variants_still_deserialize() {
        let ev: InputEvent = serde_json::from_str(r#"{"Key":{"key":"a","down":true}}"#).unwrap();
        assert_eq!(
            ev,
            InputEvent::Key {
                key: "a".into(),
                down: true
            }
        );
    }

    /// 修饰位掩码：并/差/包含与按下-释放顺序（CTRL→ALT→SHIFT→WIN）。
    #[test]
    fn mods_bitops_and_sequence() {
        let m = Mods::CTRL.union(Mods::WIN).union(Mods::SHIFT);
        assert!(m.contains(Mods::WIN) && m.contains(Mods::CTRL) && !m.contains(Mods::ALT));
        let seq: Vec<Mods> = m.press_sequence().collect();
        assert_eq!(seq, vec![Mods::CTRL, Mods::SHIFT, Mods::WIN]);
        let rel: Vec<Mods> = m.release_sequence().collect();
        assert_eq!(rel, vec![Mods::WIN, Mods::SHIFT, Mods::CTRL]);
        assert_eq!(m.difference(Mods::WIN), Mods::CTRL.union(Mods::SHIFT));
        assert_eq!(Mods::CTRL.label(), "Ctrl");
        assert_eq!(Mods::default().label(), "无");
    }

    /// FrameMeta 尾随段附加/剥离往返，且剥离后 unpack_payload 语义不变。
    #[test]
    fn frame_meta_append_strip_roundtrip() {
        let hdr = [1u8, 2, 3, 4];
        let payload = tag_payload(MediaKind::H264, &hdr);
        let meta = FrameMeta {
            color_depth: ColorDepth::Hdr10,
            color_space: ColorSpace::Bt2020Pq,
            display_slot: 1,
            max_luminance_nits: Some(1000),
            mirror: false,
        };
        let with_meta = append_frame_meta(&payload, &meta);
        let (stripped, got) = strip_frame_meta(&with_meta).unwrap();
        assert_eq!(stripped, payload);
        assert_eq!(got, meta);
        let (kind, data) = unpack_payload(stripped).unwrap();
        assert_eq!(kind, MediaKind::H264);
        assert_eq!(data, hdr);
    }

    /// R6 P2（v0.11）：mirror 标记随 meta 往返；**旧端 JSON 无 mirror
    /// 字段时按 serde(default) 解析为 false**——新客户端连旧主机不收铺满。
    #[test]
    fn frame_meta_mirror_roundtrip_and_legacy_default() {
        let payload = tag_payload(MediaKind::H264, b"frame");
        let meta = FrameMeta {
            mirror: true,
            ..FrameMeta::default()
        };
        let with_meta = append_frame_meta(&payload, &meta);
        let (stripped, got) = strip_frame_meta(&with_meta).unwrap();
        assert_eq!(stripped, payload);
        assert!(got.mirror, "复制模式标记必须随帧到达");
        // 旧端 meta（v0.11 前的四字段 JSON）：反序列化得 mirror=false。
        let legacy = r#"{"color_depth":"sdr8","color_space":"srgb","display_slot":0,"max_luminance_nits":null}"#;
        let got: FrameMeta = serde_json::from_str(legacy).unwrap();
        assert!(!got.mirror, "旧端 meta 缺字段 → 默认 false（不误铺满）");
    }

    /// 无尾随段/坏尾随段 → strip 返回 None（旧端载荷原样可用）。
    #[test]
    fn frame_meta_strip_rejects_invalid() {
        let payload = tag_payload(MediaKind::Jpeg, b"jpeg");
        assert!(strip_frame_meta(&payload).is_none());
        // 坏 JSON（尾注布局：json 在前，魔数 + len 收尾）
        let mut bad = payload.clone();
        bad.extend_from_slice(b"{}");
        bad.extend_from_slice(&FRAME_META_MAGIC);
        bad.extend_from_slice(&2u16.to_be_bytes());
        assert!(strip_frame_meta(&bad).is_none());
        // json_len = 0
        let mut zero = payload.clone();
        zero.extend_from_slice(&FRAME_META_MAGIC);
        zero.extend_from_slice(&0u16.to_be_bytes());
        assert!(strip_frame_meta(&zero).is_none());
    }

    /// R1 HDR（v0.7）：H265 kind 字节编号 2（只追加不改既有编号），线格式
    /// 往返一致；未知编号（3+）仍返回 None（旧客户端收 H265 帧时跳过不崩）。
    #[test]
    fn media_kind_h265_line_format() {
        assert_eq!(MediaKind::H265.to_byte(), 2);
        assert_eq!(MediaKind::from_byte(2), Some(MediaKind::H265));
        assert_eq!(MediaKind::from_byte(2).unwrap().label(), "H.265");
        let payload = tag_payload(MediaKind::H265, b"hevc-stream");
        assert_eq!(payload[0], 2);
        let (kind, data) = unpack_payload(&payload).unwrap();
        assert_eq!(kind, MediaKind::H265);
        assert_eq!(data, b"hevc-stream");
        assert_eq!(MediaKind::from_byte(3), None);
    }

    /// 版本协商：取小、0 视为无效回落 LEGACY、高版本按本端能力降级。
    #[test]
    fn version_negotiation() {
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION, PROTOCOL_VERSION),
            PROTOCOL_VERSION
        );
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION, PROTOCOL_VERSION_LEGACY),
            PROTOCOL_VERSION_LEGACY
        );
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION, 0),
            PROTOCOL_VERSION_LEGACY
        );
        assert_eq!(negotiate_version(PROTOCOL_VERSION, 9), PROTOCOL_VERSION);
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION_LEGACY, PROTOCOL_VERSION),
            PROTOCOL_VERSION_LEGACY
        );
    }
}
