//! Platform-independent transcript models and reconciliation shared by every client.
pub mod compaction;
pub mod constants;
pub mod parts;
pub mod plan_review;
pub mod schema;
pub mod transcript_delta;

pub use compaction::{compaction_tokens, is_compaction};
pub use parts::*;
pub use plan_review::{IMPLEMENT_PLAN_PROMPT, is_plan_exit, plan_awaiting_review};
pub use schema::*;
pub use transcript_delta::*;

pub mod cloud;
pub mod cloud_billing;

pub mod step_summary;
pub mod transcript_resume;
pub use transcript_resume::TranscriptResume;
