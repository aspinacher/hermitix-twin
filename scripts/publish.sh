#!/usr/bin/env bash
# publish.sh — Hermitix Twin 一键发布总编排（release.sh 的远端后段补齐）
#
# 一条命令串起完整发版链：
#   bump(可选) → release.sh（测试门禁 / bundle / zip / manifest / commit+tag+push
#                / Gitee Release + zip 附件 / zip 匿名复核）
#   → build_msi.sh（MSI）→ ProductCode 回读存证 → MSI 附件上传
#   → zip+MSI 双附件匿名复核 → 发布记录补全 → 删旧 Release（只留最新）
#   → 记录 commit+push → 叙述文档同步草稿
#
# 叙述性文档（README「当前状态」、UI验收清单「当前验收制品 / 本轮制品记录」）
# 由脚本产出 dist/publish-sync-vX.md 草稿（列出全部变量值与建议插入点），
# 交 Agent/人据此同步后单独提交——脚本不硬编码文案。
#
# 用法：
#   bash scripts/publish.sh [X.Y.Z]          # 完整链；带版本号则先 bump 再发
#   bash scripts/publish.sh                  # 用 Cargo.toml 当前版本（已 bump 过）
#   PUBLISH_FROM=msi bash scripts/publish.sh # release.sh 已完成，从 MSI 段续跑
#   bash scripts/publish.sh --check          # 只做前置校验 + 打印计划，不执行
#
# 凭据：优先 GITEE_TOKEN 环境变量，否则读 ~/.gitee_token（均不进 git）。
# 断点：任一阶段失败，按日志提示用 PUBLISH_FROM=msi 从 MSI 段续跑（release.sh
#       自身支持 manifest/tag 断点续跑，见其头部说明）。
# 环境：Git Bash(Windows)；需 wix(WiX v4)、curl、python 在 PATH。

set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

log()  { printf '\033[36m[publish]\033[0m %s\n' "$*"; }
warn() { printf '\033[33m[publish]\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[31m[publish]\033[0m %s\n' "$*" >&2; exit 1; }

OWNER=aspinacher
REPO=hermitix-twin
BRANCH=main
API="https://gitee.com/api/v5/repos/$OWNER/$REPO"
FROM=${PUBLISH_FROM:-all}
CHECK=0
VERSION_ARG=""

