# Build the hermitix android shell APK via the gradle wrapper.
# Self-contained: NO machine absolute paths -- everything derives from $PSScriptRoot / env.
#
# ENCODING NOTE: this file is pure ASCII on purpose. A UTF-8-no-BOM .ps1 with CJK comments
# gets misread as ANSI/GBK on some hosts, and CJK full stops can EAT the following newline
# (invalid GBK trail byte 0x0A), merging lines and nulling variables. Keep it ASCII.
#
# Prerequisites:
#   - JAVA_HOME set (machine JDK) OR .localdata\android-env\jdk\temurin17 present (fallback)
#   - repo target/{aarch64-linux-android,x86_64-linux-android}/release/libhermitix_bindings.so
#     (build via .localdata\android-env\scripts\build-dylib.ps1 -Profile release)
#   - JNA android natives staged under .localdata\android-env\stage\jnidispatch\{x86_64,aarch64}\
#     {libjnidispatch.so, libffi.so} -- auto-downloaded from the Termux repo when missing
#     (requires curl + 7z on PATH). Versions: jna 5.19.1 (matches maven jna jar 5.19.1),
#     libffi 3.8.3 (libjnidispatch NEEDED dep; clean bionic deps: libc/libdl only).
#
# Usage: .\scripts\build-android-apk.ps1 [-Release] [-Debug] [-Jdk17]
#   default  -> assembleRelease (dev-signed via .localdata keystore, installable)
#   -Debug   -> additionally assembleDebug
#   -Jdk17   -> force the staged Temurin 17 (use when the machine JDK is rejected by Gradle/AGP)
param([switch]$Release, [switch]$Debug, [switch]$Jdk17)
# Native tools (curl/7z/keytool/gradlew) write progress+warnings to stderr; under
# ErrorActionPreference=Stop those become terminating NativeCommandErrors. Use Continue
# globally and check $LASTEXITCODE explicitly after every native call instead.
$ErrorActionPreference = "Continue"
$repo = Split-Path -Parent $PSScriptRoot
$base = Join-Path $repo ".localdata\android-env"
$env:GRADLE_USER_HOME = Join-Path $base "gradle-home"
New-Item -ItemType Directory -Force -Path $env:GRADLE_USER_HOME | Out-Null

# --- JDK selection -------------------------------------------------------------
# NOTE: PowerShell vars are case-insensitive -- never name a local $Jdk17* (clashes with the switch).
$jdk17Home = Join-Path $base "jdk\temurin17"
$jdk17Ok = Test-Path (Join-Path $jdk17Home "bin\java.exe")
$machineJdkOk = Test-Path ($env:JAVA_HOME + "\bin\java.exe")
if (($Jdk17 -and $jdk17Ok) -or (-not $machineJdkOk)) {
    if ($jdk17Ok) { $env:JAVA_HOME = $jdk17Home }
}
if (-not (Test-Path ($env:JAVA_HOME + "\bin\java.exe"))) {
    throw "JAVA_HOME not usable and no staged JDK 17 at $jdk17Home"
}
"JAVA_HOME=" + $env:JAVA_HOME

# --- Android SDK location -------------------------------------------------------
# Machine-local SDK (staged under .localdata) via env var -- never via local.properties
# (that file is machine-specific; .gitignore covers it, but env keeps the repo pristine).
$env:ANDROID_HOME = Join-Path $base "sdk"
$env:ANDROID_SDK_ROOT = $env:ANDROID_HOME
"ANDROID_HOME=" + $env:ANDROID_HOME

