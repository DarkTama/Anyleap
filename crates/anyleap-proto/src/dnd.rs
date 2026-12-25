//! Do Not Disturb on the wire (SPEC-35 Phase 2b).

use serde::{Deserialize, Serialize};

/// What the phone reports. On means any interruption filter except "all"; an unknown filter
/// is not reported.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DndWire {
    pub on: bool,
    /// The Companion may switch it itself (it has notification access).
    pub can_set: bool,
}
