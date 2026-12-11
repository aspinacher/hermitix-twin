#!/usr/bin/env bash
# release.sh — Hermitix Twin 一键发布（U4：发布流程固化）。
#
# 一条命令完成：版本校验 → 测试门禁 → release 构建 → 便携 bundle → 打包 zip
# （内部根目录 = hermitix-twin-{版本}-win64）→ sha256 → manifest 生成 →
# git 提交/tag/推送 → Gitee Release + 附件上传（需 GITEE_TOKEN）→ 匿名复核下载。
#
# 安全边界（重要）：
#   - 全程不硬编码任何凭据；Gitee 私人令牌只从环境变量 GITEE_TOKEN 读取。
#   - 未设 GITEE_TOKEN 时：本地产物（bundle/zip/manifest/发布记录）照常生成，
#     打印手工上传步骤后以 42 退出——不会碰远端。
#   - 远端操作仅两件：推送 git（tag + main）与创建/上传 Release。
#
# 用法：
#   scripts/release.sh                  # 本地全流程 + 有 token 才发布
#   GITEE_TOKEN=xxxx scripts/release.sh # 完整发布（token 需含 releases 权限）
#   SKIP_TESTS=1 scripts/release.sh     # 跳过测试门禁（不建议）
#   RELEASE_BUILD_ONLY=1 scripts/release.sh  # 只重建本地制品（不打 tag、不推送）
#   NOTES_FILE=path.md scripts/release.sh  # 自定义发布说明
#   scripts/release.sh status            # **只读**体检：查「有没有未随版提交」✓
#
# 环境：Git Bash（Windows）；GTK4_BIN 指向 gvsbuild bin 目录（默认自动探测）。

set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

# 自备 PATH ✓（2026-12-12 修 ✓）：由 pwsh 起的 bash **不继承调用方 PATH** ✗
# → git 找不到 ✗ 远端探测全空 ✗ → 误判「找不到 remote」✗
#（R-28 的同型 ✗ 但这次栽在**正式件**上 ✓ —— 正式件更不该依赖调用方环境 ✓ ✓）✓。
for d in "/d/SoftWare/Git/cmd" "/c/Program Files/Git/cmd" \
         "/d/SoftWare/Rust/cargo/bin" "/c/Users/aspinacher/.dotnet/tools" \
         "/d/SoftWare/MSYS2/msys64/ucrt64/bin" "/d/SoftWare/MSYS2/msys64/usr/bin"; do
  [[ -d $d ]] && export PATH="$d:$PATH"
done


# 日志/警告/致命错误输出（必须先定义：远端探测等前置逻辑即会调用）。
log()  { printf '\033[36m[release]\033[0m %s\n' "$*"; }
warn() { printf '\033[33m[release]\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[31m[release]\033[0m %s\n' "$*" >&2; exit 1; }

OWNER=aspinacher
REPO=hermitix-twin
BRANCH=main
STAGE_LOCAL_EXIT=42

