//! Hermitix Twin 共享核心：常量、错误、模型、配置。
//! 本 crate 不依赖任何 UI / 网络 / 系统库，保持纯数据层。

pub mod catalog;
pub mod cipher_policy;
pub mod config;
pub mod consts;
pub mod coupled_params;
pub mod display_profile;
pub mod error;
pub mod error_codes;
pub mod hdr_policy;
pub mod keybinding;
pub mod keys;
pub mod model;
#[cfg(test)]
mod model_tests;
pub mod paths;
pub mod pin_guard;
pub mod port_policy;
pub mod replay_window;

pub use catalog::{artwork_missing, AppCatalog, AppEntry, APP_NAME_MAX};
pub use cipher_policy::CipherChoice;
pub use config::{
    clamp_pin_refresh_secs, clamp_update_interval_min, CaptureBackend, Config, ScreenMode,
    ThemeChoice, VideoDecoderChoice, VideoEncoderChoice, PIN_REFRESH_DEFAULT_SECS,
};
pub use consts::{
    negotiate_version, CHUNK_PAYLOAD_MAX, DEFAULT_FPS, DEFAULT_JPEG_QUALITY, DEFAULT_PORT,
    FRAME_HEADER_LEN, FRAME_MAGIC, PROTOCOL_VERSION, PROTOCOL_VERSION_LEGACY, SECURE_MAGIC,
    SERVICE_TYPE,
};
pub use coupled_params::{sync_coupled_params, CoupledParam, SyncReport, SyncSource};
pub use display_profile::{
    resolve_capture_monitor, screen_selection_needs_host_switch, ClientDisplay, DisplayProfile,
    HdrMode, HostDisplay, Resolution, ScreenSelection, WindowMode,
};
pub use error::{HermitixError, Result};
pub use error_codes::{ErrorCodeEntry, AUTHORITY_CODES, ERROR_CODES};
pub use hdr_policy::{
    pack_hdr_request, resolve_hdr_decision, unpack_hdr_request, HdrDecision, HdrDisabledReason,
    HDR_REQUEST_MASK, HDR_REQUEST_SHIFT,
};
pub use keybinding::{
    migrate_legacy_keymap, parse_binding_text, probe_event_for, render_bindings_text,
    resolve_binding, validate_binding, validate_binding_table, ComboValidationError, KeyBinding,
    KeyCombo, ModName, PROBE_KEY,
};
pub use keys::{is_modifier_key, key_display_name, key_name_table, valid_key_name};
pub use model::{
    append_frame_meta, modifier_for_key, strip_frame_meta, tag_payload, unpack_payload, ColorDepth,
    ColorSpace, DeviceInfo, DisplayInfo, DisplayMode, DisplayReport, FrameHeader, FrameMeta,
    HostCommand, HostCommandOutcome, HostCommandReport, InputEvent, MediaKind, ModState, Mods,
    Phase, RekeyAck, RoleMode, TouchPhase, CAPTURE_TARGET_DESKTOP,
};
pub use pin_guard::{
    PinAttemptOutcome, PinAttemptState, PinGuardRegistry, PIN_LOCK_SECS, PIN_MAX_FAILURES,
};
pub use port_policy::{
    port_candidates, port_in_range, PortMode, PORT_FALLBACK_RANGE, PORT_MAX, PORT_MIN,
};
pub use replay_window::{ReplayPolicy, ReplayWindow, REPLAY_WINDOW_BITS, REPLAY_WINDOW_WORDS};
