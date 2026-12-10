use crossbeam_channel::{bounded, Receiver, Sender};
use glam::Vec3;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use crate::scene::Entity;
use crate::tools::{compute_portal_transform, find_portal_by_uid};

pub const AUDIO_SAMPLE_RATE: u32 = 44_100;
pub const VIDEO_AUDIO_MAX_DIST: f32 = 50.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundEvent {
    UiClick,
    Create,
    CutSlice,
    Delete,
    Success,
    ErrorCancel,
    DoorSwing,
    DoorSlide,
    Undo,
    Redo,
    ConflictWarn,
}

#[derive(Clone, Copy)]
struct OnePoleLowpass {
    y: f32,
    alpha: f32,
}

impl OnePoleLowpass {
    fn new(cutoff_hz: f32) -> Self {
        let dt = 1.0 / AUDIO_SAMPLE_RATE as f32;
        let rc = 1.0 / (std::f32::consts::TAU * cutoff_hz.max(20.0));
        let alpha = dt / (rc + dt);
        Self { y: 0.0, alpha }
    }

    #[inline]
    fn set_cutoff(&mut self, cutoff_hz: f32) {
        let dt = 1.0 / AUDIO_SAMPLE_RATE as f32;
        let rc = 1.0 / (std::f32::consts::TAU * cutoff_hz.max(20.0));
        self.alpha = dt / (rc + dt);
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        self.y += self.alpha * (x - self.y);
        self.y
    }
}

struct Xorshift64 {
    state: u64,
}

impl Xorshift64 {
    fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
        }
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    /// Возвращает значение в диапазоне [-1.0, 1.0]
    #[inline]
    fn next_bipolar(&mut self) -> f32 {
        let v = (self.next_u64() >> 40) as f32 / ((1u32 << 24) as f32);
        v * 2.0 - 1.0
    }
}

#[inline]
fn soft_tri(phase: f32) -> f32 {
    let p = phase.fract();
    let tri = 4.0 * (p - 0.5).abs() - 1.0;
    let sine = (phase * std::f32::consts::TAU).sin();
    sine * 0.72 + tri * 0.28
}

#[inline]
fn env_fade(t: f32, dur: f32, attack: f32, release: f32) -> f32 {
    if t < 0.0 || t >= dur {
        return 0.0;
    }
    let att = if attack > 1e-6 && t < attack {
        let u = (t / attack).clamp(0.0, 1.0);
        0.5 - 0.5 * (u * std::f32::consts::PI).cos()
    } else {
        1.0
    };
    let rem = dur - t;
    let rel = if release > 1e-6 && rem < release {
        let u = (rem / release).clamp(0.0, 1.0);
        0.5 - 0.5 * (u * std::f32::consts::PI).cos()
    } else {
        1.0
    };
    att * rel
}

/// Нормализует все синтезированные звуки к единой комфортной громкости (RMS + soft peak cap),
/// а также гарантирует плавное зануление краёв без щелчков.
fn normalize_audio_buffer(samples: &mut [f32], target_rms: f32, max_peak: f32) {
    if samples.is_empty() {
        return;
    }

    // Гарантированные fade-in/out на краях (минимум 2 мс)
    let edge = ((AUDIO_SAMPLE_RATE as f32 * 0.0025) as usize).min(samples.len() / 4);
    for i in 0..edge {
        let w = i as f32 / edge.max(1) as f32;
        samples[i] *= w;
        let ri = samples.len() - 1 - i;
        samples[ri] *= w;
    }

    // Проход 1: приводим к целевому RMS и мягко сглаживаем пики транзиентов (soft knee)
    let calc_active_rms = |buf: &[f32]| -> (f32, f32, usize) {
        let mut sum_sq = 0.0f32;
        let mut cnt = 0usize;
        let mut pk = 0.0f32;
        for &s in buf {
            let a = s.abs();
            if a > pk {
                pk = a;
            }
            if a > 0.002 {
                sum_sq += s * s;
                cnt += 1;
            }
        }
        let rms = if cnt > 0 { (sum_sq / cnt as f32).sqrt() } else { 0.0 };
        (rms, pk, cnt)
    };

    let (rms1, pk1, cnt1) = calc_active_rms(samples);
    if cnt1 == 0 || pk1 < 1e-6 {
        return;
    }
    let gain1 = target_rms / rms1.max(1e-5);
    let soft_ceil = max_peak * 0.92;
    for s in samples.iter_mut() {
        let x = *s * gain1;
        *s = if x.abs() > soft_ceil {
            soft_ceil * (x / soft_ceil).tanh()
        } else {
            x
        };
    }

    // Проход 2: точная финальная подгонка RMS под единую громкость с жёстким потолком max_peak
    let (rms2, pk2, _) = calc_active_rms(samples);
    if rms2 > 1e-5 && pk2 > 1e-6 {
        let mut gain2 = target_rms / rms2;
        if pk2 * gain2 > max_peak {
            gain2 = max_peak / pk2;
        }
        for s in samples.iter_mut() {
            *s *= gain2;
        }
    }
}