# --- JNA android natives staging (Termux debs) ----------------------------------
$stage = Join-Path $base "stage\jnidispatch"
function Stage-TermuxSo {
    param([string]$Url, [string]$Arch, [string]$SoName)
    $dst = Join-Path $stage (Join-Path $Arch $SoName)
    if (Test-Path $dst) { return }
    $seven = (Get-Command 7z -ErrorAction SilentlyContinue).Source
    if (-not $seven) { throw "$SoName($Arch) missing from stage and 7z not on PATH" }
    $tmp = Join-Path $base ("tmp\stage-" + $SoName.Replace(".","") + "-" + $Arch)
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    $deb = Join-Path $tmp "pkg.deb"
    & curl.exe -L -sS --retry 3 --max-time 120 -o $deb $Url
    if ($LASTEXITCODE -ne 0) { throw "download failed: $Url (exit $LASTEXITCODE)" }
    & $seven x -y ("-o" + $tmp) $deb | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7z deb extract failed: $Url" }
    $dtar = Get-ChildItem $tmp -Filter "data.tar.xz" | Select-Object -First 1
    & $seven x -y ("-o" + $tmp + "\d1") $dtar.FullName | Out-Null
    $tar = Get-ChildItem ($tmp + "\d1") -Filter "data.tar" -Recurse | Select-Object -First 1
    & $seven x -y ("-o" + $tmp + "\d2") $tar.FullName | Out-Null
    $so = Get-ChildItem ($tmp + "\d2") -Recurse -Filter $SoName | Select-Object -First 1
    if (-not $so) { throw "$SoName not found inside $Url" }
    New-Item -ItemType Directory -Force -Path (Join-Path $stage $Arch) | Out-Null
    Copy-Item $so.FullName $dst -Force
    "staged $Arch/$SoName (" + (Get-Item $dst).Length + "B)"
}
Stage-TermuxSo "https://packages.termux.dev/apt/termux-main/pool/main/j/jna/jna_5.19.1-2_x86_64.deb" "x86_64" "libjnidispatch.so"
Stage-TermuxSo "https://packages.termux.dev/apt/termux-main/pool/main/libf/libffi/libffi_3.8.3_x86_64.deb" "x86_64" "libffi.so"
Stage-TermuxSo "https://packages.termux.dev/apt/termux-main/pool/main/j/jna/jna_5.19.1-2_aarch64.deb" "aarch64" "libjnidispatch.so"
Stage-TermuxSo "https://packages.termux.dev/apt/termux-main/pool/main/libf/libffi/libffi_3.8.3_aarch64.deb" "aarch64" "libffi.so"

# --- dev keystore for release signing (.localdata only, never committed) --------
$ks = Join-Path $base "dev-keystore.jks"
if (-not (Test-Path $ks)) {
    # keytool prints generation info to stderr -- harmless (no 2>&1 redirection needed).
    & (Join-Path $env:JAVA_HOME "bin\keytool.exe") -genkeypair -noprompt 
        -keystore $ks -storepass hermitix -keypass hermitix 
        -alias hermitix -keyalg RSA -keysize 2048 -validity 10000 
        -dname "CN=Hermitix Dev, OU=Dev, O=Hermitix, C=US"
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $ks)) { throw "keytool failed (exit $LASTEXITCODE)" }
}

# --- gradle build ---------------------------------------------------------------
$proj = Join-Path $repo "platforms\android"
$gradlew = Join-Path $proj "gradlew.bat"
if (-not (Test-Path $gradlew)) { throw "gradlew.bat missing under platforms\android -- generate the wrapper first" }
$tasks = @("assembleRelease")
if ($Debug) { $tasks += "assembleDebug" }
$props = @(
    ("-Phermitix.keystore=" + $ks),
    "-Phermitix.keystorePass=hermitix",
    "-Phermitix.keyAlias=hermitix",
    "-Phermitix.keyPass=hermitix"
)
# gradle progress/warnings may go to stderr -> tee merged stream to a log under .localdata.
$logDir = Join-Path $base "logs"
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
& $gradlew -p $proj @tasks @props 2>&1 | Tee-Object -FilePath (Join-Path $logDir "gradle-build.log") | Out-Null
$code = $LASTEXITCODE
"GRADLEW_EXIT=" + $code
if ($code -eq 0) {
    Get-ChildItem (Join-Path $proj "app\build\outputs\apk") -Recurse -Filter "*.apk" -ErrorAction SilentlyContinue |
        ForEach-Object { "APK: " + $_.FullName + " (" + $_.Length + " bytes)" }
}
exit $code
