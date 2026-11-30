//! Loudness of a bounce (EBU R128 integrated loudness, in LUFS), so versions can be compared at
//! the same loudness. Runs once per file in the background; any format the player plays.

use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Integrated loudness in LUFS, or None if the file can't be decoded or is silent.
pub fn measure(path: &Path, name_hint: &str) -> Option<f32> {
    let file = std::fs::File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = name_hint.rsplit('.').next() {
        hint.with_extension(&ext.to_lowercase());
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?;
    let mut format = probed.format;
    let track = format.default_track()?.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .ok()?;
    let rate = track.codec_params.sample_rate?;
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(2)
        .clamp(1, 8) as u32;
    let mut meter = ebur128::EbuR128::new(channels, rate, ebur128::Mode::I).ok()?;
    let mut buf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(_) => break, // end of file (or a broken tail: measure what we have)
        };
        if packet.track_id() != track.id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
            Err(_) => break,
        };
        if decoded.spec().channels.count() as u32 != channels {
            return None;
        }
        let b = buf
            .get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, *decoded.spec()));
        if (b.capacity() as u64) < decoded.capacity() as u64 * channels as u64 {
            *b = SampleBuffer::new(decoded.capacity() as u64, *decoded.spec());
        }
        b.copy_interleaved_ref(decoded);
        meter.add_frames_f32(b.samples()).ok()?;
    }
    let l = meter.loudness_global().ok()?;
    (l.is_finite() && l > -70.0).then_some(l as f32)
}

#[cfg(test)]
mod tests {
    /// EBU Tech 3341: a 1 kHz sine at -X dBFS in both channels measures -X LUFS.
    #[test]
    fn sine_wave_loudness() {
        let dir = std::env::temp_dir().join(format!("crate-lufs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sine.wav");
        let rate = 48000u32;
        let n = rate * 3;
        let amp = 10f32.powf(-20.0 / 20.0);
        let mut data = Vec::new();
        for i in 0..n {
            let s = ((i as f32 * 1000.0 * std::f32::consts::TAU / rate as f32).sin()
                * amp
                * 32767.0) as i16;
            data.extend_from_slice(&s.to_le_bytes());
            data.extend_from_slice(&s.to_le_bytes());
        }
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 4).to_le_bytes());
        w.extend_from_slice(&4u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data.len() as u32).to_le_bytes());
        w.extend_from_slice(&data);
        std::fs::write(&p, w).unwrap();
        let l = super::measure(&p, "sine.wav").expect("measured");
        assert!((l - -20.0).abs() < 0.2, "{l}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