/// Синтезирует моно-буфер сэмплов (44.1 кГц) для указанного события.
/// Каждый вызов с разными `seed` даёт узнаваемо единый характер с лёгкой органичной вариацией.
pub fn synthesize_sound(event: SoundEvent, seed: u64) -> Vec<f32> {
    let mut rng = Xorshift64::new(seed);
    let sr = AUDIO_SAMPLE_RATE as f32;

    // Небольшая вариация высоты тона (±3%) и времени (±4%) для живого отклика
    let pitch_mul = 1.0 + rng.next_bipolar() * 0.032;
    let dur_mul = 1.0 + rng.next_bipolar() * 0.04;

    let mut out = match event {
        SoundEvent::UiClick => {
            // Глухой мягкий тактильный щелчок (без звона)
            let dur = 0.034 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut phase = 0.0f32;
            let mut lp_noise = OnePoleLowpass::new(720.0 * pitch_mul);
            let mut lp_body = OnePoleLowpass::new(420.0);

            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);
                let freq = (165.0 - 95.0 * u.powf(0.55)) * pitch_mul;
                phase += freq / sr;

                let body_env = (-t * 145.0).exp() * env_fade(t, dur, 0.0015, 0.008);
                let body = lp_body.process((phase * std::f32::consts::TAU).sin() * body_env);

                let click_env = (-t * 280.0).exp() * env_fade(t, dur, 0.001, 0.006);
                let thump_noise = lp_noise.process(rng.next_bipolar()) * click_env * 0.55;

                buf.push(body * 0.85 + thump_noise);
            }
            buf
        }

        SoundEvent::Create => {
            // Насыщенная материализация блока: тёплый телесный импульс + многогармонический восходящий интервал (на повышение)
            let dur = 0.185 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph_body = 0.0f32;
            let mut ph1a = 0.0f32;
            let mut ph1b = 0.0f32;
            let mut ph2a = 0.0f32;
            let mut ph2b = 0.0f32;
            let mut ph3 = 0.0f32;
            let mut lp = OnePoleLowpass::new(3400.0);

            let f1 = 329.63 * pitch_mul; // E4
            let f2 = 493.88 * pitch_mul; // B4 (квинта вверх)
            let f3 = 739.99 * pitch_mul; // F#5 (добавочная квинта/девятка для кристального блеска)
            let split1 = 0.048 * dur_mul;
            let split2 = 0.092 * dur_mul;

            let rich_tone = |ph: f32, bright: f32| -> f32 {
                let w = ph * std::f32::consts::TAU;
                w.sin()
                    + (2.0 * w).sin() * (0.34 * bright)
                    + (3.0 * w).sin() * (0.16 * bright)
                    + (4.0 * w).sin() * (0.08 * bright * bright)
                    + (5.0 * w).sin() * (0.04 * bright * bright)
            };

            for i in 0..len {
                let t = i as f32 / sr;

                // Слой 1: мягкий низкочастотный импульс постановки массы
                let body_freq = (168.0 - 58.0 * (t / 0.05).min(1.0)) * pitch_mul;
                ph_body += body_freq / sr;
                let e_body = (-t * 58.0).exp() * env_fade(t, 0.065, 0.002, 0.025);
                let s_body = (ph_body * std::f32::consts::TAU).sin() * e_body * 0.42;

                // Слой 2: первая нота с лёгким хорусом и затухающими гармониками
                let e1 = env_fade(t, split1 + 0.065, 0.004, 0.04) * (-t * 15.0).exp();
                let bright1 = (-t * 14.0).exp();
                ph1a += (f1 * 0.997) / sr;
                ph1b += (f1 * 1.003) / sr;
                let s1 = (rich_tone(ph1a, bright1) + rich_tone(ph1b, bright1)) * 0.5 * e1;

                // Слой 3: восходящая нота (B4) с богатым тембром
                let t2 = t - split1;
                let s2 = if t2 >= 0.0 {
                    let e2 = env_fade(t2, dur - split1, 0.004, 0.065) * (-t2 * 11.5).exp();
                    let bright2 = (-t2 * 10.0).exp();
                    ph2a += (f2 * 0.9975) / sr;
                    ph2b += (f2 * 1.0025) / sr;
                    (rich_tone(ph2a, bright2) + rich_tone(ph2b, bright2)) * 0.5 * e2
                } else {
                    0.0
                };

                // Слой 4: лёгкий верхний кристальный обертон
                let t3 = t - split2;
                let s3 = if t3 >= 0.0 {
                    let e3 = env_fade(t3, dur - split2, 0.006, 0.065) * (-t3 * 14.0).exp();
                    ph3 += f3 / sr;
                    ((ph3 * std::f32::consts::TAU).sin() + 0.25 * (ph3 * 2.0 * std::f32::consts::TAU).sin()) * e3 * 0.36
                } else {
                    0.0
                };

                let u = (t / dur).clamp(0.0, 1.0);
                lp.set_cutoff(3600.0 - 1100.0 * u);
                buf.push(lp.process(s_body + s1 * 0.72 + s2 * 0.95 + s3));
            }
            buf
        }

        SoundEvent::CutSlice => {
            // Сочный многослойный срез: FM-гармонический свип + сплит-импульс + фильтрованный воздух
            let dur = 0.135 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph_car = 0.0f32;
            let mut ph_mod = 0.0f32;
            let mut ph_split = 0.0f32;
            let mut lp_tone = OnePoleLowpass::new(3200.0);
            let mut lp_air = OnePoleLowpass::new(2200.0);
            let mut hp_prev = 0.0f32;

            let split_time = 0.022 * dur_mul;

            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);

                // Слой 1: гармонически богатый FM-синтез лезвия (6 гармоник с затуханием фильтра)
                let freq = (980.0 - 720.0 * u.powf(0.58)) * pitch_mul;
                ph_car += freq / sr;
                ph_mod += (freq * 1.5) / sr;
                let fm_idx = 1.65 * (-t * 26.0).exp();
                let w = ph_car * std::f32::consts::TAU + fm_idx * (ph_mod * std::f32::consts::TAU).sin();
                let harmonic_wave = w.sin() * 0.58
                    + (2.0 * w).sin() * 0.28
                    + (3.0 * w).sin() * 0.16
                    + (4.0 * w).sin() * 0.09
                    + (5.0 * w).sin() * 0.05;
                lp_tone.set_cutoff((3400.0 - 2750.0 * u.powf(0.7)) * pitch_mul);
                let env_tone = env_fade(t, dur, 0.002, 0.04) * (-t * 20.0).exp();
                let s_blade = lp_tone.process(harmonic_wave * env_tone);

                // Слой 2: чёткий импульс разделения (transient click/snap в момент разреза)
                let ts = t - split_time;
                let s_split = if ts >= 0.0 && ts < 0.045 {
                    let us = ts / 0.045;
                    ph_split += ((1150.0 - 820.0 * us) * pitch_mul) / sr;
                    let es = (-ts * 95.0).exp() * env_fade(ts, 0.045, 0.001, 0.012);
                    ((ph_split * std::f32::consts::TAU).sin() + 0.4 * (ph_split * 2.0 * std::f32::consts::TAU).sin()) * es * 0.42
                } else {
                    0.0
                };

                // Слой 3: воздушный поток лезвия
                lp_air.set_cutoff((2400.0 - 1750.0 * u) * pitch_mul);
                let raw_n = rng.next_bipolar();
                let hp = raw_n - hp_prev * 0.82;
                hp_prev = raw_n;
                let air_env = env_fade(t, dur * 0.78, 0.002, 0.03) * (-t * 32.0).exp();
                let s_air = lp_air.process(hp) * air_env * 0.36;

                buf.push(s_blade * 0.85 + s_split + s_air);
            }
            buf
        }

        SoundEvent::Delete => {
            // Насыщенное удаление -> нисходящий гармонический мотив (на понижение)
            let dur = 0.18 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph1a = 0.0f32;
            let mut ph1b = 0.0f32;
            let mut ph2a = 0.0f32;
            let mut ph2b = 0.0f32;
            let mut lp = OnePoleLowpass::new(2200.0);

            let f1 = 369.99 * pitch_mul; // F#4
            let f2 = 246.94 * pitch_mul; // B3
            let split = 0.056 * dur_mul;

            let warm_harm = |ph: f32, bright: f32| -> f32 {
                let w = ph * std::f32::consts::TAU;
                w.sin()
                    + (2.0 * w).sin() * (0.30 * bright)
                    + (3.0 * w).sin() * (0.12 * bright)
                    + (4.0 * w).sin() * (0.05 * bright * bright)
            };

            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);
                lp.set_cutoff(2400.0 - 1700.0 * u);

                let e1 = env_fade(t, split + 0.045, 0.004, 0.035) * (-t * 16.0).exp();
                let b1 = (-t * 14.0).exp();
                ph1a += (f1 * 0.997) / sr;
                ph1b += (f1 * 1.003) / sr;
                let s1 = (warm_harm(ph1a, b1) + warm_harm(ph1b, b1)) * 0.5 * e1;

                let t2 = t - split;
                let s2 = if t2 >= 0.0 {
                    let e2 = env_fade(t2, dur - split, 0.004, 0.065) * (-t2 * 12.0).exp();
                    let b2 = (-t2 * 12.0).exp();
                    let glide = 1.0 - 0.07 * (t2 / dur);
                    ph2a += (f2 * 0.997 * glide) / sr;
                    ph2b += (f2 * 1.003 * glide) / sr;
                    (warm_harm(ph2a, b2) + warm_harm(ph2b, b2)) * 0.5 * e2
                } else {
                    0.0
                };

                buf.push(lp.process(s1 * 0.78 + s2));
            }
            buf
        }

        SoundEvent::Success => {
            // Приятный восходящий мажорный аккорд успеха с мягкими обертонами и chorus
            let dur = 0.26 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph_a = [0.0f32; 3];
            let mut ph_b = [0.0f32; 3];
            let freqs = [440.0 * pitch_mul, 554.37 * pitch_mul, 659.25 * pitch_mul]; // A4 - C#5 - E5
            let starts = [0.0, 0.048 * dur_mul, 0.096 * dur_mul];
            let mut lp = OnePoleLowpass::new(3400.0);

            for i in 0..len {
                let t = i as f32 / sr;
                let mut sum = 0.0f32;
                for k in 0..3 {
                    let tk = t - starts[k];
                    if tk >= 0.0 {
                        let rem_dur = dur - starts[k];
                        let e = env_fade(tk, rem_dur, 0.005, 0.085) * (-tk * 10.5).exp();
                        let br = (-tk * 11.0).exp();
                        ph_a[k] += (freqs[k] * 0.998) / sr;
                        ph_b[k] += (freqs[k] * 1.002) / sr;
                        let wa = ph_a[k] * std::f32::consts::TAU;
                        let wb = ph_b[k] * std::f32::consts::TAU;
                        let tone = 0.5 * (
                            (wa.sin() + 0.24 * br * (2.0 * wa).sin() + 0.08 * br * (3.0 * wa).sin())
                            + (wb.sin() + 0.24 * br * (2.0 * wb).sin() + 0.08 * br * (3.0 * wb).sin())
                        );
                        sum += tone * e * (0.78 + k as f32 * 0.11);
                    }
                }
                buf.push(lp.process(sum));
            }
            buf
        }

        SoundEvent::ErrorCancel => {
            // Неудача / запрет / отмена -> мягкое двойное понижение (в духе системного предупреждения)
            let dur = 0.215 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            let mut lp = OnePoleLowpass::new(1150.0);

            let f1 = 293.66 * pitch_mul; // D4
            let f2 = 207.65 * pitch_mul; // G#3 (уменьшённая квинта/тритон вниз, мягко отфильтрованная)
            let split = 0.082 * dur_mul;

            for i in 0..len {
                let t = i as f32 / sr;

                let e1 = env_fade(t, split + 0.03, 0.005, 0.025) * (-t * 14.0).exp();
                ph1 += f1 / sr;
                let s1 = soft_tri(ph1) * e1;

                let t2 = t - split;
                let s2 = if t2 >= 0.0 {
                    let e2 = env_fade(t2, dur - split, 0.005, 0.065) * (-t2 * 11.0).exp();
                    ph2 += f2 / sr;
                    soft_tri(ph2) * e2
                } else {
                    0.0
                };

                buf.push(lp.process(s1 * 0.8 + s2));
            }
            buf
        }

        SoundEvent::DoorSwing => {
            // Глухой щелчок защёлки + мягкий воздушный взмах полотна
            let dur = 0.185 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph = 0.0f32;
            let mut lp_latch = OnePoleLowpass::new(500.0);
            let mut lp_whoosh = OnePoleLowpass::new(380.0);

            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);
                let freq = (128.0 - 70.0 * u.powf(0.4)) * pitch_mul;
                ph += freq / sr;

                let latch_env = (-t * 65.0).exp() * env_fade(t, 0.06, 0.002, 0.02);
                let latch = lp_latch.process((ph * std::f32::consts::TAU).sin() * latch_env);

                lp_whoosh.set_cutoff((420.0 - 220.0 * u) * pitch_mul);
                let whoosh_env = env_fade(t, dur, 0.025, 0.09);
                let whoosh = lp_whoosh.process(rng.next_bipolar()) * whoosh_env * 0.65;

                buf.push(latch * 0.85 + whoosh);
            }
            buf
        }

        SoundEvent::DoorSlide => {
            // Плавное приглушённое скольжение створки по направляющим
            let dur = 0.21 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph = 0.0f32;
            let mut lp = OnePoleLowpass::new(420.0);

            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);
                let arc = (u * std::f32::consts::PI).sin();
                lp.set_cutoff((240.0 + 300.0 * arc) * pitch_mul);

                let hum_freq = (96.0 + 28.0 * arc) * pitch_mul;
                ph += hum_freq / sr;

                let env = env_fade(t, dur, 0.028, 0.085);
                let slide_n = lp.process(rng.next_bipolar());
                let hum = (ph * std::f32::consts::TAU).sin() * 0.28;

                buf.push((slide_n * 0.85 + hum) * env);
            }
            buf
        }

        SoundEvent::Undo => {
            // Деликатный короткий откат на понижение
            let dur = 0.095 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph = 0.0f32;
            let mut lp = OnePoleLowpass::new(1600.0);
            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);
                let freq = (420.0 - 125.0 * u) * pitch_mul;
                ph += freq / sr;
                let env = env_fade(t, dur, 0.004, 0.035) * (-t * 18.0).exp();
                buf.push(lp.process((ph * std::f32::consts::TAU).sin() * env));
            }
            buf
        }

        SoundEvent::Redo => {
            // Деликатный короткий повтор на повышение
            let dur = 0.095 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph = 0.0f32;
            let mut lp = OnePoleLowpass::new(1600.0);
            for i in 0..len {
                let t = i as f32 / sr;
                let u = (t / dur).clamp(0.0, 1.0);
                let freq = (300.0 + 130.0 * u) * pitch_mul;
                ph += freq / sr;
                let env = env_fade(t, dur, 0.004, 0.035) * (-t * 18.0).exp();
                buf.push(lp.process((ph * std::f32::consts::TAU).sin() * env));
            }
            buf
        }

        SoundEvent::ConflictWarn => {
            // Мягкий негромкий двухтональный сигнал предупреждения (без резких гармоник)
            let dur = 0.12 * dur_mul;
            let len = (dur * sr) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            let mut lp = OnePoleLowpass::new(1350.0);

            let f1 = 440.0 * pitch_mul; // A4
            let f2 = 349.23 * pitch_mul; // F4
            let split = 0.045 * dur_mul;

            for i in 0..len {
                let t = i as f32 / sr;
                let e1 = env_fade(t, split + 0.02, 0.006, 0.02) * (-t * 16.0).exp();
                ph1 += f1 / sr;
                let s1 = (ph1 * std::f32::consts::TAU).sin() * e1;

                let t2 = t - split;
                let s2 = if t2 >= 0.0 {
                    let e2 = env_fade(t2, dur - split, 0.006, 0.04) * (-t2 * 14.0).exp();
                    ph2 += f2 / sr;
                    (ph2 * std::f32::consts::TAU).sin() * e2
                } else {
                    0.0
                };

                buf.push(lp.process(s1 * 0.75 + s2 * 0.85));
            }
            buf
        }
    };

    let (target_rms, max_peak) = if event == SoundEvent::ConflictWarn {
        (0.085, 0.28)
    } else {
        (0.14, 0.48)
    };
    normalize_audio_buffer(&mut out, target_rms, max_peak);
    out
}

