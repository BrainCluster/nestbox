# SP4 — File metadata

Status: accepted for M1/M2. Informed by spike S3.

All guest files are really owned by the app's UID. The guest must see Android's
owners, modes and device nodes. That fake metadata is stored per file in an
extended attribute.

## 1. The `user.nb` attribute

Set on regular files, directories, FIFOs, sockets and placeholder files. Not
possible on symlinks (kernel restriction).

20 bytes, little-endian:

| Offset | Size | Field | Meaning |
|---|---|---|---|
| 0 | 1 | `version` | 1 |
| 1 | 1 | `kind` | 0 = same as the real file type, 1 = character device, 2 = block device |
| 2 | 2 | `mode` | permission bits including setuid/setgid/sticky (`07777`) |
| 4 | 4 | `uid` | |
| 8 | 4 | `gid` | |
| 12 | 4 | `rdev` | device number in the kernel's `new_encode_dev` form, 0 unless `kind` is 1 or 2 |
| 16 | 4 | `nlink` | 0 = report the real link count; otherwise the emulated count (SP3 section 7) |

A value of any other length or version is treated as absent.

## 2. When the attribute is absent

Report `uid = 0`, `gid = 0`, and the real mode bits. This applies to files
created outside the shim (for example pushed with adb during development).

Symlinks are always reported as `uid 0, gid 0, mode 0777`.

## 3. Real mode bits

The real file must stay usable by the app regardless of the guest's mode
(spike S3: `chmod 000` blocks us). Whenever the shim creates a file or changes
a mode:

- regular files, FIFOs, sockets: real mode = `guest mode | 0600`
- directories: real mode = `guest mode | 0700`
- execute bits are copied as given (the loader does not need the real `x` bit,
  it maps files itself)

The process's real umask is set to 0 by the loader. The guest's umask lives in
`state.umask` and is applied by the shim when computing the guest mode.

## 4. Creation

After a successful call that may create a filesystem object, the shim writes
the attribute with `uid = creds.fsuid`, `gid = creds.fsgid` (or the parent
directory's gid if the parent has setgid), `mode = requested & ~umask`:

| Call | How "created" is known |
|---|---|
| `mkdirat`, `mknodat`, `bind` on a unix socket | success |
| `openat` with `O_CREAT \| O_EXCL` | success |
| `openat` with `O_CREAT` without `O_EXCL` | `fgetxattr` returns `ENODATA` and the file is empty |
| `openat` with `O_TMPFILE` | success |
| `symlinkat` | nothing to write |

## 5. Reading

All `stat` variants (`newfstatat`, `fstat`, `statx`, and the 32-bit `stat64`
family) call the real syscall first, then overlay:

- `st_uid`, `st_gid` from the attribute
- `st_mode` = file type (from `kind`, else the real type) | attribute `mode`
- `st_rdev` from the attribute when `kind` is 1 or 2
- `st_nlink` from the attribute when non-zero

`fstat` uses `fgetxattr`. For an fd that is an emulated device (binder,
evdev) the result comes from the device table instead (SP2).

## 6. Device nodes

`mknodat` with `S_IFCHR` or `S_IFBLK` creates an empty regular file and sets
`kind` and `rdev`. Opening such a placeholder that is not in the device table
returns `ENXIO`. Entries in the device table do not need a placeholder, but
the supervisor creates one for each so that `readdir` of `/dev` lists them.

`mknodat` with `S_IFIFO` or `S_IFSOCK` creates the real object. `S_IFREG`
creates a regular file.

## 7. Changing

| Call | Effect |
|---|---|
| `fchmodat`, `fchmod` | update `mode`; update real mode per section 3 |
| `fchownat`, `fchown`, `lchown` | update `uid`/`gid` (−1 keeps the old value); on symlinks succeed and do nothing |
| guest `setxattr`/`getxattr`/`listxattr`/`removexattr` on `user.nb` | hidden: `ENODATA` / filtered from lists / `EPERM` on write |
| guest xattrs in `security.*` and `trusted.*` | stored as `user.nb.security.*` / `user.nb.trusted.*` and mapped back on read |

No ownership checks are made: any guest process may `chown` or `chmod`.

## 8. Permission checks

The shim does not enforce guest file permissions. Two exceptions, because
programs branch on them:

- `faccessat(X_OK)` and `execve` on a regular file return `EACCES` when the
  guest mode has no execute bit at all. (The kernel applies the same rule even
  to root.) Per-class checks against `creds` are not made.
- `open` for writing on a path under a binding flagged read-only returns `EROFS`.

## 9. Rootfs extraction (card U1)

For each archive entry: create it with the real mode from section 3, then set
the attribute from the entry's uid, gid and mode. Device entries become
placeholders. Hard-link entries are created through the SP3 section 7
procedure. Symlinks follow SP3 section 5.

## 10. Codec API (card C2, crate `nb-abi`)

```rust
pub struct Meta { pub kind: u8, pub mode: u16, pub uid: u32, pub gid: u32, pub rdev: u32, pub nlink: u32 }
pub const META_XATTR: &CStr = c"user.nb";
pub const META_LEN: usize = 20;
pub fn encode(m: &Meta) -> [u8; META_LEN];
pub fn decode(bytes: &[u8]) -> Option<Meta>;     // None for wrong length or version
pub fn real_mode(guest_mode: u16, is_dir: bool) -> u16;
```
