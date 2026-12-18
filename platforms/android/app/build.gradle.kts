import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import java.security.MessageDigest

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// 仓库根（platforms/android 的上上级）。一切外部产物路径都从这里派生——无机器绝对路径。
val repoRoot: File = rootProject.projectDir.parentFile.parentFile

// JNA Android 原生库 staging（libjnidispatch.so + libffi.so，Termux 构建，版本与 jna jar 5.19.1 对齐）。
// 可用 -Phermitix.jniStage=<dir> 覆盖；默认约定落 .localdata（工作区调试目录，gitignored）。
val jniStage = File(
    (project.findProperty("hermitix.jniStage") as String?)
        ?: repoRoot.resolve(".localdata/android-env/stage/jnidispatch").path
)

// ---------------------------------------------------------------------------
// uniffi Kotlin 绑定构建期机械补丁（lead 批准 2026-12-17，Option A，五项强制条件见 README）
//
// 缺陷：uniffi_bindgen 0.29.5–0.33.0 Kotlin ErrorTemplate 非平坦分支对字段名为 `message`
// 的 [Error] 变体生成 class Variant(val code, val message) : Base() {
//     override val message get() = "code=${ code }, message=${ message }" }
// ——构造 val message 隐藏父类 open message（Throwable.message）、与体内 override val message
// 冲突、getter 引用歧义：每变体 3 个编译错误；Kotlin 1.9.25(K1)–2.5.0(K2) 全败（含 LV 1.9）。
//
// 补丁（机械、确定性、可审计；锚定模式写死如下）：
//   锚1（构造参数，恰 13 处）：行 `val `message`: kotlin.String`（前导 8 空格）
//        → 同行插入 `override `（String 协变覆写 String?；FfiConverter 位置构造不受影响）
//   锚2（体内 override 块，恰 13 处 ×2 行）：行 `override val message` +
//        下一行 `get() = "code=...` → 两行整体删除
// 守卫：① 源文件 SHA256 必须等于 expectedHermitixKtSha256，否则响亮失败（绝不静默 patch）；
//       ② 变换计数必须恰为 13/13，任一锚定不匹配即失败。
// 可逆：-Phermitix.skipKtPatch → 不补丁、原样使用仓库根真相源（上游修复后一键撤销）。
// wire 格式不受影响：纯 Kotlin 侧属性声明修复，FFI lift/lower 不动。
// ---------------------------------------------------------------------------
// 2026-12-17 重钉（按上方注释的「源有意更新→重跑锚定重钉」流程）：阶段 1b 持久身份接线——
// connect 加 identity_dir 第三参（绑定再生；错误模板形态不变——ctor/bodyBlock/getter
// 锚定实测 13/13/13，补丁语义零变化）。
// 旧值 D9D2F2C3…E0BFE538（②c 332cd1d 时代）。
val expectedHermitixKtSha256 = "BA8E906F218F0A9341D6CB6EB17AB44DC7373C67D1058F0957AE67A26EA92429"
val skipKtPatch = project.hasProperty("hermitix.skipKtPatch")

val patchUniffiKotlin by tasks.registering {
    val src = File(repoRoot, "bindings/kotlin/uniffi/hermitix/hermitix.kt")
    val outDir = layout.buildDirectory.dir("generated/patched-kotlin").get().asFile
    inputs.file(src)
    inputs.property("skipKtPatch", skipKtPatch)
    outputs.dir(outDir)
    doLast {
        val dest = outDir.resolve("uniffi/hermitix/hermitix.kt")
        if (skipKtPatch) {
            // 撤销旗标：不补丁，原样复制源（上游 uniffi 修复模板后使用）。
            dest.parentFile.mkdirs()
            dest.writeText(src.readText())
            logger.lifecycle("patchUniffiKotlin: SKIPPED (-Phermitix.skipKtPatch) — source copied as-is")
            return@doLast
        }
        val sha = MessageDigest.getInstance("SHA-256").digest(src.readBytes())
            .joinToString("") { "%02x".format(it) }
        if (sha != expectedHermitixKtSha256.lowercase()) {
            throw GradleException(
                "SHA256 guard failed for bindings/kotlin/uniffi/hermitix/hermitix.kt:\n" +
                    "  expected: $expectedHermitixKtSha256\n  actual:   $sha\n" +
                    "源已变（source has changed）——补丁锚定模式可能失配，拒绝 patch。" +
                    "如源更新属有意：重新推导锚定（见本文件注释）、更新期望哈希，" +
                    "或传 -Phermitix.skipKtPatch 绕过。"
            )
        }
        val lines = src.readLines()
        // 锚1：构造参数行（容忍尾随空白；前导空白原样保留——replace 只插 override 前缀）。
        val ctorPattern = Regex("^\\s*val `message`: kotlin\\.String\\s*$")
        // 锚2：体内 override 块首行 + 其下的复合 getter 行。
        val blockPattern = Regex("^\\s*override val message\\s*$")
        // 注意：Kotlin Regex.matches 是全串匹配——尾部 .* 必需（实际 getter 行后还有内容）。
        val getterPattern = Regex("^\\s*get\\(\\) = \"code=.*")
        val out = ArrayList<String>(lines.size)
        var ctorCount = 0
        var blockCount = 0
        var i = 0
        while (i < lines.size) {
            val ln = lines[i]
            if (ctorPattern.matches(ln)) {
                out.add(ln.replace("val `message`", "override val `message`"))
                ctorCount++
                i++
                continue
            }
            if (blockPattern.matches(ln) && i + 1 < lines.size && getterPattern.matches(lines[i + 1])) {
                blockCount++
                i += 2
                continue
            }
            out.add(ln)
            i++
        }
        if (ctorCount != 13 || blockCount != 13) {
            throw GradleException(
                "patch anchor count mismatch: ctor=$ctorCount, bodyBlock=$blockCount (expected 13/13). " +
                    "生成代码形态与锚定模式不符——拒绝产出（fail loud，绝不部分 patch）。"
            )
        }
        dest.parentFile.mkdirs()
        dest.writeText(out.joinToString("\n") + "\n")
        logger.lifecycle("patchUniffiKotlin: 13/13 variants transformed (ctor override inserted + body override block removed); SHA256 guard OK")
    }
}

