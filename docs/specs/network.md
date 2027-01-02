# Network

Status: implemented for M5 (cards W1, W2, W3), 2026-11-26.
Code: `runtime/nb-shim/src/net.rs` (`SERVED`), `runtime/nb-supervisor/src/netsvc.rs`
(sockets), `runtime/nb-supervisor/src/netproto.rs` (wire formats, tested on
the build machine), `guest-net/` (NestboxNet), `app/.../GuestFiles.kt`.

## 1. Idea

Guest sockets are the app's sockets. A guest `connect` to an internet
address is the phone's own `connect`: it uses the phone's default network,
whatever that is, and needs nothing from the container.

What a guest needs besides is what Android's `netd` normally gives it, and
`netd` cannot do any of it inside an app sandbox (routing rules, socket
marks, firewall, DNS per network). So the supervisor serves `netd`'s three
client sockets itself, and a small guest app tells the framework there is a
network.

```
guest app ──connect──► internet          (the phone's own socket)
   │ getaddrinfo ──► /dev/socket/dnsproxyd ─┐
   │ connect ─────► /dev/socket/fwmarkd ────┼─► supervisor (netsvc)
system_server ────► /dev/socket/netd ───────┘     answers with the phone's
                                                  resolver, or "success"
NestboxNet (guest priv-app) ──► ConnectivityService: one network, connected
```

## 2. Redirection in the shim

A `connect` to `/dev/socket/dnsproxyd`, `/dev/socket/fwmarkd` or
`/dev/socket/netd` goes to the socket of the same name in the container's
`run` directory. Only `connect`: `bind`, `unlink`, `chmod` still act on the
guest path, so init still creates the guest `netd`'s sockets and the guest
`netd` still runs. It has no clients.

## 3. `dnsproxyd`

Protocol of `DnsProxyListener` (system/netd), one request per message, each
ending in a NUL, arguments separated by spaces:

| Request | Lookup |
|---|---|
| `getaddrinfo <host> <service> <flags> <family> <socktype> <protocol> <netid>` (`^` for NULL, -1 for absent hints) | `getaddrinfo` |
| `gethostbyname <netid> <name> <family>` | `getaddrinfo` for the family |
| `gethostbyaddr <address> <length> <family> <netid>` | `getnameinfo` |

Lookups use the supervisor's own C library, which asks the phone's resolver
for the app's uid. The network id is ignored.

Answers: `222\0`, then for `getaddrinfo` per address a big-endian 1, flags,
family, socket type, protocol, the sockaddr and the canonical name (each
length-prefixed), and a 0; for the two `gethostby*` a hostent (name,
aliases, type, length, addresses in 16-byte slots). Failure: `401\0`, a
big-endian length 4 and the error code. Details and unit tests in
`netproto.rs`.

Android 5 (API 22 and below, card E5) reads `getaddrinfo` answers in the
format netd had before 6.0: per address a length-prefixed raw `struct
addrinfo` (48 bytes, the 64-bit layout; the reader clears its pointers and
a 32-bit reader finds its fields at the same places), then the sockaddr and
the canonical name, and a 0 (`encode_addrinfo_legacy`, chosen by
`profile::Compat`). The newer format made every lookup from Java fail
there ("No address associated with hostname"), so the framework never
validated the network; `ping`, which uses `gethostbyname`, worked. Failed
lookups are logged in `supervisor.log`.

### 3.1 Ad servers (2026-11-30)

With the virtual phone's **Block ad servers** setting (on by default;
`blockAds` in `container.json`, settings-logs.md), `VmService` passes
`--block-ads` to nb-run, and `getaddrinfo` and `gethostbyname` of a name
in `nb-supervisor/src/adhosts.rs` (a domain or any name under it) fail as
for a name that does not exist (`EAI_NONAME`), without asking the phone's
resolver. `supervisor.log` says `ad server <name> blocked`. The list:
about forty ad networks and ad analytics, old ones (YuMe, Greystripe,
Burstly, appads, AdWhirl, Mobclix) and current ones (AdMob, DoubleClick,
MoPub, AppLovin, Unity Ads); nothing an app needs to work.