pub fn compute_spatial_attenuation(
    listener_pos: Vec3,
    listener_right: Vec3,
    source_pos: Vec3,
    source_volume: f32,
    max_dist: f32,
) -> (f32, f32) {
    let vol = source_volume.clamp(0.0, 1.0);
    if vol <= 0.001 || max_dist <= 0.01 {
        return (0.0, 0.0);
    }
    let delta = source_pos - listener_pos;
    let dist = delta.length();
    if dist >= max_dist {
        return (0.0, 0.0);
    }
    let rolloff = 1.0 / (1.0 + 0.09 * dist + 0.015 * dist * dist);
    let edge_fade = (1.0 - (dist / max_dist).powi(2)).clamp(0.0, 1.0);
    let gain = (vol * rolloff * edge_fade).clamp(0.0, 1.0);
    let dir = if dist > 0.05 { delta / dist } else { Vec3::ZERO };
    let pan = dir
        .dot(listener_right.normalize_or_zero())
        .clamp(-1.0, 1.0);
    let left = (gain * (0.65 - 0.35 * pan)).clamp(0.0, 1.0);
    let right = (gain * (0.65 + 0.35 * pan)).clamp(0.0, 1.0);
    (left, right)
}

pub fn compute_portal_aware_media_audio_gains(
    listener_pos: Vec3,
    listener_right: Vec3,
    listener_subspace: u8,
    entities: &[Entity],
    is_media_audio_tex: impl Fn(&str) -> bool,
) -> HashMap<String, (f32, f32)> {
    compute_portal_aware_video_gains(
        listener_pos,
        listener_right,
        listener_subspace,
        entities,
        is_media_audio_tex,
    )
}

