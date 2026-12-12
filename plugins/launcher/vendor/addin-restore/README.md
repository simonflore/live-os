# Addin Restore (Open MPC), vendored unchanged

`addin-restore-patch.sh` 1.3.0 and its `LICENSE` (MIT, Copyright (c) 2026 sd88me), copied unchanged
from open-mpc/mpc-vst-plugins at commit e39a878092b70cb3d421ca34633c266909738867,
`tools/mpc_patch/addin_restore/`. Source of its library: `src/addin_restore.c` there.

The Launcher's AUTOSTART runs `status` and, only when Addin Restore is missing, `install --confirmed`.
REMOVE runs `uninstall` only if the Launcher installed it and no other add-in is left in
`/data/mpc-addins`. To update: copy a newer script from Open MPC unchanged and note the commit here.