# ---- status 子命令（2026-12-11 增设 ✓）-----------------------------------------
# 治什么 ✓：本会话已**四次**出现「修复进了代码、却没进下一个版本」✗
#（v0.16.2 后 19 提交 ✗ / v0.16.3 后 14 ✗ / v0.16.4 前 14 ✗ / v0.16.6 前 5 ✗）✓
# —— 每次都靠**人工**收口才发现 ✗ → 这里把它变成一条只读命令 ✓
# 在每个 goal round 收口时跑一次 ✓：有未随版提交就该发版 ✓ 而不是直接宣布「完成了」✗。
#
# 只读 ✓：不建产物 ✓ 不打 tag ✓ 不推送 ✓ 不碰远端 ✓。
if [[ ${1:-} == "status" ]]; then
  # MSYS2 bash 的 PATH 常缺 git（2026-12-11 实测：describe 静默失败 → 误报「无 tag」✓）✓
  # → 只在 status 分支内补 PATH ✓（不动主流程的环境 ✓）✓。
  if ! command -v git >/dev/null 2>&1; then
    for g in "/c/Program Files/Git/cmd" "/d/SoftWare/Git/cmd" "/c/Program Files (x86)/Git/cmd"; do
      [[ -x "$g/git.exe" ]] && export PATH="$g:$PATH" && break
    done
  fi
  command -v git >/dev/null 2>&1 || die "找不到 git（status 需要读 tag 与提交历史 ✓）"
  # safe.directory=* ✓：MSYS2 的 git 会把本仓判成「 dubious ownership」而拒绝读 ✓
  # （主流程靠 GIT_CONFIG_* 环境变量解决 ✓ 这里用 -c 自包含 ✓ 不依赖调用方环境 ✓）✓。
  ver=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml | head -1)
  latest_tag=$(git -c safe.directory=* describe --tags --abbrev=0 2>/dev/null || echo "（无 tag）")
  echo "当前版本     : $ver"
  echo "最新 tag     : $latest_tag"
  if [[ $latest_tag == "（无 tag）" ]]; then
    echo "未随版提交   : 无 tag 可比（首次发布前 ✓）"
    exit 0
  fi
  n=$(git -c safe.directory=* rev-list --count "$latest_tag"..HEAD 2>/dev/null || echo 0)
  echo "未随版提交数 : $n"
  if [[ $n -eq 0 ]]; then
    echo "结论         : ✅ 干净——没有未随版提交 ✓"
    exit 0
  fi
  echo "--- 明细 ---"
  git -c safe.directory=* log --oneline "$latest_tag"..HEAD | sed 's/^/  /'
  # **按 scope 分档**（2026-12-11 refinement）：feat(release) 是发布工具改进，不改变用户所得 → 不能判「该发版」
  # **口径反转 ✓（2026-12-12 修 ✓）**：旧实现是「产品 scope 白名单」✓ —— 漏掉一个 scope
  # 就把**真实修复**静默判成「可收口」✗（本轮就犯了 ✓：fix(concurrency) 不在白名单 ✓ →
  # 差点漏发 ✗）✓。改为**默认算行为类 ✓ 只有显式非产品 scope 才排除** ✓ —— 漏一个新 scope
  # 也只会**多报**（安全方向 ✓）不会漏报 ✗ ✓。
    # **口径反转 ✓（2026-12-12 修 ✓）**：旧实现是「产品 scope 白名单」✓ —— 漏掉一个 scope
  # 就把**真实修复**静默判成「可收口」✗（本轮就犯了 ✓：fix(concurrency) 不在白名单 ✓ →
  # 差点漏发 ✗）✓。改为**默认算行为类 ✓ 只有显式非产品 scope 才排除** ✓ —— 漏一个新 scope
  # 也只会**多报**（安全方向 ✓）不会漏报 ✗ ✓。
  #
  # **正则写法 ✓（2026-12-12 修 ✓）**：MSYS grep 对 `[:(]` 这类括号表达式**行为不稳定** ✓
  # （同形模式有的匹配有的不匹配 ✓ —— 这种不确定性绝不能进发布门禁 ✗）→ 一律改用
  # `[(]` / `[)]` 字符类 ✓（已完成 7 条样本矩阵验证 ✓ 全对 ✓）✓。
  # 非产品 scope ✓：docs / release / ci / test / chore / build / deps ✓
  #（发布与记录工具 ✓ 不改变用户设备上跑的行为 ✓）✓。
  # 判定口径单一真源 ✓（2026-12-12 抽出 ✓）：scripts/lib/commit_class.sh ✓
  # 那文件**自带 8 例自测** ✓ → 口径回归被它自己抓住 ✓ 不等漏发 ✓
  # **先自测、后 source** ✓（2026-12-12 订正 ✓）：source 一个**语法坏掉**的文件会
  # 直接让脚本以 2 退出 ✓（fail-closed ✓ 但信息是 bash 的语法错 ✓ 不说「怎么修」✗）→
  # 先跑 selftest ✓ 它非 0 就走 die 给**明确修法** ✓ 再 source ✓ ✓。
  bash "$ROOT/scripts/lib/commit_class.sh" --selftest >/dev/null 2>&1 ||
    die "提交分类自测失败 ✓ —— 判定口径回归了 ✓ 先修 scripts/lib/commit_class.sh ✓（宁可报错也不漏判 ✓）"
  # shellcheck source=/dev/null
  source "$ROOT/scripts/lib/commit_class.sh"
  productive=0
  while IFS= read -r subj; do
    if commit_is_product "$subj"; then productive=$((productive + 1)); fi
  done < <(git -c safe.directory=* log --format="%s" "$latest_tag"..HEAD)
  echo "--- 判定 ---"
  if [[ $productive -gt 0 ]]; then
    echo "结论         : ⚠️  有 $productive 个**改变产品行为**的提交未随版（产品 scope 的 fix/feat/refactor/perf ✓）"
    echo "               该发版了 ✓ —— 用户手上仍是旧版 ✗（发布链：scripts/release.sh ✓）"
    exit 1
  fi
  echo "结论         : ✅ 可收口——未随版的都是记录类提交 ✓（docs/release ✓ 不改变用户所得 ✓）"
  exit 0
