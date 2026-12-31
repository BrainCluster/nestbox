# SP3 — Path translation

Status: accepted for M1. Informed by spike S3.

Terms: a **guest path** is what guest code passes to a syscall. A **host
path** is what the shim passes to the kernel. `ROOT` is `state.root`, the host
directory that holds the guest's `/`. `LINKS` is `state.links`.

## 1. Pipeline for a path argument

```
(dirfd, guest path string)
  → make absolute      (section 2)
  → normalise          (section 3)
  → device lookup      (SP2 device table; only for open/stat-type calls)
  → binding lookup     (section 4)
  → host path
```

The result is always an absolute host path; the shim then calls the real
syscall with `AT_FDCWD`. An empty path with `AT_EMPTY_PATH` skips translation
and operates on the fd.

## 2. Making a path absolute

- Starts with `/`: already absolute.
- `dirfd == AT_FDCWD`: prefix with `state.cwd`.
- Other `dirfd`: `readlink("/proc/self/fd/<dirfd>")`, reverse-translate
  (section 6), prefix with the result. A failure returns `EBADF`.

## 3. Normalisation (pure function, card V1)

Input: absolute guest path bytes. Output: absolute guest path, at most 4095
bytes, else `ENAMETOOLONG`.

1. Split on `/`. Drop empty components and `.`.
2. `..` removes the previous component; at the root it is dropped (`/..` = `/`).
3. Join with single slashes. The result has no trailing slash, except the
   root itself which is `/`.
4. If the input ended in `/` (or `/.`) and is not the root, report
   `must_be_dir = true` to the caller, which appends `/` to the host path so
   the kernel enforces directory semantics.

Normalisation is lexical: `a/symlink/..` is treated as `a`. This differs from
the kernel when `symlink` points to a directory elsewhere. Accepted deviation.

Required test vectors:

| Input | Output | must_be_dir |
|---|---|---|
| `/` | `/` | false |
| `//system///bin/` | `/system/bin` | true |
| `/system/./bin/../lib64` | `/system/lib64` | false |
| `/../../etc` | `/etc` | false |
| `/a/b/../../..` | `/` | false |
| `/a/.` | `/a` | true |
| `/a/...` | `/a/...` | false |

## 4. Bindings (card V2)

```
struct Binding { guest: PathBuf256, host: PathBuf256, flags: u32 }
```

Longest-prefix match on whole components: binding `/proc` matches `/proc` and
`/proc/1/maps`, not `/procfs`. The matched guest prefix is replaced by `host`.
If nothing matches, the host path is `ROOT + guest path`.

Standard table written by the supervisor:

| Guest | Host | Notes |
|---|---|---|
| `/proc` | `/proc` | individual files overridden by synthesized content (card C5) |
| `/sys` | `/sys` | same |
| `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random`, `/dev/urandom`, `/dev/tty`, `/dev/ptmx` | same path | host nodes |
| `/dev/pts` | `/dev/pts` | |
| everything else, including the rest of `/dev` | under `ROOT` | |

For each binding the supervisor also creates a symlink inside `ROOT` at the
guest location pointing to the host target (for example `ROOT/proc → /proc`),
so that paths the kernel resolves by itself (through symlinks, or relative to
an fd) land in the same place.

## 5. Symlinks

Guest symlink targets are stored so that the kernel resolves them correctly
without help:

| Guest target | Stored target |
|---|---|
| relative | unchanged |
| absolute | the **host path** obtained by normalising and binding the target (section 3–4) |

`readlink`/`readlinkat`: if the stored target is absolute, reverse-translate
it (section 6) before returning. If it starts with `LINKS/`, the name is an
emulated hard link and `readlink` returns `EINVAL` (section 7).

Because stored targets contain `ROOT`, moving a container directory requires a
fix-up pass that rewrites absolute symlink targets. The supervisor records
`ROOT` in the container's config file and runs the pass when it differs
(card U1 provides the function).

Rootfs extraction applies the same rule to symlinks in the archive.

## 5a. The SD card ignores case

A phone's shared storage takes no notice of upper and lower case in names;
a container's is a directory in the app's data, where the kernel does (and
an app cannot switch that off there). Games count on it: they look for
`games/example` where their data are in `games/Example`.

