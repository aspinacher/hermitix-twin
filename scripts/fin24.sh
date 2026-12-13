#!/usr/bin/env bash
cd /d/WorkSpace/hermitix-twin
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
git config --global --add safe.directory /d/WorkSpace/hermitix-twin 2>/dev/null || true
rm -f scripts/msi.sh scripts/fin22.sh scripts/fin23.sh scripts/.gt9 .workbuddy/pub23.log .workbuddy/pub24.log .workbuddy/pub22.log .workbuddy/fin22.log .workbuddy/fin23.log 2>/dev/null
git add -A Cargo.lock packaging/ dist/manifest.json dist/releases/ docs/ 2>/dev/null || true
git commit -q -m 'release(v0.16.22): 收口（lock + ProductCode + manifest + 文档）' || echo nothingf
echo '--- clean? ---'
git status --short | head -4
export GITEE_TOKEN=$(cat scripts/.gtA 2>/dev/null || echo '')
rm -f scripts/.gtA
if [[ -z $GITEE_TOKEN ]]; then echo NO_TOKEN; exit 0; fi
echo '=== full release ==='
NOTES_FILE=dist/release-notes-v0.16.22.md bash scripts/release.sh > /tmp/rf27.log 2>&1; echo RELEASE_EXIT=$? >> /tmp/rf27.log
tail -10 /tmp/rf27.log
