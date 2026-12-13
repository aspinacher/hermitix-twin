#!/usr/bin/env bash
cd /d/WorkSpace/hermitix-twin
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
git config --global --add safe.directory /d/WorkSpace/hermitix-twin 2>/dev/null || true
rm -f scripts/.gtB
git add -A scripts/ 2>/dev/null || true
git commit -q -m 'chore: 清理 token 临时文件残留' || echo nothingc
git status --short | head -3
export GITEE_TOKEN=$(cat /tmp/.gtC 2>/dev/null || echo '')
rm -f /tmp/.gtC
if [[ -z $GITEE_TOKEN ]]; then echo NO_TOKEN; exit 0; fi
echo '=== full release ==='
NOTES_FILE=dist/release-notes-v0.16.22.md bash scripts/release.sh > /tmp/rf29.log 2>&1; echo RELEASE_EXIT=$? >> /tmp/rf29.log
tail -10 /tmp/rf29.log
