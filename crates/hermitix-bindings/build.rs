//! UniFFI scaffolding 生成（UDL 路线）：编译期由 src/hermitix.udl 生成
//! `hermitix.uniffi.rs` 到 OUT_DIR，lib.rs 再以 include_scaffolding! 纳入。

fn main() {
    uniffi::generate_scaffolding("./src/hermitix.udl")
        .expect("generate scaffolding from src/hermitix.udl");
    println!("cargo:rerun-if-changed=src/hermitix.udl");
}
