use super::*;

struct Capture(Arc<Mutex<Vec<String>>>);
#[async_trait::async_trait]
impl Harness for Capture {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Provider context fixture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> zuse_protocol::SteeringMode {
        zuse_protocol::SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
        zuse_providers::HarnessError,
    > {
        lock(&self.0).push(request.prompt);
        Ok(futures::stream::iter(vec![Ok(AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        })])
        .boxed())
    }
}
