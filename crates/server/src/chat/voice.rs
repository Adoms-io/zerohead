//! Thin re-export of the shared install-level voice service (`crate::voice`).

pub(crate) use crate::voice::{MAX_VOICE_BYTES, VoiceError, check_voice_bounds, transcribe_audio};
