use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSink;
use livekit::options::{TrackPublishOptions, VideoCodec, VideoEncoding};
use crate::api::ShareSource;
use livekit::prelude::*;
use livekit::webrtc::video_frame::{BoxVideoFrame, I420Buffer, VideoFrame, VideoRotation};
use livekit_capture::error::SourceError;
use livekit_capture::pixel::{PixelVideoPump, PixelVideoSource};
use livekit_capture::primitive::VideoResolution;
use livekit_capture::pump::{PumpStop, RunningPump};

struct ScreenCapture {
    _session: ashpd::desktop::Session<Screencast>,
    _remote: std::os::fd::OwnedFd,
    pipeline: gst::Pipeline,
    sink: AppSink,
    resolution: VideoResolution,
}

impl ScreenCapture {
    async fn open(source: ShareSource) -> Result<Self, String> {
        gst::init().map_err(|e| format!("initialising GStreamer: {e}"))?;

        let screencast = Screencast::new()
            .await
            .map_err(|e| format!("connecting to the portal: {e}"))?;
        let session = screencast
            .create_session(Default::default())
            .await
            .map_err(|e| format!("creating a screencast session: {e}"))?;

        screencast
            .select_sources(
                &session,
                SelectSourcesOptions::default()
                    .set_sources(match source {
                        ShareSource::Screen => SourceType::MONITOR,
                        ShareSource::Window => SourceType::WINDOW,
                    })
                    .set_multiple(false)
                    .set_cursor_mode(CursorMode::EMBEDDED),
            )
            .await
            .map_err(|e| format!("selecting a monitor: {e}"))?;

        let streams = screencast
            .start(&session, None, StartCastOptions::default())
            .await
            .map_err(|e| format!("starting the screencast: {e}"))?
            .response()
            .map_err(|e| format!("reading the portal response: {e}"))?;

        let stream = streams
            .streams()
            .first()
            .ok_or("the portal returned no stream")?;
        let node_id = stream.pipe_wire_node_id();
        let (width, height) = stream.size().unwrap_or((1920, 1080));

        let remote = screencast
            .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
            .await
            .map_err(|e| format!("opening the PipeWire remote: {e}"))?;

        let src = gst::ElementFactory::make("pipewiresrc")
            .property("fd", std::os::fd::AsRawFd::as_raw_fd(&remote))
            .property("path", node_id.to_string())
            .build()
            .map_err(|e| format!("creating pipewiresrc: {e}"))?;
        let convert = gst::ElementFactory::make("videoconvert")
            .build()
            .map_err(|e| format!("creating videoconvert: {e}"))?;
        let caps = gst::Caps::builder("video/x-raw").field("format", "I420").build();
        let capsfilter = gst::ElementFactory::make("capsfilter")
            .property("caps", &caps)
            .build()
            .map_err(|e| format!("creating capsfilter: {e}"))?;
        let sink = gstreamer_app::AppSink::builder()
            .sync(false)
            .max_buffers(2)
            .drop(true)
            .build();
        let sink_element = sink.clone().upcast::<gst::Element>();

        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many([&src, &convert, &capsfilter, &sink_element])
            .map_err(|e| format!("assembling the pipeline: {e}"))?;
        gst::Element::link_many([&src, &convert, &capsfilter, &sink_element])
            .map_err(|e| format!("linking the capture pipeline: {e}"))?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| format!("starting the capture pipeline: {e}"))?;

        Ok(Self {
            _session: session,
            _remote: remote,
            pipeline,
            sink,
            resolution: VideoResolution { width: width as u32, height: height as u32 },
        })
    }
}

impl PixelVideoSource for ScreenCapture {
    fn resolution(&self) -> VideoResolution {
        self.resolution
    }

    fn next_frame(&mut self, stop: &PumpStop) -> Result<Option<BoxVideoFrame>, SourceError> {
        while !stop.is_stopped() {
            let Some(sample) = self.sink.try_pull_sample(gst::ClockTime::from_mseconds(100)) else {
                continue;
            };
            let Some(buffer) = sample.buffer() else {
                continue;
            };
            let caps = sample
                .caps()
                .ok_or_else(|| SourceError::new(std::io::Error::other("sample has no caps")))?;
            let mapped = buffer
                .map_readable()
                .map_err(|_| SourceError::new(std::io::Error::other("buffer not readable")))?;

            let frame_info = gstreamer_video::VideoInfo::from_caps(caps)
                .map_err(|_| SourceError::new(std::io::Error::other("unparsable caps")))?;

            let (width, height) = (frame_info.width(), frame_info.height());
            let mut i420 = I420Buffer::new(width, height);
            let (stride_y, stride_u, stride_v) = i420.strides();
            let (dst_y, dst_u, dst_v) = i420.data_mut();

            let copy_plane = |plane: usize, dst: &mut [u8], dst_stride: u32| -> bool {
                let src_stride = frame_info.stride()[plane] as usize;
                let rows = frame_info.height() as usize / if plane == 0 { 1 } else { 2 };
                for row in 0..rows {
                    let src_start = frame_info.offset()[plane] + row * src_stride;
                    let dst_start = row * dst_stride as usize;
                    let len = dst_stride as usize;
                    if src_start + len > mapped.size() || dst_start + len > dst.len() {
                        return false;
                    }
                    dst[dst_start..dst_start + len]
                        .copy_from_slice(&mapped[src_start..src_start + len]);
                }
                true
            };

            let copied = copy_plane(0, dst_y, stride_y)
                && copy_plane(1, dst_u, stride_u)
                && copy_plane(2, dst_v, stride_v);
            if !copied {
                return Err(SourceError::new(std::io::Error::other(
                    "capture buffer does not match the negotiated frame geometry",
                )));
            }

            return Ok(Some(VideoFrame {
                rotation: VideoRotation::VideoRotation0,
                timestamp_us: 0,
                frame_metadata: None,
                buffer: Box::new(i420),
            }));
        }
        Ok(None)
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

pub async fn publish_screen(room: &Room, source: ShareSource) -> Result<(RunningPump, TrackSid), String> {
    let capture = ScreenCapture::open(source).await?;
    let pump = PixelVideoPump::new(capture);
    let track = LocalVideoTrack::create_video_track("screen", pump.rtc_source());

    let publication = room
        .local_participant()
        .publish_track(
            LocalTrack::Video(track),
            TrackPublishOptions {
                source: TrackSource::Screenshare,
                video_codec: VideoCodec::H264,
                simulcast: true,
                video_encoding: Some(VideoEncoding { max_bitrate: 6_000_000, max_framerate: 60.0 }),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| format!("publishing the screen track: {e}"))?;

    let sid = publication.sid();
    let running = pump.spawn().map_err(|e| format!("spawning the frame pump: {e}"))?;
    Ok((running, sid))
}
