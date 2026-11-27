//! Audio output: beatmap music (any format the decoder supports) and tiny synthesised effect sounds,
//! so the game needs no sample files at all. If there is no audio device the game keeps working with
//! a wall-clock based timeline.

use rodio::{buffer::SamplesBuffer, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use std::fs::File;
use std::num::NonZero;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fx {
    Hit,
    Tick,
    Miss,
    Bonus,
    Fail,
    Click,
}

struct Sfx {
    hit: SamplesBuffer,
    tick: SamplesBuffer,
    miss: SamplesBuffer,
    bonus: SamplesBuffer,
    fail: SamplesBuffer,
}

pub struct Audio {
    sink: Option<MixerDeviceSink>,
    music: Option<Player>,
    /// Where in the file the current playback started (the decoder is pre-seeked).
    music_offset_ms: f64,
    /// Playback speed of the current music (the player reports output time, not source time).
    music_rate: f64,
    music_gain: f32,
    sfx: Option<Sfx>,
    pub master: f32,
    pub music_vol: f32,
    pub fx_vol: f32,
}

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.0 >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0
    }
}

fn synth(rate: u32, channels: u16, dur_s: f32, f: impl Fn(f32, &mut Lcg) -> f32) -> SamplesBuffer {
    let n = (rate as f32 * dur_s) as usize;
    let mut rng = Lcg(0x1234_5678);
    let mut data = Vec::with_capacity(n * channels as usize);
    for i in 0..n {
        let t = i as f32 / rate as f32;
        // 2 ms fade-in/out so the buffers never click
        let edge = (t / 0.002).min(1.0) * ((dur_s - t) / 0.002).clamp(0.0, 1.0);
        let v = (f(t, &mut rng) * edge).clamp(-1.0, 1.0);
        for _ in 0..channels {
            data.push(v);
        }
    }
    SamplesBuffer::new(
        NonZero::new(channels).unwrap_or(NonZero::new(2).unwrap()),
        NonZero::new(rate).unwrap_or(NonZero::new(44100).unwrap()),
        data,
    )
}

fn make_sfx(rate: u32, channels: u16) -> Sfx {
    use std::f32::consts::TAU;
    Sfx {
        hit: synth(rate, channels, 0.11, |t, r| {
            let env = (-t / 0.02).exp();
            let tone = (TAU * (700.0 + 700.0 * (-t / 0.015).exp()) * t).sin();
            let noise = r.next() * (-t / 0.006).exp();
            0.55 * (0.75 * tone * env + 0.35 * noise)
        }),
        tick: synth(rate, channels, 0.05, |t, _| 0.22 * (TAU * 2600.0 * t).sin() * (-t / 0.012).exp()),
        miss: synth(rate, channels, 0.25, |t, r| 0.5 * (TAU * 110.0 * t).sin() * (-t / 0.09).exp() + 0.1 * r.next() * (-t / 0.03).exp()),
        bonus: synth(rate, channels, 0.2, |t, _| 0.25 * ((TAU * 1760.0 * t).sin() + 0.4 * (TAU * 2637.0 * t).sin()) * (-t / 0.07).exp()),
        fail: synth(rate, channels, 0.7, |t, _| {
            let f = 420.0 * (-t / 0.35).exp() + 60.0;
            0.45 * (TAU * f * t).sin() * (1.0 - t / 0.7)
        }),
    }
}

