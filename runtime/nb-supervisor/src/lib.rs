//! Supervisor-side code: the guest's parent process and the binder broker.

pub mod adhosts;
#[cfg(target_os = "android")]
pub mod audio;
#[cfg(target_os = "android")]
pub mod broker;
#[cfg(target_os = "android")]
pub mod clip;
pub mod clipproto;
#[cfg(target_os = "android")]
pub mod devhub;
pub mod logger;
#[cfg(target_os = "android")]
pub mod gfpipe;
#[cfg(target_os = "android")]
pub mod hostcli;
pub mod inputenc;
pub mod netproto;
#[cfg(target_os = "android")]
pub mod netsvc;
pub mod profile;
pub mod resample;
pub mod rmtree;
pub mod rompkg;
pub mod rtnl;
pub mod vintf;
pub mod voldproto;