for arg in "$@"; do
  case "$arg" in
    --check) CHECK=1 ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
    *) [[ $arg =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "未知参数: $arg"; VERSION_ARG=$arg ;;
  esac
done

[[ -f Cargo.toml ]] || die "必须在仓库根目录运行"
command -v curl >/dev/null  || die "curl 缺失"
command -v python >/dev/null || die "python 缺失"
command -v wix >/dev/null   || die "wix(WiX v4) 缺失——MSI 阶段必需"
[[ $FROM == all || $FROM == msi ]] || die "PUBLISH_FROM 只能是 all 或 msi"

# ---- 凭据（不写死、不进 git）-------------------------------------------------
TOKEN=${GITEE_TOKEN:-}
TOKEN_SRC=env
if [[ -z $TOKEN && -f "$HOME/.gitee_token" ]]; then
  TOKEN=$(tr -d '\r\n' < "$HOME/.gitee_token")
  TOKEN_SRC=file
fi
[[ -n $TOKEN ]] || die "缺少 GITEE_TOKEN（环境变量或 ~/.gitee_token）"
export GITEE_TOKEN="$TOKEN"

# ---- 版本与产物命名（单一事实源：Cargo.toml）--------------------------------
CUR=$(grep -m1 '^version[[:space:]]*=' Cargo.toml | sed 's/.*"\([^"]*\)".*/\1/')
[[ $CUR =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Cargo.toml 版本非法: $CUR"
if [[ -n $VERSION_ARG && $VERSION_ARG != "$CUR" ]]; then
  [[ $FROM == all ]] || die "PUBLISH_FROM=msi 模式不接受 bump 参数"
  VERSION=$VERSION_ARG
else
  VERSION=${VERSION_ARG:-$CUR}
fi
TAG="v$VERSION"
NOTES="dist/release-notes-$TAG.md"
ZIP="dist/hermitix-twin-$TAG-win64-portable.zip"
MSI="dist/hermitix-twin-$TAG-x64.msi"
BUNDLE="dist/hermitix-twin-$VERSION-win64"
REC="dist/releases/$TAG.md"

# 远端选择（与 release.sh 同规则）
REMOTE=${RELEASE_REMOTE:-}
if [[ -z $REMOTE ]]; then
  for c in origin gitee "$OWNER"; do
    if git remote | grep -qx "$c"; then REMOTE=$c; break; fi
  done
fi
[[ -n $REMOTE ]] || die "找不到可推送的 git remote（设置 RELEASE_REMOTE 指定）"

# ---- 前置校验 ---------------------------------------------------------------
[[ -f "$NOTES" ]] || die "缺少发版说明 $NOTES（先产出该文件，脚本不代写文案）"
if git rev-parse --verify -q "refs/tags/$TAG" >/dev/null; then
  if [[ $FROM == all && $CHECK == 0 ]]; then
    die "tag $TAG 已存在：release.sh 前半段已完成，用 PUBLISH_FROM=msi 续跑"
  fi
  [[ $CHECK == 1 ]] && warn "tag $TAG 已存在——正式执行需 PUBLISH_FROM=msi"
fi

if [[ $CHECK == 1 ]]; then
  cat <<PLAN
[check] 前置校验通过
  版本:      $CUR -> $VERSION（tag $TAG，模式 $FROM，远端 $REMOTE）
  凭据:      ${#TOKEN} 字符（来源: $TOKEN_SRC，不打印值）
  发版说明:  $NOTES
  产物:      $ZIP / $MSI / $BUNDLE
  记录:      $REC
  计划步骤:
    1. $([[ $VERSION != "$CUR" ]] && echo "bump Cargo.toml $CUR -> $VERSION 并 commit" || echo "版本已就绪，跳过 bump")
    2. bash scripts/release.sh        测试门禁 → zip → Release → zip 匿名复核
    3. bash scripts/build_msi.sh      MSI 构建
    4. wix msi decompile → 回读 ProductCode → 更新 packaging/windows/product_code.txt
    5. MSI 附件上传 → zip + MSI 双附件匿名复核（均不带 token 下载）
    6. 补全 $REC（MSI 段 / release id / 双附件复核）
    7. 删除旧 Release（只保留 $TAG；tag 保留）
    8. git add -f + commit + push 记录
    9. 产出 dist/publish-sync-$TAG.md（README/UI验收清单叙述同步草稿）
PLAN
  exit 0
fi

log "版本 $CUR -> $VERSION（tag $TAG，模式 $FROM，远端 $REMOTE）"

# ---- 1. bump（可选）----------------------------------------------------------
if [[ $VERSION != "$CUR" ]]; then
  git diff --quiet && git diff --cached --quiet || die "工作区有未提交改动，先 commit 再 bump"
  N=$(grep -c '^version[[:space:]]*=' Cargo.toml)
  [[ $N -eq 1 ]] || die "Cargo.toml 有 $N 处顶层 version，拒绝自动 bump"
  sed -i "s/^version[[:space:]]*=.*/version = \"$VERSION\"/" Cargo.toml
  # 同步 Cargo.lock（cargo 构建前 lock 必须与 Cargo.toml 一致，否则 release.sh
  # 的「工作区干净」前置检查会因 lock 脏而中断）。
  cargo check -q >/dev/null 2>&1 || die "cargo check 同步 Cargo.lock 失败"
  git add Cargo.toml Cargo.lock
  git commit -q -m "release: bump $CUR -> $VERSION"
  log "bump 已提交：$CUR -> $VERSION"
fi

# ---- 2. release.sh：本地构建 + zip Release + zip 复核 -------------------------
if [[ $FROM == all ]]; then
  log "调用 release.sh（测试门禁 → bundle → zip → Release → zip 匿名复核）"
  NOTES_FILE="$NOTES" bash scripts/release.sh
  log "release.sh 完成"
else
  log "PUBLISH_FROM=msi：跳过 release.sh"
  [[ -d $BUNDLE ]] || die "bundle 不存在: $BUNDLE"
  [[ -f $REC ]] || die "发布记录不存在: $REC"
fi

# ---- 3. MSI 构建 -------------------------------------------------------------
log "构建 MSI"
bash scripts/build_msi.sh
[[ -f "$MSI" ]] || die "MSI 未生成: $MSI"

RELEASE_ID=$(grep -o 'id=[0-9][0-9]*' "$REC" | head -1 | cut -d= -f2)
[[ -n $RELEASE_ID ]] || die "未能从 $REC 提取 release id（release.sh 是否完整跑完？）"
log "release id=$RELEASE_ID"

# ---- 4. ProductCode 回读存证（结构化替换，保留原格式文案）---------------------
log "回读 MSI ProductCode"
DEC=$(mktemp)
TMP_PC="$DEC.pc"
trap 'rm -f "$DEC" "$TMP_PC"' EXIT
wix msi decompile "$MSI" -o "$DEC" >/dev/null
NEW_PC=$(grep -o 'ProductCode="{[^"]*}"' "$DEC" | head -1 | grep -o '{[^"]*}')
[[ -n $NEW_PC ]] || die "无法从 decompile 结果提取 ProductCode（检查 WiX 版本兼容性）"
OLD_PC=$(grep -m1 '^PRODUCT_CODE ' packaging/windows/product_code.txt | awk '{print $2}')
OLD_TAG=$(grep -m1 '^v[0-9]' packaging/windows/product_code.txt | awk '{print $1}')
OLD_VER=${OLD_TAG#v}
[[ -n $OLD_PC && -n $OLD_TAG ]] || die "product_code.txt 格式异常，无法定位旧存证"
grep -q '^历史记录（保留）：' packaging/windows/product_code.txt \
  || die "product_code.txt 缺少「历史记录（保留）：」锚点，拒绝更新"
log "ProductCode: $OLD_PC -> $NEW_PC"
awk -v npc="$NEW_PC" -v tag="$TAG" -v ver="$VERSION" \
    -v msi="dist/hermitix-twin-$TAG-x64.msi" \
    -v opc="$OLD_PC" -v otag="$OLD_TAG" -v over="$OLD_VER" '
  NR==1 { print "PRODUCT_CODE " npc; next }
  NR==2 { print tag " (" ver ".0) per-user x64"; next }
  NR==3 {
    print "来源：" msi " 构建时由 WiX v4 自动生成（wix msi decompile 回读存证；scripts/build_msi.sh 复建同值不变——每次 build 仍会变）"
    next
  }
  /^历史记录（保留）：/ {
    print; print "- " otag " (" over ".0)：" opc "（wix msi decompile 回读存证）"; next
  }
  { print }
' packaging/windows/product_code.txt > "$TMP_PC"
grep -q -- "- $OLD_TAG" "$TMP_PC" || die "ProductCode 历史行插入失败，未改动原文件"
mv "$TMP_PC" packaging/windows/product_code.txt

# ---- 5. MSI 附件上传 + 双附件匿名复核 ----------------------------------------
log "上传 MSI 附件"
UP=$(curl -sS -X POST "$API/releases/$RELEASE_ID/attach_files" \
  -F "access_token=$TOKEN" -F "release_id=$RELEASE_ID" -F "file=@$MSI")
printf '%s' "$UP" | grep -q 'browser_download_url' || die "MSI 上传失败: $UP"

log "双附件匿名复核（不带 token）"
ZIP_SHA=$(sha256sum "$ZIP" | cut -d' ' -f1)
ZIP_SIZE=$(stat -c %s "$ZIP" 2>/dev/null || stat -f %z "$ZIP")
MSI_SHA=$(sha256sum "$MSI" | cut -d' ' -f1)
MSI_SIZE=$(stat -c %s "$MSI" 2>/dev/null || stat -f %z "$MSI")
for asset in "$ZIP" "$MSI"; do
  name=$(basename "$asset")
  local_sha=$(sha256sum "$asset" | cut -d' ' -f1)
  tmp=$(mktemp)
  if ! curl -sSL --max-time 600 -o "$tmp" \
      "https://gitee.com/$OWNER/$REPO/releases/download/$TAG/$name"; then
    rm -f "$tmp"; die "匿名下载失败: $name"
  fi
  remote_sha=$(sha256sum "$tmp" | cut -d' ' -f1)
  rm -f "$tmp"
  [[ $remote_sha == "$local_sha" ]] \
    || die "匿名复核 sha 不一致: $name（本地 $local_sha / 远端 $remote_sha）"
  log "匿名复核通过: $name"
done

# ---- 6. 补全发布记录（机械字段，不写叙述文案）--------------------------------
{
  echo
  echo "- MSI：\`$MSI\`（$MSI_SIZE 字节，ProductCode $NEW_PC 存证 packaging/windows/product_code.txt，UpgradeCode 固定）"
  echo "- MSI sha256：$MSI_SHA"
  echo "- zip sha256 / 大小：$ZIP_SHA / $ZIP_SIZE 字节"
  echo "- 双附件匿名复核：zip + MSI 均 sha256 一致（$(date -Iseconds)）"
} >> "$REC"
log "发布记录已补全：$REC"

# ---- 7. 删旧 Release（只保留最新版；用户已授权发版链内删旧）-------------------
log "删除旧 Release（只保留 $TAG，tag 全部保留）"
LIST=$(curl -sS "$API/releases?access_token=$TOKEN&per_page=100")
OLD_IDS=$(printf '%s' "$LIST" | TAG="$TAG" python -c '
import sys, json, os
data = json.load(sys.stdin)
print(" ".join(str(r["id"]) for r in data if r.get("tag_name") != os.environ["TAG"]))
')
for id in $OLD_IDS; do
  code=$(curl -sS -X DELETE "$API/releases/$id?access_token=$TOKEN" \
    -o /dev/null -w '%{http_code}')
  log "删除 Release id=$id → HTTP $code"
done
[[ -n $OLD_IDS ]] || log "无旧 Release 需删除"

# ---- 8. 记录提交 + 推送（dist 被 gitignore，需 -f）----------------------------
git add -f packaging/windows/product_code.txt "$REC" packaging/windows/hermitix.wxs
if ! git diff --cached --quiet; then
  git commit -q -m "release: $TAG MSI 构建、ProductCode 存证与双附件复核记录"
  git push "$REMOTE" "$BRANCH"
  log "记录已提交并推送 $REMOTE:$BRANCH"
else
  warn "暂存区无改动（外部已同步？），跳过记录提交"
fi

# ---- 9. 叙述文档同步草稿（不硬编码正文，交 Agent/人据此填写）------------------
SYNC="dist/publish-sync-$TAG.md"
cat > "$SYNC" <<EOF
# $TAG 叙述文档同步草稿（publish.sh 生成，需 Agent/人据此更新后单独提交）

脚本已完成的机械步骤：bump / zip Release / MSI / ProductCode 存证 / 双附件上传与复核 / 删旧 Release / 记录推送。
以下两处为叙述性长文本，脚本不代写，请据本草稿同步：

## 变量表（已核实）

| 项 | 值 |
|---|---|
| 版本 / tag | $VERSION / $TAG |
| Gitee Release id | $RELEASE_ID |
| zip | \`$ZIP\`（$ZIP_SIZE 字节，sha256 \`$ZIP_SHA\`） |
| MSI | \`$MSI\`（$MSI_SIZE 字节，sha256 \`$MSI_SHA\`） |
| ProductCode | $NEW_PC（旧 $OLD_PC 已降入历史） |
| manifest latest | $VERSION |

## 待同步位置

1. \`README.md\` → 「## 当前状态」段顶部：插入 $TAG 已上线段（Release id / 修复摘要 / 制品 sha / ProductCode / 已知限制）；旧版本段落标注「按策略已被 $TAG 取代」，格式沿用上一段。
2. \`docs/研发实施/UI验收清单.md\` → 顶部「当前验收制品」行 + 「Gitee Release 策略」行 + 文末「本轮制品记录」段：更新制品名/版本/sha/Release id/ProductCode，并把旧版待真人验收项保留为沿承。
3. 同步后执行：\`git add README.md docs/研发实施/UI验收清单.md && git commit -m "release: $TAG 记录五处同步（README/UI验收清单）" && git push "$REMOTE" "$BRANCH"\`。

## 仍需真人确认

- GUI 冒烟：解压 zip 启动，核对窗口标题 / 跨 30s 设备超时窗口无崩溃 / 进程零残留；MSI 安装路径可选、卸载链正常。
- 双机真人走查（见 UI验收清单「待真人验收项」）；MSI 未签名（RK-05 待证书）。
EOF
log "完成：$TAG 全流程机械步骤已闭环；叙述同步草稿 → $SYNC"
warn "请按 $SYNC 同步 README/UI验收清单并做 GUI 冒烟——脚本不代写文案、不替代真人走查"
