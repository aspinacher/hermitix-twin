#!/usr/bin/env bash
# commit_class.sh —— 「这个提交改变用户所得吗」的单一真源 ✓。
#
# 为什么单独成文件 ✓：判定口径是发布安全的一部分 ✓（漏判 = 修复滞留不发 ✗）→
# 必须有**自测** ✓ 不能只靠人肉核对 ✓（2026-12-12 就因口径写错漏判过一次 ✗）✓。
#
# 判定口径（2026-12-12 修订 ✓）✓：
#   - 只认 conventional commits 的行为类型 ✓：fix / feat / refactor / perf ✓
#   - **默认算行为类** ✓ —— 只有**显式非产品 scope** 才排除 ✓
#     非产品 scope：docs / release / ci / test / chore / build / deps ✓
#   - 为什么反转 ✓：旧实现是「产品 scope 白名单」✓ 漏一个新 scope 就**静默漏报** ✗
#     （fix(concurrency) 就不在白名单里 ✗ → 真实修复被判「可收口」✗）✓
#   - 正则只用 `[(]` / `[)]` 字符类 ✓ —— MSYS grep 对 `[:(]` 行为不稳定 ✓
#     （同形模式两种命运 ✓ 这种不确定性不能进发布门禁 ✗ ✓）
#
# 用法 ✓：
#   source commit_class.sh; commit_is_product "fix(core): 真修复" && echo 行为类
#   bash commit_class.sh --selftest    # 跑 7 例矩阵自测（防回归 ✓）

# 返回 0 = 行为类（该发版 ✓）/ 1 = 非行为类（可收口 ✓）
commit_is_product() {
    local subject=$1
    # ① 先看是不是行为类型 ✓（docs/release: 这类无类型前缀的直接出局 ✓）
    if ! printf '%s\n' "$subject" | grep -qE "^(fix|feat|refactor|perf)[(]"; then
        return 1
    fi
    # ② 非产品 scope 排除 ✓（注意用字符类 ✓ 不用 [:(] ✗）
    if printf '%s\n' "$subject" |
        grep -qE "^(fix|feat|refactor|perf)[(](docs|release|ci|test|chore|build|deps)[)]"; then
        return 1
    fi
    return 0
}

if [[ ${1:-} == "--selftest" ]]; then
    fail=0
    check() {
        local subject=$1 want=$2
        local got
        if commit_is_product "$subject"; then got=product; else got=noproduct; fi
        if [[ $got == "$want" ]]; then
            printf '  ok   : %-30s → %s\n' "$subject" "$got"
        else
            printf '  FAIL : %-30s → %s（期望 %s）\n' "$subject" "$got" "$want"
            fail=1
        fi
    }
    echo "commit_class selftest ✓（7 例矩阵 ✓）✓"
    check "fix(updater): 真修复"             product
    check "fix(concurrency): 锁 poison 统一" product
    check "fix(brandnew): 未来才有的 scope"  product
    check "feat(release): 发布工具改进"      noproduct
    check "fix(release): 修发布脚本"         noproduct
    check "docs(治理): 台账 R-95"           noproduct
    check "release: v0.16.8 上传记录"       noproduct
    check "chore(ci): 门禁"                noproduct
    if [[ $fail -eq 0 ]]; then
        echo "SELFTEST_OK ✓（8 例全对 ✓）"
        exit 0
    fi
    echo "SELFTEST_FAILED —— 判定口径回归了 ✓ 修 commit_class.sh ✓"
    exit 1
fi