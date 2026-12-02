use codex_protocol::ThreadId;
use tokio::sync::watch;
use uuid::Uuid;

/// Live state shared by the members of an interactive session family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AwayModeState {
    pub family_id: Uuid,
    pub root_thread_id: Option<ThreadId>,
    pub enabled: bool,
    pub revision: u64,
}

pub(crate) struct AwayMode {
    state: watch::Sender<AwayModeState>,
}

impl Default for AwayMode {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(AwayModeState {
                family_id: Uuid::new_v4(),
                root_thread_id: None,
                enabled: false,
                revision: 0,
            }),
        }
    }
}

impl AwayMode {
    pub(crate) fn initialize(&self, root_thread_id: ThreadId) {
        self.state.send_if_modified(|state| {
            if state.root_thread_id.is_some() {
                return false;
            }
            state.root_thread_id = Some(root_thread_id);
            true
        });
    }

    pub(crate) fn state(&self) -> AwayModeState {
        *self.state.borrow()
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<AwayModeState> {
        self.state.subscribe()
    }

    pub(crate) fn toggle(&self) -> AwayModeState {
        let mut changed = None;
        self.state.send_modify(|state| {
            state.enabled = !state.enabled;
            state.revision += 1;
            changed = Some(*state);
        });
        changed.expect("the away state was updated")
    }

    pub(crate) fn clear(&self) -> Option<AwayModeState> {
        let mut changed = None;
        self.state.send_if_modified(|state| {
            if !state.enabled {
                return false;
            }
            state.enabled = false;
            state.revision += 1;
            changed = Some(*state);
            true
        });
        changed
    }
}
