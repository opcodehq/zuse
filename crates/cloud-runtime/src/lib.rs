//! Guest identity, enrollment and storage admission. No control-plane database access.
pub mod authority;
pub mod capabilities;
pub mod cloud_dns;
pub mod identity;
pub mod out_of_memory;
pub mod package_restarts;
pub mod storage;
pub use authority::Authority;
pub use identity::{Identity, IdentityBinding};
pub use storage::{DataLock, Storage};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
pub mod harness_updates;
#[cfg(unix)]
pub mod parking;
pub mod rpc_guard;
pub mod supervisor;
#[cfg(unix)]
pub mod updates;

pub mod mailbox;

#[cfg(feature = "engine")]
pub mod engine;
#[cfg(feature = "engine")]
pub mod task_progress;

pub mod preparation;
pub mod repository;
pub mod startup;
pub mod workspace_wait;

pub mod environment;
pub mod machine;
pub mod tool_output;

pub mod grants;
#[cfg(unix)]
pub mod workload_secrets;

#[cfg(all(unix, feature = "engine"))]
pub mod grok_auth;

#[cfg(all(unix, feature = "engine"))]
pub mod antigravity_auth;

#[cfg(feature = "engine")]
pub mod lifecycle;
#[cfg(all(unix, feature = "engine"))]
pub mod memory_transport;

#[cfg(feature = "engine")]
pub mod projection;

#[cfg(feature = "engine")]
pub mod recovery;
#[cfg(feature = "engine")]
pub mod run_progress;
#[cfg(feature = "engine")]
pub mod saved_checkout;

pub mod image;

pub mod handoff;

#[cfg(unix)]
pub mod github;

#[cfg(target_os = "linux")]
pub mod native_sockets;

#[cfg(feature = "engine")]
pub mod automations;
#[cfg(feature = "engine")]
pub mod interns;
#[cfg(feature = "engine")]
pub mod phones;
#[cfg(feature = "engine")]
pub mod plugins;
pub mod project_cache;

#[cfg(all(target_os = "linux", feature = "engine"))]
pub mod preview_startup;
#[cfg(feature = "engine")]
pub mod previews;
#[cfg(feature = "engine")]
pub mod publications;

pub mod inference_relay;
