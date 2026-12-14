//! ui 的测试（2/2，按规则 22 拆出）。

use super::input::gdk_button_to_proto;
#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod gdk_button_tests {
    use super::gdk_button_to_proto;

    #[test]
    fn gdk_numbers_map_to_protocol_numbers() {
        // GDK 1/2/3 = 左/中/右；协议 0/1/2 = 左/右/中（两者顺序不同，别抄错）。
        assert_eq!(gdk_button_to_proto(1), Some(0));
        assert_eq!(gdk_button_to_proto(2), Some(2));
        assert_eq!(gdk_button_to_proto(3), Some(1));
        assert_eq!(gdk_button_to_proto(8), Some(3));
        assert_eq!(gdk_button_to_proto(9), Some(4));
    }

    #[test]
    fn wheel_and_unknown_buttons_are_not_mapped() {
        // 滚轮 4/5 与未知号一律 None——绝不折叠成左键（那条老路就是 bug）。
        assert_eq!(gdk_button_to_proto(4), None);
        assert_eq!(gdk_button_to_proto(5), None);
        assert_eq!(gdk_button_to_proto(0), None);
        assert_eq!(gdk_button_to_proto(6), None);
    }
}

#[cfg(test)]
mod window_mode_immersive_map_tests {
    use crate::ui::{immersive_from_window_mode, ImmersiveMode};
    #[test]
    fn window_mode_maps_to_immersive_one_to_one() {
        assert_eq!(
            immersive_from_window_mode(hermitix_core::WindowMode::Fullscreen),
            ImmersiveMode::Fullscreen
        );
        assert_eq!(
            immersive_from_window_mode(hermitix_core::WindowMode::Borderless),
            ImmersiveMode::Borderless
        );
        assert_eq!(
            immersive_from_window_mode(hermitix_core::WindowMode::Window),
            ImmersiveMode::Windowed
        );
    }

    #[test]
    fn three_window_modes_map_to_three_distinct_immersives() {
        let all = [
            immersive_from_window_mode(hermitix_core::WindowMode::Fullscreen),
            immersive_from_window_mode(hermitix_core::WindowMode::Borderless),
            immersive_from_window_mode(hermitix_core::WindowMode::Window),
        ];
        assert_ne!(all[0], all[1], "全屏与无边框不可同态");
        assert_ne!(all[0], all[2]);
        assert_ne!(all[1], all[2]);
    }
}
