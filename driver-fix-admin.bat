@echo off
REM hermitix-twin driver fix (run as administrator)
REM Why: this machine's ShellExecute runas channel is broken (returns success
REM      but never launches the target). Right-click this file -> Run as
REM      administrator, then the three steps below complete the driver setup.
REM Steps: 1) create virtual screen  2) install virtual mouse  3) re-check.

echo [1/3] Create virtual screen (vdd config)...
"%~dp0hermitix-twin.exe" vdd config
if errorlevel 1 (
  echo [FAIL] create screen failed - see output above.
  goto END
)

echo [2/3] Install virtual mouse driver (vmouse install)...
"%~dp0hermitix-twin.exe" vmouse install
if errorlevel 1 (
  echo [FAIL] vmouse install failed - see output above.
  goto END
)

echo [3/3] Re-check (vdd info / vmouse probe)...
"%~dp0hermitix-twin.exe" vdd info
"%~dp0hermitix-twin.exe" vmouse probe

:END
echo Done.
