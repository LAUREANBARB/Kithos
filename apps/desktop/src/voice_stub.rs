use crate::api::ShareSource;
use livekit::prelude::{Room, TrackSid};
use livekit_capture::pump::RunningPump;

pub async fn publish_screen(
    _room: &Room,
    _source: ShareSource,
) -> Result<(RunningPump, TrackSid), String> {
    Err("screen sharing is not available on this platform yet".to_string())
}
