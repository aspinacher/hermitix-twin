#!/usr/bin/env bash
cd /d/WorkSpace/hermitix-twin
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
git config --global --add safe.directory /d/WorkSpace/hermitix-twin 2>/dev/null || true
rm -f scripts/.gt5
git add -A Cargo.toml Cargo.lock README.md docs/
git commit -q -m 'feat: v0.16.22 虚拟鼠标端到端打通（access=0 打开 + install 前 remove devnode）' || echo nothing
git status --short | head -3
export GITEE_TOKEN=$(cat scripts/.gt6 2>/dev/null || echo '')
rm -f scripts/.gt6
if [[ -z $GITEE_TOKEN ]]; then echo NO_TOKEN; exit 0; fi
echo '=== full release ==='
NOTES_FILE=dist/release-notes-v0.16.22.md bash scripts/release.sh > /tmp/rf23.log 2>&1; echo RELEASE_EXIT=$? >> /tmp/rf23.log
tail -12 /tmp/rf23.log
