// Hermitix Twin — Android Kotlin 壳（P9）。版本组合（2026-12 核实）：
// AGP 8.13.2（最新稳定 8.x；9.x 为新一线主版本，迁移风险高，未采用）
// + Gradle 8.14.9（最新稳定 8.x，wrapper 见 gradle/wrapper/）。
// Kotlin 插件锁 2.1.20：uniffi 0.29 生成物（hermitix.kt 错误变体模式：构造 val message +
// 体内 override val message）在 Kotlin 2.2+ 的严格诊断下报 hides-member/conflicting-declarations，
// 2.1.x 时代码生成输出可编译（bindings 为只读真相源，不可改生成物——只能迁就工具链）。
plugins {
    id("com.android.application") version "8.13.2" apply false
    id("org.jetbrains.kotlin.android") version "2.4.21" apply false
}
