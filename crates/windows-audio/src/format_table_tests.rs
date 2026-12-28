//! Format table (WP6): every conversion between a device's format and the
//! engine's interleaved float32 must keep each channel on its own channel.
//!
//! Each channel carries its own recognisable value, so a swap, a drop or a
//! smear shows as a number in the wrong place instead of passing as "audio
//! came out". Mutation M4 (swap two channels in `widen_float32_frames`) must
//! fail this module.

use super::*;

/// A value that identifies the channel (`channel`) and the frame (`frame`).
fn marker(channel: usize, frame: usize) -> f32 {
    0.01 * (channel as f32 + 1.0) + 0.0005 * frame as f32
}

fn bytes_of(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_ne_bytes()).collect()
}

fn samples_of(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

#[test]
fn widening_keeps_every_source_channel_in_place_and_silences_the_rest() {
    // Source of 1, 2 and 6 channels into devices of 2 to 32 channels.
    let mut rows = 0;
    for source_channels in [1_usize, 2, 6] {
        for device_channels in [2_usize, 6, 8, 32] {
            if source_channels > device_channels {
                continue;
            }
            let frames = 5;
            let mut source = Vec::new();
            for frame in 0..frames {
                for channel in 0..source_channels {
                    source.push(marker(channel, frame));
                }
            }
            let mut destination = vec![0xAB_u8; frames * device_channels * 4];
            widen_float32_frames(
                &bytes_of(&source),
                source_channels * 4,
                &mut destination,
                device_channels * 4,
            )
            .unwrap();
            let heard = samples_of(&destination);
            for frame in 0..frames {
                for channel in 0..device_channels {
                    let expected = if channel < source_channels {
                        marker(channel, frame)
                    } else {
                        0.0
                    };
                    assert_eq!(
                        heard[frame * device_channels + channel],
                        expected,
                        "{source_channels} -> {device_channels} channels, frame {frame}, channel {channel}"
                    );
                }
            }
            rows += 1;
        }
    }
    assert_eq!(rows, 11);
}

#[test]
fn widening_refuses_a_source_wider_than_the_device() {
    let mut destination = [0_u8; 64];
    assert!(widen_float32_frames(&[0; 32], 16, &mut destination, 8).is_err());
}

#[test]
fn integer_loopback_samples_keep_left_and_right_apart() {
    // 16-bit stereo in the front of the buffer, expanded in place to float32.
    let frames = 6;
    let mut buffer = vec![0_u8; frames * 8];
    let left: Vec<i16> = (0..frames).map(|f| 1_000 + 100 * f as i16).collect();
    let right: Vec<i16> = (0..frames).map(|f| -2_000 - 50 * f as i16).collect();
    for frame in 0..frames {
        buffer[frame * 4..frame * 4 + 2].copy_from_slice(&left[frame].to_le_bytes());
        buffer[frame * 4 + 2..frame * 4 + 4].copy_from_slice(&right[frame].to_le_bytes());
    }
    let written = expand_pcm16_stereo_to_float32(&mut buffer, frames).unwrap();
    assert_eq!(written, frames * 8);
    let heard = samples_of(&buffer[..written]);
    for frame in 0..frames {
        let l = f32::from(left[frame]) / f32::from(i16::MAX);
        let r = f32::from(right[frame]) / f32::from(i16::MAX);
        assert_eq!(heard[frame * 2], l, "left at frame {frame}");
        assert_eq!(heard[frame * 2 + 1], r, "right at frame {frame}");
    }
}

#[test]
fn every_rate_pair_keeps_each_channel_its_own() {
    // Channel 0 rises, channel 1 falls, channel 2 is a constant: after any
    // rate change each output channel must still follow its own shape. Linear
    // interpolation keeps a ramp a ramp and a constant a constant.
    let rates = [8_000_u32, 16_000, 44_100, 48_000, 96_000, 192_000];
    let mut pairs = 0;
    for &from in &rates {
        for &to in &rates {
            let channels = 3;
            let mut resampler = InterleavedStreamingResampler::new(channels, 4_096, from, to)
                .unwrap_or_else(|e| panic!("{from} -> {to}: {e:?}"));
            let frames = 400;
            let mut input = Vec::new();
            for frame in 0..frames {
                input.push(frame as f32 * 0.001);
                input.push(1.0 - frame as f32 * 0.001);
                input.push(0.25);
            }
            resampler.push(&input).unwrap();
            let available = resampler.available_output_frames().min(256);
            assert!(available > 8, "{from} -> {to}: only {available} frames");
            let mut output = vec![0.0_f32; available * channels];
            let produced = resampler.pop_into(&mut output).unwrap();
            assert!(produced > 8, "{from} -> {to}: produced {produced}");
            let heard: Vec<&[f32]> = output.chunks_exact(channels).take(produced).collect();
            for pair in heard.windows(2) {
                assert!(
                    pair[1][0] >= pair[0][0],
                    "{from} -> {to}: channel 0 must keep rising"
                );
                assert!(
                    pair[1][1] <= pair[0][1],
                    "{from} -> {to}: channel 1 must keep falling"
                );
            }
            for (frame, values) in heard.iter().enumerate() {
                assert!(
                    (values[2] - 0.25).abs() < 1e-6,
                    "{from} -> {to}: channel 2 changed at frame {frame}: {}",
                    values[2]
                );
                assert!(
                    (values[0] + values[1] - 1.0).abs() < 1e-3,
                    "{from} -> {to}: channels 0 and 1 are mixed at frame {frame}: {values:?}"
                );
            }
            pairs += 1;
        }
    }
    assert_eq!(pairs, 36);
}
