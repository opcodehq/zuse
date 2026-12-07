//! General account services (sign-in, account, billing, models) and cloud tasks
//! use separate default origins: accounts stay on the existing production API,
//! cloud computers and hosted plugins use the Rust cloud backend. One explicit
//! override still scopes both, so staging and local development keep a single
//! origin.
//! Workspace/relay authentication keeps its own edge URL.
pub(crate) const DEFAULT_API_URL: &str = "https://api.zuse.sh";
pub(crate) const DEFAULT_CLOUD_API_URL: &str = "https://api-rust.zuse.sh";

pub(crate) struct ApiOrigins {
    pub general: String,
    pub cloud: String,
}

pub(crate) fn from_env() -> ApiOrigins {
    resolve(
        std::env::var("ZUSE_API_URL").ok(),
        std::env::var("ZUSE_CLOUD_API_URL").ok(),
    )
}

pub(crate) fn resolve(general: Option<String>, cloud: Option<String>) -> ApiOrigins {
    let explicit_general = general.clone();
    let general = general
        .or_else(|| cloud.clone())
        .unwrap_or_else(|| DEFAULT_API_URL.into());
    ApiOrigins {
        cloud: cloud
            .or(explicit_general)
            .unwrap_or_else(|| DEFAULT_CLOUD_API_URL.into()),
        general,
    }
}
