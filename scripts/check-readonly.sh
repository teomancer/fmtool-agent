#!/usr/bin/env bash
# Hard Rule #1: Verify our sync crate and desktop UI never invoke any memory-writing API.
set -euo pipefail

TARGETS=("crates/fmtool-sync" "fmtool-app")
FORBIDDEN=(
  "open_read_write"
  "write_bytes"
  "WriteProcessMemory"
  "mach_vm_write"
  "CreateRemoteThread"
  "VirtualAllocEx"
  "PROCESS_VM_WRITE"
  "apply_tactics"
  "plan_max_tactics"
  "vouch_for_save"
  "allow_unknown_build"
)

FOUND=0
for pattern in "${FORBIDDEN[@]}"; do
  if grep -rn --exclude-dir=target --exclude-dir=node_modules "$pattern" "${TARGETS[@]}" 2>/dev/null; then
    echo "ERROR: Forbidden write API '$pattern' found in FMTool sync agent code!"
    FOUND=1
  fi
done

if [ "$FOUND" -ne 0 ]; then
  exit 1
fi

echo "OK: Read-only check passed — zero memory-writing APIs referenced in fmtool-sync or fmtool-app."