For a guest path below `/sdcard`, `/storage`, `/data/media`, `/mnt/sdcard`,
`/mnt/media_rw` or `/mnt/runtime`, `xlate` checks that the host path exists.
If not, it walks the guest's part of it and replaces each name that is
missing with one from that directory that differs in ASCII case only; it
stops at the first name without one. So:

- a name as it is written always comes first;
- creating `a` where `A` exists opens (or, for `mkdir`, refuses) `A`;
- renaming `a` to `A` changes the name.

The cost is one `faccessat` for a path on the card, and reading the
directory when the file is not there. Paths elsewhere are unaffected.

## 6. Reverse translation (host → guest)

Used by `getcwd`, `readlink`, `/proc/self/fd/N` lookups, `/proc/*/exe`.

1. If the host path equals `ROOT` → `/`. If it starts with `ROOT/` → strip `ROOT`.
2. Else if it starts with a binding's `host` on a component boundary →
   replace with the binding's `guest`. Longest host prefix wins.
3. Else if it equals the loader path of either ABI → `state.exe`.
4. Else return it unchanged (paths the guest reached legitimately, such as
   `/proc/...`, pipes `pipe:[123]`, sockets, `anon_inode:`).

A trailing ` (deleted)` marker is preserved.

## 7. Hard links (spike S3: the kernel refuses `link` in app data)

`linkat(old, new)`:

1. `lstat` old. Directories → `EPERM`. A symlink that is not an emulated hard
   link → `EPERM` unless `AT_SYMLINK_FOLLOW`, in which case resolve it first.
2. If old is a regular file (not yet linked): pick an id, `rename` it to
   `LINKS/<id>` (same filesystem, so the rename is atomic), set `nlink = 1` in
   its metadata (SP4), and create a symlink at old's name pointing to
   `LINKS/<id>`.
3. Create a symlink at new's name pointing to the same store file and
   increment `nlink`.

Ids are 16 hex digits from `getrandom`; retry on `EEXIST`.

Consequences for other calls on a name whose `lstat` shows a symlink into
`LINKS/`:

| Call | Behaviour |
|---|---|
| `lstat`, `fstatat(AT_SYMLINK_NOFOLLOW)` | stat the store file; report it as a regular file with `st_nlink` from metadata |
| `open` with `O_NOFOLLOW` | clear `O_NOFOLLOW` |
| `unlink` | remove the symlink, decrement `nlink`; at 0 remove the store file |
| `rename` over such a name | treat the overwritten name as unlinked |
| `readlink` | `EINVAL` |
| `lchown`, `fchmodat` etc. | apply to the store file |

Update of `nlink` is read-modify-write on an xattr and is not atomic across
processes. Accepted: a wrong count only delays or hastens deletion of a store
file that is already unreachable by name in the worst case. The supervisor's
start-up check removes store files that no symlink references.

## 8. Unix socket addresses

`bind`, `connect`, `sendto`, `sendmsg` with an `AF_UNIX` pathname address:
translate the path as above. If the host path exceeds 107 bytes, open the
host directory with `O_PATH` and use `/proc/self/fd/<fd>/<basename>` as the
address, closing the fd afterwards.

Abstract addresses (a leading NUL) live in the guest's own namespace
(implemented 2026-11-28, card E9): `bind`, `connect` and `sendto` prefix
the name with `nb<pid of the boot's init>:`, so guest processes find each
other's sockets and never the phone's. (Before, the guest's ART connected
to the phone's `adbd` on `@jdwp-control`. On Android 11 every process of a
test build then tried the guest's own every two seconds, as there is no
guest `adbd`; the supervisor holds those connections and sends nothing. The
guest's init calls `listen` on that socket, so its processes see root as
the peer, the only one they trust.) `getsockname` and `getpeername`
remove the prefix. Not translated: `sendmsg` with an address, and the
addresses `accept` and `recvfrom` report.

One exception: `@xtables`, iptables' lock, stays in the phone's namespace.
There the guest's iptables cannot take it and gives up at once, which the
guest's netd expects; in the guest's own namespace one iptables got
further, hung holding the lock, and every later one, netd included, waited
forever (Android 7.1 then never finished booting).

## 9. Things deliberately not handled

- Guest-visible effects of lexical `..` (section 3).
- Permission checks on intermediate directories. All host directories are
  owner-accessible; guest permission errors are produced only where SP4 says so.
- Races between translation and use. The guest is trusted not to attack its
  own filesystem.