fi

# 远端判定：RELEASE_REMOTE 优先，否则按 origin → gitee → aspinacher 取第一个存在的。
# RELEASE_BUILD_ONLY=1：**只重建本地制品** ✓（不要求远端 ✓ / 不打 tag ✓ / 不推送 ✓）——
# 用于「发布通道受阻（令牌无效 ✓）但制品必须随修复更新」✓ 的场景 ✓（2026-12-10 实测 ✓）。
REMOTE=${RELEASE_REMOTE:-}
if [[ "${RELEASE_BUILD_ONLY:-0}" != "1" ]]; then
  if [[ -z $REMOTE ]]; then
    for candidate in origin gitee "$OWNER"; do
      if git remote | grep -qx "$candidate"; then REMOTE=$candidate; break; fi
    done
  fi
  [[ -n $REMOTE ]] || die "找不到可推送的 git remote（设置 RELEASE_REMOTE 指定）"
  log "远端=$REMOTE  仓库=$OWNER/$REPO  分支=$BRANCH"
else
  log "RELEASE_BUILD_ONLY=1 ✓：只重建本地制品 ✓（跳过 tag 与推送 ✓）"
fi

# JSON 字符串转义（manifest 的 notes 可能含换行/引号/中文）；不依赖 python。
json_escape() {
  local s=$1
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  s=${s//$'\r'/\\r}
  s=${s//$'\n'/\\n}
  s=${s//$'\t'/\\t}
  printf '%s' "$s"
}

# 读取 zip 首个条目名（unzip → Windows 自带 tar.exe；两者都是随环境必有件）。
# 注意用 sed 全量消费输入：`| head -1` 会让上游提前收到 SIGPIPE，
# 在 set -o pipefail 下偶发把退出码变成 141（时序竞态，v0.2.8 实测复现）。
zip_first_entry() {
  local zip_path=$1
  if command -v unzip >/dev/null 2>&1; then
    unzip -Z1 "$zip_path" | sed -n '1p'
  elif [[ -x /c/Windows/System32/tar.exe ]]; then
    /c/Windows/System32/tar.exe -tf "$(cygpath -w "$zip_path" 2>/dev/null || echo "$zip_path")" | sed -n '1p'
  else
    die "没有可用的 zip 读取工具（unzip / tar.exe 均缺失）"
  fi
}

# ---- 0. 前置校验 --------------------------------------------------------------
[[ -f Cargo.toml ]] || die "必须在仓库根目录运行"
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
# 最低支持版本：必须**独立于 VERSION** ✓（旧实现硬写 $VERSION → 门槛等于当前版 ✓
#   → 把上一版用户全部挡死 ✗；R-63 已修为「取上一版」✓）✓。
#
# 「低于最低支持版」导致无法升级。
#
# 取值口径（2026-12-12 修订 ✓）：发布者显式指定 > **git 上一个 tag** >
# manifest 的 latest > $VERSION（兜底 ✓）。
#
# 为什么不能用 manifest.latest 兜底 ✓：断点续跑时 manifest **已被上一次运行重生成**
# 成当前版本 ✓ → 兜底源被污染 → min 追平 latest → 上一版用户全被挡死 ✗
# （2026-12-12 实测被 5b 断言抓到 ✓：min_supported=0.16.7 == latest ✗）。
# git 上一个 tag 不受 manifest 重生成影响 ✓ 是稳定的「上一版」✓。
if [[ -z ${MIN_SUPPORTED:-} ]]; then
  PREV_TAG=$(git tag --list "v*" --sort=-v:refname | grep -v "^v$VERSION$" | head -1)
  PREV_MANIFEST=$(sed -n 's/.*"latest": *"\([^"]*\)".*/\1/p' dist/manifest.json 2>/dev/null | head -1)
  PREV=${PREV_TAG:-${PREV_MANIFEST:-$VERSION}}
  MIN_SUPPORTED=${PREV#v}
fi
export MIN_SUPPORTED
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Cargo.toml version 不是三段式: $VERSION"
TAG="v$VERSION"
ZIP_NAME="hermitix-twin-$TAG-win64-portable.zip"
BUNDLE="dist/hermitix-twin-$VERSION-win64"
log "版本 $VERSION  tag=$TAG  制品=$ZIP_NAME"

git diff --quiet && git diff --cached --quiet || die "工作区有未提交改动，先 commit"
git fetch "$REMOTE" "$BRANCH" 2>/dev/null || warn "fetch $REMOTE/$BRANCH 失败（跳过领先检查）"
if git rev-parse --verify -q "refs/tags/$TAG" >/dev/null; then
  # **断点续跑** ✓（2026-12-12 增设 ✓）：tag 已存在**且正指向 HEAD** ⇒
  # 上次已成功推到这一步 ✓ 只是**后面卡住**（token 失效 / 网络断 ✓ 本轮实测 ✓）→
  # 放行继续上传 ✓ 不必重打 tag ✓（重打 = 逼人删 tag ✗ 危险 ✗）✓。
  # 红线不变 ✓：指向**别的 commit** 仍 die ✓ —— 那才是回退/篡改版本号 ✗ ✓。
  # 口径 ✓：tag 必须是 **HEAD 的祖先** ✓（已包含在历史里 ✓ **不是回退** ✓）✓，
  # 不要求**恰好等于** HEAD ✓ —— 发布后又提交文档是常态 ✓（R-126 实测 ✓）✓。
  # 反过来才危险 ✗：HEAD 是 tag 的祖先 ⇒ 本地**倒退**了 ✗ 必须 die ✓ ✓。
  if git merge-base --is-ancestor "$TAG" HEAD; then
    warn "tag $TAG 已存在且是 HEAD 祖先 ✓ —— 判定为上次发布中断 ✓ 继续上传"
  else
    die "tag $TAG 不在 HEAD 历史里（本地已倒退？）——版本号只进不退 ✓"
  fi
  warn "tag $TAG 已存在且指向 HEAD ✓ —— 判定为上次发布中断 ✓ 继续上传（不断点重跑 ✗）"
fi
if git rev-parse --verify -q "refs/remotes/$REMOTE/$BRANCH" >/dev/null; then
  git merge-base --is-ancestor "$REMOTE/$BRANCH" HEAD || die "本地落后于 $REMOTE/$BRANCH，先 pull"
fi
# manifest.latest 与新版的关系：必须 <= 新版本。
# - latest <  VERSION：正常递增发布；
# - latest == VERSION：仅当 tag 未创建时允许（上一次试跑在打 tag 前中断的同版本续跑）；
# - latest >  VERSION：版本号回退，拒绝。
# 这样脚本可从「manifest 已生成、tag 未打」的断点安全续跑。
if [[ -f dist/manifest.json ]]; then
  CURRENT_LATEST=$(sed -n 's/.*"latest"[[:space:]]*:[[:space:]]*"\([0-9.]*\)".*/\1/p' dist/manifest.json | head -1)
  if [[ -n $CURRENT_LATEST ]]; then
    if ! awk -v a="$CURRENT_LATEST" -v b="$VERSION" 'BEGIN{
      split(a,x,"."); split(b,y,".");
      for(i=1;i<=3;i++){ if(x[i]+0<y[i]+0) exit 0; if(x[i]+0>y[i]+0) exit 1 }
      exit 0
    }'; then
      die "manifest.latest=$CURRENT_LATEST 高于新版本 $VERSION（版本号只进不退，改版本请升号）"
    fi
    if [[ $CURRENT_LATEST == "$VERSION" ]]; then
      if git rev-parse --verify -q "refs/tags/$TAG" >/dev/null; then
        die "manifest.latest=$CURRENT_LATEST 等于新版本且 tag $TAG 已存在——同版本重复发布无意义，请升号"
      fi
      warn "manifest.latest=$CURRENT_LATEST 已等于新版本（tag $TAG 未创建）：按同一版本续跑断点"
    else
      log "清单 latest=$CURRENT_LATEST → $VERSION（递增 OK）"
    fi
  fi
fi

# ---- 1. 测试门禁 --------------------------------------------------------------
if [[ ${SKIP_TESTS:-0} == 1 ]]; then
  warn "SKIP_TESTS=1：跳过测试门禁"
else
  log "运行测试门禁（cargo test --workspace --all-targets）"
  # **发布工具自身门禁** ✓（2026-12-12 增设 ✓）：status 的判定口径是发布安全的一部分 ✓
  # 不验就会腐烂 ✗（R-94 的教训：口径写错 → 真实修复被判「可收口」✗ 差点漏发 ✗）✓。
  # 放最前 ✓：口径坏了就没必要继续跑测试门禁 ✓（省时间 ✓ 也避免用坏口径做判断 ✗ ✓）。
  bash "$ROOT/scripts/lib/commit_class.sh" --selftest ||
    die "提交分类自测未过 ✓ —— 判定口径回归了 ✓ 先修 scripts/lib/commit_class.sh ✓"
  # **失败时留全文** ✓（2026-12-12 修 ✓）：旧写法 `| tail -3` 把 panicked/断言文案
  # 全截掉 ✗ → 只看到「1 failed」✓ 不知道**为什么** ✗ → 每次都要重跑一次才能定位 ✗
  #（本轮 v0.16.11 连发三次 ✗ 三次都在瞎猜原因 ✗ ✓）✓。
  if ! cargo test --workspace --all-targets -- --test-threads=1 > /tmp/gates-full.log 2>&1; then
    tail -3 /tmp/gates-full.log
    echo "---- 失败详情（全文见 /tmp/gates-full.log ✓）----"
    grep -n -A6 "panicked at\|^failures:" /tmp/gates-full.log | head -30
    die "测试门禁未过 ✓ —— 先看上面的断言文案 ✓ 全文在 /tmp/gates-full.log ✓"
  else
    tail -3 /tmp/gates-full.log
  fi
fi

# ---- 2. 构建 bundle -----------------------------------------------------------
log "构建便携 bundle（release + GTK 闭包）"
bash scripts/make_windows_bundle.sh

[[ -f "$BUNDLE/hermitix-twin.exe" ]] || die "bundle 缺少 hermitix-twin.exe"
COUNT=$(find "$BUNDLE" -type f | wc -l)
log "bundle 就绪：$BUNDLE（$COUNT 文件）"

# ---- 3. 打包 zip（根目录名必须等于 bundle 名，防止错位）-------------------------
# 统一产标准 zip（正斜杠条目）：优先 zip 命令，其次 Windows 自带 tar.exe（bsdtar zip 模式）。
# 不用 PowerShell Compress-Archive：PS 5.1 产出反斜杠分隔的非标准 zip
# （v0.2.7 实测如此），Linux/curl 侧工具链会认不出条目。
log "打包 zip"
mkdir -p dist
if command -v zip >/dev/null 2>&1; then
  ( cd dist && rm -f "$ZIP_NAME" && zip -qr "$ZIP_NAME" "hermitix-twin-$VERSION-win64" )
elif [[ -x /c/Windows/System32/tar.exe ]]; then
  rm -f "dist/$ZIP_NAME"
  /c/Windows/System32/tar.exe -a -c -f "$(cygpath -w "dist/$ZIP_NAME")" \
    -C dist "hermitix-twin-$VERSION-win64"
else
  die "没有可用的 zip 打包工具（zip / tar.exe 均缺失）"
fi
[[ -f "dist/$ZIP_NAME" ]] || die "zip 未生成"
# 根目录断言：zip 内首个条目必须形如 hermitix-twin-{VERSION}-win64/
FIRST_ENTRY=$(zip_first_entry "dist/$ZIP_NAME")
[[ $FIRST_ENTRY == hermitix-twin-$VERSION-win64/* ]] \
  || die "zip 根目录错位（首条目=$FIRST_ENTRY，期望 hermitix-twin-$VERSION-win64/）——会换不掉 exe"
log "zip 就绪：dist/$ZIP_NAME（首条目 $FIRST_ENTRY）"

# ---- 4. sha256 + 大小 ---------------------------------------------------------
SHA=$(sha256sum "dist/$ZIP_NAME" | cut -d' ' -f1)
SIZE=$(stat -c %s "dist/$ZIP_NAME" 2>/dev/null || stat -f %z "dist/$ZIP_NAME")
log "sha256=$SHA  size=$SIZE"

# ---- 5. 生成 manifest ---------------------------------------------------------
NOTES_FILE=${NOTES_FILE:-}
if [[ -z $NOTES_FILE || ! -f $NOTES_FILE ]]; then
  NOTES_FILE="dist/release-notes-$TAG.md"
fi
NOTES="见仓库提交历史与 RELEASE 记录。"
[[ -f $NOTES_FILE ]] && NOTES=$(cat "$NOTES_FILE")
PUBLISHED_AT=$(date -Iseconds)
cat > dist/manifest.json <<JSON
{
  "schema": 1,
  "latest": "$VERSION",
  "min_supported": "$MIN_SUPPORTED",
  "published_at": "$PUBLISHED_AT",
  "channel": "stable",
  "notes": "$(json_escape "$NOTES")",
  "assets": [
    {
      "name": "$ZIP_NAME",
      "url": "https://gitee.com/$OWNER/$REPO/releases/download/$TAG/$ZIP_NAME",
      "sha256": "$SHA",
      "size_bytes": $SIZE
    }
  ]
}
JSON
log "manifest 已生成（latest=$VERSION）"

# ---- 5b. 发布态一致性断言（2026-12-11 增设 ✓）------------------------

# ---- 5c. 构建产物回写断言（2026-12-12 增设 ✓）------------------------------
# 为什么放这里 ✓：product_code.txt 的版本段是 MSI 构建后才知道的值 ✓
#（ProductCode 由 WiX 生成 ✓）→ 放进构建前门禁就会逼人编造 GUID ✗
#（R-120 踩过 ✓：门禁放错时点 = 逼人造假 ✗）→ 分层 ✓（与 R-77/R-190 同型 ✓）✓。
# 此时点：zip/manifest 已成 ✓ 但记录尚未 git 提交 ✓ → 还有机会补 ✓ 不是马后炮 ✓。
PC_FILE="packaging/windows/product_code.txt"
grep -q "v$VERSION ($VERSION.0)" "$PC_FILE" ||
  die "product_code 必须跟上当前版本 v$VERSION ✓ —— MSI 构建后请回写"
grep -qE "^PRODUCT_CODE \{[^}]+\}" "$PC_FILE" ||
  die "product_code 必须有 PRODUCTCODE 行 ✓（否则装机侧无从回退 ✗）"
log "product_code 已跟上 v$VERSION ✓（构建产物回写 ✓）"----------
# 为什么放在这里而不是单元测试 ✓：单元测试在「升版已提交、manifest 未重生」的
# **发布中间态**会误报 ✗（zip 的 sha256 要等产物出来才算得出 ✓ 鸡蛋问题 ✓）✓；
# 而此处 manifest 刚生成、产物刚就绪 ✓ 正是断言「三处同版」的正确时点 ✓。
GEN_LATEST=$(sed -n 's/.*"latest"[[:space:]]*:[[:space:]]*"\([0-9.]*\)".*/\1/p' dist/manifest.json)
GEN_MIN=$(sed -n 's/.*"min_supported"[[:space:]]*:[[:space:]]*"\([0-9.]*\)".*/\1/p' dist/manifest.json)
[[ $GEN_LATEST == "$VERSION" ]] || die "manifest.latest=$GEN_LATEST 与本次版本 $VERSION 不一致"
[[ -n $GEN_MIN && $GEN_MIN != "$VERSION" ]] || die "min_supported=$GEN_MIN 不得为空或追平 latest（追平=把上一版用户全部挡死）"
[[ -f "dist/release-notes-$TAG.md" ]] || die "缺发布说明 dist/release-notes-$TAG.md——升版必须同步写"
log "发布态一致：latest=$GEN_LATEST min_supported=$GEN_MIN（说明齐全 ✓）"

# ---- 6. git 提交 + tag + 推送 ---------------------------------------------------
log "提交发布记录并打 tag"
mkdir -p dist/releases
{
  echo "# $TAG 发布记录"
  echo
  echo "- 日期：$PUBLISHED_AT"
  echo "- 制品：$ZIP_NAME（$SIZE 字节）"
  echo "- sha256：$SHA"
  echo "- bundle 根目录：hermitix-twin-$VERSION-win64/（打包时断言）"
  echo
  echo "## 发布说明"
  echo
  echo "$NOTES"
} > "dist/releases/$TAG.md"
# 注意 -f：.gitignore 有 /dist/ 规则；manifest.json 与发布记录是**有意跟踪**的
# （manifest 是自动更新的单一事实源，updater 从 dist/manifest.json 读取）。
git add -f dist/manifest.json "dist/releases/$TAG.md"
git commit -q -m "release: $TAG manifest 与发布记录"
if [[ "${RELEASE_BUILD_ONLY:-0}" == "1" ]]; then
  log "RELEASE_BUILD_ONLY=1 ✓：已提交发布记录 ✓（跳过 tag 与推送 ✓）"
else
  git tag -a "$TAG" -m "Release $VERSION"
  git push "$REMOTE" "$BRANCH"
  git push "$REMOTE" "$TAG"
  log "已推送 $REMOTE:$BRANCH 与 tag $TAG"
fi

# ---- 7. Gitee Release + 附件（无 token 到此为止）---------------------------------
if [[ -z ${GITEE_TOKEN:-} ]]; then
  warn "未设置 GITEE_TOKEN：本地产物已就绪，远端发布跳过。"
  cat <<MANUAL
  手工完成远端发布（或设置 GITEE_TOKEN 后重跑本脚本的此步）：
    1) 浏览器打开 https://gitee.com/$OWNER/$REPO/releases/new
       tag 选 $TAG，标题 v$VERSION，说明粘贴 dist/releases/$TAG.md 正文。
    2) 附件上传 dist/$ZIP_NAME。
    3) 复核：匿名下载
       curl -sL -o /tmp/$ZIP_NAME "https://gitee.com/$OWNER/$REPO/releases/download/$TAG/$ZIP_NAME"
       sha256sum /tmp/$ZIP_NAME   # 应等于 $SHA
MANUAL
  exit "$STAGE_LOCAL_EXIT"
fi

log "创建 Gitee Release"
RESP=$(curl -sS -X POST "https://gitee.com/api/v5/repos/$OWNER/$REPO/releases" \
  --data-urlencode "access_token=$GITEE_TOKEN" \
  --data-urlencode "tag_name=$TAG" \
  --data-urlencode "name=$TAG" \
  --data-urlencode "body=$NOTES" \
  --data-urlencode "target_commitish=$BRANCH" \
  --data-urlencode "prerelease=false")
RELEASE_ID=$(printf '%s' "$RESP" | grep -o '"id"[[:space:]]*:[[:space:]]*[0-9]*' | head -1 | grep -o '[0-9]*$')
[[ -n $RELEASE_ID ]] || die "创建 Release 失败：$RESP"
log "release id=$RELEASE_ID"

log "上传附件 $ZIP_NAME"
UP=$(curl -sS -X POST "https://gitee.com/api/v5/repos/$OWNER/$REPO/releases/$RELEASE_ID/attach_files" \
  -F "access_token=$GITEE_TOKEN" \
  -F "release_id=$RELEASE_ID" \
  -F "file=@dist/$ZIP_NAME")
printf '%s' "$UP" | grep -q '"browser_download_url"' || warn "上传响应异常（继续匿名复核）：$UP"

# ---- 8. 匿名复核（不带任何凭据，模拟真实客户端）----------------------------------
log "匿名复核下载（不带 token）"
ASSET_URL="https://gitee.com/$OWNER/$REPO/releases/download/$TAG/$ZIP_NAME"
VERIFY_TMP=$(mktemp)
if curl -sSL --max-time 600 -o "$VERIFY_TMP" "$ASSET_URL"; then
  VERIFY_SHA=$(sha256sum "$VERIFY_TMP" | cut -d' ' -f1)
  if [[ $VERIFY_SHA == "$SHA" ]]; then
    log "匿名复核通过：下载内容 sha256 与本地一致"
  else
    die "匿名复核失败：远端 sha=$VERIFY_SHA 本地 sha=$SHA"
  fi
else
  die "匿名下载失败：$ASSET_URL"
fi
rm -f "$VERIFY_TMP"

# ---- 9. 收尾 -------------------------------------------------------------------
{
  echo
  echo "- Gitee release: https://gitee.com/$OWNER/$REPO/releases/$TAG（id=$RELEASE_ID）"
  echo "- 匿名复核：sha256 一致（$(date -Iseconds)）"
} >> "dist/releases/$TAG.md"
git add -f "dist/releases/$TAG.md"
git commit -q -m "release: $TAG 上传与匿名复核记录"
git push "$REMOTE" "$BRANCH"

# ---- 10. 旧制品清理（保留策略：dist 只留最新版制品；用户 2026-11-30/12-02 两次裁决）----
# v0.7.1 治理 #21：发版链自身清理旧 bundle / 旧 zip / 旧 MSI / wixpdb，dist 不再
# 无限回涨（历史上 17 版制品 + 一处更新链备份嵌套现场令 dist 达 50G）。
# 三条安全边界：
#   1) manifest.json 与 releases/ 是自动更新与发布记录事实源（git 跟踪），绝不清；
#   2) 只删「版本号 != 当前 TAG」的制品——当前版与上一轮遗留一律保留；
#   3) 远端 Gitee Release 已上传并通过匿名复核，本地旧 zip/MSI 可再生可再下载。
prune_dist_artifacts() {
  local removed=0 dir f
  # bundle：只保留当前版本（旧 bundle 内容已由旧 zip 承载，zip 可再生）。
  for dir in dist/hermitix-twin-*-win64; do
    [[ -d $dir ]] || continue
    if [[ $dir != "dist/hermitix-twin-$VERSION-win64" ]]; then
      # 尽力而为：旧 bundle 被运行中的实例占用（Windows EBUSY）时不得阻断
      # 发版链——v0.9.2 首跑即因此步中断，MSI 段靠 PUBLISH_FROM=msi 续跑才
      # 收尾。清理失败留告警，由实例退出后的下一轮 prune 或手工清理承接。
      if rm -rf "$dir" 2>/dev/null; then
        removed=$((removed+1))
      else
        warn "旧 bundle 清理跳过（$dir 被占用中——有实例正在运行？保留待后续清理）"
      fi
    fi
  done
  # 根一级的 zip/MSI/wixpdb：只清非当前版本（manifest/releases/ 由上一循环与
  # git 保护，archive/ 属刻意历史存档，均不在本 glob 范围）。
  for f in dist/hermitix-twin-v*-win64-portable.zip \
           dist/hermitix-twin-v*-x64.msi \
           dist/hermitix-twin-v*-x64.wixpdb; do
    [[ -f $f ]] || continue
    case "$(basename "$f")" in
      *"-v$VERSION-"*) continue ;;  # 当前版本制品保留
    esac
    if rm -f "$f" 2>/dev/null; then
      removed=$((removed+1))
    else
      warn "旧制品清理跳过（$f 被占用中）"
    fi
  done
  if (( removed > 0 )); then
    log "旧制品清理：删除 $removed 项（保留 $TAG 与 manifest/releases/archive/）"
  else
    log "旧制品清理：无旧制品可清（dist 已是最新版保留态）"
  fi
  local total
  total=$(du -sh dist 2>/dev/null | cut -f1)
  log "dist 当前占用：$total"
}
prune_dist_artifacts

log "发布完成：$TAG —— 客户端将在下一个检查周期收到更新"