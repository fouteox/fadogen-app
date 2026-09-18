#!/bin/bash
# Opens the portal in the VM's own copy of the tree, and proves it moved one line.
set -eu
f=~/fadogen/src-tauri/src/domain/services/mode/engine.rs
cp $f /tmp/engine.rs.main
sed -i 's/^        self == Self::MACOS_ARM64$/        self == Self::MACOS_ARM64 || self.os == "linux"/' $f
diff /tmp/engine.rs.main $f || true
test "$(diff /tmp/engine.rs.main $f | grep -c '^[<>]')" = 2
