use livekit::prelude::Room;
use livekit_capture::pump::RunningPump;

pub async fn publish_screen(_room: &Room) -> Result<RunningPump, String> {
    Err("screen sharing is not available on this platform yet".to_string())
}
