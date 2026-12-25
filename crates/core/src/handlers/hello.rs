use feresa_protocol::{
    HelloParams, HelloResult, OLDEST_AGENT_PROTOCOL, PROTOCOL_VERSION, RpcError,
};

use crate::claude_update::ClaudeUpdates;
use crate::mcp::HELLO_CLIENT;
use crate::router::{Ctx, bad_request};

pub(super) async fn hello(ctx: Ctx, params: HelloParams) -> Result<HelloResult, RpcError> {
    hello_from(PROTOCOL_VERSION, ctx, params).await
}

/// The program beside an agent stays as it was when the agent started, so it may be older.
fn speaks(ours: u32, params: &HelloParams) -> bool {
    let oldest = match params.client == HELLO_CLIENT {
        true => OLDEST_AGENT_PROTOCOL,
        false => ours,
    };
    (oldest..=ours).contains(&params.protocol_version)
}

/// The hello of a core whose protocol is `ours`.
async fn hello_from(ours: u32, ctx: Ctx, params: HelloParams) -> Result<HelloResult, RpcError> {
    if !speaks(ours, &params) {
        return Err(bad_request(format!(
            "This Feresa core speaks protocol {ours} and {} speaks protocol {}. Update the older one.",
            params.client, params.protocol_version
        )));
    }
    tracing::info!(conn = ctx.conn.id().0, client = %params.client, "client said hello");
    // The app opening is when a new model is most wanted. Each chat's MCP server says hello too.
    if params.client != HELLO_CLIENT {
        ClaudeUpdates::window_connected(&ctx.core);
    }
    Ok(HelloResult {
        protocol_version: ours,
        core_version: env!("CARGO_PKG_VERSION").to_owned(),
        dev: ctx.core.config.dev,
        restored_from_ms: ctx.core.restored_from_ms,
    })
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{DeviceList, Devices, Empty, Hello};

    use super::*;
    use crate::mcp::calls;
    use crate::router::Router;
    use crate::{CoreConfig, start};

    #[test]
    fn only_the_program_beside_an_agent_may_be_older() {
        let newer = PROTOCOL_VERSION + 1;
        let speaks = |client: &str, protocol_version| {
            let client = client.to_owned();
            super::speaks(
                newer,
                &HelloParams {
                    protocol_version,
                    client,
                },
            )
        };
        assert!(speaks("window", newer));
        assert!(!speaks("window", PROTOCOL_VERSION));
        assert!(speaks(HELLO_CLIENT, newer));
        assert!(speaks(HELLO_CLIENT, OLDEST_AGENT_PROTOCOL));
        assert!(!speaks(HELLO_CLIENT, OLDEST_AGENT_PROTOCOL - 1));
        assert!(!speaks(HELLO_CLIENT, newer + 1));
    }

    #[tokio::test]
    async fn a_core_with_a_newer_protocol_serves_a_running_agent() {
        let dir = tempfile::tempdir().unwrap();
        let mut router = Router::new();
        router.on::<Hello, _, _>(|ctx, params| hello_from(PROTOCOL_VERSION + 1, ctx, params));
        router.on::<DeviceList, _, _>(|_, _| async {
            Ok(Devices {
                id: None,
                name: "PC".into(),
                kind: Default::default(),
                linked: false,
                built_ms: None,
                addresses: Vec::new(),
                runs_folder: None,
                devices: Vec::new(),
                pairing: None,
            })
        });
        let config = CoreConfig::new(dir.path().to_path_buf(), true);
        let _running = start(config, router).await.unwrap();
        let answer = calls::call::<DeviceList>(dir.path(), Empty {}, calls::COMES_BACK, |_| ());
        assert_eq!(answer.await.unwrap().unwrap().name, "PC");
    }
}
