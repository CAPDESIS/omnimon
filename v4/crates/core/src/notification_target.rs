//! What a click on an OS notification opens (#190).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Key under which the target travels inside a notification.
pub const EXTRA_KEY: &str = "omnimonTarget";

/// Serialized as the payload the interface receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "camelCase")]
pub enum NotificationTarget {
    /// A process that was still running. The name guards against a reused PID.
    Process {
        pid: u32,
        name: String,
    },
    Automations,
    ZombieKiller,
}

impl NotificationTarget {
    /// A killed process has nothing left to show, so its notice opens the
    /// rules. An alert, or a kill that failed, opens the process.
    pub fn for_automation(killed: bool, pid: u32, name: &str) -> Self {
        if killed {
            Self::Automations
        } else {
            Self::Process {
                pid,
                name: name.to_string(),
            }
        }
    }

    /// Reads the target back from the extra payload of a clicked notification.
    pub fn from_extra(extra: &HashMap<String, serde_json::Value>) -> Option<Self> {
        serde_json::from_value(extra.get(EXTRA_KEY)?.clone()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn targets_serialize_as_the_interface_reads_them() {
        assert_eq!(
            serde_json::to_value(NotificationTarget::for_automation(false, 7, "worker")).unwrap(),
            json!({ "view": "process", "pid": 7, "name": "worker" })
        );
        assert_eq!(
            serde_json::to_value(NotificationTarget::for_automation(true, 7, "worker")).unwrap(),
            json!({ "view": "automations" })
        );
        assert_eq!(
            serde_json::to_value(NotificationTarget::ZombieKiller).unwrap(),
            json!({ "view": "zombieKiller" })
        );
    }

    #[test]
    fn only_a_known_target_is_read_back() {
        let extra = |value| HashMap::from([(EXTRA_KEY.to_string(), value)]);
        assert_eq!(
            NotificationTarget::from_extra(&extra(
                json!({ "view": "process", "pid": 7, "name": "worker" })
            )),
            Some(NotificationTarget::Process {
                pid: 7,
                name: "worker".into()
            })
        );
        for unreadable in [
            json!({ "view": "shell" }),
            json!({ "view": "process" }),
            json!("automations"),
        ] {
            assert_eq!(NotificationTarget::from_extra(&extra(unreadable)), None);
        }
        assert_eq!(NotificationTarget::from_extra(&HashMap::new()), None);
    }
}
