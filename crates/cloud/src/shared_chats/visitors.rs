//! Who has a link open, for links that are for certain people.
use crate::{
    error::ApiError,
    github::native::organizations::{VerifiedUser, WorkosDirectory},
};
use axum::http::HeaderMap;
use std::sync::Arc;

/// Reads who someone is from the request that opens their connection.
#[async_trait::async_trait]
pub trait Visitors: Send + Sync {
    /// `None` when nobody is signed in there.
    async fn signed_in(&self, headers: &HeaderMap) -> Result<Option<VerifiedUser>, ApiError>;
}

/// The account whose web app session a request carries.
pub type Session = Arc<dyn Fn(&HeaderMap) -> Option<String> + Send + Sync>;

/// People signed in to the web app.
pub struct SignedIn {
    pub session: Session,
    pub directory: Arc<WorkosDirectory>,
}
#[async_trait::async_trait]
impl Visitors for SignedIn {
    async fn signed_in(&self, headers: &HeaderMap) -> Result<Option<VerifiedUser>, ApiError> {
        match (self.session)(headers) {
            Some(account) => self.directory.verified_user(&account).await,
            None => Ok(None),
        }
    }
}
