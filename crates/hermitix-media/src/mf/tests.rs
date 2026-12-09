//! mf 的测试（按规则 22 拆出）。

use super::*;

#[test]
fn default_encoding_settings_match_current_behavior() {
    // v0.4.0.1：默认帧率 20 → 30（跟手性），其余沿用估算语义。
    assert_eq!(DEFAULT_FPS, 30);
    assert_eq!(DEFAULT_BITRATE_KBPS, 0);
    assert_eq!(frame_duration_100ns(DEFAULT_FPS), 333_333);
    assert_eq!(bitrate_bps(1280, 720, 80, DEFAULT_BITRATE_KBPS), 3_686_400);
    assert_eq!(bitrate_bps(320, 240, 80, DEFAULT_BITRATE_KBPS), 1_000_000);
}

#[test]
fn explicit_encoding_settings_are_clamped_and_override_estimation() {
    assert_eq!(clamp_fps(0), 1);
    assert_eq!(clamp_fps(30), 30);
    assert_eq!(clamp_fps(241), 240);
    assert_eq!(frame_duration_100ns(30), 333_333);

    assert_eq!(clamp_bitrate_kbps(0), 0);
    assert_eq!(clamp_bitrate_kbps(1), 500);
    assert_eq!(clamp_bitrate_kbps(2_000), 2_000);
    assert_eq!(clamp_bitrate_kbps(100_001), 100_000);
    assert_eq!(bitrate_bps(1280, 720, 80, 2_000), 2_000_000);
}

#[test]
fn h264_level_follows_resolution_and_frame_rate() {
    assert_eq!(h264_level(1280, 720, 30), 31);
    assert_eq!(h264_level(1920, 1080, 30), 40);
    assert_eq!(h264_level(1920, 1080, 60), 42);
    assert_eq!(h264_level(2560, 1440, 60), 51);
    assert_eq!(h264_level(3840, 2160, 60), 52);
    assert_eq!(h264_level(7680, 4320, 30), 60);
    // 超出标准 6.2 能力时仍返回明确的最大 Level，由真实 MFT 拒绝并触发兼容回退。
    assert_eq!(h264_level(7680, 4320, 240), 62);
}