Why: old games carry ad libraries whose servers are gone. A name that no
longer exists fails at once anyway; one that still resolves to a dead
address costs a connection timeout per attempt (Cut the Rope's YuMe,
`plg1.yumenetworks.com`: 16 s, retried with a growing pause). Refused, the
attempt fails in about 60 ms. Measured on the reference phone with Cut
the Rope, its loading screen takes 53 s to the menu either way: its ad
requests run beside the loading. The loading is paced by the game's own
frames (renderer/README.md, and TASKS.md after E5): its GL thread does a
little each frame and waits for the next one.

## 4. `fwmarkd`

Every guest `connect`, `accept` and network selection asks `fwmarkd` to mark
the socket (libnetd_client, linked into every guest program through libc);
if that fails, the `connect` fails. The stub reads the 12-byte
`FwmarkCommand` and any descriptor with it, closes the descriptor, and
answers `int 0`.

## 5. `netd`

system_server's command channel (`NativeDaemonConnector`): `<seq> <command
...>\0`, answered with `<code> <seq> <text>\0` lines. Every command
succeeds. Queries whose callers check the code get it: `ipfwd status` 211,
`tether status` 210, `interface getcfg` 213 (a down interface with no
address), `clatd status` 223, `bandwidth get*quota` 220. Lists are empty.
Every command is logged to `log/netd.log` in the container.

The stub starts listening only once the guest's own `netd` accepts
connections on its socket. system_server looks up `netd`'s binder service
as soon as the command socket answers, and the real `netd` opens that socket
only after registering the service. Until then system_server retries every
5 s.

### 5.1 The traffic counters of Android 6 to 9 (2026-12-31)

Up to Android 9 the framework turns its traffic accounting on only if the
kernel has the `xt_qtaguid` module (`/proc/net/xt_qtaguid/ctrl`). Phones for
Android 10 and later have no such module (BPF does the work), and the guest
got the answer "no". `NetworkPolicyManagerService` then returns early from its
start, with two results on Android 9: `system_server` waits 30 s for the rest
of that start on every boot ("Service NetworkPolicy init timeout"), and its
link to the usage statistics stays null. The package manager uses that link
when it installs an app that opens web links (`android:autoVerify`), so such an
install crashed `system_server`; the app was there after the restart, but the
installer reported an error.

nb-run therefore gives guests of API 23 to 28 a `/proc/net/xt_qtaguid` with an
empty `ctrl` and counters that hold only their header lines. The framework
starts fully and counts no traffic, as before. Android 5 and older have no link
to the usage statistics there, and Android 10 and later do not look for the
module.

## 6. NestboxNet

A privileged, persistent, direct-boot-aware guest app (Android 5.0 and
later: `minSdk` 21; NetworkAgent and the calls by reflection are the same
there)
(`org.nestbox.guest.net`, `guest-net/`), copied by the host app into
`/system/priv-app/NestboxNet/` before every boot (`GuestFiles.kt`). Nestbox's
own ROMs build it in (card R7, rom-build.md section 7) and say so with
`ro.nestbox.guest_net=rom` in their `build.prop`. Since 2026-11-30 the host
app's copy replaces the ROM's there too (and the ROM's precompiled `oat/`
for it is removed): a newer NestboxNet then needs no new ROM build. Its
privileged permissions come from `/system/priv-app`, not from the
signature, up to Android 10. From Android 11, registering a network needs
`NETWORK_FACTORY`, a signature permission, and without it the guest had no
default network (Google's images as well as Nestbox's own ROMs). The app
therefore carries a second build of NestboxNet, signed with AOSP's public
test platform key (`guest-net/aosp-platform-test.p12`, from
`build/target/product/security/platform.*`), which signs both kinds of ROM
(`test-keys`), and copies that one into guests of API 30 and later
(2026-12-15). The package manager takes the changed signature of a system
app ("signature changed; retaining data"). Android 12 also removed the
`NetworkAgent` constructor that takes a `NetworkInfo`: from API 30 NestboxNet
uses the newer one (with a `NetworkAgentConfig` whose legacy type is Wi-Fi),
`register()` and `markConnected()`; from API 31 it also declares
`NOT_VCN_MANAGED`, which the framework's default requests ask for (without
it the network satisfied no request and was torn down after 5 s). At start
it registers a `NetworkAgent`, unless the phone has no network (section 11):

| | |
|---|---|
| Type | Wi-Fi (`TYPE_WIFI`, `TRANSPORT_WIFI`; Ethernet until 2026-11-30: apps and their libraries often take anything but Wi-Fi or mobile data for "offline", as an ad library in Cut the Rope did) |
| Capabilities | internet, not restricted, trusted, not VPN; not metered while the phone's network is not (section 11) |
| Interface | `eth0`, 10.0.2.15/24, gateway 10.0.2.2, DNS 10.0.2.3 |
| Score | 70 |

From Android 12 the network also has the details of a Wi-Fi network
(`WifiInfo`, as the `TransportInfo` of its capabilities; 2027-01-02): the name
"Nestbox" and a strong signal. The quick settings' Internet tile reads them,
and said "Networks unavailable" on Android 15. That version also looks the
network up among the saved ones, by its number, so NestboxNet saves an open
network of that name. The system takes one only once it has read its list, at
the end of the boot; NestboxNet sends the details again then. Android's Wi-Fi
itself stays off. On Android 11 a network cannot carry these details.

The addresses are placeholders (the emulator's): nothing routes by them,
and the DNS server is never contacted.

On Android 11 and later NestboxNet also keeps the media library up to date
(`MediaWatch`, 2026-12-25). A phone of those versions serves
`/storage/emulated` through FUSE, by MediaProvider itself, which so sees
every file an app creates; apps no longer announce theirs. In Nestbox apps
reach the files directly, and a picture saved by path never showed up in the
gallery. MediaWatch puts an inotify watch on each directory of the shared
storage (not on hidden ones, `Android/data` and `Android/obb`; at most 2000)
and has files that were written, moved or deleted scanned a second later.
Files the host app puts there are seen too. Watching starts once the volume
is mounted; MediaProvider scans what is there by then itself. Up to Android
10 apps announce their files, on a phone as well, so nothing watches there.
`guest test m4` checks it.

The framework then has a default network. Its connectivity check
(`connectivitycheck.gstatic.com`) runs through the same sockets as any app,
so the network is "validated" exactly when the phone has internet.

## 7. Prerequisites on the phone

The app needs `INTERNET` (in the manifest) and must be allowed to use the
network. Android blocks network access for cached apps, so a guest must run
under a foreground service: `VmService`, or the debug `TestRunnerService`,
which now stays in the foreground while any program it started runs.
LineageOS's per-app "Network access" switch must be on.

## 8. Tests

`python tools/nb.py guest test m5 --boot 2` (`tools/guest/m5.sh`): name
resolution, TCP by address, HTTP by name, NestboxNet running, the default
network present and validated, no netd errors. `ping` works too: Android
lets apps send ICMP echo through datagram sockets.

## 9. Not done

- The network's addresses do not follow the phone's, and the guest has no
  IPv6 address. Its IPv6 connections work where the phone's do, through the
  phone's sockets.
- The guest's network is Wi-Fi whatever the phone uses; only metered or not
  follows it.
- The guest `netd` still runs, does its failing firewall setup at boot
  (about a second of CPU), and is never used.

## 10. Network interfaces (2026-11-30)

The phone's sandbox hides its interfaces from an app: `/sys/class/net`,
`/proc/net/if_inet6`, route netlink dumps ("Cannot send dump request:
Permission denied") and the interface `ioctl`s are refused. Java's
`NetworkInterface.getNetworkInterfaces()` threw (Android 5: a null list
from `/sys/class/net`; Android 7 and later: `getifaddrs` failed), and so
did native code and Chromium's address tracker. The guest now sees a
fixed `lo` (127.0.0.1/8, ::1) and `eth0` (10.0.2.15/24, MAC
52:54:00:12:34:56, the addresses NestboxNet announces), from one table
(`nb_abi::netif`):

| What the guest asks | Answered by |
|---|---|
| `socket(AF_NETLINK, NETLINK_ROUTE)`: `getifaddrs`, Java from Android 7, `ip` | the shim connects a packet socket to the supervisor's `run/rtnl`; `nb-supervisor/src/rtnl.rs` answers `RTM_GETLINK` and `RTM_GETADDR` dumps, an empty dump for other dumps (either bit of `NLM_F_DUMP` asks for one, as in the kernel: some programs' own `getifaddrs` sends only `NLM_F_ROOT`, and waited for ever before 2026-12-31), an error for any other get, and success to other requests that ask for an acknowledgement (netd's route changes; routing rules are kept, section 11). A packet socket keeps netlink's message boundaries and ignores the netlink address of `sendto`/`sendmsg` |
| `ioctl` `SIOCGIFFLAGS`, `ADDR`, `BRDADDR`, `NETMASK`, `MTU`, `HWADDR`, `INDEX` for `lo` or `eth0`: Android 5's Java, `if_nametoindex` | the shim (`net::ifreq_ioctl`); other names go to the kernel. `SIOCSIFFLAGS` on them returns 0 and changes nothing (Android 11's emulator RIL sets `eth0`'s flags, card E11) |
| `/sys/class/net/<if>/{ifindex,address,mtu,flags,type,operstate,carrier}`, `/proc/net/if_inet6`: Android 5's Java | files nb-run writes in the container (`sysnet/`, `if_inet6`) and binds there |

Measured on the reference phone with the test app's `NetActivity`
(testapps/hello): Java lists `lo` and `eth0` with their addresses, index
and MAC on Android 5.1 and 7.1, and the active network is `WIFI`,
connected. `ip addr` gets the answers but rejects them ("Wrong address
length 2"): iproute2 checks that the sender address is a netlink one,
and a packet socket's is not. Apps do not check it.

## 11. The phone's network comes and goes (2026-12-27)

The guest showed a network whatever the phone had. Apps heard nothing when
the phone went offline, and nothing when it came back or moved from Wi-Fi to
mobile data, which is when they reconnect.

`NetworkSync` (in the slot's process) follows the phone's default network
and writes one line to the container's `sysnet/eth0/nestbox`, which the
guest sees as `/sys/class/net/eth0/nestbox`:

```
<network> <metered>
```

The network is a number that is another one for each network of the phone, 0
for none; metered is 0 or 1. The file is replaced by a rename. A lost
network is reported after 2 s, because a phone that changes from one network
to another may have none in between.

- **Android 5.0 and later**: NestboxNet watches the directory. Offline it
  ends its `NetworkAgent`; online it registers one. Another network of the
  phone ends the old one and registers a new one: the connections apps had
  are broken then, and a lost network is how they learn of it. Metered or
  not is updated in place. Without the file (an older host app) there is
  always a network.
- **Android 4.4** has no NetworkAgent; its `EthernetDataTracker` listens to
  netd. The supervisor's netd connection sends `600 Iface linkstate eth0
  down` and `up`. The tracker begins connected and does not listen before,
  so nothing is sent until its last command for that, `resolver setdefaultif
  eth0`. When the network goes it stops its DHCP client and waits up to 5 s
  for init to report it; Nestbox's network has none, so nb-run sets
  `init.svc.dhcpcd_eth0=stopped`.

Android 13's own netd takes part: removing an interface, it deletes the
routing rules of one priority until the kernel has no more. `rtnl` answered
every deletion with success, so it never ended and the guest stayed offline
after the first change. `rtnl` now keeps the rules the guest adds and answers
a deletion without a match with `ENOENT`.
