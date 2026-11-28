"""Copies the main container's guest kernel log to build/kmsg.log on the PC.

    python tools/guest/pull_log.py [container]
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import nb  # noqa: E402

container = sys.argv[1] if len(sys.argv) > 1 else "main"
pkg = nb.pkg_name(None)
tmp = f"{nb.DEVICE_TMP}/kmsg.log"
nb.sh(f"run-as {pkg} cat files/containers/{container}/log/kmsg.log > {tmp}")
out = nb.ROOT / "build" / "kmsg.log"
out.parent.mkdir(exist_ok=True)
nb.adb("pull", tmp, str(out))
print(out)