android {
    namespace = "com.hermitix.twin.shell"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.hermitix.twin.shell"
        minSdk = 24
        targetSdk = 34
        versionCode = 2
        // v0.17.2 F4③：壳版本对齐工作区（root Cargo.toml = 0.17.1）。
        // 副标题「core X」由原生 coreVersion() FFI 动态跟随（编译期 CARGO_PKG_VERSION，
        // MainActivity.kt:172-175）；本波同步重建 libhermitix_bindings.so 使标签实际显示 0.17.1。
        versionName = "0.17.3"
    }

    // 本地开发签名（可选）：传 -Phermitix.keystore=<path> 时启用；keystore 只落 .localdata，不入库。
    signingConfigs {
        val ksPath = project.findProperty("hermitix.keystore") as String?
        if (ksPath != null) {
            create("local") {
                storeFile = file(ksPath)
                storePassword = (project.findProperty("hermitix.keystorePass") as String?) ?: "hermitix"
                keyAlias = (project.findProperty("hermitix.keyAlias") as String?) ?: "hermitix"
                keyPassword = (project.findProperty("hermitix.keyPass") as String?) ?: "hermitix"
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (project.hasProperty("hermitix.keystore")) {
                signingConfig = signingConfigs.getByName("local")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlin {
        compilerOptions {
            jvmTarget.set(JvmTarget.JVM_17)
        }
    }

    sourceSets {
        getByName("main") {
            // uniffi 绑定源码目录：构建期补丁副本（patchUniffiKotlin → build/generated/patched-kotlin，
            // gitignored）；-Phermitix.skipKtPatch 时直接用仓库根真相源（bindings/kotlin，勿手改）。
            if (skipKtPatch) {
                java.srcDir("../../../bindings/kotlin")
            } else {
                java.srcDir(layout.buildDirectory.dir("generated/patched-kotlin"))
            }
        }
    }
}

// 构建期注入原生库：cargo 产物 .so + JNA Android 原生库 → app/src/main/jniLibs/（gitignored，二进制不入库）。
val copyNativeLibs by tasks.registering {
    val bindingsArm64 = File(repoRoot, "target/aarch64-linux-android/release/libhermitix_bindings.so")
    val bindingsX64 = File(repoRoot, "target/x86_64-linux-android/release/libhermitix_bindings.so")
    val dispatchArm64 = File(jniStage, "aarch64/libjnidispatch.so")
    val dispatchX64 = File(jniStage, "x86_64/libjnidispatch.so")
    val ffiArm64 = File(jniStage, "aarch64/libffi.so")
    val ffiX64 = File(jniStage, "x86_64/libffi.so")
    val armDir = file("src/main/jniLibs/arm64-v8a")
    val x64Dir = file("src/main/jniLibs/x86_64")
    doLast {
        fun require(f: File, what: String) {
            if (!f.exists()) {
                throw GradleException("$what 缺失: ${f.path} —— 先构建 cargo dylib（双 target release）并 staging JNA 原生库（见 scripts/build-android-apk.ps1）")
            }
        }
        require(bindingsArm64, "libhermitix_bindings.so(arm64-v8a)")
        require(bindingsX64, "libhermitix_bindings.so(x86_64)")
        require(dispatchArm64, "libjnidispatch.so(aarch64)")
        require(dispatchX64, "libjnidispatch.so(x86_64)")
        require(ffiArm64, "libffi.so(aarch64)")
        require(ffiX64, "libffi.so(x86_64)")
        armDir.mkdirs()
        x64Dir.mkdirs()
        copy { from(bindingsArm64); into(armDir) }
        copy { from(bindingsX64); into(x64Dir) }
        copy { from(dispatchArm64); into(armDir) }
        copy { from(dispatchX64); into(x64Dir) }
        copy { from(ffiArm64); into(armDir) }
        copy { from(ffiX64); into(x64Dir) }
    }
}
tasks.matching { it.name == "preBuild" }.configureEach { dependsOn(copyNativeLibs, patchUniffiKotlin) }

dependencies {
    // JNA：uniffi 0.29 Kotlin 生成物的 FFI 运行层（com.sun.jna.*）。
    // Android 端 libjnidispatch.so/libffi.so 走 jniLibs（JNA 在 Android 上 System.loadLibrary 加载，见 Native.java）。
    implementation("net.java.dev.jna:jna:5.19.1")
    // P10 Moonlight 风格化：HostTile 磁贴网格（GridLayoutManager）+ 配对/设置 DialogFragment。
    // 版本钉 = compileSdk 34 兼容稳定线（recyclerview 1.4+ / fragment 1.8+ 需 compileSdk 35）。
    implementation("androidx.recyclerview:recyclerview:1.3.2")
    implementation("androidx.fragment:fragment:1.6.2")
}
