//! Actual durable job/provider allocation: one positive create may advance the
//! same leased operation once, never claim another workspace or repeat create.
