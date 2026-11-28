use crate::error::{AppError, AppResult};
use crate::geometry::Rect;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingState {
    Idle,
    SelectingRegion,
    Recording,
    Paused,
    Finalizing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RecordingAction {
    TriggerCapture,
    RegionSelected(Rect),
    CancelSelection,
    StartRecording(Rect),
    Pause,
    Resume,
    Stop,
    FinishedFinalizing,
    Fail(String),
}

#[derive(Debug, Clone)]
pub struct StateMachine {
    current: RecordingState,
    active_region: Option<Rect>,
}

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateMachine {
    pub fn new() -> Self {
        Self {
            current: RecordingState::Idle,
            active_region: None,
        }
    }

    pub fn state(&self) -> RecordingState {
        self.current
    }

    pub fn active_region(&self) -> Option<Rect> {
        self.active_region
    }

    pub fn transition(&mut self, action: RecordingAction) -> AppResult<RecordingState> {
        let next_state = match (self.current, &action) {
            (RecordingState::Idle, RecordingAction::TriggerCapture) => {
                RecordingState::SelectingRegion
            }
            (RecordingState::SelectingRegion, RecordingAction::RegionSelected(rect)) => {
                self.active_region = Some(*rect);
                RecordingState::Recording
            }
            (RecordingState::SelectingRegion, RecordingAction::StartRecording(rect)) => {
                self.active_region = Some(*rect);
                RecordingState::Recording
            }
            (RecordingState::SelectingRegion, RecordingAction::CancelSelection) => {
                self.active_region = None;
                RecordingState::Idle
            }
            (RecordingState::Recording, RecordingAction::Pause) => RecordingState::Paused,
            (RecordingState::Paused, RecordingAction::Resume) => RecordingState::Recording,
            (RecordingState::Recording, RecordingAction::Stop)
            | (RecordingState::Paused, RecordingAction::Stop) => RecordingState::Finalizing,
            (RecordingState::Finalizing, RecordingAction::FinishedFinalizing) => {
                self.active_region = None;
                RecordingState::Idle
            }
            (_, RecordingAction::Fail(_)) => {
                self.active_region = None;
                RecordingState::Idle
            }
            _ => {
                return Err(AppError::InvalidStateTransition {
                    from: format!("{:?}", self.current),
                    action: format!("{:?}", action),
                });
            }
        };

        self.current = next_state;
        Ok(next_state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lifecycle_state_transitions() {
        let mut sm = StateMachine::new();
        assert_eq!(sm.state(), RecordingState::Idle);

        sm.transition(RecordingAction::TriggerCapture).unwrap();
        assert_eq!(sm.state(), RecordingState::SelectingRegion);

        let region = Rect::new(0, 0, 1920, 1080);
        sm.transition(RecordingAction::RegionSelected(region))
            .unwrap();
        assert_eq!(sm.state(), RecordingState::Recording);
        assert_eq!(sm.active_region(), Some(region));

        sm.transition(RecordingAction::Pause).unwrap();
        assert_eq!(sm.state(), RecordingState::Paused);

        sm.transition(RecordingAction::Resume).unwrap();
        assert_eq!(sm.state(), RecordingState::Recording);

        sm.transition(RecordingAction::Stop).unwrap();
        assert_eq!(sm.state(), RecordingState::Finalizing);

        sm.transition(RecordingAction::FinishedFinalizing).unwrap();
        assert_eq!(sm.state(), RecordingState::Idle);
        assert_eq!(sm.active_region(), None);
    }

    #[test]
    fn test_cancel_selection_returns_to_idle() {
        let mut sm = StateMachine::new();
        sm.transition(RecordingAction::TriggerCapture).unwrap();
        assert_eq!(sm.state(), RecordingState::SelectingRegion);

        sm.transition(RecordingAction::CancelSelection).unwrap();
        assert_eq!(sm.state(), RecordingState::Idle);
    }
}
