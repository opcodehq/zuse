//! This computer's place on Zuse Relay, for whoever is signed in.
use crate::{
    account::AccountError,
    cloud::{CloudHttpFailure, identity::CloudIdentity, own_account_request},
};
use std::sync::{Mutex, PoisonError};
use zuse_protocol::phone_relay::{DISABLED, Problem, TICKET_PATH, Ticket};
use zuse_serve::relay::{Admission, Login, validate_origin};

pub(super) struct Account {
    identity: CloudIdentity,
    /// Who the last ticket was for.
    admitted: Mutex<Option<String>>,
}
impl Account {
    pub(super) fn new(identity: CloudIdentity) -> Self {
        Self {
            identity,
            admitted: Mutex::default(),
        }
    }
    pub(super) fn signed_in(&self) -> Option<String> {
        self.identity.user_id()
    }
}
#[async_trait::async_trait]
impl Login for Account {
    async fn login(&self) -> Result<Admission, Problem> {
        let account = self.signed_in().ok_or(Problem::SignedOut)?;
        let path: Vec<&str> = TICKET_PATH.trim_start_matches('/').split('/').collect();
        let value = own_account_request(
            &self.identity,
            &account,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({})),
        )
        .await
        .map_err(|error| problem(&error))?;
        let ticket: Ticket = serde_json::from_value(value).map_err(|_| Problem::Unavailable)?;
        let origin = validate_origin(&ticket.origin).map_err(|_| Problem::Unavailable)?;
        *self.admitted.lock().unwrap_or_else(PoisonError::into_inner) = Some(account);
        Ok(Admission {
            origin,
            bearer: ticket.ticket,
        })
    }
    fn stands(&self) -> bool {
        let admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        *admitted == self.signed_in()
    }
}
fn problem(error: &anyhow::Error) -> Problem {
    if let Some(AccountError::SignedOut | AccountError::Changed) = error.downcast_ref() {
        return Problem::SignedOut;
    }
    let Some(failure) = error.downcast_ref::<CloudHttpFailure>() else {
        return Problem::Unreachable;
    };
    match (failure.code(), failure.status()) {
        // A service from before the relay doesn't know the address.
        (Some(DISABLED), _) | (_, 404) => Problem::Unavailable,
        (_, 401 | 403) => Problem::SignedOut,
        _ => Problem::Unreachable,
    }
}