pub fn compute_portal_aware_video_gains(
    listener_pos: Vec3,
    listener_right: Vec3,
    listener_subspace: u8,
    entities: &[Entity],
    is_video_tex: impl Fn(&str) -> bool,
) -> HashMap<String, (f32, f32)> {
    let mut best: HashMap<String, (f32, f32)> = HashMap::new();
    let closest_point_on_ent = |ent: &Entity, p: Vec3| -> Vec3 {
        if ent.is_identity_rot() && !ent.is_poly() {
            let (mn, mx) = ent.get_aabb();
            p.clamp(mn, mx)
        } else {
            let lp = ent.world_to_local_point(p);
            let h = ent.scale * 0.5;
            ent.local_to_world_point(lp.clamp(-h, h))
        }
    };

    let mut accumulate_subspace = |sub: u8, l_pos: Vec3, l_right: Vec3, extra_atten: f32| {
        for ent in entities {
            if ent.subspace != sub || ent.is_hole || ent.is_portal || ent.video_volume <= 0.001 {
                continue;
            }
            let src_pt = closest_point_on_ent(ent, l_pos);
            let (lg, rg) = compute_spatial_attenuation(
                l_pos,
                l_right,
                src_pt,
                ent.video_volume * extra_atten,
                VIDEO_AUDIO_MAX_DIST,
            );
            if lg <= 0.001 && rg <= 0.001 {
                continue;
            }
            for t in ent.faces_textures.iter().flatten() {
                if is_video_tex(t) {
                    let e = best.entry(t.clone()).or_insert((0.0, 0.0));
                    e.0 = e.0.max(lg);
                    e.1 = e.1.max(rg);
                }
            }
            if let Some(ref poly) = ent.poly {
                for f in &poly.faces {
                    if let Some(ref t) = f.texture {
                        if is_video_tex(t) {
                            let e = best.entry(t.clone()).or_insert((0.0, 0.0));
                            e.0 = e.0.max(lg);
                            e.1 = e.1.max(rg);
                        }
                    }
                }
            }
        }
    };

    accumulate_subspace(listener_subspace, listener_pos, listener_right, 1.0);

    // Проброс звука видеоэкранa через ближайшие порталы (1 хоп)
    for src in entities {
        if !src.is_portal || src.subspace != listener_subspace {
            continue;
        }
        let Some(ref target_uid) = src.portal_target_uid else {
            continue;
        };
        let Some(dst) = find_portal_by_uid(entities, target_uid) else {
            continue;
        };
        let d_portal = (listener_pos - src.pos).length();
        if d_portal > VIDEO_AUDIO_MAX_DIST {
            continue;
        }
        let n_src = src.portal_normal_vec3();
        let side = (listener_pos - src.pos).dot(n_src);
        if !src.portal_bidirectional && side < -0.1 {
            continue;
        }
        let m = compute_portal_transform(src, dst);
        let virt_pos = (m * listener_pos.extend(1.0)).truncate();
        let virt_right = m.transform_vector3(listener_right).normalize_or_zero();
        accumulate_subspace(dst.subspace, virt_pos, virt_right, 0.90);
    }

    best
}

