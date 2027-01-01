//! 频谱：把一小段声音分成若干频段，算出每段的音量。

use std::cell::RefCell;
use std::f32::consts::TAU;

use realfft::RealFftPlanner;

pub const BANDS: usize = 16;
/// 每次分析多少帧。
pub const WINDOW: usize = 2048;

const LOWEST: f32 = 60.0;
const HIGHEST: f32 = 14000.0;
/// 低于这个音量算没有声音。
const FLOOR_DB: f32 = -60.0;

thread_local! {
    static PLANNER: RefCell<RealFftPlanner<f32>> = RefCell::new(RealFftPlanner::new());
}

/// 首尾两段是低于 `LOWEST` 和高于 `HIGHEST` 的部分，中间按音高均分。
fn band(hz: f32) -> usize {
    if hz < LOWEST {
        return 0;
    }
    let steps = (BANDS - 2) as f32;
    let place = (hz / LOWEST).ln() / (HIGHEST / LOWEST).ln() * steps;
    (1 + place as usize).min(BANDS - 1)
}

pub fn analyze(samples: &[f32], rate: u32) -> [f32; BANDS] {
    let mut levels = [0.0; BANDS];
    if samples.len() < WINDOW {
        return levels;
    }
    let fft = PLANNER.with_borrow_mut(|p| p.plan_fft_forward(WINDOW));
    let mut input = fft.make_input_vec();
    for (i, (x, sample)) in input.iter_mut().zip(samples).enumerate() {
        *x = sample * (0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos());
    }
    let mut output = fft.make_output_vec();
    if fft.process(&mut input, &mut output).is_err() {
        return levels;
    }
    for (i, value) in output.iter().enumerate().skip(1) {
        let hz = i as f32 * rate as f32 / WINDOW as f32;
        levels[band(hz)] += value.norm_sqr();
    }
    // 单边频谱要乘 2，窗函数的平均能量是 3/8
    let scale = 2.0 / (0.375 * (WINDOW * WINDOW) as f32);
    for level in &mut levels {
        let db = 10.0 * (*level * scale).log10();
        *level = (1.0 - db / FLOOR_DB).clamp(0.0, 1.0);
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: u32) -> [f32; BANDS] {
        let samples: Vec<f32> = (0..WINDOW)
            .map(|i| 0.5 * (TAU * hz * i as f32 / rate as f32).sin())
            .collect();
        analyze(&samples, rate)
    }

    #[test]
    fn peak_follows_the_pitch() {
        for rate in [22050, 44100, 48000, 96000] {
            for hz in [100.0, 1000.0, 8000.0] {
                let levels = tone(hz, rate);
                let peak = (0..BANDS)
                    .max_by(|a, b| levels[*a].total_cmp(&levels[*b]))
                    .unwrap();
                // 采样率很高时低频分不细，可能落到相邻的一段
                assert!(peak.abs_diff(band(hz)) <= 1, "{rate} {hz} {levels:?}");
                // 0.5 的正弦波是 -9 dB
                assert!((levels[peak] - 0.85).abs() < 0.05, "{levels:?}");
            }
        }
    }

    #[test]
    fn silence_is_empty() {
        assert_eq!(analyze(&[0.0; WINDOW], 48000), [0.0; BANDS]);
        assert_eq!(analyze(&[], 48000), [0.0; BANDS]);
    }
}
