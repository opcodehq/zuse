//! Real PG/control path with a caller-cancelled remote object operation.
// Deterministic remote-I/O boundary for PostgreSQL/control isolation tests.
// A submitted PUT survives cancellation of its client future, as a real R2
// request may continue committing after the caller disconnects.
