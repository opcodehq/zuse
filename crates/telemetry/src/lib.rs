//! Sends Zuse's own traces and metrics to a collector the user runs, over
//! OTLP/HTTP. Off until someone sets an address, here or with the standard
//! `OTEL_EXPORTER_OTLP_*` variables. Zuse's analytics (`zuse-analytics`) is
//! separate: neither switches the other.
//!
//! Nothing a person or an agent wrote is sent: no prompts, replies, commands,
//! file contents, file names or error texts. A collector that is slow or gone
//! costs an agent nothing: sending happens on its own threads, from queues
//! that drop what doesn't fit.
mod export;
mod plan;
mod settings;
mod turn;
mod usage;

#[cfg(test)]
mod tests;

pub use settings::Exporter;
pub use turn::{Started, Turn};
pub use usage::Usage;
