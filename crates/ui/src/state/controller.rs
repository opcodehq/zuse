//! The computer that owns the account for cloud work, as it is connected now.
//!
//! A workspace switch replaces a state's engine connection, and the engine
//! refuses requests stamped with the workspace that was open before. What
//! outlives a switch (a cloud computer's connection, a cloud chat, an
//! account route) therefore holds this handle, never an [`EngineHandle`]:
//! its state swaps the engine in one place ([`AppState::set_engine`]) and
//! every holder's next call goes out on the current connection.
use super::*;
use tokio::sync::watch;

#[derive(Clone)]
pub struct Controller(Arc<watch::Sender<EngineHandle>>);

impl Controller {
    fn new(engine: EngineHandle) -> Self {
        Self(Arc::new(watch::Sender::new(engine)))
    }

    /// The current engine. For one operation; keep the controller instead.
    pub(crate) fn engine(&self) -> EngineHandle {
        self.0.borrow().clone()
    }

    /// The current engine's client. For one operation, like [`Self::engine`].
    pub(crate) fn client(&self) -> ControllerClient {
        ControllerClient(self.engine())
    }

    /// Changes whenever the engine is replaced.
    pub(super) fn changes(&self) -> watch::Receiver<EngineHandle> {
        self.0.subscribe()
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A controller no state swaps, for tests and fixtures.
    #[cfg(any(test, feature = "appshots-fixture", feature = "image-links-fixture"))]
    pub(crate) fn from_test_client(client: RpcClient) -> Self {
        Self::new(EngineHandle::from_test_client(client))
    }
}

#[cfg(test)]
impl From<EngineHandle> for Controller {
    fn from(engine: EngineHandle) -> Self {
        Self::new(engine)
    }
}

/// Keeps the engine alive for the call it is used for.
pub(crate) struct ControllerClient(EngineHandle);

impl std::ops::Deref for ControllerClient {
    type Target = RpcClient;
    fn deref(&self) -> &RpcClient {
        self.0.client()
    }
}

impl AppState {
    /// The only place a state's engine is installed: everything holding its
    /// controller moves to `engine` with it.
    pub(super) fn set_engine(&mut self, engine: EngineHandle) {
        match &self.controller {
            Some(controller) => {
                controller.0.send_replace(engine.clone());
            }
            None => self.controller = Some(Controller::new(engine.clone())),
        }
        self.engine = Some(engine);
    }

    /// This state's engine as a controller, while it has one.
    pub(crate) fn controller(&self) -> Option<Controller> {
        self.engine.as_ref()?;
        self.controller.clone()
    }

    /// Whether `controller` is this state's, connected right now or not.
    pub(crate) fn is_controller(&self, controller: &Controller) -> bool {
        self.controller
            .as_ref()
            .is_some_and(|own| own.same(controller))
    }
}
