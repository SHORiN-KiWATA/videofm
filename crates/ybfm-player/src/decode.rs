//! 解码：把下载到的数据变成双声道的采样。

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::RegisterableAudioDecoder;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia_adapter_fdk_aac::AacDecoder;

use crate::layout::Kind;
use crate::shared::{CHANNELS, Shared};

/// 依次读出下载线程放进 [`Shared`] 的数据。
pub struct Source {
    pub shared: Arc<Shared>,
    pub turn: u64,
    pub chunk: io::Cursor<Vec<u8>>,
}

impl Read for Source {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            let count = self.chunk.read(out)?;
            if count > 0 || out.is_empty() {
                return Ok(count);
            }
            let mut state = self.shared.lock();
            loop {
                if state.turn != self.turn {
                    return Err(io::Error::other("已换歌"));
                }
                if let Some(chunk) = state.chunks.pop_front() {
                    self.chunk = io::Cursor::new(chunk);
                    self.shared.changed.notify_all();
                    break;
                }
                match &state.download {
                    Some(Ok(())) => return Ok(0),
                    Some(Err(e)) => return Err(io::Error::other(e.clone())),
                    None => state = self.shared.wait(state),
                }
            }
        }
    }
}

impl Seek for Source {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    samples: Vec<f32>,
}

/// 解码出的一小段。
pub struct Block<'a> {
    pub rate: u32,
    pub samples: &'a [f32],
}

impl Decoder {
    pub fn new(source: impl MediaSource + 'static, kind: Kind) -> Result<Self, String> {
        let mut hint = Hint::new();
        hint.with_extension(match kind {
            Kind::Mp4 => "m4a",
            Kind::Aac => "aac",
        });
        let stream = MediaSourceStream::new(Box::new(source), Default::default());
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                stream,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(describe)?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or("没有找到音轨")?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or("没有找到音轨")?;
        let options = AudioDecoderOptions::default();
        let decoder = match symphonia::default::get_codecs().make_audio_decoder(params, &options) {
            // Symphonia 不支持 HE-AAC
            Err(Error::Unsupported(_)) => AacDecoder::try_registry_new(params, &options),
            result => result,
        }
        .map_err(describe)?;
        Ok(Self {
            track: track.id,
            format,
            decoder,
            samples: Vec::new(),
        })
    }

    /// 解码下一段，结束时返回 `None`。
    pub fn next(&mut self) -> Result<Option<Block<'_>>, String> {
        let (rate, channels) = loop {
            let Some(packet) = self.format.next_packet().map_err(describe)? else {
                return Ok(None);
            };
            if packet.track_id != self.track {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(audio) => {
                    audio.copy_to_vec_interleaved(&mut self.samples);
                    break (audio.spec().rate(), audio.spec().channels().count());
                }
                // 个别数据损坏，跳过就好
                Err(Error::DecodeError(_)) => {}
                Err(e) => return Err(describe(e)),
            }
        };
        to_stereo(&mut self.samples, channels);
        Ok(Some(Block {
            rate,
            samples: &self.samples,
        }))
    }
}

fn to_stereo(samples: &mut Vec<f32>, channels: usize) {
    match channels {
        CHANNELS => {}
        1 => *samples = samples.iter().flat_map(|s| [*s; CHANNELS]).collect(),
        // 左、右、中置，其余是环绕和低音，减弱后混入
        _ => {
            *samples = samples
                .chunks_exact(channels)
                .flat_map(|f| {
                    let rest = f[2..].iter().sum::<f32>() * 0.5;
                    [(f[0] + rest) * 0.6, (f[1] + rest) * 0.6]
                })
                .collect();
        }
    }
}

fn describe(error: Error) -> String {
    match error {
        Error::IoError(e) => e.to_string(),
        Error::Unsupported(e) => format!("不支持的音频格式：{e}"),
        e => format!("音频解码失败：{e}"),
    }
}
