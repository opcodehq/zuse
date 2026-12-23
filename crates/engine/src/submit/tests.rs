use super::*;
use serde_json::json;
use std::collections::VecDeque;
use zuse_protocol::submit::{CloudPlace, Intent};

type Answer = Option<Result<OutgoingState, RouteError>>;
/// Answers from a script; `None` never answers. Past its end it accepts.
#[derive(Default)]
struct Script {
    answers: Mutex<VecDeque<Answer>>,
    sent: Mutex<Vec<String>>,
    acted: Mutex<Vec<Act>>,
    /// What taking a message back comes to; past its end it is taken back.
    withdrawn: Mutex<VecDeque<Option<Result<bool, RouteError>>>>,
}
impl Script {
    fn new(answers: Vec<Answer>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.into()),
            ..Self::default()
        })
    }
    fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }
}
#[async_trait]
impl Route for Script {
    async fn submit(&self, message: &Submission) -> Result<OutgoingState, RouteError> {
        self.sent.lock().unwrap().push(message.id.clone());
        let answer = self.answers.lock().unwrap().pop_front();
        match answer {
            Some(Some(answer)) => answer,
            Some(None) => std::future::pending().await,
            None => Ok(accepted()),
        }
    }
    async fn act(&self, act: &Act) -> Result<Value, RouteError> {
        self.acted.lock().unwrap().push(act.clone());
        Ok(json!({"removed": true}))
    }
    async fn withdraw(&self, act: &Act) -> Result<bool, RouteError> {
        self.acted.lock().unwrap().push(act.clone());
        let answer = self.withdrawn.lock().unwrap().pop_front();
        match answer {
            Some(Some(answer)) => answer,
            Some(None) => std::future::pending().await,
            None => Ok(true),
        }
    }
    async fn again(&self, _: &Act) -> Result<Again, RouteError> {
        Ok(Again::New(Box::new(message("m1-again"))))
    }
    async fn pick(&self, pick: &PickSettings) -> Result<SettingsView, RouteError> {
        Err(RouteError::NoAnswer(pick.conversation.chat_id.clone()))
    }
}
fn accepted() -> OutgoingState {
    OutgoingState::Accepted {
        queue_id: None,
        revision: None,
        command_id: None,
        waiting_for: None,
    }
}
fn no_answer() -> Answer {
    Some(Err(RouteError::NoAnswer("503".into())))
}
fn conversation() -> Conversation {
    Conversation {
        chat_id: "c1".into(),
        cloud: Some(CloudPlace {
            account_id: "a".into(),
            organization_id: None,
            workspace_id: "w".into(),
        }),
    }
}
fn message(id: &str) -> Submission {
    Submission {
        id: id.into(),
        conversation: conversation(),
        text: "hi".into(),
        files: vec![],
        settings: None,
        intent: Intent::Run,
        place: Default::default(),
    }
}
fn act(id: &str, verb: Verb) -> Act {
    Act {
        conversation: conversation(),
        message_id: id.into(),
        verb,
    }
}
/// The conversation's messages once `done` holds for them.
async fn until(submit: &Submit, done: impl Fn(&[Outgoing]) -> bool) -> Vec<Outgoing> {
    let mut messages = submit.watch(&conversation());
    loop {
        let now = messages.next().await.unwrap();
        if done(&now) {
            return now;
        }
    }
}
fn settled(messages: &[Outgoing]) -> bool {
    !messages.is_empty() && messages.iter().all(|m| m.state != OutgoingState::Sending)
}
fn is_accepted(message: &Outgoing) -> bool {
    matches!(message.state, OutgoingState::Accepted { .. })
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_message_goes_again_under_its_id_and_the_next_one_waits_its_turn() {
    let route = Script::new(vec![no_answer(), None, no_answer()]);
    let submit = Submit::new(route.clone(), None);
    submit.send(message("m1")).unwrap();
    submit.send(message("m2")).unwrap();
    let messages = until(&submit, settled).await;
    assert!(messages.iter().all(is_accepted));
    assert_eq!(route.sent(), ["m1", "m1", "m1", "m1", "m2"]);
}

#[tokio::test(start_paused = true)]
async fn the_same_id_is_one_message() {
    let route = Script::new(vec![]);
    let submit = Submit::new(route.clone(), None);
    submit.send(message("m1")).unwrap();
    until(&submit, settled).await;
    assert!(is_accepted(&submit.send(message("m1")).unwrap()));
    assert_eq!(route.sent(), ["m1"]);
}

#[tokio::test(start_paused = true)]
async fn a_minute_without_an_answer_shows_not_sent_and_retry_keeps_the_id() {
    let route = Script::new((0..200).map(|_| no_answer()).collect());
    let submit = Submit::new(route.clone(), None);
    let started = Instant::now();
    submit.send(message("m1")).unwrap();
    let messages = until(&submit, settled).await;
    assert_eq!(messages[0].state, OutgoingState::NotSent);
    assert!(started.elapsed() >= budget::CONFIRM);
    assert!(started.elapsed() < budget::CONFIRM + budget::ATTEMPT);
    route.answers.lock().unwrap().clear();
    submit.act(act("m1", Verb::Retry)).await.unwrap();
    assert!(is_accepted(&until(&submit, settled).await[0]));
    assert!(route.sent().iter().all(|id| id == "m1"));
}

#[tokio::test(start_paused = true)]
async fn waiting_for_an_updating_computer_is_never_a_failure() {
    let updating = || Some(Err(RouteError::NotYet("updating")));
    let route = Script::new((0..40).map(|_| updating()).collect());
    let submit = Submit::new(route, None);
    let started = Instant::now();
    submit.send(message("m1")).unwrap();
    assert!(is_accepted(&until(&submit, settled).await[0]));
    assert!(started.elapsed() > budget::CONFIRM * 3);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_is_final_and_does_not_hold_up_the_next_message() {
    let route = Script::new(vec![Some(Err(RouteError::Refused("No plan.".into())))]);
    let submit = Submit::new(route.clone(), None);
    submit.send(message("m1")).unwrap();
    submit.send(message("m2")).unwrap();
    let messages = until(&submit, settled).await;
    assert_eq!(
        messages[0].state,
        OutgoingState::Refused {
            reason: "No plan.".into()
        }
    );
    assert!(is_accepted(&messages[1]));
    submit.act(act("m1", Verb::Dismiss)).await.unwrap();
    assert_eq!(until(&submit, |_| true).await.len(), 1);
    // A refused message was never taken, so there is nothing to take back.
    assert!(route.acted.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_message_taken_back_while_sending_is_taken_back_everywhere() {
    let route = Script::new(vec![None]);
    let submit = Submit::new(route.clone(), None);
    submit.send(message("m1")).unwrap();
    submit.send(message("m2")).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    submit
        .act(act("m1", Verb::Cancel { revision: None }))
        .await
        .unwrap();
    let messages = until(&submit, settled).await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].submission.id, "m2");
    assert_eq!(
        *route.acted.lock().unwrap(),
        [act("m1", Verb::Cancel { revision: None })]
    );
}

#[tokio::test(start_paused = true)]
async fn an_unconfirmed_message_survives_quitting_and_an_accepted_one_is_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let first = Submit::new(Script::new(vec![None]), Some(store.clone()));
    first.send(message("m1")).unwrap();
    first.send(message("m2")).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    drop(first);
    assert_eq!(store.outgoing().unwrap().len(), 2);

    let route = Script::new(vec![]);
    let again = Submit::new(route.clone(), Some(store.clone()));
    until(&again, settled).await;
    assert_eq!(route.sent(), ["m1", "m2"]);
    assert!(store.outgoing().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn retry_of_a_message_the_conversation_has_sends_it_once_more() {
    let route = Script::new(vec![]);
    let submit = Submit::new(route.clone(), None);
    let reply = submit.act(act("m1", Verb::Retry)).await.unwrap();
    assert_eq!(reply["messageId"], "m1-again");
    until(&submit, settled).await;
    assert_eq!(route.sent(), ["m1-again"]);
}

/// A message nobody confirmed may be running. It leaves this device only once
/// the cloud says it does not have it.
#[tokio::test(start_paused = true)]
async fn an_unconfirmed_message_is_kept_until_the_cloud_says_what_became_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let route = Script::new((0..200).map(|_| no_answer()).collect());
    let submit = Submit::new(route.clone(), Some(store.clone()));
    submit.send(message("m1")).unwrap();
    until(&submit, settled).await;
    route.withdrawn.lock().unwrap().extend([
        None,
        Some(Err(RouteError::NoAnswer("503".into()))),
        Some(Ok(false)),
    ]);
    // The app quits, or the connection is gone, while the cloud is asked.
    let cancel = || act("m1", Verb::Cancel { revision: None });
    let asked = tokio::time::timeout(Duration::from_secs(1), submit.act(cancel())).await;
    assert!(asked.is_err());
    assert_eq!(store.outgoing().unwrap().len(), 1);
    assert!(submit.act(cancel()).await.is_err(), "nothing is known yet");
    assert_eq!(store.outgoing().unwrap().len(), 1);
    assert_eq!(
        until(&submit, settled).await[0].state,
        OutgoingState::NotSent
    );
    // It ran after all: it is the conversation's, not a draft's.
    assert_eq!(submit.act(cancel()).await.unwrap()["removed"], false);
    assert!(is_accepted(&until(&submit, settled).await[0]));
    assert!(store.outgoing().unwrap().is_empty());
}

/// Back to the draft: the text is still saved until the app says it has it.
#[tokio::test(start_paused = true)]
async fn a_message_taken_back_is_kept_until_its_text_is_somewhere_else() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let submit = Submit::new(Script::new(vec![None]), Some(store.clone()));
    submit.send(message("m1")).unwrap();
    submit.act(act("m1", Verb::TakeBack)).await.unwrap();
    let held = until(&submit, settled).await;
    assert!(matches!(held[0].state, OutgoingState::Refused { .. }));
    assert_eq!(store.outgoing().unwrap().len(), 1);
    submit.act(act("m1", Verb::Dismiss)).await.unwrap();
    assert!(store.outgoing().unwrap().is_empty());
}
