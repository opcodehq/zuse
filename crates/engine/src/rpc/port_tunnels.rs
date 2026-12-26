//! Lets a connected computer reach this one's loopback ports, so a dev server
//! running here opens there. A connection that may call this can already open
//! a terminal here, so any port is allowed except Zuse's own.
use super::*;
use std::sync::{LazyLock, RwLock};

/// Ports this process serves its unauthenticated local RPC on.
static OWN_PORTS: LazyLock<RwLock<HashSet<u16>>> = LazyLock::new(Default::default);

/// Never tunnel to `port`: reaching it would make a remote page a trusted
/// local client.
pub(crate) fn reserve(port: u16) {
    OWN_PORTS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(port);
}

impl EngineRpc {
    pub(super) async fn port_tunnel_rpc(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if method == methods::WRITE_PORT_TUNNEL {
            self.port_tunnels.write(parse_params(params)?).await?;
            return RpcReply::value(&serde_json::json!({ "ok": true }));
        }
        let params: zuse_protocol::OpenPortTunnelParams = parse_params(params)?;
        let own = OWN_PORTS
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&params.port);
        if own {
            return Err(RpcError::Failed(format!(
                "Port {} belongs to Zuse and can't be forwarded.",
                params.port
            )));
        }
        self.port_tunnels.open(params).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_connected_computer_reaches_a_server_here_but_not_zuse_itself() {
        let root = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(root.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let open = |port: u16| {
            rpc.handle(
                methods::OPEN_PORT_TUNNEL,
                serde_json::json!({ "port": port }),
            )
        };
        assert!(matches!(open(port).await, Ok(RpcReply::Stream(_))));

        let ipc = crate::serve_ipc(0, rpc.clone()).await.unwrap();
        let own = *OWN_PORTS.read().unwrap().iter().next().unwrap();
        let refused = open(own).await.err().unwrap().to_string();
        assert!(refused.contains("belongs to Zuse"), "{refused}");
        ipc.abort();
    }
}
