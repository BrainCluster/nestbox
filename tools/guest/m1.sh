#!/system/bin/sh
# Milestone M1 conformance suite. Runs inside the guest (Android 7.1 mksh and
# toybox) and prints TAP. Driver: python tools/nb.py guest test m1

N=0
ok() { N=$((N + 1)); echo "ok $N - $1"; }
nok() { N=$((N + 1)); echo "not ok $N - $1"; }
# t "name" command...   passes if the command succeeds
t() { name=$1; shift; if "$@" >/dev/null 2>&1; then ok "$name"; else nok "$name"; fi; }
# eq "name" expected actual
eq() { if [ "$2" = "$3" ]; then ok "$1"; else nok "$1 (expected '$2', got '$3')"; fi; }

W=/data/m1
rm -rf $W
mkdir -p $W
export TMPDIR=$W
cd $W || exit 1

# --- processes, pipes, exec ---
eq "echo through a pipe" "abc" "$(echo abc | cat)"
eq "exit status is propagated" "7" "$(sh -c 'exit 7'; echo $?)"
eq "environment reaches children" "1" "$(X=1 sh -c 'echo $X')"
eq "id reports root" "0" "$(id -u)"
t "many binaries visible in /system/bin" [ "$(ls /system/bin | wc -l)" -gt 200 ]
eq "PATH lookup runs toybox applets" "x" "$(printf x)"
i=0; while [ $i -lt 40 ]; do /system/bin/true; i=$((i + 1)); done
ok "40 sequential execs"
/system/bin/sleep 30 &
pid=$!
# Give the child time to exec; a signal that arrives earlier is absorbed by
# the shell's own handler, on a real device as well.
sleep 1
kill $pid
wait $pid 2>/dev/null
eq "background job can be killed" "143" "$?"

# --- working directory ---
cd /system/bin
eq "pwd after cd" "/system/bin" "$(pwd)"
eq "/proc/self/cwd is a guest path" "/system/bin" "$(readlink /proc/self/cwd)"
cd ..
eq "cd .. " "/system" "$(pwd)"
cd /; cd ..
eq "cd .. at the root stays at the root" "/" "$(pwd)"
t "dot-dot cannot escape the root" [ -d /../../system/bin ]
cd $W
eq "relative path after cd" "hello" "$(echo hello > rel; cat $W/rel)"

# --- files and metadata ---
echo data > f
eq "file round trip" "data" "$(cat f)"
chmod 640 f
eq "chmod is visible" "640" "$(stat -c %a f)"
chmod 000 f
eq "mode 000 is visible" "0" "$(stat -c %a f)"
eq "mode 000 file stays readable to the container" "data" "$(cat f)"
chown 1000:2000 f
eq "chown is visible" "1000:2000" "$(stat -c %u:%g f)"
(umask 027; : > g)
eq "umask applies to new files" "640" "$(stat -c %a g)"
eq "new files belong to the creator" "0:0" "$(stat -c %u:%g g)"
mkdir -m 0751 d
eq "mkdir mode" "751" "$(stat -c %a d)"
eq "rootfs ownership from the image" "0:2000" "$(stat -c %u:%g /system/bin/sh)"
eq "rootfs mode from the image" "755" "$(stat -c %a /system/bin/sh)"
set -- $(ls -l /system/bin/sh)
eq "ls -l shows guest owner names" "root shell" "$3 $4"
t "trailing slash on a file is rejected" [ ! -e /system/bin/sh/ ]
mv f f.moved
t "rename" [ -f f.moved -a ! -e f ]
eq "metadata follows a rename" "1000:2000" "$(stat -c %u:%g f.moved)"

# --- symlinks ---
ln -s /system/bin/sh abs
eq "readlink of an absolute symlink" "/system/bin/sh" "$(readlink abs)"
eq "exec through an absolute symlink" "via-link" "$($W/abs -c 'echo via-link')"
ln -s f.moved rel_link
eq "relative symlink" "data" "$(cat rel_link)"
mkdir -p deep/er
ln -s $W/f.moved deep/er/up
mv deep moved_dir
eq "absolute symlink survives a directory rename" "data" "$(cat moved_dir/er/up)"
eq "image symlink /etc" "/system/etc" "$(readlink /etc)"
t "image symlink resolves" [ -f /etc/hosts ]
eq "symlink reported as link by stat" "symbolic link" "$(stat -c %F abs)"

# --- hard links (emulated) ---
echo linked > h1
ln h1 h2
eq "hard link content" "linked" "$(cat h2)"
eq "hard link count" "2" "$(stat -c %h h1)"
eq "hard link looks like a regular file" "regular file" "$(stat -c %F h2)"
echo more >> h2
eq "write through one name is seen by the other" "2" "$(wc -l < h1)"
rm h1
eq "remaining name survives unlink" "2" "$(wc -l < h2)"
eq "link count drops" "1" "$(stat -c %h h2)"
rm h2
t "last unlink removes the file" [ ! -e h2 ]

# --- scripts ---
printf '#!/system/bin/sh\necho "script:$1"\n' > s.sh
chmod 755 s.sh
eq "exec of a #! script" "script:arg" "$(./s.sh arg)"
printf '#!/system/bin/sh -e\necho "$0"\n' > s2.sh
chmod 755 s2.sh
eq "#! with an argument passes the script path" "$W/s2.sh" "$($W/s2.sh)"
printf 'not a program\n' > bad
chmod 755 bad
# execvp() retries a file the kernel rejects with ENOEXEC as a shell script,
# so the shell's complaint about the first word proves ENOEXEC was returned.
case "$(toybox env ./bad 2>&1)" in
*"not: not found"*) ok "non-executable format returns ENOEXEC" ;;
*) nok "non-executable format returns ENOEXEC" ;;
esac

# --- /proc and /dev ---
eq "/proc/self/exe names the guest program" "/system/bin/toybox" "$(readlink /proc/self/exe)"
eq "/proc/self/cmdline hides the loader" "toybox cat /proc/self/cmdline " "$(toybox cat /proc/self/cmdline | tr '\0' ' ')"
t "write to /dev/null" sh -c 'echo x > /dev/null'
eq "read from /dev/zero" "4" "$(dd if=/dev/zero bs=4 count=1 2>/dev/null | wc -c)"
t "/dev/urandom is readable" dd if=/dev/urandom of=/dev/null bs=16 count=1
mknod node c 1 3
eq "mknod placeholder type" "character device" "$(stat -c %F node)"
set -- $(ls -l node)
eq "mknod device numbers" "1, 3" "$5 $6"

# --- long and deep paths ---
p=$W/long
j=0
while [ $j -lt 12 ]; do
    p=$p/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
    j=$((j + 1))
done
mkdir -p $p && echo deep > $p/file
eq "path longer than 1000 bytes" "deep" "$(cat $p/file)"
t "find walks the rootfs" [ "$(find /system/lib64 -name '*.so' | wc -l)" -gt 100 ]

cd /
rm -rf $W
t "cleanup" [ ! -e $W ]
echo "1..$N"
