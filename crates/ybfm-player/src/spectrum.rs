//! 频谱：在 mpv 里把声音分成若干频段，读每段的音量。声音本身不改动，只有多声道会并成立体声。

use std::fmt::Write;

use serde_json::Value;

pub const BANDS: usize = 16;
pub const LABEL: &str = "viz";

const LOWEST: f32 = 60.0;
const HIGHEST: f32 = 14000.0;
/// 每段多少个采样，48 kHz 下约每秒 30 次。
const WINDOW: u32 = 1600;
/// 采样率低于这个值就装不下最高的频段，要先转换。
const LOWEST_RATE: u64 = 32000;
/// 低于这个音量算没有声音。
const FLOOR_DB: f32 = -60.0;

/// `rate` 是正在播放的声音的采样率，不知道时按常见的处理。
pub fn filter(rate: Option<u64>) -> String {
    let convert = if rate.is_some_and(|r| r < LOWEST_RATE) {
        "aresample=48000,"
    } else {
        ""
    };
    let steps = BANDS - 2;
    let splits: Vec<String> = (0..=steps)
        .map(|i| {
            format!(
                "{:.0}",
                LOWEST * (HIGHEST / LOWEST).powf(i as f32 / steps as f32)
            )
        })
        .collect();
    let pads = (0..BANDS).fold(String::new(), |mut s, i| {
        let _ = write!(s, "[b{i}]");
        s
    });
    format!(
        "@{LABEL}:lavfi=[{convert}aformat=channel_layouts=stereo,asplit=2[o][s];\
         [s]pan=mono|c0=0.5*c0+0.5*c1,acrossover=split={}:order=4th{pads};\
         [o]{pads}amerge=inputs={},asetnsamples=n={WINDOW}:p=0,\
         astats=metadata=1:reset=1:measure_perchannel=RMS_level:measure_overall=none,\
         pan=stereo|c0=c0|c1=c1]",
        splits.join(" "),
        BANDS + 1,
    )
}

/// 每个频段 0 到 1。还没有数据时返回 `None`。
pub fn parse(metadata: &Value) -> Option<[f32; BANDS]> {
    let mut levels = [0.0; BANDS];
    for (i, level) in levels.iter_mut().enumerate() {
        // 前两个声道是原声
        let text = metadata
            .get(format!("lavfi.astats.{}.RMS_level", i + 3))?
            .as_str()?;
        let db: f32 = text.parse().unwrap_or(f32::NEG_INFINITY);
        *level = if db.is_nan() {
            0.0
        } else {
            (1.0 - db / FLOOR_DB).clamp(0.0, 1.0)
        };
    }
    Some(levels)
}
