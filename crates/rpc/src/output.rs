//! Byte admission survives dequeue and is released only when transport drops it.
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

pub struct OutputFrame {
    pub text: String,
    _bytes: OwnedSemaphorePermit,
}
impl std::ops::Deref for OutputFrame {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
#[derive(Clone)]
pub(crate) enum Output {
    Plain(mpsc::Sender<String>),
    Bounded {
        sender: mpsc::Sender<OutputFrame>,
        budget: Arc<Semaphore>,
        limit: usize,
    },
}
pub(crate) enum Permit {
    Plain(mpsc::OwnedPermit<String>),
    Bounded {
        permit: mpsc::OwnedPermit<OutputFrame>,
        budget: Arc<Semaphore>,
        limit: usize,
    },
}
impl Output {
    pub(crate) fn bounded(sender: mpsc::Sender<OutputFrame>, limit: usize) -> Self {
        Self::Bounded {
            sender,
            budget: Arc::new(Semaphore::new(limit.max(1))),
            limit: limit.max(1),
        }
    }
    pub(crate) async fn reserve(&self) -> Result<Permit, ()> {
        Ok(match self {
            Self::Plain(sender) => {
                Permit::Plain(sender.clone().reserve_owned().await.map_err(|_| ())?)
            }
            Self::Bounded {
                sender,
                budget,
                limit,
            } => Permit::Bounded {
                permit: sender.clone().reserve_owned().await.map_err(|_| ())?,
                budget: budget.clone(),
                limit: *limit,
            },
        })
    }
}
impl Permit {
    pub(crate) async fn send(self, text: String) -> Result<(), ()> {
        match self {
            Self::Plain(permit) => {
                permit.send(text);
            }
            Self::Bounded {
                permit,
                budget,
                limit,
            } => {
                // An intact oversized response is admitted exclusively, never
                // split or silently lost. Ordinary queued + in-flight frames
                // share this budget, even after the receiver dequeues them.
                let size = text.len().max(1).min(limit).min(u32::MAX as usize) as u32;
                let bytes = budget.acquire_many_owned(size).await.map_err(|_| ())?;
                permit.send(OutputFrame {
                    text,
                    _bytes: bytes,
                });
            }
        }
        Ok(())
    }
}
