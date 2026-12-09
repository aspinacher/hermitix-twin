//! R-22：设置页**采集闭包**的单元测试。
//!
//! 补上设置页「零自动化覆盖」的既有缺口（本轮改造把「读控件 → 写配置」下沉到
//! 各节闭包后，这段逻辑终于可测）。
//!
//! 覆盖：
//! - 正例：各节闭包按登记顺序生效；
//! - 反例：任一节校验失败 → **后续节不再执行**（配合调用方丢弃暂存副本 → 真实配置
//!   不被半写），这正是旧实现 panic 的反面。

#[allow(unused_imports)]
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 正例：全部成功 → 各节写入都生效。
#[test]
fn collectors_apply_in_order() {
    let mut staged = Config::default();
    let collectors: Vec<SettingCollector> = vec![
        std::boxed::Box::new(|cfg: &mut Config| {
            cfg.fps = 60;
            Ok(())
        }),
        std::boxed::Box::new(|cfg: &mut Config| {
            cfg.bitrate_kbps = 20_000;
            Ok(())
        }),
    ];
    collect_into_staged(&collectors, &mut staged).expect("全部成功");
    assert_eq!(staged.fps, 60);
    assert_eq!(staged.bitrate_kbps, 20_000);
}

/// 反例：中间节校验失败 → 报错且**后续节不再执行**（真实配置由调用方丢弃暂存副本保护）。
#[test]
fn collector_error_stops_before_later_collectors() {
    let mut staged = Config::default();
    let later_ran = Arc::new(AtomicBool::new(false));
    let collectors: Vec<SettingCollector> = vec![
        std::boxed::Box::new(|cfg: &mut Config| {
            cfg.fps = 60;
            Ok(())
        }),
        std::boxed::Box::new(|_cfg: &mut Config| Err("请选择帧率".to_string())),
        std::boxed::Box::new({
            let later_ran = later_ran.clone();
            move |_cfg: &mut Config| {
                later_ran.store(true, Ordering::SeqCst);
                Ok(())
            }
        }),
    ];
    let err = collect_into_staged(&collectors, &mut staged).expect_err("中间节应失败");
    assert_eq!(err, "请选择帧率", "错误文案要原样透出（用户可见文案）");
    assert!(
        !later_ran.load(Ordering::SeqCst),
        "失败后不得继续执行后续节"
    );
}

/// 反例（故障留证）：旧的保存路径「外层 `borrow_mut` 仍存活时又 `borrow_mut`」必然 panic——
/// 这就是 R-22 修掉的**真实用户可见故障**（点「保存并应用」即崩）。
/// 本用例把该失败模式固化成断言：RefCell 双重可变借用必须 panic，
/// 因此新路径只能用「暂存副本 + 一次 borrow_mut」写法。
#[test]
fn double_mutable_borrow_would_panic() {
    let cell = std::cell::RefCell::new(0u32);
    let _outer = cell.borrow_mut();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _inner = cell.borrow_mut();
    }));
    assert!(
        result.is_err(),
        "RefCell 双重可变借用必须 panic——旧保存路径正是这么写的（每点一次保存崩一次）"
    );
}
