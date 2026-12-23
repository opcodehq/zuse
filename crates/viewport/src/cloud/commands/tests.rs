use super::*;
use std::prelude::v1::test;

#[gpui::test]
fn unknown_recovery_allows_only_fresh_work_and_never_retries_the_original(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(initialize);
    let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
    let (_events, incoming) = futures::channel::mpsc::unbounded();
    let window = cx.add_window(|window, cx| {
        WorkspaceView::new(
            Transport {
                requests,
                events: incoming,
            },
            window,
            cx,
        )
    });
    window.update(cx,|view,_,cx|{
        view.selected=Some(json!({"id":"session","deviceId":"cloud:task","cwd":"."}));view.queue_paused=true;
        view.cloud.guest=true;view.cloud.guest_status=json!({"commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2,"commandApiAuthorized":true,"taskCommandCanEdit":true});
        let rows=vec![json!({"sessionId":"session","commandId":"old-interrupted-control","messageId":null,"executionState":"outcome-unknown","unknownReviewed":false,"errorCode":"delivery-outcome-unknown"})];
        view.keep_cloud_admissions(&rows);assert!(view.messages.is_empty(),"recovery metadata must not fabricate a user message");assert_eq!(view.cloud_unreviewed_command().as_deref(),Some("old-interrupted-control"));
        view.review_unknown_command(cx);let (id,_,_)=view.unknown_review_request.clone().unwrap();view.review_unknown_command(cx);
        assert!(view.receive_unknown_review(id,&json!({"id":id,"ok":{"reviewed":true,"interruptedCommandId":"old-interrupted-control","durablyAdmitted":true}}),cx));
        assert!(view.cloud_unreviewed_command().is_none());assert!(view.queue_paused,"recovery never silently resumes automatic queue work");
        view.keep_cloud_admissions(&[]);view.keep_cloud_admissions(&rows);assert!(view.cloud_unreviewed_command().is_none(),"late old history cannot undo confirmed review");
    }).unwrap();
    let mut actions = vec![];
    while let Ok(frame) = outgoing.try_recv() {
        assert_ne!(frame["method"], methods::QUEUE_COMMAND);
        if frame["method"] == methods::CLOUD_TASK_COMMAND {
            actions.push(frame);
        }
    }
    assert_eq!(actions.len(), 1);
    let request = &actions[0]["params"]["request"];
    assert_eq!(request["sessionId"], "session");
    assert_eq!(
        request["action"],
        json!({"type":"review-unknown","interruptedCommandId":"old-interrupted-control"})
    );
    assert_ne!(request["commandId"], "old-interrupted-control");
}
