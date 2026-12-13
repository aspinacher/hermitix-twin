#!/usr/bin/env bash
cd /d/WorkSpace/hermitix-twin
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
git config --global --add safe.directory /d/WorkSpace/hermitix-twin 2>/dev/null || true
rm -f scripts/commit.sh scripts/gate.sh
echo '=== msi ==='
bash scripts/build_msi.sh > /tmp/m5.log 2>&1; echo MSI_EXIT=$? >> /tmp/m5.log
grep -E 'MSI 就绪|sha256' /tmp/m5.log | tail -2
wix msi decompile dist/hermitix-twin-v0.16.22-x64.msi -o /tmp/d5.wxs > /dev/null 2>&1
PC=$(grep -o 'ProductCode="{[A-F0-9-]*}"' /tmp/d5.wxs | head -1 | grep -o '{.*}')
echo 'ProductCode: ' + $PC
if ! grep -q 'v0.16.22 (0.16.22.0)' packaging/windows/product_code.txt; then
  echo "- v0.16.22 (0.16.22.0): $PC（wix msi decompile 回读存证）" >> packaging/windows/product_code.txt
  echo appended
else echo already; fi
git add -A packaging/
git commit -q -m 'release(v0.16.22): MSI 重读 ProductCode' || echo nothingpc
export GITEE_TOKEN=$(cat scripts/.gt7 2>/dev/null || echo '')
rm -f scripts/.gt7
if [[ -z $GITEE_TOKEN ]]; then echo NO_TOKEN; exit 0; fi
echo '=== full release ==='
NOTES_FILE=dist/release-notes-v0.16.22.md bash scripts/release.sh > /tmp/rf24.log 2>&1; echo RELEASE_EXIT=$? >> /tmp/rf24.log
tail -10 /tmp/rf24.log
