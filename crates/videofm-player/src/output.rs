//! 声音输出。Linux 上优先直接连接声音服务，其余交给 cpal。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, StreamConfig};

use crate::shared::{CHANNELS, Shared};

/// 每秒送多少次声音。
const PERIODS: u32 = 50;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Output {
    /// 系统默认设备。
    #[default]
    Default,
    /// 照常计时但不出声，供测试使用。
    Null,
}

/// 打开着的声音设备，丢弃时关闭。
pub enum Stream {
    #[cfg(target_os = "linux")]
    Pulse {
        _stream: crate::pulse::Stream,
    },
    Device {
        _stream: cpal::Stream,
    },
    Null {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    },
}

impl Output {
    pub fn open(self, rate: u32, shared: &Arc<Shared>) -> Result<Stream, String> {
        match self {
            Self::Default => {
                #[cfg(target_os = "linux")]
                if let Ok(_stream) = crate::pulse::open(rate, shared) {
                    return Ok(Stream::Pulse { _stream });
                }
                open_device(rate, shared)
                    .map_err(|e| format!("无法打开声音设备：{e}"))
                    .map(|_stream| Stream::Device { _stream })
            }
            Self::Null => Ok(open_null(rate, shared.clone())),
        }
    }
}

fn open_device(rate: u32, shared: &Arc<Shared>) -> Result<cpal::Stream, cpal::Error> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| cpal::Error::with_message(ErrorKind::DeviceNotAvailable, "未找到设备"))?;
    let config = StreamConfig {
        channels: CHANNELS as u16,
        sample_rate: rate,
        buffer_size: BufferSize::Fixed(rate / PERIODS),
    };
    let (source, errors) = (shared.clone(), shared.clone());
    let stream = device.build_output_stream(
        config,
        move |out: &mut [f32], _: &_| {
            source.lock().fill(out);
            source.changed.notify_all();
        },
        move |error: cpal::Error| {
            // 偶尔来不及送声音，会自己恢复
            if !matches!(
                error.kind(),
                ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
            ) {
                errors.lock().broken = true;
                errors.changed.notify_all();
            }
        },
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

fn open_null(rate: u32, shared: Arc<Shared>) -> Stream {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let thread = thread::spawn(move || {
        let mut out = vec![0.0; (rate / PERIODS) as usize * CHANNELS];
        let mut next = Instant::now();
        while !stopped.load(Ordering::Relaxed) {
            shared.lock().fill(&mut out);
            shared.changed.notify_all();
            next += Duration::from_secs(1) / PERIODS;
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    });
    Stream::Null {
        stop,
        thread: Some(thread),
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Self::Null { stop, thread } = self {
            stop.store(true, Ordering::Relaxed);
            if let Some(thread) = thread.take() {
                let _ = thread.join();
            }
        }
    }
}