struct PcmFileStream {
    path: PathBuf,
    file: File,
    total_frames: usize,
    buf: Vec<i16>,
    buf_start_frame: usize,
    buf_frames: usize,
}

impl PcmFileStream {
    fn total_frames(&self) -> usize {
        self.total_frames
    }

    fn read_frame(&mut self, frame_idx: usize) -> (i16, i16) {
        let total = self.total_frames;
        if total == 0 {
            return (0, 0);
        }
        let f = frame_idx % total;
        if f < self.buf_start_frame || f >= self.buf_start_frame + self.buf_frames {
            const CHUNK_FRAMES: usize = 8192;
            let req = CHUNK_FRAMES.min(total - f);
            let byte_off = (f * 4) as u64;
            if self.file.seek(SeekFrom::Start(byte_off)).is_ok() {
                let mut raw = vec![0u8; req * 4];
                let n_bytes = self.file.read(&mut raw).unwrap_or(0);
                let got_frames = n_bytes / 4;
                self.buf.resize(got_frames * 2, 0);
                for i in 0..(got_frames * 2) {
                    self.buf[i] = i16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]);
                }
                self.buf_start_frame = f;
                self.buf_frames = got_frames;
            }
        }
        if f >= self.buf_start_frame && f < self.buf_start_frame + self.buf_frames {
            let rel = f - self.buf_start_frame;
            (self.buf[rel * 2], self.buf[rel * 2 + 1])
        } else {
            (0, 0)
        }
    }
}

