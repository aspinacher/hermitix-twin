//! 虚拟鼠标协议：驱动与客户端之间的 HID 报告约定。
//!
//! 本文件是**唯一权威定义**。驱动侧（C++，`driver/`）与客户端侧（Rust）
//! 都必须与本文件一致；改动此处必须同步改驱动并升 `REPORT_VERSION`。
//!
//! 协议来源：Sunshine `src/platform/windows/virtual_mouse.cpp` 的事实性
//! 接口（VID/PID/报告布局）。仅复刻协议常量与语义，不含其实现代码。

/// 报告版本。任何字段布局变更都必须递增。
pub const REPORT_VERSION: u8 = 1;

/// USB Vendor ID（Zako 虚拟鼠标）。
pub const VMOUSE_VID: u16 = 0x1ACE;
/// USB Product ID。
pub const VMOUSE_PID: u16 = 0x0002;

/// HID 输出报告 ID。
pub const OUTPUT_REPORT_ID: u8 = 0x02;
/// 输出报告总长度（含 report ID 字节）。
pub const OUTPUT_REPORT_SIZE: usize = 8;

/// 按钮位（可 OR 组合）。
pub mod buttons {
    pub const LEFT: u8 = 0x01;
    pub const RIGHT: u8 = 0x02;
    pub const MIDDLE: u8 = 0x04;
    /// X1 / Back
    pub const SIDE: u8 = 0x08;
    /// X2 / Forward
    pub const EXTRA: u8 = 0x10;
}

/// 单次移动增量的取值范围（int16）。
pub const DELTA_MIN: i32 = -32767;
pub const DELTA_MAX: i32 = 32767;

/// 把增量钳到 int16 可表示范围。
pub fn clamp_delta(d: i32) -> i16 {
    d.clamp(DELTA_MIN, DELTA_MAX) as i16
}

/// 构造 8 字节 HID 输出报告。
///
/// 布局（小端）：
/// ```text
/// [0] report ID = 0x02
/// [1] buttons   (bitmask)
/// [2] dx 低字节  [3] dx 高字节
/// [4] dy 低字节  [5] dy 高字节
/// [6] scroll_v  (int8, 正 = 上)
/// [7] scroll_h  (int8, 正 = 右)
/// ```
pub fn build_report(
    button_state: u8,
    dx: i16,
    dy: i16,
    scroll_v: i8,
    scroll_h: i8,
) -> [u8; OUTPUT_REPORT_SIZE] {
    [
        OUTPUT_REPORT_ID,
        button_state,
        (dx & 0xFF) as u8,
        ((dx >> 8) & 0xFF) as u8,
        (dy & 0xFF) as u8,
        ((dy >> 8) & 0xFF) as u8,
        scroll_v as u8,
        scroll_h as u8,
    ]
}

/// 按钮状态迁移：按下置位，抬起清位。
pub fn apply_button(current: u8, mask: u8, release: bool) -> u8 {
    if release {
        current & !mask
    } else {
        current | mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_layout_is_stable() {
        // 这条断言是协议契约：布局一改就必须同步驱动。
        let r = build_report(0b0000_0101, 0x0102, -0x0304, 1, -1);
        assert_eq!(r[0], 0x02, "report id");
        assert_eq!(r[1], 0b0000_0101, "buttons");
        // dx = 0x0102 小端 → [0x02, 0x01]
        assert_eq!((r[2], r[3]), (0x02, 0x01), "dx little-endian");
        // dy = -0x0304 = 0xFCFC → [0xFC, 0xFC]
        assert_eq!((r[4], r[5]), (0xFC, 0xFC), "dy little-endian");
        assert_eq!(r[6], 1, "scroll v");
        assert_eq!(r[7], 0xFF, "scroll h (-1)");
        assert_eq!(r.len(), OUTPUT_REPORT_SIZE);
    }

    #[test]
    fn negative_delta_roundtrips() {
        for d in [-32767i16, -1000, -1, 0, 1, 1000, 32767] {
            let r = build_report(0, d, d, 0, 0);
            let back = i16::from_le_bytes([r[2], r[3]]);
            assert_eq!(back, d, "dx roundtrip for {d}");
            let back_y = i16::from_le_bytes([r[4], r[5]]);
            assert_eq!(back_y, d, "dy roundtrip for {d}");
        }
    }

    #[test]
    fn clamp_guards_int16_overflow() {
        assert_eq!(clamp_delta(100_000), 32767);
        assert_eq!(clamp_delta(-100_000), -32767);
        assert_eq!(clamp_delta(42), 42);
    }

    #[test]
    fn button_transitions_are_correct() {
        let s = apply_button(0, buttons::LEFT, false);
        assert_eq!(s, buttons::LEFT);
        // 叠加右键不清左键
        let s = apply_button(s, buttons::RIGHT, false);
        assert_eq!(s, buttons::LEFT | buttons::RIGHT);
        // 抬左键不影响右键
        let s = apply_button(s, buttons::LEFT, true);
        assert_eq!(s, buttons::RIGHT);
    }

    #[test]
    fn button_masks_are_distinct_bits() {
        let all = [
            buttons::LEFT,
            buttons::RIGHT,
            buttons::MIDDLE,
            buttons::SIDE,
            buttons::EXTRA,
        ];
        for (i, &a) in all.iter().enumerate() {
            assert_eq!(a.count_ones(), 1, "每个按钮必须是单独一位");
            for &b in &all[i + 1..] {
                assert_eq!(a & b, 0, "按钮位不得重叠");
            }
        }
    }
}
