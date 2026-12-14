//! The node view: one device's id, services and panel door, and how it is derived
//! from the running configuration.
//!
//! Split from `node.rs` by cluster.

use summrise_protocol::{ServiceName, ServiceRegistration};

use crate::config::Config;
use crate::identity;

use super::{service_names, NodeError, NodeId};

/// The panel door this node serves: loopback only, on the device's own HTTP port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NodePanel {
    /// The loopback port the panel is served on (the device's configured port).
    // pub(super): the node tests construct a panel directly; the local_origin
    // accessor remains the view outside the node module tree.
    pub(super) port: u16,
}

impl NodePanel {
    /// The panel's local origin - the only address it is actually served on.
    pub(crate) fn local_origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The panel's fleet address: the panel scheme over the node id.
    ///
    /// It is derived at the door and never registered as a service (A3 D4/D6): a registration is a
    /// claim about what the channel serves, and the panel is a separate, loopback-only door.
    pub(crate) fn uri(&self, id: &NodeId) -> String {
        format!("panel://{id}")
    }
}

/// One device as a node: its id, the services it offers and its panel door.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    id: NodeId,
    services: Vec<ServiceName>,
    panel: NodePanel,
}

impl Node {
    /// Derive the view from the running configuration.
    ///
    /// It reads the identity file; it never mints one. A device with no identity has no node id, and
    /// that is a typed refusal naming the file, not a reason to create a key.
    pub(crate) fn from_config(config: &Config) -> Result<Node, NodeError> {
        let path = config.data.join(identity::IDENTITY_FILE);
        let id = match identity::peer_id(&config.data) {
            Ok(Some(id)) => {
                NodeId::parse(&id).map_err(|source| NodeError::InvalidId { value: id, source })?
            }
            Ok(None) => return Err(NodeError::NoIdentity { path }),
            Err(source) => return Err(NodeError::Identity { path, source }),
        };
        Ok(Node {
            id,
            services: service_names(),
            panel: NodePanel { port: config.port },
        })
    }

    /// The node's id.
    pub(crate) fn id(&self) -> &NodeId {
        &self.id
    }

    /// The services this node offers.
    pub(crate) fn services(&self) -> &[ServiceName] {
        &self.services
    }

    /// The registration the status frame carries: this node's services, in their one wire shape.
    pub(crate) fn registration(&self) -> ServiceRegistration {
        ServiceRegistration::new(self.services.clone())
    }

    /// The node's panel door.
    pub(crate) fn panel(&self) -> &NodePanel {
        &self.panel
    }
}
