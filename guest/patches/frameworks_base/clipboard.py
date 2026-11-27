"""The emulator's host clipboard link in Android 7.1.2's ClipboardService
(card R7, docs/specs/clipboard-keyboard.md section 2).

AOSP added HostClipboardMonitor in Android 8.0 (frameworks/base,
android-8.0.0_r1, Apache 2.0): when ro.kernel.qemu is 1 the clipboard
service holds the emulator pipe service "clipboard" open; text from the
host becomes the clipboard, and text an app copies goes to the host. The
SDK's 7.1 images carry it; AOSP 7.1.2 does not. This puts the 8.0 class into
7.1.2's file, with the hooks where 7.1.2's service (a binder stub that locks
on itself) needs them. Unlike 8.0, a copy goes to the host only once the
app's clipboard write was allowed.

Usage: clipboard.py FRAMEWORKS_BASE (a clean checkout of the file).
"""
import sys
from pathlib import Path

REL = "services/core/java/com/android/server/clipboard/ClipboardService.java"

MONITOR = '''
// Nestbox (card R7): from Android 8.0's ClipboardService. Android Emulator
// specific: reads and writes the host system's clipboard over the pipe
// service "clipboard", each message a little-endian 32-bit length and
// that many bytes of UTF-8.
class HostClipboardMonitor implements Runnable {
    public interface HostClipboardCallback {
        void onHostClipboardUpdated(String contents);
    }

    private RandomAccessFile mPipe = null;
    private HostClipboardCallback mHostClipboardCallback;
    private static final String PIPE_NAME = "pipe:clipboard";
    private static final String PIPE_DEVICE = "/dev/qemu_pipe";

    private void openPipe() {
        try {
            // String.getBytes doesn't include the null terminator,
            // but the QEMU pipe device requires the pipe service name
            // to be null-terminated.
            byte[] b = new byte[PIPE_NAME.length() + 1];
            b[PIPE_NAME.length()] = 0;
            System.arraycopy(PIPE_NAME.getBytes(), 0, b, 0, PIPE_NAME.length());
            mPipe = new RandomAccessFile(PIPE_DEVICE, "rw");
            mPipe.write(b);
        } catch (IOException e) {
            try {
                if (mPipe != null) mPipe.close();
            } catch (IOException ee) {}
            mPipe = null;
        }
    }

    public HostClipboardMonitor(HostClipboardCallback cb) {
        mHostClipboardCallback = cb;
    }

    @Override
    public void run() {
        while (!Thread.interrupted()) {
            try {
                // There's no guarantee that QEMU pipes will be ready at the moment
                // this method is invoked. We simply try to get the pipe open and
                // retry on failure indefinitely.
                while (mPipe == null) {
                    openPipe();
                    Thread.sleep(100);
                }
                int size = mPipe.readInt();
                size = Integer.reverseBytes(size);
                byte[] receivedData = new byte[size];
                mPipe.readFully(receivedData);
                mHostClipboardCallback.onHostClipboardUpdated(new String(receivedData));
            } catch (IOException e) {
                try {
                    if (mPipe != null) mPipe.close();
                } catch (IOException ee) {}
                mPipe = null;
            } catch (InterruptedException e) {}
        }
    }

    public synchronized void setHostClipboard(String content) {
        try {
            if (mPipe != null) {
                byte[] b = content.getBytes();
                mPipe.writeInt(Integer.reverseBytes(b.length));
                mPipe.write(b);
            }
        } catch (IOException e) {
            Slog.e("HostClipboardMonitor", "Failed to set host clipboard " + e.getMessage());
        }
    }
}
'''

EDITS = [
    # Imports.
    ("import android.os.ServiceManager;\n",
     "import android.os.ServiceManager;\nimport android.os.SystemProperties;\n"),
    ("import java.util.HashSet;\n",
     "import java.io.IOException;\nimport java.io.RandomAccessFile;\nimport java.util.HashSet;\n"),
    # The class, before the service's javadoc.
    ("/**\n * Implementation of the clipboard for copy and paste.\n */\npublic class ClipboardService",
     MONITOR.lstrip("\n") + "\n/**\n * Implementation of the clipboard for copy and paste.\n */\npublic class ClipboardService"),
    # Fields.
    ("    private final IUserManager mUm;\n",
     "    private final IUserManager mUm;\n"
     "    private static final boolean IS_EMULATOR =\n"
     "        SystemProperties.getBoolean(\"ro.kernel.qemu\", false);\n"
     "    private HostClipboardMonitor mHostClipboardMonitor = null;\n"),
    # Start the monitor at the end of the constructor's permission setup.
    ("        mPermissionOwner = permOwner;\n",
     "        mPermissionOwner = permOwner;\n"
     "        if (IS_EMULATOR) {\n"
     "            mHostClipboardMonitor = new HostClipboardMonitor(\n"
     "                new HostClipboardMonitor.HostClipboardCallback() {\n"
     "                    @Override\n"
     "                    public void onHostClipboardUpdated(String contents) {\n"
     "                        ClipData clip = new ClipData(\"host clipboard\",\n"
     "                            new String[]{\"text/plain\"}, new ClipData.Item(contents));\n"
     "                        synchronized (ClipboardService.this) {\n"
     "                            setPrimaryClipInternal(getClipboard(0), clip);\n"
     "                        }\n"
     "                    }\n"
     "                });\n"
     "            Thread t = new Thread(mHostClipboardMonitor, \"HostClipboardMonitor\");\n"
     "            t.setDaemon(true);\n"
     "            t.start();\n"
     "        }\n"),
    # Send an allowed copy to the host.
    ("""            if (mAppOps.noteOp(AppOpsManager.OP_WRITE_CLIPBOARD, callingUid,
                    callingPackage) != AppOpsManager.MODE_ALLOWED) {
                return;
            }
""", """            if (mAppOps.noteOp(AppOpsManager.OP_WRITE_CLIPBOARD, callingUid,
                    callingPackage) != AppOpsManager.MODE_ALLOWED) {
                return;
            }
            if (mHostClipboardMonitor != null && clip != null
                    && clip.getItemAt(0).getText() != null) {
                mHostClipboardMonitor.setHostClipboard(clip.getItemAt(0).getText().toString());
            }
"""),
]


def main() -> None:
    f = Path(sys.argv[1]) / REL
    s = f.read_text(encoding="utf-8")
    if "class HostClipboardMonitor" in s:
        sys.exit("clipboard.py: already patched; check out a clean copy first")
    for old, new in EDITS:
        if s.count(old) != 1:
            sys.exit(f"clipboard.py: expected text not found once: {old[:60]!r}")
        s = s.replace(old, new)
    f.write_text(s, encoding="utf-8")
    print(f"clipboard.py: patched {REL}")


if __name__ == "__main__":
    main()
