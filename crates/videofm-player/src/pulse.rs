//! 直接连接 PulseAudio 或 PipeWire。
//!
//! 不经过 cpal，是因为它会固定在某个声卡上，切换系统默认声卡时声音不会跟过去。

use std::ffi::CStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use futures::executor::block_on;
use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{
    ChannelMap, ChannelVolume, PlaybackStreamParams, Prop, Props, SampleFormat, SampleSpec,
};
use pulseaudio::{AsPlaybackSource, Client, PlaybackStream};

use crate::shared::{CHANNELS, Shared};

const NAME: &CStr = c"听视频不啦";
/// 服务没有响应时最多等多久。
const TIMEOUT: Duration = Duration::from_secs(2);
const SAMPLE: usize = size_of::<f32>();

pub struct Stream {
    stream: Option<PlaybackStream>,
    _client: Client,
    closing: Arc<AtomicBool>,
}

pub fn open(rate: u32, shared: &Arc<Shared>) -> Result<Stream, String> {
    let (sender, result) = channel();
    let (abandoned, source) = (Arc::new(AtomicBool::new(false)), shared.clone());
    let given_up = abandoned.clone();
    thread::spawn(move || {
        let result = connect(rate, source, given_up);
        let _ = sender.send(result);
    });
    let (client, stream) = result.recv_timeout(TIMEOUT).unwrap_or_else(|_| {
        abandoned.store(true, Ordering::Relaxed);
        Err("声音服务没有响应".into())
    })?;

    let closing = Arc::new(AtomicBool::new(false));
    let (ended, closed, shared) = (stream.clone(), closing.clone(), shared.clone());
    thread::spawn(move || {
        // 声音服务退出，或者我们自己关闭时才会返回
        let end = {
            let wait = async move { ended.source_eof().await };
            block_on(wait)
        };
        if end.is_err() && !closed.load(Ordering::Relaxed) {
            shared.lock().broken = true;
            shared.changed.notify_all();
        }
    });
    Ok(Stream {
        stream: Some(stream),
        _client: client,
        closing,
    })
}

fn connect(
    rate: u32,
    shared: Arc<Shared>,
    abandoned: Arc<AtomicBool>,
) -> Result<(Client, PlaybackStream), String> {
    let client = Client::from_env(NAME).map_err(|e| e.to_string())?;
    let mut props = Props::new();
    props.set(Prop::MediaName, NAME);
    props.set(Prop::MediaRole, c"music");
    let params = PlaybackStreamParams {
        sample_spec: SampleSpec {
            format: SampleFormat::Float32Le,
            channels: CHANNELS as u8,
            sample_rate: rate,
        },
        channel_map: ChannelMap::stereo(),
        cvolume: Some(ChannelVolume::norm(CHANNELS as u8)),
        buffer_attr: BufferAttr {
            // 约 100 毫秒
            target_length: rate / 10 * (CHANNELS * SAMPLE) as u32,
            ..Default::default()
        },
        flags: StreamFlags {
            adjust_latency: true,
            ..Default::default()
        },
        props,
        ..Default::default()
    };
    let mut samples = Vec::new();
    let source = move |out: &mut [u8]| {
        samples.resize(out.len() / SAMPLE, 0.0);
        if abandoned.load(Ordering::Relaxed) {
            samples.fill(0.0);
        } else {
            shared.lock().fill(&mut samples);
            shared.changed.notify_all();
        }
        for (out, sample) in out.as_chunks_mut::<SAMPLE>().0.iter_mut().zip(&samples) {
            *out = sample.to_le_bytes();
        }
        samples.len() * SAMPLE
    };
    let stream = block_on(client.create_playback_stream(params, source.as_playback_source()))
        .map_err(|e| e.to_string())?;
    Ok((client, stream))
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        if let Some(stream) = self.stream.take() {
            let (sender, done) = channel();
            thread::spawn(move || {
                let _ = block_on(stream.delete());
                let _ = sender.send(());
            });
            let _ = done.recv_timeout(Duration::from_millis(300));
        }
    }
}
