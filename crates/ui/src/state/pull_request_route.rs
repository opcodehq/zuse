//! Where pull request reads and writes go.
//!
//! Pull requests are read from GitHub by URL, so any engine with the user's
//! GitHub access can serve them. A view bound to another engine (a cloud
//! chat's computer, a paired device) still loads its pull requests through
//! this computer's own engine while that engine is asleep or offline.
use super::*;

/// This computer's own engine: embedded, or the daemon behind its local IPC
/// port. Set by whichever state attaches it, cleared when that runtime is
/// replaced.
#[derive(Default)]
struct ThisComputerEngine(Option<EngineHandle>);

impl gpui::Global for ThisComputerEngine {}

/// Call `f` whenever this computer's engine is registered or retired. Its
/// owner is another state, so a view watching only its own state would miss
/// a route appearing.
pub(crate) fn observe_pull_request_routes<T: 'static>(
    cx: &mut Context<T>,
    f: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> gpui::Subscription {
    cx.observe_global::<ThisComputerEngine>(f)
}

/// The capability a cloud-only controller reports; it serves no GitHub reads.
const CLOUD_CONTROLLER: &str = "cloud-controller-v1";

/// An engine to ask, and the device to address through it.
#[derive(Clone)]
pub(crate) struct PullRequestRoute {
    pub(crate) engine: EngineHandle,
    /// `None` reads with the routed engine's own GitHub access.
    pub(crate) target: Option<String>,
}

impl PullRequestRoute {
    /// Address `params` to the routed device only, never to one the route
    /// went around.
    pub(crate) fn apply(&self, params: &mut serde_json::Value) {
        let Some(object) = params.as_object_mut() else {
            return;
        };
        match &self.target {
            Some(target) => {
                object.insert("targetDeviceId".into(), target.clone().into());
            }
            None => {
                object.remove("targetDeviceId");
            }
        }
    }

    /// Two routes reach the same connection and device, so a standing watch
    /// over one serves the other.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.engine.same_connection(&other.engine) && self.target == other.target
    }
}

impl EngineHandle {
    fn serves_github_here(&self) -> bool {
        self.on_this_machine() && !self.engine_info().supports(CLOUD_CONTROLLER)
    }
}

impl AppState {
    /// Remember the engine as this computer's GitHub route if it is one.
    pub(super) fn offer_this_computer_engine(handle: &EngineHandle, cx: &mut App) {
        if handle.serves_github_here() {
            cx.set_global(ThisComputerEngine(Some(handle.clone())));
        }
    }

    /// The engine is going away; stop routing through it.
    pub(super) fn retire_this_computer_engine(handle: &EngineHandle, cx: &mut App) {
        if cx
            .try_global::<ThisComputerEngine>()
            .and_then(|global| global.0.as_ref())
            .is_some_and(|engine| engine.same_engine(handle))
        {
            cx.set_global(ThisComputerEngine(None));
        }
    }

    /// Whether `target` (a device id, `None` for the bound engine itself)
    /// can answer through this state's engine right now.
    fn pull_request_target_reachable(&self, target: Option<&str>) -> bool {
        if self.engine.is_none() || !matches!(self.connection, ConnectionStatus::Ready) {
            return false;
        }
        target.is_none_or(|device| self.device_online(device, Utc::now()))
    }

    /// Where to read or update a pull request opened for `target`.
    ///
    /// A cloud chat reads through this computer's engine first: a cloud
    /// computer is never needed, or kept awake, for a GitHub read. Otherwise
    /// the bound engine serves when it and the target device are reachable,
    /// else this computer's engine with its own GitHub access, else the
    /// bound engine anyway so its own error explains the failure. `None`
    /// only when no engine is available at all.
    pub(crate) fn pull_request_route(
        &self,
        target: Option<&str>,
        cx: &App,
    ) -> Option<PullRequestRoute> {
        let bound = self.engine.clone();
        let this_computer = || {
            bound
                .clone()
                .filter(|engine| {
                    engine.serves_github_here()
                        && matches!(self.connection, ConnectionStatus::Ready)
                })
                .or_else(|| {
                    cx.try_global::<ThisComputerEngine>()
                        .and_then(|global| global.0.clone())
                })
                .map(|engine| PullRequestRoute {
                    engine,
                    target: None,
                })
        };
        let own = || {
            bound.clone().map(|engine| PullRequestRoute {
                engine,
                target: target.map(str::to_owned),
            })
        };
        if self.hosted_on_cloud_computer {
            return this_computer().or_else(own);
        }
        if self.pull_request_target_reachable(target) {
            return own();
        }
        this_computer().or_else(own)
    }

    #[cfg(test)]
    pub(crate) fn set_this_computer_engine_for_test(handle: EngineHandle, cx: &mut App) {
        cx.set_global(ThisComputerEngine(Some(handle)));
    }
}