pub struct SpatialAudioStream {
    backing: PcmFileStream,
    pub cursor_frame: usize,
    pub left_gain: f32,
    pub right_gain: f32,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct SpatialVideoCmd {
    pub key: String,
    pub pcm_path: PathBuf,
    pub left_gain: f32,
    pub right_gain: f32,
    pub sync_time_sec: Option<f32>,
}

enum AudioCmd {
    Play(SoundEvent, f32),
    SyncSpatialVideos(Vec<SpatialVideoCmd>),
    ClearSpatialVideos,
}

pub struct ActiveVoice {
    pub samples: Vec<f32>,
    pub cursor: usize,
    pub gain: f32,
}

pub struct AudioMixer {
    pub voices: Vec<ActiveVoice>,
    pub spatial_streams: HashMap<String, SpatialAudioStream>,
    pub master_volume: f32,
    pub ui_volume: f32,
    pub world_volume: f32,
    seed_counter: u64,
}

impl AudioMixer {
    pub fn new() -> Self {
        Self {
            voices: Vec::with_capacity(16),
            spatial_streams: HashMap::new(),
            master_volume: 1.0,
            ui_volume: 1.0,
            world_volume: 1.0,
            seed_counter: 0x414E_5445_5249_4F01,
        }
    }

    pub fn trigger_with_gain(&mut self, event: SoundEvent, gain: f32) {
        self.seed_counter = self
            .seed_counter
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let samples = synthesize_sound(event, self.seed_counter);
        if self.voices.len() >= 16 {
            self.voices.remove(0);
        }
        self.voices.push(ActiveVoice { samples, cursor: 0, gain: gain.clamp(0.0, 1.0) });
    }

    pub fn sync_spatial_video_cmds(&mut self, cmds: Vec<SpatialVideoCmd>) {
        for s in self.spatial_streams.values_mut() {
            s.active = false;
        }
        for c in cmds {
            if let Some(existing) = self.spatial_streams.get_mut(&c.key) {
                let path_changed = existing.backing.path != c.pcm_path;
                if !path_changed {
                    existing.left_gain = c.left_gain.clamp(0.0, 1.0);
                    existing.right_gain = c.right_gain.clamp(0.0, 1.0);
                    existing.active = true;
                    if let Some(st) = c.sync_time_sec {
                        let total = existing.backing.total_frames().max(1);
                        let target_frame =
                            (((st.max(0.0) as f64) * AUDIO_SAMPLE_RATE as f64).round() as usize) % total;
                        let diff_fwd = (target_frame + total - existing.cursor_frame) % total;
                        let diff_bwd = (existing.cursor_frame + total - target_frame) % total;
                        if diff_fwd.min(diff_bwd) > (AUDIO_SAMPLE_RATE as usize / 2) {
                            existing.cursor_frame = target_frame;
                        }
                    }
                    continue;
                }
            }
            if let Ok(file) = File::open(&c.pcm_path) {
                let len_bytes = file.metadata().map(|m| m.len()).unwrap_or(0) as usize;
                let total_frames = len_bytes / 4;
                if total_frames > 0 {
                    let start_frame = c
                        .sync_time_sec
                        .map(|t| ((t * AUDIO_SAMPLE_RATE as f32).round() as usize) % total_frames)
                        .unwrap_or(0);
                    self.spatial_streams.insert(
                        c.key,
                        SpatialAudioStream {
                            backing: PcmFileStream {
                                path: c.pcm_path,
                                file,
                                total_frames,
                                buf: Vec::new(),
                                buf_start_frame: 0,
                                buf_frames: 0,
                            },
                            cursor_frame: start_frame,
                            left_gain: c.left_gain.clamp(0.0, 1.0),
                            right_gain: c.right_gain.clamp(0.0, 1.0),
                            active: true,
                        },
                    );
                }
            }
        }
        self.spatial_streams.retain(|_, s| s.active);
    }

    pub fn clear_spatial_sources(&mut self) {
        self.spatial_streams.clear();
    }

    pub fn mix_into_i16_stereo(&mut self, out_stereo: &mut [i16]) {
        let mv = self.master_volume.clamp(0.0, 1.0);
        let uiv = (self.ui_volume.clamp(0.0, 1.0) * mv).clamp(0.0, 1.0);
        let wv = (self.world_volume.clamp(0.0, 1.0) * mv).clamp(0.0, 1.0);
        let frames = out_stereo.len() / 2;
        for f in 0..frames {
            let mut sum_l = 0.0f32;
            let mut sum_r = 0.0f32;
            if uiv > 0.0005 {
                for v in &mut self.voices {
                    if v.cursor < v.samples.len() {
                        let s = v.samples[v.cursor] * v.gain * uiv;
                        sum_l += s;
                        sum_r += s;
                        v.cursor += 1;
                    }
                }
            } else {
                for v in &mut self.voices {
                    if v.cursor < v.samples.len() {
                        v.cursor += 1;
                    }
                }
            }
            for (key, s) in &mut self.spatial_streams {
                if !s.active {
                    continue;
                }
                let total = s.backing.total_frames();
                if total == 0 {
                    continue;
                }
                let stream_vol = if key == "__fd_preview_audio__" {
                    uiv.max(wv)
                } else {
                    wv
                };
                if stream_vol > 0.0005 && (s.left_gain > 0.001 || s.right_gain > 0.001) {
                    let (sl, sr) = s.backing.read_frame(s.cursor_frame);
                    sum_l += (sl as f32 / 32768.0) * s.left_gain * stream_vol;
                    sum_r += (sr as f32 / 32768.0) * s.right_gain * stream_vol;
                }
                s.cursor_frame = (s.cursor_frame + 1) % total;
            }
            let lim_l = (sum_l * 0.95).tanh();
            let lim_r = (sum_r * 0.95).tanh();
            out_stereo[f * 2] = (lim_l * 32767.0).clamp(-32767.0, 32767.0) as i16;
            out_stereo[f * 2 + 1] = (lim_r * 32767.0).clamp(-32767.0, 32767.0) as i16;
        }
        self.voices.retain(|v| v.cursor < v.samples.len());
    }
}

pub struct AudioEngine {
    sender: Option<Sender<AudioCmd>>,
    running: Arc<AtomicBool>,
    ui_volume_bits: Arc<AtomicU32>,
    world_volume_bits: Arc<AtomicU32>,
    handle: Option<thread::JoinHandle<()>>,
    last_played: HashMap<SoundEvent, Instant>,
    last_spatial_had_entries: bool,
}

impl AudioEngine {
    pub fn new() -> Self {
        let (tx, rx) = bounded::<AudioCmd>(64);
        let running = Arc::new(AtomicBool::new(true));
        let ui_volume_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let world_volume_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let run_clone = Arc::clone(&running);
        let ui_vol_clone = Arc::clone(&ui_volume_bits);
        let world_vol_clone = Arc::clone(&world_volume_bits);

        let handle = thread::Builder::new()
            .name("anterio_audio".to_string())
            .spawn(move || {
                audio_worker_main(rx, run_clone, ui_vol_clone, world_vol_clone);
            })
            .ok();

        Self {
            sender: if handle.is_some() { Some(tx) } else { None },
            running,
            ui_volume_bits,
            world_volume_bits,
            handle,
            last_played: HashMap::new(),
            last_spatial_had_entries: false,
        }
    }

