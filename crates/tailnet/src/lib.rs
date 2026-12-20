//! Embedded userspace Tailscale (`tsnet`) node for Zuse.
//!
//! Runs a Tailscale WireGuard + gVisor userspace networking stack in-process
//! without requiring the standalone Tailscale app or claiming the OS VPN slot.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailnetConfig {
    pub state_dir: PathBuf,
    #[serde(default)]
    pub hostname: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_url: Option<String>,
    #[serde(default)]
    pub ephemeral: bool,
}

fn deserialize_null_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailnetStatus {
    pub state: String,
    #[serde(default)]
    pub auth_url: Option<String>,
    #[serde(default)]
    pub dns_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_vec")]
    pub ips: Vec<String>,
    #[serde(default)]
    pub login_name: Option<String>,
    #[serde(default)]
    pub tailnet_name: Option<String>,
    #[serde(default)]
    pub user_id: Option<u64>,
    #[serde(default)]
    pub tagged: bool,
    #[serde(default)]
    pub proxy_addr: Option<String>,
    #[serde(default)]
    pub proxy_user: Option<String>,
    #[serde(default)]
    pub proxy_pass: Option<String>,
    #[serde(default)]
    pub tcp_port: Option<u16>,
    #[serde(default)]
    pub https_port: Option<u16>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Default for TailnetStatus {
    fn default() -> Self {
        Self {
            state: "stopped".to_owned(),
            auth_url: None,
            dns_name: None,
            ips: Vec::new(),
            login_name: None,
            tailnet_name: None,
            user_id: None,
            tagged: false,
            proxy_addr: None,
            proxy_user: None,
            proxy_pass: None,
            tcp_port: None,
            https_port: None,
            error: None,
        }
    }
}

impl TailnetStatus {
    pub fn is_running(&self) -> bool {
        self.state == "running"
    }

    pub fn needs_login(&self) -> bool {
        self.state == "needs_login"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailnetPeer {
    pub host_name: String,
    #[serde(default)]
    pub dns_name: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_vec")]
    pub ips: Vec<String>,
}

/// Returns `true` when this binary was compiled with the embedded Go `tsnet`
/// static library.
pub fn is_supported() -> bool {
    cfg!(has_tsnet)
}

#[cfg(has_tsnet)]
mod ffi {
    use std::ffi::{CStr, CString, c_char, c_int};

    unsafe extern "C" {
        pub fn zuse_tailnet_start(config_json: *const c_char, err_out: *mut *mut c_char) -> u64;
        pub fn zuse_tailnet_status(handle: u64) -> *mut c_char;
        pub fn zuse_tailnet_expose_tcp_with_header(
            handle: u64,
            tailnet_port: u16,
            local_target: *const c_char,
            header_token: *const c_char,
            err_out: *mut *mut c_char,
        ) -> c_int;
        pub fn zuse_tailnet_expose_https(
            handle: u64,
            tailnet_port: u16,
            local_target: *const c_char,
            err_out: *mut *mut c_char,
        ) -> c_int;
        pub fn zuse_tailnet_stop_expose(handle: u64);
        pub fn zuse_tailnet_forward(
            handle: u64,
            target_addr: *const c_char,
            err_out: *mut *mut c_char,
        ) -> c_int;
        pub fn zuse_tailnet_peers(handle: u64, err_out: *mut *mut c_char) -> *mut c_char;
        pub fn zuse_tailnet_whois(
            handle: u64,
            addr: *const c_char,
            err_out: *mut *mut c_char,
        ) -> *mut c_char;
        pub fn zuse_tailnet_logout(handle: u64, err_out: *mut *mut c_char) -> c_int;
        pub fn zuse_tailnet_stop(handle: u64);
        pub fn zuse_tailnet_free_string(s: *mut c_char);
    }

    pub fn take_string(ptr: *mut c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        unsafe { zuse_tailnet_free_string(ptr) };
        Some(s)
    }

    pub fn cstring(value: &str) -> anyhow::Result<CString> {
        CString::new(value).map_err(|_| anyhow::anyhow!("string contains interior NUL byte"))
    }
}

/// Owned handle to a running embedded Tailscale node.
/// Stopping or dropping the handle cleanly shuts down the node and its proxy.
pub struct TailnetNode {
    #[cfg(has_tsnet)]
    handle: std::sync::atomic::AtomicU64,
}

impl TailnetNode {
    pub fn start(config: TailnetConfig) -> anyhow::Result<Self> {
        #[cfg(has_tsnet)]
        {
            let json = serde_json::to_string(&config)?;
            let c_json = ffi::cstring(&json)?;
            let mut err_ptr = std::ptr::null_mut();
            let handle = unsafe { ffi::zuse_tailnet_start(c_json.as_ptr(), &mut err_ptr) };
            if handle == 0 {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "failed to start embedded Tailscale node".to_owned());
                anyhow::bail!("{msg}");
            }
            Ok(Self {
                handle: std::sync::atomic::AtomicU64::new(handle),
            })
        }
        #[cfg(not(has_tsnet))]
        {
            let _ = config;
            anyhow::bail!("Built-in Tailscale (tsnet) is not compiled into this binary")
        }
    }

    pub fn status(&self) -> TailnetStatus {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            if handle == 0 {
                return TailnetStatus::default();
            }
            let ptr = unsafe { ffi::zuse_tailnet_status(handle) };
            let Some(json) = ffi::take_string(ptr) else {
                return TailnetStatus::default();
            };
            serde_json::from_str(&json).unwrap_or_default()
        }
        #[cfg(not(has_tsnet))]
        {
            TailnetStatus::default()
        }
    }

    pub fn expose_tcp(&self, tailnet_port: u16, local_target: &str) -> anyhow::Result<()> {
        self.expose_tcp_with_peer_header(tailnet_port, local_target, "")
    }

    pub fn expose_tcp_with_peer_header(
        &self,
        tailnet_port: u16,
        local_target: &str,
        header_token: &str,
    ) -> anyhow::Result<()> {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            anyhow::ensure!(handle != 0, "tailnet node is stopped");
            let c_target = ffi::cstring(local_target)?;
            let c_token = ffi::cstring(header_token)?;
            let mut err_ptr = std::ptr::null_mut();
            let rc = unsafe {
                ffi::zuse_tailnet_expose_tcp_with_header(
                    handle,
                    tailnet_port,
                    c_target.as_ptr(),
                    c_token.as_ptr(),
                    &mut err_ptr,
                )
            };
            if rc != 0 {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "failed to expose TCP port on tailnet".to_owned());
                anyhow::bail!("{msg}");
            }
            Ok(())
        }
        #[cfg(not(has_tsnet))]
        {
            let _ = (tailnet_port, local_target, header_token);
            anyhow::bail!("Built-in Tailscale (tsnet) is not compiled into this binary")
        }
    }

    pub fn expose_https(&self, tailnet_port: u16, local_target: &str) -> anyhow::Result<()> {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            anyhow::ensure!(handle != 0, "tailnet node is stopped");
            let c_target = ffi::cstring(local_target)?;
            let mut err_ptr = std::ptr::null_mut();
            let rc = unsafe {
                ffi::zuse_tailnet_expose_https(
                    handle,
                    tailnet_port,
                    c_target.as_ptr(),
                    &mut err_ptr,
                )
            };
            if rc != 0 {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "failed to expose HTTPS port on tailnet".to_owned());
                anyhow::bail!("{msg}");
            }
            Ok(())
        }
        #[cfg(not(has_tsnet))]
        {
            let _ = (tailnet_port, local_target);
            anyhow::bail!("Built-in Tailscale (tsnet) is not compiled into this binary")
        }
    }

    pub fn stop_expose(&self) {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            if handle != 0 {
                unsafe { ffi::zuse_tailnet_stop_expose(handle) };
            }
        }
    }

    pub fn forward(&self, target_addr: &str) -> anyhow::Result<u16> {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            anyhow::ensure!(handle != 0, "tailnet node is stopped");
            let c_target = ffi::cstring(target_addr)?;
            let mut err_ptr = std::ptr::null_mut();
            let port =
                unsafe { ffi::zuse_tailnet_forward(handle, c_target.as_ptr(), &mut err_ptr) };
            if port <= 0 {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "failed to open tailnet forwarder".to_owned());
                anyhow::bail!("{msg}");
            }
            Ok(port as u16)
        }
        #[cfg(not(has_tsnet))]
        {
            let _ = target_addr;
            anyhow::bail!("Built-in Tailscale (tsnet) is not compiled into this binary")
        }
    }

    pub fn peers(&self) -> anyhow::Result<Vec<TailnetPeer>> {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            anyhow::ensure!(handle != 0, "tailnet node is stopped");
            let mut err_ptr = std::ptr::null_mut();
            let ptr = unsafe { ffi::zuse_tailnet_peers(handle, &mut err_ptr) };
            let Some(json) = ffi::take_string(ptr) else {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "tailnet peer listing failed".to_owned());
                anyhow::bail!("{msg}");
            };
            Ok(serde_json::from_str(&json)?)
        }
        #[cfg(not(has_tsnet))]
        {
            anyhow::bail!("Built-in Tailscale (tsnet) is not compiled into this binary")
        }
    }

    pub fn whois_json(&self, addr: &str) -> anyhow::Result<serde_json::Value> {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.load(std::sync::atomic::Ordering::Acquire);
            anyhow::ensure!(handle != 0, "tailnet node is stopped");
            let c_addr = ffi::cstring(addr)?;
            let mut err_ptr = std::ptr::null_mut();
            let ptr = unsafe { ffi::zuse_tailnet_whois(handle, c_addr.as_ptr(), &mut err_ptr) };
            let Some(json) = ffi::take_string(ptr) else {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "tailnet whois lookup failed".to_owned());
                anyhow::bail!("{msg}");
            };
            Ok(serde_json::from_str(&json)?)
        }
        #[cfg(not(has_tsnet))]
        {
            let _ = addr;
            anyhow::bail!("Built-in Tailscale (tsnet) is not compiled into this binary")
        }
    }

    pub fn logout(&self) -> anyhow::Result<()> {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.swap(0, std::sync::atomic::Ordering::AcqRel);
            if handle == 0 {
                return Ok(());
            }
            let mut err_ptr = std::ptr::null_mut();
            let rc = unsafe { ffi::zuse_tailnet_logout(handle, &mut err_ptr) };
            if rc != 0 {
                let msg = ffi::take_string(err_ptr)
                    .unwrap_or_else(|| "failed to log out of Tailscale".to_owned());
                anyhow::bail!("{msg}");
            }
            Ok(())
        }
        #[cfg(not(has_tsnet))]
        {
            Ok(())
        }
    }

    pub fn stop(&self) {
        #[cfg(has_tsnet)]
        {
            let handle = self.handle.swap(0, std::sync::atomic::Ordering::AcqRel);
            if handle != 0 {
                unsafe { ffi::zuse_tailnet_stop(handle) };
            }
        }
    }
}

impl Drop for TailnetNode {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_status_is_stopped() {
        let status = TailnetStatus::default();
        assert_eq!(status.state, "stopped");
        assert!(!status.is_running());
        assert!(!status.needs_login());
    }

    #[test]
    fn decodes_pre_login_status_with_empty_or_null_ips() {
        for raw in [
            r#"{"state":"needs_login","authUrl":"https://login.tailscale.com/a/abc","ips":[]}"#,
            r#"{"state":"needs_login","authUrl":"https://login.tailscale.com/a/abc","ips":null}"#,
        ] {
            let status: TailnetStatus = serde_json::from_str(raw).unwrap();
            assert!(status.needs_login());
            assert_eq!(
                status.auth_url.as_deref(),
                Some("https://login.tailscale.com/a/abc")
            );
            assert!(status.ips.is_empty());
        }
    }
}
