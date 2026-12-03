#!/usr/bin/env python3
"""Android 4.4's Ethernet tracker with Nestbox's network (card E4).

Android 4.4 has no NetworkAgent (API 21), so NestboxNet cannot register
Nestbox's network there. Instead Nestbox's 4.4 ROM lists Ethernet in its
framework overlay (device/nestbox/nbox4_arm/overlay) and this patch makes
EthernetDataTracker connect `eth0` without DHCP, with the configuration
every Nestbox guest has (network.md; NestboxNet's NetApp.java):
10.0.2.15/24, default route through 10.0.2.2, DNS server 10.0.2.3 (never
contacted: lookups go to dnsproxyd, which the supervisor answers).

It also keeps a failing netd call from stopping system_server: in a
container, `setInterfaceUp` can fail, and the tracker caught only
RemoteException around it at start.

Usage: ethernet44.py <frameworks/base>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "core/java/android/net/EthernetDataTracker.java"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()


def replace(old: str, new: str) -> None:
    global s
    if s.count(old) != 1:
        sys.exit(f"ethernet44.py: expected one match in {path}:\n{old}")
    s = s.replace(old, new)


replace(
    """                DhcpResults dhcpResults = new DhcpResults();
                if (!NetworkUtils.runDhcp(mIface, dhcpResults)) {
                    Log.e(TAG, "DHCP request error:" + NetworkUtils.getDhcpError());
                    return;
                }
                mLinkProperties = dhcpResults.linkProperties;
""",
    """                // Nestbox (card E4): the guest's network is configured,
                // there is no DHCP server.
                LinkProperties lp = new LinkProperties();
                lp.setInterfaceName(mIface);
                lp.addLinkAddress(new LinkAddress(
                        NetworkUtils.numericToInetAddress("10.0.2.15"), 24));
                lp.addRoute(new RouteInfo(NetworkUtils.numericToInetAddress("10.0.2.2")));
                lp.addDns(NetworkUtils.numericToInetAddress("10.0.2.3"));
                mLinkProperties = lp;
                Log.d(TAG, "Nestbox network on " + mIface + ": " + lp);
""",
)

# The interface is Nestbox's and always up; a netd error must not escape.
replace(
    """                    mIface = iface;
                    mNMService.setInterfaceUp(iface);
                    InterfaceConfiguration config = mNMService.getInterfaceConfig(iface);
                    mLinkUp = config.hasFlag("up");
""",
    """                    mIface = iface;
                    try {
                        mNMService.setInterfaceUp(iface);
                    } catch (Exception e) {
                        Log.w(TAG, "Nestbox: cannot set " + iface + " up: " + e);
                    }
                    InterfaceConfiguration config = null;
                    try {
                        config = mNMService.getInterfaceConfig(iface);
                    } catch (Exception e) {
                        Log.w(TAG, "Nestbox: no configuration for " + iface + ": " + e);
                    }
                    mLinkUp = true;
""",
)
replace(
    """        } catch (RemoteException e) {
            Log.e(TAG, "Could not get list of interfaces " + e);
        }
""",
    """        } catch (Exception e) {
            Log.e(TAG, "Could not get list of interfaces " + e);
        }
""",
)

# Apps see the network as Wi-Fi (TYPE_WIFI): the overlay lists Wi-Fi
# ("wifi,1,1,..."), ConnectivityService makes this tracker for it
# (connectivity44.py), and its NetworkInfo must carry that type, which
# ConnectivityService uses to find the tracker.
# Apps of 4.4's time expect a Wi-Fi network; some use
# getNetworkInfo(TYPE_WIFI) without a null check (Where's My Water). As on
# Wi-Fi, the extra information is the SSID in quotes, not the MAC address.
replace(
    """    private static final String NETWORKTYPE = "ETHERNET";
""",
    """    private static final String NETWORKTYPE = "WIFI";
    private static final String NESTBOX_SSID = "\\"Nestbox\\"";
""",
)
replace(
    "        mNetworkInfo = new NetworkInfo(ConnectivityManager.TYPE_ETHERNET, 0, NETWORKTYPE, \"\");\n",
    "        mNetworkInfo = new NetworkInfo(ConnectivityManager.TYPE_WIFI, 0, NETWORKTYPE, \"\");\n",
)
replace(
    "        mNetworkInfo.setDetailedState(DetailedState.DISCONNECTED, null, mHwAddr);\n",
    "        mNetworkInfo.setDetailedState(DetailedState.DISCONNECTED, null, NESTBOX_SSID);\n",
)
replace(
    "                mNetworkInfo.setDetailedState(DetailedState.CONNECTED, null, mHwAddr);\n",
    "                mNetworkInfo.setDetailedState(DetailedState.CONNECTED, null, NESTBOX_SSID);\n",
)
replace(
    "                            mNetworkInfo.setExtraInfo(mHwAddr);\n",
    "                            mNetworkInfo.setExtraInfo(NESTBOX_SSID);\n",
)

# LinkAddress and RouteInfo are in the tracker's own package.
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print("ethernet44.py: patched", path)