    #[allow(dead_code)]
    pub fn set_volume(&self, volume: f32) {
        self.set_ui_volume(volume);
    }

    pub fn set_ui_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        self.ui_volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn set_world_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        self.world_volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn ui_volume(&self) -> f32 {
        f32::from_bits(self.ui_volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    #[allow(dead_code)]
    pub fn world_volume(&self) -> f32 {
        f32::from_bits(self.world_volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    #[allow(dead_code)]
    pub fn volume(&self) -> f32 {
        self.ui_volume()
    }

    pub fn play(&mut self, event: SoundEvent) {
        self.play_with_gain(event, 1.0);
    }

    pub fn play_with_gain(&mut self, event: SoundEvent, gain: f32) {
        if self.ui_volume() <= 0.002 {
            return;
        }
        let g = gain.clamp(0.0, 1.0);
        if g <= 0.01 {
            return;
        }
        let min_gap_ms = match event {
            SoundEvent::UiClick => 22,
            SoundEvent::Undo | SoundEvent::Redo => 65,
            SoundEvent::ConflictWarn => 2000,
            _ => 35,
        };
        let now = Instant::now();
        if let Some(&prev) = self.last_played.get(&event) {
            if now.duration_since(prev).as_millis() < min_gap_ms {
                return;
            }
        }
        self.last_played.insert(event, now);
        if let Some(tx) = &self.sender {
            let _ = tx.try_send(AudioCmd::Play(event, g));
        }
    }

    pub fn sync_spatial_video_sources(&mut self, cmds: Vec<SpatialVideoCmd>) {
        let is_empty = cmds.is_empty();
        if is_empty && !self.last_spatial_had_entries {
            return;
        }
        self.last_spatial_had_entries = !is_empty;
        if let Some(tx) = &self.sender {
            if is_empty {
                let _ = tx.try_send(AudioCmd::ClearSpatialVideos);
            } else {
                let _ = tx.try_send(AudioCmd::SyncSpatialVideos(cmds));
            }
        }
    }

    pub fn clear_spatial_video_sources(&mut self) {
        if !self.last_spatial_had_entries {
            return;
        }
        self.last_spatial_had_entries = false;
        if let Some(tx) = &self.sender {
            let _ = tx.try_send(AudioCmd::ClearSpatialVideos);
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.sender.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(target_os = "windows")]
mod winmm_out {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;

    const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
    const WAVE_FORMAT_PCM: u16 = 1;
    const CALLBACK_EVENT: u32 = 0x0005_0000;
    const WHDR_DONE: u32 = 0x0000_0001;
    const MMSYSERR_NOERROR: u32 = 0;

    #[repr(C)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    #[repr(C)]
    struct WaveHdr {
        lp_data: *mut u8,
        dw_buffer_length: u32,
        dw_bytes_recorded: u32,
        dw_user: usize,
        dw_flags: u32,
        dw_loops: u32,
        lp_next: *mut WaveHdr,
        reserved: usize,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveOutOpen(
            phwo: *mut *mut c_void,
            u_device_id: u32,
            pwfx: *const WaveFormatEx,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn waveOutPrepareHeader(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutWrite(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutUnprepareHeader(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutReset(hwo: *mut c_void) -> u32;
        fn waveOutClose(hwo: *mut c_void) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            lp_event_attributes: *const c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn ResetEvent(h_event: *mut c_void) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    pub fn run_winmm_loop(
        rx: Receiver<AudioCmd>,
        running: Arc<AtomicBool>,
        ui_vol_bits: Arc<AtomicU32>,
        world_vol_bits: Arc<AtomicU32>,
    ) {
        const NUM_BUFFERS: usize = 4;
        const FRAMES_PER_BUF: usize = 512; // ~11.6 ms на буфер

        unsafe {
            let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if event.is_null() {
                drain_silently(rx, running);
                return;
            }

            let fmt = WaveFormatEx {
                w_format_tag: WAVE_FORMAT_PCM,
                n_channels: 2,
                n_samples_per_sec: AUDIO_SAMPLE_RATE,
                n_avg_bytes_per_sec: AUDIO_SAMPLE_RATE * 4,
                n_block_align: 4,
                w_bits_per_sample: 16,
                cb_size: 0,
            };

            let mut hwo: *mut c_void = std::ptr::null_mut();
            let res = waveOutOpen(
                &mut hwo,
                WAVE_MAPPER,
                &fmt,
                event as usize,
                0,
                CALLBACK_EVENT,
            );
            if res != MMSYSERR_NOERROR || hwo.is_null() {
                CloseHandle(event);
                drain_silently(rx, running);
                return;
            }

            let mut bufs: Vec<Box<[i16; FRAMES_PER_BUF * 2]>> = (0..NUM_BUFFERS)
                .map(|_| Box::new([0i16; FRAMES_PER_BUF * 2]))
                .collect();
            let mut hdrs: Vec<Box<WaveHdr>> = bufs
                .iter_mut()
                .map(|b| {
                    Box::new(WaveHdr {
                        lp_data: b.as_mut_ptr() as *mut u8,
                        dw_buffer_length: (FRAMES_PER_BUF * 4) as u32,
                        dw_bytes_recorded: 0,
                        dw_user: 0,
                        dw_flags: 0,
                        dw_loops: 0,
                        lp_next: std::ptr::null_mut(),
                        reserved: 0,
                    })
                })
                .collect();

            let hdr_size = size_of::<WaveHdr>() as u32;
            for i in 0..NUM_BUFFERS {
                waveOutPrepareHeader(hwo, &mut *hdrs[i], hdr_size);
                waveOutWrite(hwo, &mut *hdrs[i], hdr_size);
            }

            let mut mixer = AudioMixer::new();
            while running.load(Ordering::Relaxed) {
                WaitForSingleObject(event, 20);
                ResetEvent(event);

                mixer.ui_volume = f32::from_bits(ui_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
                mixer.world_volume = f32::from_bits(world_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);

                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        AudioCmd::Play(ev, gain) => mixer.trigger_with_gain(ev, gain),
                        AudioCmd::SyncSpatialVideos(cmds) => mixer.sync_spatial_video_cmds(cmds),
                        AudioCmd::ClearSpatialVideos => mixer.clear_spatial_sources(),
                    }
                }

                for i in 0..NUM_BUFFERS {
                    if (hdrs[i].dw_flags & WHDR_DONE) != 0 {
                        mixer.mix_into_i16_stereo(&mut *bufs[i]);
                        waveOutWrite(hwo, &mut *hdrs[i], hdr_size);
                    }
                }
            }

            waveOutReset(hwo);
            for i in 0..NUM_BUFFERS {
                waveOutUnprepareHeader(hwo, &mut *hdrs[i], hdr_size);
            }
            waveOutClose(hwo);
            CloseHandle(event);
        }
    }
}

fn drain_silently(rx: Receiver<AudioCmd>, running: Arc<AtomicBool>) {
    while running.load(Ordering::Relaxed) {
        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(_) => {}
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(target_os = "linux")]
fn run_linux_loop(
    rx: Receiver<AudioCmd>,
    running: Arc<AtomicBool>,
    ui_vol_bits: Arc<AtomicU32>,
    world_vol_bits: Arc<AtomicU32>,
) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let candidates: [(&str, &[&str]); 3] = [
        ("pw-cat", &["--playback", "--raw", "--rate", "44100", "--channels", "2", "--format", "s16", "-"]),
        ("paplay", &["--raw", "--rate=44100", "--channels=2", "--format=s16le", "--latency-msec=25"]),
        ("aplay", &["-q", "-f", "S16_LE", "-c", "2", "-r", "44100", "-t", "raw"]),
    ];

    let mut child_opt = None;
    for (bin, args) in &candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            thread::sleep(std::time::Duration::from_millis(30));
            match child.try_wait() {
                Ok(None) => {
                    child_opt = Some(child);
                    break;
                }
                _ => {
                    let _ = child.wait();
                }
            }
        }
    }

    let Some(mut child) = child_opt else {
        drain_silently(rx, running);
        return;
    };
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        drain_silently(rx, running);
        return;
    };

    const FRAMES: usize = 512;
    let mut pcm = [0i16; FRAMES * 2];
    let mut bytes = [0u8; FRAMES * 4];
    let mut mixer = AudioMixer::new();

    while running.load(Ordering::Relaxed) {
        if mixer.voices.is_empty() && mixer.spatial_streams.is_empty() {
            match rx.recv_timeout(std::time::Duration::from_millis(25)) {
                Ok(cmd) => match cmd {
                    AudioCmd::Play(ev, gain) => mixer.trigger_with_gain(ev, gain),
                    AudioCmd::SyncSpatialVideos(cmds) => mixer.sync_spatial_video_cmds(cmds),
                    AudioCmd::ClearSpatialVideos => mixer.clear_spatial_sources(),
                },
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
        }
        mixer.ui_volume = f32::from_bits(ui_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        mixer.world_volume = f32::from_bits(world_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                AudioCmd::Play(ev, gain) => mixer.trigger_with_gain(ev, gain),
                AudioCmd::SyncSpatialVideos(cmds) => mixer.sync_spatial_video_cmds(cmds),
                AudioCmd::ClearSpatialVideos => mixer.clear_spatial_sources(),
            }
        }
        mixer.mix_into_i16_stereo(&mut pcm);
        for (i, &s) in pcm.iter().enumerate() {
            let b = s.to_le_bytes();
            bytes[i * 2] = b[0];
            bytes[i * 2 + 1] = b[1];
        }
        if stdin.write_all(&bytes).is_err() {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            if running.load(Ordering::Relaxed) {
                drain_silently(rx, running);
            }
            return;
        }
    }

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
}

fn audio_worker_main(
    rx: Receiver<AudioCmd>,
    running: Arc<AtomicBool>,
    ui_vol_bits: Arc<AtomicU32>,
    world_vol_bits: Arc<AtomicU32>,
) {
    #[cfg(target_os = "windows")]
    {
        winmm_out::run_winmm_loop(rx, running, ui_vol_bits, world_vol_bits);
        return;
    }

    #[cfg(target_os = "linux")]
    {
        run_linux_loop(rx, running, ui_vol_bits, world_vol_bits);
        return;
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (ui_vol_bits, world_vol_bits);
        drain_silently(rx, running);
    }
}