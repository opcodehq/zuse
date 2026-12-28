use crate::Refused;

#[derive(Debug)]
pub(crate) enum Hold {}

impl Hold {
    pub(crate) fn active(&mut self) -> bool {
        match *self {}
    }
}

pub(crate) fn hold() -> Result<Hold, Refused> {
    Err(Refused::Unavailable("not on this system".into()))
}

pub(crate) fn on_battery() -> bool {
    false
}
