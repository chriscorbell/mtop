//! Where snapshots come from.

use crate::model::{Host, Snapshot};
use std::sync::Arc;

pub trait Source: Send {
    fn host(&self) -> Arc<Host>;
    /// Take a reading. Rates cover the time since the previous call.
    fn sample(&mut self) -> Snapshot;
}