impl Audio {
    pub fn new() -> Audio {
        let open = |frames: Option<u32>| -> Option<MixerDeviceSink> {
            let mut b = DeviceSinkBuilder::from_default_device().ok()?;
            if let Some(f) = frames {
                b = b.with_buffer_size(rodio::cpal::BufferSize::Fixed(f));
            }
            b.open_sink_or_fallback().ok()
        };
        // A small buffer keeps latency low; fall back to the driver default if it is refused.
        let frames: u32 = std::env::var("OSU_OFFLINE_AUDIO_BUFFER").ok().and_then(|v| v.parse().ok()).unwrap_or(1024);
        let mut sink = open(Some(frames)).or_else(|| open(None));
        let sfx = sink.as_mut().map(|s| {
            s.log_on_drop(false);
            make_sfx(s.config().sample_rate().get(), s.config().channel_count().get())
        });
        Audio { sink, music: None, music_offset_ms: 0.0, music_rate: 1.0, music_gain: 1.0, sfx, master: 0.6, music_vol: 0.8, fx_vol: 0.8 }
    }

    pub fn available(&self) -> bool {
        self.sink.is_some()
    }

    pub fn set_volumes(&mut self, master: f32, music: f32, fx: f32) {
        self.master = master;
        self.music_vol = music;
        self.fx_vol = fx;
        self.refresh_music_volume();
    }

    fn refresh_music_volume(&self) {
        if let Some(p) = &self.music {
            p.set_volume(self.master * self.music_vol * self.music_gain);
        }
    }

    /// Starts the beatmap music at `start_ms`. With `paused`, the audio is queued but silent until
    /// [`Audio::set_paused`]`(false)` — that lets the game start sound at an exact moment.
    pub fn play_music(&mut self, path: &Path, start_ms: f64, rate: f32, paused: bool, gain: f32, fade_in_ms: u64) -> Result<(), String> {
        self.stop_music();
        let Some(sink) = &self.sink else { return Err("no audio device".into()) };
        let file = File::open(path).map_err(|e| format!("cannot open audio: {e}"))?;
        let mut dec = Decoder::try_from(file).map_err(|e| format!("cannot decode audio: {e}"))?;
        let mut offset = 0.0;
        if start_ms > 1.0 {
            if dec.try_seek(Duration::from_secs_f64(start_ms / 1000.0)).is_ok() {
                offset = start_ms;
            }
        }
        let player = Player::connect_new(sink.mixer());
        if paused {
            player.pause();
        }
        self.music_gain = gain;
        player.set_volume(self.master * self.music_vol * gain);
        if (rate - 1.0).abs() > 1e-3 {
            player.set_speed(rate);
        }
        if fade_in_ms > 0 {
            player.append(dec.fade_in(Duration::from_millis(fade_in_ms)));
        } else {
            player.append(dec);
        }
        self.music = Some(player);
        self.music_offset_ms = offset;
        self.music_rate = rate as f64;
        Ok(())
    }

    pub fn stop_music(&mut self) {
        if let Some(p) = self.music.take() {
            p.stop();
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if let Some(p) = &self.music {
            if paused {
                p.pause();
            } else {
                p.play();
            }
        }
    }

    pub fn has_music(&self) -> bool {
        self.music.is_some()
    }

    /// Position in the audio file in milliseconds (source time: the player's output-time position
    /// multiplied by the playback speed).
    pub fn music_pos_ms(&self) -> Option<f64> {
        self.music.as_ref().map(|p| self.music_offset_ms + p.get_pos().as_secs_f64() * 1000.0 * self.music_rate)
    }

    pub fn music_ended(&self) -> bool {
        self.music.as_ref().map(|p| p.empty()).unwrap_or(false)
    }

    pub fn fx(&self, which: Fx, gain: f32) {
        let (Some(sink), Some(sfx)) = (&self.sink, &self.sfx) else { return };
        let (buf, base) = match which {
            Fx::Hit => (&sfx.hit, 1.0),
            Fx::Tick => (&sfx.tick, 0.8),
            Fx::Miss => (&sfx.miss, 0.9),
            Fx::Bonus => (&sfx.bonus, 0.8),
            Fx::Fail => (&sfx.fail, 1.0),
            Fx::Click => (&sfx.tick, 0.5),
        };
        let v = self.master * self.fx_vol * base * gain;
        if v > 0.001 {
            sink.mixer().add(buf.clone().amplify(v));
        }
    }
}
