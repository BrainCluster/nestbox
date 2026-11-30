//! Ad and tracking servers the guest's name lookups do not find (the
//! virtual phone's "Block ad servers" setting, network.md section 3.1).
//!
//! Old games carry ad libraries whose servers are gone. A name that no
//! longer exists fails at once; one that still resolves to a dead address
//! makes the library wait for its connection to time out, again and again,
//! and the game with it: Cut the Rope's video ads (YuMe,
//! `plg1.yumenetworks.com`) held its loading screen for a minute and more.
//! Answered "no such host", every library gives up at once, as offline.
//!
//! A name is blocked when it is one of these domains or ends in
//! `.` + one of them. Only ad networks and ad analytics: nothing an app
//! needs to work (stores, sign-in, content delivery) is on the list.

/// Ad networks and their analytics, old and current, as games embed them.
pub const DOMAINS: &[&str] = &[
    // Seen in Cut the Rope and Angry Birds (2026-11-30).
    "yumenetworks.com",
    "appads.com",
    "greystripe.com",
    "burstly.com",
    "flurry.com",
    // Other networks of the same era, mostly gone.
    "adwhirl.com",
    "mobclix.com",
    "admarvel.com",
    "jumptap.com",
    "millennialmedia.com",
    "mydas.mobi",
    "medialets.com",
    "quattrowireless.com",
    "smaato.net",
    "airpush.com",
    "leadbolt.net",
    "revmob.com",
    "madvertise.de",
    "mobfox.com",
    // Current networks.
    "admob.com",
    "doubleclick.net",
    "googleadservices.com",
    "googlesyndication.com",
    "inmobi.com",
    "mopub.com",
    "adcolony.com",
    "chartboost.com",
    "applovin.com",
    "vungle.com",
    "tapjoy.com",
    "tapjoyads.com",
    "startappservice.com",
    "unityads.unity3d.com",
    "supersonicads.com",
    "ironsrc.com",
    "adjust.com",
    "appsflyer.com",
];

/// Whether lookups of `host` are refused.
pub fn blocked(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    DOMAINS.iter().any(|d| {
        h == *d
            || (h.len() > d.len() && h.ends_with(d) && h.as_bytes()[h.len() - d.len() - 1] == b'.')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_and_their_subdomains() {
        assert!(blocked("plg1.yumenetworks.com"));
        assert!(blocked("yumenetworks.com"));
        assert!(blocked("SATURN2.appads.com."));
        assert!(blocked("data.flurry.com"));
    }

    #[test]
    fn other_names_pass() {
        assert!(!blocked("notyumenetworks.com"));
        assert!(!blocked("yumenetworks.com.example.org"));
        assert!(!blocked("connectivitycheck.gstatic.com"));
        assert!(!blocked("www.google.com"));
        assert!(!blocked("unity3d.com"));
        assert!(!blocked(""));
    }

    #[test]
    fn the_list_is_lowercase_without_dots_at_the_ends() {
        for d in DOMAINS {
            assert_eq!(*d, d.to_ascii_lowercase());
            assert!(!d.starts_with('.') && !d.ends_with('.') && d.contains('.'));
        }
    }
}
