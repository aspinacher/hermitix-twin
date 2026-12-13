#!/usr/bin/env bash
cd /d/WorkSpace/hermitix-twin
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
nohup bash scripts/build_msi.sh > /tmp/m7.log 2>&1 &
echo 'started msiexec build pid=' + $!
