//! The timeline of a message (`zuse_rust_message_events`, migration 0118)
//! and its log lines, written where its state changes: each writer of
//! [`super::transitions`], the wake rule, a refusal and the release of its
//! files call here once. One call logs the line and stores the row
//! (`zuse_message_trace::store::record_in`).
//!
//! Nothing here decides anything about a message, and nothing here can fail
//! one: every read and write runs in its own savepoint and an error is logged
//! and dropped.

#[cfg(test)]
mod tests {
    use crate::runtime::messages::{held, refusal};
    use zuse_message_trace::code::{self, Class};
    use zuse_protocol::messages::{RefusalReason, held as reasons};

    fn refusals() -> Vec<String> {
        use RefusalReason::*;
        // A new reason does not compile here until it is listed.
        let listed = |reason: RefusalReason| match reason {
            Invalid
            | NotAllowed
            | ConversationUnavailable
            | ModelNotOffered
            | AgentNotConnected
            | FileMissing
            | PlanOrCreditsNeeded
            | MessageChanged => true,
            Other => false,
        };
        [
            Invalid,
            NotAllowed,
            ConversationUnavailable,
            ModelNotOffered,
            AgentNotConnected,
            FileMissing,
            PlanOrCreditsNeeded,
            MessageChanged,
            Other,
        ]
        .into_iter()
        .filter(|reason| listed(*reason))
        .map(|reason| {
            serde_json::to_value(reason)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
    }

    /// What a person is shown for a message that waits or was refused is
    /// worded in one table: every reason the server can send has a row.
    #[test]
    fn every_reason_a_message_waits_or_is_refused_for_has_a_code() {
        let reasons = reasons::ALL.iter().map(|reason| (*reason).to_owned());
        let missing: Vec<String> = reasons
            .chain(refusals())
            .filter(|reason| code::lookup(reason).is_none())
            .collect();
        assert!(missing.is_empty(), "no row in code::CODES for {missing:?}");
    }

    /// A wake refused for the plan holds its messages with a code of class
    /// `plan`: the person is told to look at the plan, not at the computer.
    #[test]
    fn a_message_held_for_the_plan_is_of_class_plan() {
        for refused in ["cloud_entitlement_required", "workspace_plan_required"] {
            let shown = held::reason(refused);
            assert_eq!(shown, reasons::PLAN_OR_CREDITS_NEEDED);
            assert_eq!(code::lookup(shown).map(|code| code.class), Some(Class::Plan));
        }
    }

    /// One implementation of the reference: what the routes answer is what
    /// the shared vectors say, for every id in them.
    #[test]
    fn the_routes_answer_the_shared_reference_vectors() {
        let vectors: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../../message-trace/fixtures/references.json"
        ))
        .unwrap();
        assert!(vectors.len() >= 5);
        for vector in vectors {
            let id = vector["messageId"].as_str().unwrap();
            let refused = refusal::refusal_of(
                &crate::error::ApiError::conflict("cloud_task_queue_changed"),
                Some(id),
            )
            .unwrap();
            assert_eq!(refused.reference.as_deref(), vector["ref"].as_str(), "{id}");
            assert_eq!(
                crate::runtime::messages::reference(id),
                zuse_message_trace::ref_of(id)
            );
        }
    }
}
