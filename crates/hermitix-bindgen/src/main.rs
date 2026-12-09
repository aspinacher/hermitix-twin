//! workspace 内置的 uniffi-bindgen CLI（M3-T01）。
//!
//! 用法（scripts/gen-bindings.sh 封装）：
//!   cargo run -p hermitix-bindgen -- generate \
//!     crates/hermitix-bindings/src/hermitix.udl --language kotlin --out-dir bindings/kotlin
//!
//! 直接转发 uniffi crate 的 CLI 实现（uniffi 的 "cli" feature），
//! 与 `cargo install uniffi-bindgen` 行为一致，但随 workspace 锁定版本、离线可用。

fn main() {
    // uniffi_bindgen_main 内部已处理错误（打印 + 退出非零）。
    uniffi::uniffi_bindgen_main();
}
