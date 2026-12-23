//! Reading a node over its JSON-RPC: the checker's own node (to report its tip) and the
//! State's node (to check what checkers report).

use aletheia_wallet::flow::Rpc;
use aletheia_wallet::http::HttpRpc;
use serde_json::{Value, json};

use crate::collector::ChainView;

/// A node reached over plain HTTP JSON-RPC on a local or private address.
#[derive(Debug, Clone)]
pub(crate) struct NodeRpc {
    rpc: HttpRpc,
}

/// A finalized tip as the node reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tip {
    pub(crate) chain_id: u32,
    pub(crate) height: u64,
    pub(crate) block_id: String,
}

fn u64_field(value: &Value, name: &str) -> Result<u64, String> {
    value
        .get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("the node's answer has no number \"{name}\""))
}

fn is_not_found(error: &str) -> bool {
    error.contains("no finalized block")
}

impl NodeRpc {
    pub(crate) fn parse(address: &str) -> Result<NodeRpc, String> {
        Ok(NodeRpc {
            rpc: HttpRpc::parse(address).map_err(|e| e.to_string())?,
        })
    }

    async fn call(&self, method: &str) -> Result<Value, String> {
        self.rpc
            .call(method, json!({}))
            .await
            .map_err(|e| e.to_string())
    }

    pub(crate) async fn tip(&self) -> Result<Tip, String> {
        let params = self.call("getChainParams").await?;
        let head = self.call("getFinalizedHead").await?;
        let chain_id = u32::try_from(u64_field(&params, "chainId")?)
            .map_err(|_| "chainId does not fit 32 bits".to_owned())?;
        let block_id = head
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "the node's head has no block id".to_owned())?
            .to_owned();
        Ok(Tip {
            chain_id,
            height: u64_field(&head, "height")?,
            block_id,
        })
    }
}

impl ChainView for NodeRpc {
    async fn finalized_height(&self) -> Result<u64, String> {
        let head = self.call("getFinalizedHead").await?;
        u64_field(&head, "height")
    }

    async fn block_id_at(&self, height: u64) -> Result<Option<String>, String> {
        match self
            .rpc
            .call("getBlockByHeight", json!({ "height": height }))
            .await
        {
            Ok(block) => Ok(block.get("id").and_then(Value::as_str).map(str::to_owned)),
            Err(e) if is_not_found(&e.to_string()) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}
