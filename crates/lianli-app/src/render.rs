//! Turns a device's lighting into the frames a wireless device stores and loops.
//!
//! Devices are drawn on their real layout: an SL V4 (SL Flex) fan has 13 positions on its
//! inner ring and 13 on its outer ring, packed into the first 26 of its 52 slots; a Strimer
//! repeats one 29- or 22-LED line along its rows. L-Connect effects go through the Lian Li
//! renderer from lianli-media, which knows each family's own patterns.

use crate::effects::{Effect, EffectKind, Side};
use anyhow::{Context, Result};
use lianli_media::rgb::{family, sync_layout::Layout};
use lianli_shared::rgb::{
    RgbDirection, RgbEffect, RgbPlaybackTiming, RgbRegionConfig, RgbRenderFamily, RgbRenderProfile,
    RgbScope,
};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

const SL_V4_POSITIONS: usize = 13;
const SL_V4_SLOTS_PER_FAN: usize = 26;

/// What a device shows on each of its sides; `None` means its plain color.
/// Devices without sides only use `inner`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lighting {
    pub inner: Option<Effect>,
    pub outer: Option<Effect>,
    /// A Strimer's lanes with their own effects; empty when it runs one effect throughout.
    /// A lane without one shows the plain color.
    pub lanes: Vec<Option<Effect>>,
}

impl Lighting {
    pub fn whole(effect: Effect) -> Self {
        Self {
            inner: Some(effect.clone()),
            outer: Some(effect),
            lanes: Vec::new(),
        }
    }

    pub fn is_static(&self) -> bool {
        self.inner.is_none() && self.outer.is_none() && self.lanes.iter().all(Option::is_none)
    }

    /// Puts an effect on the side or lane it names; a whole-device effect replaces everything.
    /// The first lane given its own effect leaves the others on the device's effect.
    pub fn apply(&mut self, effect: Effect, has_sides: bool, lanes: usize) {
        if let Some(lane) = effect
            .lane
            .map(usize::from)
            .filter(|l| (1..=lanes).contains(l))
        {
            if self.lanes.len() != lanes {
                let current = self.primary().cloned().map(|e| Effect {
                    side: Side::Both,
                    ..e
                });
                self.lanes = (1..=lanes)
                    .map(|n| {
                        current.clone().map(|e| Effect {
                            lane: Some(n as u8),
                            ..e
                        })
                    })
                    .collect();
            }
            self.lanes[lane - 1] = Some(effect);
            return;
        }
        let effect = Effect {
            lane: None,
            ..effect
        };
        match (has_sides, effect.side) {
            (true, Side::Inner) => self.inner = Some(effect),
            (true, Side::Outer) => self.outer = Some(effect),
            _ => *self = Self::whole(effect),
        }
    }

    pub fn from_saved(
        effect: Option<Effect>,
        outer: Option<Effect>,
        lanes: Vec<Option<Effect>>,
    ) -> Self {
        Self {
            outer: outer.or_else(|| effect.clone().filter(|e| e.side == Side::Both)),
            inner: effect,
            lanes,
        }
    }

    /// The config form: `effect` is the whole-device or inner effect, `outer` only when it differs.
    pub fn to_saved(&self) -> (Option<Effect>, Option<Effect>) {
        let outer = (self.outer != self.inner
            || self.inner.as_ref().is_some_and(|e| e.side != Side::Both))
        .then(|| self.outer.clone())
        .flatten();
        (self.inner.clone(), outer)
    }

    /// The effect to show for the device as a whole (UI, devices without sides).
    pub fn primary(&self) -> Option<&Effect> {
        self.inner.as_ref().or(self.outer.as_ref())
    }
}

pub fn has_sides(profile: Option<RgbRenderProfile>) -> bool {
    profile.is_some_and(|p| p.family == RgbRenderFamily::SlV4)
}

/// How many lanes a Strimer has that can each run their own effect (0 for other devices).
pub fn lane_count(profile: Option<RgbRenderProfile>) -> usize {
    match profile {
        Some(p) if p.family == RgbRenderFamily::Strimer => match p.led_count {
            88 | 116 => 4,
            132 | 174 => 6,
            _ => 0,
        },
        _ => 0,
    }
}

pub struct Frames {
    pub frames: Vec<Vec<[u8; 3]>>,
    pub timing: RgbPlaybackTiming,
}

impl Frames {
    fn clone_frames(&self) -> Frames {
        Frames {
            frames: self.frames.clone(),
            timing: self.timing,
        }
    }

    /// Each LED eases toward its next color over about `fade_ms` instead of switching at
    /// once. Lian Li's Hourglass turns LEDs fully on or off a frame at a time, which reads
    /// as sections cutting out. Run round the loop twice so the start eases from the end.
    fn eased(&self, fade_ms: f32) -> Frames {
        let frame_ms = self.timing.interval_hundredths as f32 / 160.0;
        let follow = 1.0 - (-frame_ms / fade_ms.max(1.0)).exp();
        let mut now: Vec<[f32; 3]> = self
            .frames
            .last()
            .map_or_else(Vec::new, |f| f.iter().map(|c| c.map(f32::from)).collect());
        let mut out = Vec::with_capacity(self.frames.len());
        for pass in 0..2 {
            for frame in &self.frames {
                for (eased, target) in now.iter_mut().zip(frame) {
                    for (e, &t) in eased.iter_mut().zip(target) {
                        *e += (f32::from(t) - *e) * follow;
                    }
                }
                if pass == 1 {
                    out.push(now.iter().map(|c| c.map(|v| v.round() as u8)).collect());
                }
            }
        }
        Frames {
            frames: out,
            timing: self.timing,
        }
    }

    /// Each channel rounded to `levels` steps of brightness.
    fn quantized(&self, levels: u32) -> Frames {
        let step = 255 / (levels - 1);
        let round = |v: u8| ((u32::from(v) + step / 2) / step * step).min(255) as u8;
        Frames {
            frames: self
                .frames
                .iter()
                .map(|f| f.iter().map(|c| c.map(round)).collect())
                .collect(),
            timing: self.timing,
        }
    }
}

impl Frames {
    pub fn compressed_len(&self) -> Result<usize> {
        let raw: Vec<u8> = self.frames.iter().flatten().flatten().copied().collect();
        Ok(lianli_devices::tinyuz::compress(&raw)?.len())
    }

    /// Rotates the loop so it plays in step with `clock_ms`, `delay_ms` behind it. Wireless
    /// devices play frame `ticks * 100 / interval` of the RF master clock, whenever the upload
    /// landed, so with a reading of that clock every device lines up exactly; without one the
    /// upload is assumed to start playing `UPLOAD_LATENCY_MS` from now.
    pub fn on_clock(mut self, delay_ms: u32, master: Option<(u32, Instant)>) -> Self {
        let len = self.frames.len();
        if len < 2 {
            return self;
        }
        let interval = f64::from(self.timing.interval_hundredths.max(1));
        let frame_ms = interval / 160.0;
        let (now_ms, playing) = match master {
            Some((ticks, sampled)) => (clock_ms_at(sampled), f64::from(ticks) * 100.0 / interval),
            None => (clock_ms() + UPLOAD_LATENCY_MS, 0.0),
        };
        let wanted = (now_ms - i64::from(delay_ms)) as f64 / frame_ms;
        let shift = (wanted - playing).round().rem_euclid(len as f64) as usize;
        self.frames.rotate_left(shift % len);
        self
    }

    /// Keeps every `step`-th frame and stretches the timing to match.
    fn decimated(self, step: usize) -> Self {
        if step <= 1 || self.frames.len() < 2 * step {
            return self;
        }
        let frames: Vec<_> = self.frames.into_iter().step_by(step).collect();
        let step = step as u32;
        let mut timing = self.timing;
        timing.interval_hundredths = timing
            .interval_hundredths
            .saturating_mul(step)
            .min(6_553_599);
        if timing.secondary_frame_count > 0 {
            timing.secondary_interval_ticks =
                timing.secondary_interval_ticks.saturating_mul(step as u16);
            timing.secondary_frame_count =
                timing.secondary_frame_count.div_ceil(step as u16).max(1);
            timing.secondary_frame_count = timing.secondary_frame_count.min(frames.len() as u16);
        }
        Self { frames, timing }
    }
}

/// A Lian Li effect rendered the way L-Connect draws it, or `None` when this device's
/// family doesn't have that effect (the caller then falls back to RGBable's version).
fn lianli_frames(
    lighting: &Lighting,
    base: &[[u8; 3]],
    profile: RgbRenderProfile,
) -> Option<Frames> {
    let native = |e: &Option<Effect>| {
        e.as_ref().is_some_and(|e| {
            e.kind == EffectKind::Lianli && e.travel_span().is_none() && e.turn.is_none()
        })
    };
    let lanes = lane_count(Some(profile));
    let separate = lanes > 0 && lighting.lanes.len() == lanes;
    if separate {
        if !lighting.lanes.iter().any(native)
            || lighting
                .lanes
                .iter()
                .flatten()
                .any(|e| e.kind != EffectKind::Lianli)
        {
            return None;
        }
    } else if !native(&lighting.inner) && !native(&lighting.outer) {
        return None;
    }
    let to_region = |effect: Option<&Effect>, scope: RgbScope| -> Option<RgbRegionConfig> {
        let effect = match effect {
            Some(e) if e.kind == EffectKind::Lianli => e.clone(),
            Some(_) => return None,
            None => Effect {
                kind: EffectKind::Lianli,
                mode: Some(lianli_shared::rgb::RgbMode::Static),
                colors: vec![base.first().copied().unwrap_or([0, 0, 0])],
                ..Effect::default()
            },
        };
        let mode = effect.mode?;
        let parameters = lianli_media::rgb::parameters::for_scope(profile, scope)
            .into_iter()
            .find(|p| p.mode == mode)?;
        let wanted = if parameters.per_fan_colors {
            usize::from(profile.fan_count.max(1))
        } else {
            effect.colors.len().clamp(
                usize::from(parameters.min_colors),
                usize::from(parameters.max_colors),
            )
        };
        let source = if effect.colors.is_empty() {
            vec![[255, 255, 255]]
        } else {
            effect.colors.clone()
        };
        let colors: Vec<[u8; 3]> = (0..wanted)
            .map(|i| source[i.min(source.len() - 1)])
            .collect();
        let direction = effect
            .direction
            .filter(|d| parameters.directions.contains(d))
            .or_else(|| parameters.directions.first().copied())
            .unwrap_or_default();
        let direction = if effect.reverse {
            opposite(direction)
        } else {
            direction
        };
        Some(RgbRegionConfig {
            effect: RgbEffect {
                mode,
                colors,
                speed: effect.speed.clamp(1, 5) - 1,
                brightness: ((u16::from(effect.brightness.min(100)) + 12) / 25) as u8,
                direction,
                scope,
                disabled: false,
            },
            flip: false,
        })
    };
    const LANES: [RgbScope; 6] = [
        RgbScope::Segment1,
        RgbScope::Segment2,
        RgbScope::Segment3,
        RgbScope::Segment4,
        RgbScope::Segment5,
        RgbScope::Segment6,
    ];
    let whole = (!separate && (!has_sides(Some(profile)) || lighting.inner == lighting.outer))
        .then(|| to_region(lighting.primary(), RgbScope::All))
        .flatten();
    let regions = match whole {
        None if separate => lighting
            .lanes
            .iter()
            .zip(LANES)
            .map(|(e, scope)| to_region(e.as_ref(), scope))
            .collect::<Option<Vec<_>>>()?,
        Some(region) => vec![region],
        None if has_sides(Some(profile)) => vec![
            to_region(lighting.inner.as_ref(), RgbScope::Inner)?,
            to_region(lighting.outer.as_ref(), RgbScope::Outer)?,
        ],
        None => return None,
    };
    match family::render(profile, &regions) {
        Ok(animation) => Some(Frames {
            timing: animation.timing(),
            frames: animation.frames,
        }),
        Err(e) => {
            tracing::debug!("Lian Li renderer: {e:#}");
            None
        }
    }
}

/// How many times an effect repeats in a loop of `period_ms`, so both sides loop together.
fn repeats(effect: &Effect, period_ms: u32) -> f32 {
    (period_ms as f32 / effect.period_ms().max(1) as f32)
        .round()
        .max(1.0)
}

/// RGBable's own effects, drawn on the device's real layout.
/// The frame count nearest `count`, not above it, that splits `period_ms` into whole playback
/// intervals. Otherwise the interval is rounded and the loop runs a little long or short, which
/// adds up over many loops to devices drifting out of step with each other.
fn whole_interval_count(period_ms: u32, count: usize) -> usize {
    let ticks = u64::from(period_ms) * 160;
    (count.max(2) / 2..=count.max(2))
        .rev()
        .find(|&n| ticks % n as u64 == 0)
        .unwrap_or(count)
}

fn generic_frames(
    lighting: &Lighting,
    base: &[[u8; 3]],
    zones: &[usize],
    profile: Option<RgbRenderProfile>,
    interval_ms: u32,
) -> Frames {
    let lane_total = lane_count(profile);
    let separate = lane_total > 0 && lighting.lanes.len() == lane_total;
    let lane_len = profile.map_or(1, |p| usize::from(p.led_count) / lane_total.max(1));
    let (inner, outer) = if separate {
        (None, None)
    } else {
        (
            lighting.inner.as_ref().map(Effect::generic),
            lighting.outer.as_ref().map(Effect::generic),
        )
    };
    let lanes: Vec<Option<Effect>> = if separate {
        lighting
            .lanes
            .iter()
            .map(|e| e.as_ref().map(Effect::generic))
            .collect()
    } else {
        Vec::new()
    };
    let lane_of = |slot: usize| (slot / lane_len.max(1)).min(lanes.len().saturating_sub(1));
    let all = || {
        inner
            .iter()
            .chain(outer.iter())
            .chain(lanes.iter().flatten())
    };
    let period = all()
        .filter(|e| e.is_animated())
        .map(Effect::period_ms)
        .max();
    let Some(period) = period else {
        let still = |e: &Option<Effect>| e.as_ref().map(|e| e.frame(&[1], 0.0)[0]);
        let frame = paint(base, zones, profile, |side, _, slot| {
            if separate {
                return still(&lanes[lane_of(slot)]);
            }
            match side {
                Side::Outer => still(&outer),
                _ => still(&inner),
            }
        });
        return Frames {
            frames: vec![frame],
            timing: RgbPlaybackTiming::from_millis(5000),
        };
    };
    let layout = logical_layout(zones, profile);
    let animated: Vec<&Effect> = all().filter(|e| e.is_animated()).collect();
    let steps = animated[0].steps(&layout.zones);
    let stepped = steps.filter(|_| {
        animated
            .iter()
            .all(|e| e.steps(&layout.zones) == steps && e.period_ms() == period)
    });
    let count = match stepped {
        Some(steps) => {
            let step_ms = (period as f32 / steps as f32).max(1.0);
            let skip = (interval_ms as f32 / step_ms).round().max(1.0) as usize;
            (steps / skip).max(2)
        }
        None => whole_interval_count(period, (period / interval_ms.max(1)).max(2) as usize),
    };
    let frames = (0..count)
        .map(|n| {
            let t = n as f32 / count as f32;
            let render = |e: &Option<Effect>| {
                e.as_ref()
                    .map(|e| e.frame(&layout.zones, (t * repeats(e, period)).fract()))
            };
            let (inner_frame, outer_frame) = (render(&inner), render(&outer));
            let lane_frames: Vec<_> = lanes.iter().map(render).collect();
            paint(base, zones, profile, |side, logical, slot| {
                if separate {
                    return lane_frames[lane_of(slot)].as_ref().map(|f| f[logical]);
                }
                match side {
                    Side::Outer => outer_frame.as_ref().map(|f| f[logical]),
                    _ => inner_frame.as_ref().map(|f| f[logical]),
                }
            })
        })
        .collect();
    Frames {
        frames,
        // the loop lasts exactly one effect period, so devices on the shared clock stay in step
        timing: RgbPlaybackTiming {
            interval_hundredths: (u64::from(period) * 160 / count as u64) as u32,
            ..RgbPlaybackTiming::default()
        },
    }
}

struct LogicalLayout {
    zones: Vec<usize>,
}

fn logical_layout(zones: &[usize], profile: Option<RgbRenderProfile>) -> LogicalLayout {
    match profile {
        Some(p) if p.family == RgbRenderFamily::SlV4 => LogicalLayout {
            zones: vec![SL_V4_POSITIONS; usize::from(p.fan_count)],
        },
        Some(p) => match Layout::for_profile(p) {
            Some(layout) => LogicalLayout {
                zones: vec![layout.logical_led_count()],
            },
            None => LogicalLayout {
                zones: zones.to_vec(),
            },
        },
        None => LogicalLayout {
            zones: zones.to_vec(),
        },
    }
}

/// Builds a physical frame: `color(side, logical_index, physical_index)` gives each slot's
/// color, or `None` to keep the device's plain color there.
fn paint(
    base: &[[u8; 3]],
    zones: &[usize],
    profile: Option<RgbRenderProfile>,
    color: impl Fn(Side, usize, usize) -> Option<[u8; 3]>,
) -> Vec<[u8; 3]> {
    let physical: usize = zones.iter().sum();
    let mut frame: Vec<[u8; 3]> = (0..physical)
        .map(|i| base.get(i).copied().unwrap_or([0, 0, 0]))
        .collect();
    match profile {
        Some(p) if p.family == RgbRenderFamily::SlV4 => {
            frame.iter_mut().for_each(|c| *c = [0, 0, 0]);
            for fan in 0..usize::from(p.fan_count) {
                for i in 0..SL_V4_POSITIONS {
                    let logical = fan * SL_V4_POSITIONS + i;
                    for (side, offset) in [(Side::Inner, 0), (Side::Outer, SL_V4_POSITIONS)] {
                        let slot = fan * SL_V4_SLOTS_PER_FAN + offset + i;
                        if let Some(target) = frame.get_mut(slot) {
                            *target = color(side, logical, slot)
                                .unwrap_or_else(|| base.get(slot).copied().unwrap_or([0, 0, 0]));
                        }
                    }
                }
            }
        }
        Some(p) => {
            if let Some(layout) = Layout::for_profile(p) {
                let logical_count = layout.logical_led_count();
                let index: Vec<usize> = (0..logical_count).collect();
                let mapped: Vec<[u8; 3]> = index
                    .iter()
                    .map(|&i| [i as u8, (i >> 8) as u8, 1])
                    .collect();
                if let Ok(projected) = layout.project_frame(&mapped, 0..logical_count, false) {
                    for (slot, marker) in projected.iter().enumerate() {
                        if marker[2] == 1 && slot < frame.len() {
                            let logical = usize::from(marker[0]) | (usize::from(marker[1]) << 8);
                            if let Some(c) = color(Side::Both, logical, slot) {
                                frame[slot] = c;
                            }
                        }
                    }
                    return frame;
                }
            }
            for (slot, target) in frame.iter_mut().enumerate() {
                if let Some(c) = color(Side::Both, slot, slot) {
                    *target = c;
                }
            }
        }
        None => {
            for (slot, target) in frame.iter_mut().enumerate() {
                if let Some(c) = color(Side::Both, slot, slot) {
                    *target = c;
                }
            }
        }
    }
    frame
}

/// The loop to upload at `shrink` level: L-Connect effects come from the Lian Li renderer and
/// are thinned out to fit; RGBable effects use longer frames until they fit `budget`.
/// One clock for every device's effect loop, so delays, flows and turns line up across
/// wireless fans, the OLED ring and OpenRGB devices.
static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// Where `clock_ms` reads zero, in milliseconds after `EPOCH`; moved to start every effect over.
static ORIGIN_MS: AtomicI64 = AtomicI64::new(0);

pub fn clock_ms() -> i64 {
    clock_ms_at(Instant::now())
}

pub fn clock_ms_at(at: Instant) -> i64 {
    since_epoch_ms(at) - ORIGIN_MS.load(Ordering::Relaxed) - DRIFT_MS.load(Ordering::Relaxed)
}

fn since_epoch_ms(at: Instant) -> i64 {
    let epoch = *EPOCH.get_or_init(Instant::now);
    at.saturating_duration_since(epoch).as_millis() as i64
}

/// How far the PC's clock has run ahead of the dongle's RF master clock since `MASTER_BASE`.
/// Wireless loops play on the master clock, so `clock_ms` follows it too; otherwise the
/// OpenRGB devices and the ring slowly slide away from the wireless ones.
static DRIFT_MS: AtomicI64 = AtomicI64::new(0);
static MASTER_BASE: std::sync::Mutex<Option<(u32, i64)>> = std::sync::Mutex::new(None);

/// Takes a reading of the master clock (in 0.625 ms ticks) made at `at`.
pub fn note_master_clock(ticks: u32, at: Instant) {
    let host = since_epoch_ms(at);
    let Ok(mut base) = MASTER_BASE.lock() else {
        return;
    };
    match *base {
        Some((base_ticks, base_host)) => {
            let master = i64::from(ticks.wrapping_sub(base_ticks)) * 5 / 8;
            let drift = host - base_host - master;
            if drift.abs() < 2000 {
                DRIFT_MS.store(drift, Ordering::Relaxed);
            } else {
                // the dongle restarted or the clock wrapped: start over from here
                *base = Some((ticks, host - DRIFT_MS.load(Ordering::Relaxed)));
            }
        }
        None => *base = Some((ticks, host)),
    }
}

/// Starts every effect over from its beginning `lead_ms` from now.
pub fn restart_clock(lead_ms: i64) {
    let epoch = *EPOCH.get_or_init(Instant::now);
    ORIGIN_MS.store(
        epoch.elapsed().as_millis() as i64 + lead_ms,
        Ordering::Relaxed,
    );
}

/// Longest loop sent to a wireless device. Lian Li's own effects stay well under this;
/// fans dropped off the radio while running loops of several hundred frames.
const MAX_WIRELESS_FRAMES: usize = 360;

/// About how long a wireless device takes from the upload being prepared to playing it.
const UPLOAD_LATENCY_MS: i64 = 300;

/// White balance for everything RGBable sends, -50 (cooler) to 50 (warmer). LEDs show full
/// white with a blue tint, so warming takes blue (and a little green) out.
pub static WARMTH: std::sync::atomic::AtomicI8 = std::sync::atomic::AtomicI8::new(0);

fn balance(color: [u8; 3], warmth: i8) -> [u8; 3] {
    let warmth = f32::from(warmth.clamp(-50, 50)) / 100.0;
    let gains = if warmth >= 0.0 {
        [1.0, 1.0 - 0.3 * warmth, 1.0 - 0.9 * warmth]
    } else {
        [1.0 + 0.9 * warmth, 1.0 + 0.3 * warmth, 1.0]
    };
    [0, 1, 2].map(|i| (f32::from(color[i]) * gains[i]).round() as u8)
}

/// A device's own warmth meaning "follow the global setting".
pub const GLOBAL_WARMTH: i8 = i8::MIN;

/// White balance with a device's own warmth, or the global one for [`GLOBAL_WARMTH`].
pub fn balance_with(colors: &mut [[u8; 3]], own: i8) {
    let warmth = if own == GLOBAL_WARMTH {
        WARMTH.load(std::sync::atomic::Ordering::Relaxed)
    } else {
        own
    };
    if warmth != 0 {
        for c in colors {
            *c = balance(*c, warmth);
        }
    }
}

/// The Lian Li renderers read "reverse" from the direction, so a reversed effect runs the
/// other way round.
fn opposite(direction: RgbDirection) -> RgbDirection {
    match direction {
        RgbDirection::Clockwise => RgbDirection::CounterClockwise,
        RgbDirection::CounterClockwise => RgbDirection::Clockwise,
        RgbDirection::Up => RgbDirection::Down,
        RgbDirection::Down => RgbDirection::Up,
        RgbDirection::Spread => RgbDirection::Gather,
        RgbDirection::Gather => RgbDirection::Spread,
    }
}

/// Fits every Lian Li effect's loop to the Lian Li fans' loop of the same effect, so devices
/// whose own versions of an effect run at different rates stay in step. Off by default.
pub static LOCK_LOOPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long one loop of `effect` takes on Lian Li's fans (SL wireless), in ms.
pub(crate) fn fan_loop_ms(effect: &Effect) -> Option<f64> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static LOOPS: OnceLock<Mutex<HashMap<String, Option<f64>>>> = OnceLock::new();
    let key = serde_json::to_string(effect).ok()?;
    let loops = LOOPS.get_or_init(Default::default);
    if let Some(found) = loops.lock().ok()?.get(&key) {
        return *found;
    }
    let profile = RgbRenderProfile {
        family: RgbRenderFamily::SlV4,
        fan_count: 3,
        led_count: 156,
        right_attach: false,
    };
    let mut lighting = Lighting::default();
    // the loop of the effect itself, wherever the device sits in a sequence
    let plain = Effect {
        span: None,
        turn: None,
        ..effect.clone()
    };
    lighting.apply(plain, true, 0);
    let found = lianli_frames(&lighting, &[[0, 0, 0]; 156], profile)
        .filter(|f| f.frames.len() > 1)
        .map(|f| f.frames.len() as f64 * f64::from(f.timing.interval_hundredths) / 160.0);
    let mut loops = loops.lock().ok()?;
    if loops.len() > 64 {
        loops.clear();
    }
    loops.insert(key, found);
    found
}

/// How much to stretch a loop of `own_ms` so it fits the fans' loop of `effect`: a whole
/// number of loops per fan loop, or one loop per whole number of fan loops, whichever needs
/// the smaller change. 1.0 when locking is off or the fans don't have the effect.
pub fn loop_stretch(effect: &Effect, own_ms: f64) -> f64 {
    loop_stretch_with(effect, own_ms, false)
}

/// [`loop_stretch`], or with `one_to_one` exactly one loop per fan loop: Lian Li's fan loops
/// grow with the number of fans, so a lone fan otherwise plays several loops to the
/// group's one and looks sped up.
fn loop_stretch_with(effect: &Effect, own_ms: f64, one_to_one: bool) -> f64 {
    if !LOCK_LOOPS.load(Ordering::Relaxed) || own_ms <= 0.0 {
        return 1.0;
    }
    let Some(fan_ms) = fan_loop_ms(effect) else {
        return 1.0;
    };
    if one_to_one {
        return fan_ms / own_ms;
    }
    stretch_to(fan_ms, own_ms)
}

/// The stretch fitting a loop of `own_ms` to one of `fan_ms` (see [`loop_stretch`]).
fn stretch_to(fan_ms: f64, own_ms: f64) -> f64 {
    let change = |target: f64| (target / own_ms).ln().abs();
    let target = (1..=8u32)
        .flat_map(|k| [fan_ms / f64::from(k), fan_ms * f64::from(k)])
        .min_by(|a, b| change(*a).total_cmp(&change(*b)))
        .unwrap_or(own_ms);
    target / own_ms
}

/// Lian Li's Duel, which L-Connect only has for fans, for `lanes` side-by-side strips of
/// `lane_len` LEDs. It follows the fans' own drawing for a row of three: the two colors run
/// in from the ends and meet in the middle, then run back out from it, first on one bank
/// of LEDs (the fans' top arcs; the first half of the lanes) and then the other, frame for
/// frame with the fans so the two stay in step. A single strip plays both banks.
fn duel_frames(effect: &Effect, lanes: usize, lane_len: usize) -> Option<(Vec<Vec<[u8; 3]>>, f64)> {
    const TRACK: usize = 40;
    const HALF: usize = TRACK / 2;
    const WIDTH: usize = 6;
    const SPAN: usize = HALF + WIDTH - 1;
    if lanes == 0 || lane_len == 0 {
        return None;
    }
    let fan_ms = fan_loop_ms(effect)?;
    let level = f32::from(effect.brightness.min(100)) / 100.0;
    let pick = |i: usize, default: [u8; 3]| {
        effect
            .colors
            .get(i)
            .copied()
            .unwrap_or(default)
            .map(|v| (f32::from(v) * level).round() as u8)
    };
    let colors = [pick(0, [255, 0, 0]), pick(1, [0, 255, 0])];
    let mut frames = Vec::with_capacity(4 * SPAN);
    for bank in 0..2 {
        for pass in 0..2 {
            for step in 0..SPAN {
                let mut track = [None; TRACK];
                for position in 0..HALF {
                    if position < step && position + WIDTH > step {
                        let (first, second) = if pass == 0 {
                            (position, TRACK - position - 1)
                        } else {
                            (HALF - position - 1, HALF + position)
                        };
                        track[first] = Some(colors[0]);
                        track[second] = Some(colors[1]);
                    }
                }
                let line: Vec<[u8; 3]> = (0..lane_len)
                    .map(|i| {
                        // the fans leave off the track's last LED
                        let from = (i * (TRACK - 1) / lane_len).min(TRACK - 2);
                        let to = ((i + 1) * (TRACK - 1) / lane_len).clamp(from + 1, TRACK - 1);
                        track[from..to]
                            .iter()
                            .flatten()
                            .next()
                            .copied()
                            .unwrap_or([0; 3])
                    })
                    .collect();
                let mut frame = Vec::with_capacity(lanes * lane_len);
                for lane in 0..lanes {
                    let shown = lanes == 1 || (lane < lanes.div_ceil(2)) == (bank == 0);
                    if shown {
                        frame.extend_from_slice(&line);
                    } else {
                        frame.extend(std::iter::repeat_n([0; 3], lane_len));
                    }
                }
                frames.push(frame);
            }
        }
    }
    let interval_ms = fan_ms / frames.len() as f64;
    Some((frames, interval_ms))
}

/// A Lian Li effect drawn for a plain strip, as frames a set time apart.
pub struct StripFrames {
    pub frames: Vec<Vec<[u8; 3]>>,
    /// Exact, so the loop doesn't slowly slide away from the Lian Li devices' loops.
    pub interval_ms: f64,
}

impl StripFrames {
    pub fn loop_ms(&self) -> f64 {
        self.interval_ms.max(0.1) * self.frames.len().max(1) as f64
    }

    /// The frame showing `ms` into the effect.
    pub fn frame_at(&self, ms: i64) -> &[[u8; 3]] {
        let behind = (ms as f64).rem_euclid(self.loop_ms());
        let at = (behind / self.interval_ms.max(0.1)) as usize % self.frames.len().max(1);
        &self.frames[at]
    }
}

/// L-Connect's own frames for a Lian Li effect on a strip of `leds` LEDs (an OpenRGB device),
/// drawn by its strip renderer and fitted to the length; None for anything else, or in a
/// chain, which only RGBable's versions can do. Kept once drawn, since devices ask for a frame
/// many times a second.
pub fn strip_frames(effect: &Effect, leds: usize) -> Option<std::sync::Arc<StripFrames>> {
    lianli_strip(effect, leds, false)
}

/// [`strip_frames`] for a ring of `leds` LEDs (the HydroShift II OLED ring), where effects
/// drawn for a ring such as Electric current keep their ring path.
pub fn ring_frames(effect: &Effect, leds: usize) -> Option<std::sync::Arc<StripFrames>> {
    lianli_strip(effect, leds, true)
}

fn lianli_strip(effect: &Effect, leds: usize, ring: bool) -> Option<std::sync::Arc<StripFrames>> {
    use lianli_media::rgb::universal;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static DRAWN: OnceLock<Mutex<HashMap<String, Option<Arc<StripFrames>>>>> = OnceLock::new();

    let mode = effect.mode.filter(|_| effect.kind == EffectKind::Lianli)?;
    let duel = mode == lianli_shared::rgb::RgbMode::Duel;
    if leds == 0
        || !(duel || universal::MODES.contains(&mode))
        || effect.travel_span().is_some()
        || effect.turn.is_some()
    {
        return None;
    }
    let locked = LOCK_LOOPS.load(Ordering::Relaxed);
    let key = format!(
        "{}|{leds}|{locked}|{ring}",
        serde_json::to_string(effect).ok()?
    );
    let drawn = DRAWN.get_or_init(Default::default);
    if let Some(found) = drawn.lock().ok()?.get(&key) {
        return found.clone();
    }
    if duel {
        let made = duel_frames(effect, 1, leds).map(|(frames, interval_ms)| {
            Arc::new(StripFrames {
                frames,
                interval_ms,
            })
        });
        let mut cache = drawn.lock().ok()?;
        cache.insert(key, made.clone());
        return made;
    }
    let colors = if effect.colors.is_empty() {
        vec![[255, 255, 255]]
    } else {
        effect.colors.iter().take(6).copied().collect()
    };
    let rgb = RgbEffect {
        mode,
        colors,
        speed: effect.speed.clamp(1, 5) - 1,
        brightness: 4,
        direction: if effect.reverse {
            RgbDirection::CounterClockwise
        } else {
            RgbDirection::Clockwise
        },
        scope: RgbScope::All,
        disabled: false,
    };
    // the renderer draws 60 to 255 LEDs; shorter devices take an even sample
    let ring_path = !ring && mode == lianli_shared::rgb::RgbMode::ElectricCurrent;
    let drawn_len = if ring_path { 60 } else { leds.clamp(60, 255) };
    let made = universal::render(&rgb, drawn_len).ok().map(|animation| {
        let level = f32::from(effect.brightness.min(100)) / 100.0;
        let frames = animation
            .frames
            .iter()
            .map(|f| {
                if ring_path {
                    return from_both_ends(f, leds, level);
                }
                // each LED shows the brightest point of its stretch, so short flashes such as
                // the bolts aren't skipped on a device with few LEDs
                (0..leds)
                    .map(|i| {
                        let from = (i * drawn_len / leds).min(f.len() - 1);
                        let to = ((i + 1) * drawn_len / leds).clamp(from + 1, f.len());
                        let c = f[from..to]
                            .iter()
                            .copied()
                            .max_by_key(|c| c.iter().map(|&v| u16::from(v)).sum::<u16>())
                            .unwrap_or([0; 3]);
                        c.map(|v| (f32::from(v) * level).round() as u8)
                    })
                    .collect()
            })
            .collect();
        let interval_ms = f64::from(animation.interval_hundredths.max(1)) / 160.0;
        let frames: Vec<Vec<[u8; 3]>> = frames;
        let stretch = loop_stretch(effect, interval_ms * frames.len() as f64);
        Arc::new(StripFrames {
            frames,
            interval_ms: interval_ms * stretch,
        })
    });
    let mut cache = drawn.lock().ok()?;
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(key, made.clone());
    made
}

/// Electric current is drawn for a fan ring: a 31-step path runs both ways round from LED 47
/// and meets on the far side. On a straight device the path runs in from both ends instead
/// and meets in the middle.
fn from_both_ends(ring: &[[u8; 3]], leds: usize, level: f32) -> Vec<[u8; 3]> {
    const STEPS: usize = 31;
    let step = |k: usize| ring[47 - k];
    let half = leds.div_ceil(2).max(1);
    (0..leds)
        .map(|i| {
            let from_end = i.min(leds - 1 - i);
            let first = from_end * STEPS / half;
            let last = ((from_end + 1) * STEPS / half).clamp(first + 1, STEPS);
            let c = (first..last)
                .map(step)
                .max_by_key(|c| c.iter().map(|&v| u16::from(v)).sum::<u16>())
                .unwrap_or([0; 3]);
            c.map(|v| (f32::from(v) * level).round() as u8)
        })
        .collect()
}

/// The L-Connect effect that looks the same as an RGBable one. The effect list shows each of
/// these once; a device that has the Lian Li version plays that, which is drawn by L-Connect's
/// own renderer and makes a smaller upload.
// No Runway: Lian Li's is a few dots creeping over a lit background, nothing like RGBable's
// blocks running along, so it read as doing nothing.
fn lianli_twin(kind: EffectKind) -> Option<lianli_shared::rgb::RgbMode> {
    use lianli_shared::rgb::RgbMode;
    Some(match kind {
        EffectKind::Static => RgbMode::Static,
        EffectKind::Rainbow => RgbMode::Rainbow,
        EffectKind::Breathing => RgbMode::Breathing,
        EffectKind::ColorCycle => RgbMode::ColorCycle,
        EffectKind::Meteor => RgbMode::Meteor,
        EffectKind::Ripple => RgbMode::Ripple,
        EffectKind::Twinkle => RgbMode::Twinkle,
        EffectKind::Drizzle => RgbMode::Drizzling,
        _ => return None,
    })
}

/// Swaps effects for their Lian Li twins where this device has them, except in a flow or turns,
/// which only RGBable's versions can do.
const FAN_ROW: RgbRenderProfile = RgbRenderProfile {
    family: RgbRenderFamily::SlV4,
    fan_count: 3,
    led_count: 156,
    right_attach: false,
};

fn native_versions(lighting: &Lighting, profile: RgbRenderProfile) -> Lighting {
    let modes: Vec<_> = lianli_media::rgb::parameters::for_scope(profile, RgbScope::All)
        .iter()
        .map(|p| p.mode)
        .collect();
    // A Strimer only takes Lian Li's own version when the fans do too: Lian Li's Strimer
    // Ripple, say, runs its own timing and colors, so it would never line up with the fans
    // drawing RGBable's. Drizzle is the exception: the fans copy the Strimers' own.
    let fan_modes: Vec<_> = lianli_media::rgb::parameters::for_scope(FAN_ROW, RgbScope::All)
        .iter()
        .map(|p| p.mode)
        .collect();
    let shared = |kind: EffectKind, mode| {
        profile.family != RgbRenderFamily::Strimer
            || fan_modes.contains(&mode)
            || kind == EffectKind::Drizzle
    };
    let swap = |e: &Option<Effect>| {
        e.clone().map(|e| match lianli_twin(e.kind) {
            // a drizzle with its own trail is drawn by RGBable; the Strimers' own can't do it
            Some(mode)
                if modes.contains(&mode)
                    && shared(e.kind, mode)
                    && e.travel_span().is_none()
                    && e.turn.is_none()
                    && e.trail.is_none() =>
            {
                Effect {
                    kind: EffectKind::Lianli,
                    mode: Some(mode),
                    ..e
                }
            }
            _ => e,
        })
    };
    Lighting {
        inner: swap(&lighting.inner),
        outer: swap(&lighting.outer),
        lanes: lighting.lanes.iter().map(swap).collect(),
    }
}

/// Stretches a Lian Li loop to fit the fans' loop of its effect when loops are locked.
fn lock_to_fans(frames: &mut Frames, lighting: &Lighting, profile: RgbRenderProfile) {
    let Some(effect) = [&lighting.inner, &lighting.outer]
        .into_iter()
        .chain(lighting.lanes.iter())
        .flatten()
        .find(|e| e.kind == EffectKind::Lianli)
    else {
        return;
    };
    if frames.frames.len() < 2 {
        return;
    }
    let interval = f64::from(frames.timing.interval_hundredths.max(1));
    let fans = profile.fan_count > 0 && profile.family != RgbRenderFamily::Strimer;
    let stretch = loop_stretch_with(effect, frames.frames.len() as f64 * interval / 160.0, fans);
    if (stretch - 1.0).abs() < 1e-6 {
        return;
    }
    frames.timing.interval_hundredths = (interval * stretch).round().clamp(1.0, 6_553_599.0) as u32;
    if frames.timing.secondary_frame_count > 0 {
        frames.timing.secondary_interval_ticks =
            (f64::from(frames.timing.secondary_interval_ticks) * stretch)
                .round()
                .clamp(1.0, f64::from(u16::MAX)) as u16;
    }
}

/// Drizzle on SL fans, sideways across the whole row the way Lian Li's meteor runs: the
/// inner ring of every fan is one track and the outer ring another, so drops run on through
/// the fans, and the two rings drop at different times.
fn fan_drizzle(lighting: &Lighting, profile: RgbRenderProfile) -> Option<Frames> {
    const PER_FAN: usize = 13;
    let effect = lighting.primary()?;
    let fans = usize::from(profile.fan_count);
    let same = |e: &Option<Effect>| e.as_ref().is_none_or(|e| e == effect);
    if profile.family != RgbRenderFamily::SlV4
        || !(1..=4).contains(&fans)
        || usize::from(profile.led_count) != fans * 52
        || !same(&lighting.inner)
        || !same(&lighting.outer)
        || !matches!(
            effect.generic().kind,
            EffectKind::Drizzle | EffectKind::DrizzleOver
        )
        || effect.taking_turns().is_some()
        || effect.span.is_some_and(|s| s.len < 1000)
    {
        return None;
    }
    let effect = effect.generic();
    let len = fans * PER_FAN;
    let count = (effect.drizzle_drops() * 2 * len).max(2);
    let frames = (0..count)
        .map(|n| {
            let phase = n as f32 / count as f32;
            // the inner and outer rings drop at different times
            let rings = [0, 1].map(|ring| effect.drizzle_track(len, ring, phase));
            let mut frame = vec![[0; 3]; fans * 52];
            for fan in 0..fans {
                for (ring, offset) in [(0, 0), (1, SL_V4_POSITIONS)] {
                    let slot = fan * SL_V4_SLOTS_PER_FAN + offset;
                    frame[slot..slot + PER_FAN]
                        .copy_from_slice(&rings[ring][fan * PER_FAN..(fan + 1) * PER_FAN]);
                }
            }
            frame
        })
        .collect();
    let interval_ms = f64::from(effect.period_ms().max(1)) / count as f64;
    Some(Frames {
        frames,
        timing: RgbPlaybackTiming {
            interval_hundredths: (interval_ms * 160.0).round().max(100.0) as u32,
            ..Default::default()
        },
    })
}

/// Drizzle on color, or Drizzle with its own trail, on a Strimer: each lane is its own track and starts at its own point,
/// so drops come down the lanes at different times the way the Strimers' own Drizzling does,
/// rather than in a line across them.
fn strimer_drizzle(lighting: &Lighting, profile: RgbRenderProfile) -> Option<Frames> {
    let lanes = lane_count(Some(profile));
    let effect = lighting.primary()?;
    if lanes == 0
        || lighting.lanes.iter().flatten().any(|e| e != effect)
        || !matches!(
            effect.generic().kind,
            EffectKind::Drizzle | EffectKind::DrizzleOver
        )
        || effect.travel_span().is_some()
        || effect.turn.is_some()
    {
        return None;
    }
    let effect = effect.generic();
    let lane_len = usize::from(profile.led_count) / lanes;
    let over = effect.kind == EffectKind::DrizzleOver;
    let palette = &effect.colors()[usize::from(over)..];
    let palette = if palette.is_empty() {
        effect.colors()
    } else {
        palette
    };
    // Every drop color in the loop makes it longer. Past what a Strimer reliably takes,
    // each lane cycles fewer colors (each lane a different set) rather than the motion
    // getting choppy.
    let mut best = None;
    for per_lane in (1..=palette.len()).rev() {
        let lane_effects: Vec<Effect> = (0..lanes)
            .map(|lane| {
                let mut colors: Vec<[u8; 3]> = if over {
                    vec![effect.colors()[0]]
                } else {
                    Vec::new()
                };
                colors.extend((0..per_lane).map(|j| palette[(lane + j) % palette.len()]));
                Effect {
                    colors,
                    ..effect.clone()
                }
            })
            .collect();
        let count = (per_lane * 2 * lane_len).max(2);
        let frames = (0..count)
            .map(|n| {
                let phase = n as f32 / count as f32;
                lane_effects
                    .iter()
                    .enumerate()
                    .flat_map(|(lane, e)| e.drizzle_track(lane_len, lane, phase))
                    .collect()
            })
            .collect();
        let frames = Frames {
            frames,
            timing: RgbPlaybackTiming {
                interval_hundredths: (u64::from(lane_effects[0].period_ms()) * 160 / count as u64)
                    as u32,
                ..Default::default()
            },
        };
        let fits = frames
            .compressed_len()
            .is_ok_and(|len| len <= STRIMER_DRIZZLE_BUDGET);
        best = Some(frames);
        if fits {
            break;
        }
    }
    best
}

/// Strimer uploads near the 3 KB limit often go unconfirmed and get cut down, so drizzles
/// aim lower.
/// How long an Hourglass LED takes to fade on or off.
const HOURGLASS_FADE_MS: f32 = 70.0;

const STRIMER_DRIZZLE_BUDGET: usize = 2048;

/// Twinkle on a wireless device, timed like RGBable's Twinkle on every other device (Lian
/// Li's own runs about 1.7 times slower) and as many frames as fit, so it fades smoothly.
fn wireless_twinkle(lighting: &Lighting, profile: RgbRenderProfile) -> Option<Frames> {
    const BLOCK: usize = 26;
    const BUDGET: usize = 2400;
    let effect = lighting.primary()?;
    if effect.generic().kind != EffectKind::Twinkle
        || lighting.inner.as_ref() != lighting.outer.as_ref() && lighting.outer.is_some()
        || lighting.lanes.iter().flatten().any(|e| e != effect)
        || effect.travel_span().is_some()
        || effect.turn.is_some()
    {
        return None;
    }
    let effect = effect.generic();
    let leds = usize::from(profile.led_count);
    let mut best = None;
    for count in [128usize, 100, 80, 64, 48] {
        let frames = Frames {
            frames: (0..count)
                .map(|n| effect.twinkle_blocks(leds, BLOCK, n as f32 / count as f32))
                .collect(),
            timing: RgbPlaybackTiming {
                interval_hundredths: (u64::from(effect.period_ms()) * 160 / count as u64) as u32,
                ..Default::default()
            },
        };
        let fits = frames.compressed_len().is_ok_and(|len| len <= BUDGET);
        best = Some(frames);
        if fits {
            break;
        }
    }
    best
}

/// Ripple on a Strimer, from the middle of the cable out along and across the lanes, in
/// the fans' timing and colors.
fn strimer_ripple(lighting: &Lighting, profile: RgbRenderProfile) -> Option<Frames> {
    // Lian Li's reaches the next lanes out once the middle ones have grown about 5 LEDs
    // each way, so the lanes count as about that far apart
    const LANE_GAP: f32 = 5.5;
    const BUDGET: usize = 2048;
    let lanes = lane_count(Some(profile));
    let effect = lighting.primary()?;
    if lanes == 0
        || lighting.lanes.iter().flatten().any(|e| e != effect)
        || effect.generic().kind != EffectKind::Ripple
        || effect.travel_span().is_some()
        || effect.turn.is_some()
    {
        return None;
    }
    let effect = effect.generic();
    let lane_len = usize::from(profile.led_count) / lanes;
    let mut best = None;
    for count in [150usize, 120, 100, 75, 60, 48, 36] {
        let count = count * effect.colors().len().max(2) / 2;
        let frames = Frames {
            frames: (0..count)
                .map(|n| effect.ripple_lanes(lanes, lane_len, LANE_GAP, n as f32 / count as f32))
                .collect(),
            timing: RgbPlaybackTiming {
                interval_hundredths: (u64::from(effect.period_ms()) * 160 / count as u64) as u32,
                ..Default::default()
            },
        };
        let fits = frames.compressed_len().is_ok_and(|len| len <= BUDGET);
        best = Some(frames);
        if fits {
            break;
        }
    }
    best
}

/// Duel on a Strimer, which L-Connect doesn't have there (see [`duel_frames`]).
fn strimer_duel(lighting: &Lighting, profile: RgbRenderProfile) -> Option<Frames> {
    let lanes = lane_count(Some(profile));
    let effect = lighting.primary()?;
    if lanes == 0
        || lighting.lanes.iter().flatten().any(|e| e != effect)
        || effect.kind != EffectKind::Lianli
        || effect.mode != Some(lianli_shared::rgb::RgbMode::Duel)
        || effect.travel_span().is_some()
        || effect.turn.is_some()
    {
        return None;
    }
    let (frames, interval_ms) = duel_frames(effect, lanes, usize::from(profile.led_count) / lanes)?;
    Some(Frames {
        frames,
        timing: RgbPlaybackTiming {
            interval_hundredths: (interval_ms * 160.0).round() as u32,
            ..Default::default()
        },
    })
}

pub fn wireless_frames(
    lighting: &Lighting,
    base: &[[u8; 3]],
    zones: &[usize],
    profile: Option<RgbRenderProfile>,
    budget: usize,
    slowest_ms: u32,
    first_ms: u32,
) -> Result<Frames> {
    let twins = profile.map(|p| native_versions(lighting, p));
    if let Some((mut native, p)) = profile.and_then(|p| {
        wireless_twinkle(lighting, p)
            .or_else(|| strimer_ripple(lighting, p))
            .or_else(|| lianli_frames(twins.as_ref().unwrap_or(lighting), base, p))
            .or_else(|| strimer_duel(lighting, p))
            .or_else(|| strimer_drizzle(lighting, p))
            .or_else(|| fan_drizzle(lighting, p))
            .map(|f| (f, p))
    }) {
        lock_to_fans(&mut native, twins.as_ref().unwrap_or(lighting), p);
        let eased = lighting
            .primary()
            .is_some_and(|e| e.mode == Some(lianli_shared::rgb::RgbMode::Hourglass));
        if eased {
            native = native.eased(HOURGLASS_FADE_MS);
        }
        // a fade keeps reading as a fade in a few steps, but a color gradient would band
        let levels: &[u32] = if eased { &[32, 16, 8, 4] } else { &[32, 16] };
        // fades fill an upload right up, and Strimers get unreliable near the full budget
        let budget = if eased && p.family == RgbRenderFamily::Strimer {
            budget.min(STRIMER_DRIZZLE_BUDGET)
        } else {
            budget
        };
        let mut step = 1;
        loop {
            let full = native.clone_frames().decimated(step);
            // round fades (as eased frames have) before dropping frames, as for the rest
            let mut candidate = full.clone_frames();
            for &n in levels {
                if candidate.compressed_len()? <= budget {
                    break;
                }
                candidate = full.quantized(n);
            }
            if candidate.compressed_len()? <= budget || candidate.frames.len() <= 2 {
                return Ok(candidate);
            }
            step *= 2;
        }
    }
    // Strimers get unreliable near the full budget (see STRIMER_DRIZZLE_BUDGET)
    let budget = match profile {
        Some(p) if p.family == RgbRenderFamily::Strimer => budget.min(STRIMER_DRIZZLE_BUDGET),
        _ => budget,
    };
    let mut interval = first_ms;
    loop {
        let full = generic_frames(lighting, base, zones, profile, interval);
        // Smooth fades (a scanner's tail, a wave) compress badly. Rounding the brightness
        // to 32 or 16 steps is hard to see and fits two to four times the frames, which
        // shows far more than the steps do.
        let mut frames = full.clone_frames();
        for levels in [32, 16] {
            if frames.frames.len() <= 1 || frames.compressed_len()? <= budget {
                break;
            }
            frames = full.quantized(levels);
        }
        let fits = frames.frames.len() <= MAX_WIRELESS_FRAMES && frames.compressed_len()? <= budget;
        if frames.frames.len() == 1 || fits || interval >= slowest_ms {
            if frames.frames.len() > 1 && !fits {
                return still(lighting, base, zones, profile).context("effect too large");
            }
            return Ok(frames);
        }
        interval *= 2;
    }
}

/// The first frame of the lighting, held still.
pub fn still(
    lighting: &Lighting,
    base: &[[u8; 3]],
    zones: &[usize],
    profile: Option<RgbRenderProfile>,
) -> Result<Frames> {
    let mut frames = generic_frames(lighting, base, zones, profile, 1000);
    frames.frames.truncate(1);
    frames.timing = RgbPlaybackTiming::from_millis(5000);
    Ok(frames)
}

/// Frames for the editor's preview: one SL Flex fan, inner ring then outer ring (26 LEDs).
pub type PreviewFrames = (Vec<Vec<[u8; 3]>>, u32);

pub fn preview(effect: Effect) -> Result<PreviewFrames, String> {
    if effect.kind == EffectKind::Script {
        crate::script::check(effect.script.as_deref().unwrap_or(""), &effect.colors)?;
    }
    let profile = RgbRenderProfile {
        family: RgbRenderFamily::SlV4,
        fan_count: 1,
        led_count: 52,
        right_attach: false,
    };
    let mut lighting = Lighting::default();
    lighting.apply(effect, true, 0);
    let base = vec![[0, 0, 0]; 52];
    let frames = lianli_frames(&lighting, &base, profile)
        .unwrap_or_else(|| generic_frames(&lighting, &base, &[52], Some(profile), 40));
    let step = frames.frames.len().div_ceil(150).max(1);
    let frames = frames.decimated(step);
    let interval_ms = (frames.timing.interval_hundredths / 160).max(10);
    Ok((
        frames
            .frames
            .into_iter()
            .map(|f| f[..26].to_vec())
            .collect(),
        interval_ms,
    ))
}

/// The effect on a straight strip of LEDs, for the effect panel's live strip: Lian Li's own
/// effects as L-Connect draws them on a strip, the rest as RGBable draws any strip.
pub fn preview_strip(effect: Effect, leds: usize) -> Result<PreviewFrames, String> {
    if let Some(strip) = strip_frames(&effect, leds) {
        let step = strip.frames.len().div_ceil(150).max(1);
        let frames: Vec<_> = strip.frames.iter().step_by(step).cloned().collect();
        return Ok((
            frames,
            (strip.interval_ms * step as f64).round().max(10.0) as u32,
        ));
    }
    if effect.kind == EffectKind::Lianli {
        return preview(effect);
    }
    if effect.kind == EffectKind::Script {
        crate::script::check(effect.script.as_deref().unwrap_or(""), &effect.colors)?;
    }
    let mut lighting = Lighting::default();
    lighting.apply(effect, true, 0);
    let frames = generic_frames(&lighting, &vec![[0, 0, 0]; leds], &[leds], None, 40);
    let step = frames.frames.len().div_ceil(150).max(1);
    let frames = frames.decimated(step);
    let interval_ms = (frames.timing.interval_hundredths / 160).max(10);
    Ok((frames.frames, interval_ms))
}

/// An L-Connect effect the editor can offer, with what it accepts on SL Flex fans.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LianliEffect {
    pub mode: lianli_shared::rgb::RgbMode,
    pub whole: bool,
    pub side: bool,
    pub min_colors: u8,
    pub max_colors: u8,
    pub per_fan_colors: bool,
    pub directions: Vec<lianli_shared::rgb::RgbDirection>,
    pub speed: bool,
    /// Runs on a single Strimer lane, taking `lane_colors` colors there.
    pub lane: bool,
    pub lane_colors: u8,
    pub lane_directions: Vec<lianli_shared::rgb::RgbDirection>,
}

pub fn lianli_effects() -> Vec<LianliEffect> {
    use lianli_media::rgb::parameters::for_scope;
    let profile = RgbRenderProfile {
        family: RgbRenderFamily::SlV4,
        fan_count: 3,
        led_count: 156,
        right_attach: false,
    };
    let whole = for_scope(profile, RgbScope::All);
    let side = for_scope(profile, RgbScope::Inner);
    let mut list: Vec<LianliEffect> = Vec::new();
    for (parameters, is_whole) in whole
        .iter()
        .map(|p| (p, true))
        .chain(side.iter().map(|p| (p, false)))
    {
        if parameters.mode == lianli_shared::rgb::RgbMode::Off {
            continue;
        }
        if let Some(existing) = list.iter_mut().find(|e| e.mode == parameters.mode) {
            if is_whole {
                existing.whole = true;
            } else {
                existing.side = true;
            }
            continue;
        }
        list.push(LianliEffect {
            mode: parameters.mode,
            whole: is_whole,
            side: !is_whole,
            min_colors: parameters.min_colors,
            max_colors: parameters.max_colors,
            per_fan_colors: parameters.per_fan_colors,
            directions: parameters.directions.clone(),
            speed: parameters.supports_speed,
            lane: false,
            lane_colors: 0,
            lane_directions: Vec::new(),
        });
    }
    let strimer = RgbRenderProfile {
        family: RgbRenderFamily::Strimer,
        fan_count: 0,
        led_count: 116,
        right_attach: false,
    };
    for parameters in for_scope(strimer, RgbScope::Segment1) {
        if parameters.mode == lianli_shared::rgb::RgbMode::Off {
            continue;
        }
        let index = match list.iter().position(|e| e.mode == parameters.mode) {
            Some(index) => index,
            None => {
                list.push(LianliEffect {
                    mode: parameters.mode,
                    whole: false,
                    side: false,
                    min_colors: parameters.min_colors,
                    max_colors: parameters.max_colors,
                    per_fan_colors: false,
                    directions: Vec::new(),
                    speed: parameters.supports_speed,
                    lane: false,
                    lane_colors: 0,
                    lane_directions: Vec::new(),
                });
                list.len() - 1
            }
        };
        let entry = &mut list[index];
        entry.lane = true;
        entry.lane_colors = parameters.max_colors;
        entry.lane_directions = parameters.directions.clone();
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_effect_panel_strip_has_one_color_per_led() {
        let meteor = Effect {
            kind: EffectKind::Meteor,
            ..Effect::default()
        };
        let (frames, interval) = preview_strip(meteor, 30).unwrap();
        assert!(frames.len() > 1 && frames.len() <= 150 && interval >= 10);
        assert!(frames.iter().all(|f| f.len() == 30));
        let drizzling = Effect {
            kind: EffectKind::Lianli,
            mode: Some(lianli_shared::rgb::RgbMode::Drizzling),
            ..Effect::default()
        };
        assert!(!preview_strip(drizzling, 30).unwrap().0.is_empty());
    }

    /// The frame a device plays when the master clock reads `ticks`.
    fn playing(frames: &Frames, ticks: u32) -> u8 {
        let index = u64::from(ticks) * 100 / u64::from(frames.timing.interval_hundredths);
        frames.frames[(index % frames.frames.len() as u64) as usize][0][0]
    }

    #[test]
    fn loops_last_exactly_one_period() {
        for (period, count) in [(9295, 232), (2400, 60), (9342, 233), (7777, 194)] {
            let n = whole_interval_count(period, count);
            assert!(n <= count && n >= count / 2);
            if n != count || u64::from(period) * 160 % count as u64 == 0 {
                assert_eq!(
                    u64::from(period) * 160 % n as u64,
                    0,
                    "{period} {count} -> {n}"
                );
            }
        }
    }

    #[test]
    fn loops_play_in_step_with_the_shared_clock_whatever_the_master_clock_reads() {
        let loop_of = || Frames {
            frames: (0..10u8).map(|i| vec![[i, 0, 0]]).collect(),
            timing: RgbPlaybackTiming {
                interval_hundredths: 16_000,
                ..RgbPlaybackTiming::default()
            },
        };
        let now = Instant::now();
        let expected = |delay: i64| ((clock_ms_at(now) - delay).rem_euclid(1000) / 100) as u8;
        for ticks in [0u32, 37, 1_234_567, 4_000_000_000] {
            let aligned = loop_of().on_clock(0, Some((ticks, now)));
            let got = playing(&aligned, ticks);
            assert!(
                got.abs_diff(expected(0)) <= 1 || got.abs_diff(expected(0)) == 9,
                "ticks {ticks}: {got}"
            );
            let delayed = loop_of().on_clock(300, Some((ticks, now)));
            let got = playing(&delayed, ticks);
            assert!(
                got.abs_diff(expected(300)) <= 1 || got.abs_diff(expected(300)) == 9,
                "ticks {ticks}: {got}"
            );
        }
    }

    fn sl_v4(fans: u8) -> RgbRenderProfile {
        RgbRenderProfile {
            family: RgbRenderFamily::SlV4,
            fan_count: fans,
            led_count: u16::from(fans) * 52,
            right_attach: false,
        }
    }

    fn solid(color: [u8; 3]) -> Effect {
        Effect {
            colors: vec![color],
            ..Effect::default()
        }
    }

    #[test]
    fn sl_v4_sides_land_in_each_fans_first_26_slots() {
        let mut lighting = Lighting::default();
        lighting.apply(
            Effect {
                side: Side::Inner,
                ..solid([255, 0, 0])
            },
            true,
            0,
        );
        lighting.apply(
            Effect {
                side: Side::Outer,
                ..solid([0, 0, 255])
            },
            true,
            0,
        );
        let base = vec![[9, 9, 9]; 156];
        let frames = generic_frames(&lighting, &base, &[52, 52, 52], Some(sl_v4(3)), 40);
        let frame = &frames.frames[0];
        for fan in 0..3 {
            assert_eq!(frame[fan * 26], [255, 0, 0]);
            assert_eq!(frame[fan * 26 + 12], [255, 0, 0]);
            assert_eq!(frame[fan * 26 + 13], [0, 0, 255]);
            assert_eq!(frame[fan * 26 + 25], [0, 0, 255]);
        }
        assert!(frame[78..].iter().all(|c| *c == [0, 0, 0]));
    }

    #[test]
    fn one_side_effect_keeps_the_other_side_plain() {
        let mut lighting = Lighting::default();
        lighting.apply(
            Effect {
                side: Side::Outer,
                ..solid([0, 255, 0])
            },
            true,
            0,
        );
        let base = vec![[7, 7, 7]; 52];
        let frame = &generic_frames(&lighting, &base, &[52], Some(sl_v4(1)), 40).frames[0];
        assert_eq!(frame[0], [7, 7, 7]);
        assert_eq!(frame[13], [0, 255, 0]);
    }

    #[test]
    fn saved_sides_round_trip() {
        let mut lighting = Lighting::default();
        lighting.apply(solid([1, 1, 1]), true, 0);
        let (effect, outer) = lighting.to_saved();
        assert!(outer.is_none());
        assert_eq!(Lighting::from_saved(effect, outer, Vec::new()), lighting);
        lighting.apply(
            Effect {
                side: Side::Outer,
                ..solid([2, 2, 2])
            },
            true,
            0,
        );
        let (effect, outer) = lighting.to_saved();
        assert_eq!(Lighting::from_saved(effect, outer, Vec::new()), lighting);
    }

    #[test]
    fn duel_plays_on_strips_and_strimers_in_step_with_the_fans() {
        let duel = Effect {
            kind: EffectKind::Lianli,
            mode: Some(lianli_shared::rgb::RgbMode::Duel),
            colors: vec![[255, 0, 0], [0, 0, 255]],
            ..Default::default()
        };
        let fan = fan_loop_ms(&duel).expect("fans have Duel");
        let strip = strip_frames(&duel, 30).expect("strip frames");
        assert!((strip.loop_ms() - fan).abs() < 1e-6);
        // red comes in from the start, blue from the end
        let early = &strip.frames[3];
        assert_eq!(early[0], [255, 0, 0]);
        assert_eq!(early[29], [0, 0, 255]);
        let mut lighting = Lighting::default();
        lighting.apply(duel, true, 4);
        let profile = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 116,
            right_attach: false,
        };
        let frames = strimer_duel(&lighting, profile).expect("strimer frames");
        assert_eq!(frames.frames.len(), 100);
        assert_eq!(frames.frames[3][0], [255, 0, 0]);
        // the first bank lights the first two lanes only
        assert!(frames.frames[3][58..].iter().all(|c| *c == [0; 3]));
        let loop_ms = 100.0 * f64::from(frames.timing.interval_hundredths) / 160.0;
        assert!((loop_ms - fan).abs() < 1.0);
    }

    #[test]
    fn locked_loops_fit_whole_fan_loops() {
        let electric = Effect {
            kind: EffectKind::Lianli,
            mode: Some(lianli_shared::rgb::RgbMode::ElectricCurrent),
            ..Default::default()
        };
        let fan = fan_loop_ms(&electric).expect("fans have Electric current");
        let strip = strip_frames(&electric, 12).expect("frames").loop_ms();
        let fitted = strip * stretch_to(fan, strip);
        let per_fan = fan / fitted;
        assert!((per_fan - per_fan.round()).abs() < 1e-9 && per_fan >= 1.0);
        // never more than the nearest whole fit away
        assert!((fitted / strip - 1.0).abs() < 0.2);
        assert!((stretch_to(10_400.0, 6_050.0) * 6_050.0 - 5_200.0).abs() < 1e-6);
        assert!((stretch_to(6_050.0, 10_400.0) * 10_400.0 - 12_100.0).abs() < 1e-6);
    }

    #[test]
    fn openrgb_devices_play_lian_lis_own_electric_current() {
        let electric = Effect {
            kind: EffectKind::Lianli,
            mode: Some(lianli_shared::rgb::RgbMode::ElectricCurrent),
            colors: vec![[255, 0, 0]],
            ..Effect::default()
        };
        let strip = strip_frames(&electric, 12).expect("frames");
        assert!(strip.frames.iter().all(|f| f.len() == 12));
        // the bolts flash white over the chosen color
        let all: std::collections::BTreeSet<[u8; 3]> =
            strip.frames.iter().flatten().copied().collect();
        assert!(all.iter().any(|c| c.iter().all(|&v| v > 250)), "{all:?}");
        assert!(all.iter().any(|c| c[0] > 250 && c[1] == 0), "{all:?}");
        // RGBable's own effects keep their own drawing
        assert!(strip_frames(&Effect::default(), 12).is_none());
    }

    #[test]
    fn merged_effects_play_their_lian_li_twin_except_in_a_flow() {
        let meteor = Effect {
            kind: EffectKind::Meteor,
            colors: vec![[255, 0, 0]],
            ..Effect::default()
        };
        let native = native_versions(&Lighting::whole(meteor.clone()), sl_v4(3));
        assert_eq!(native.inner.as_ref().unwrap().kind, EffectKind::Lianli);
        let flowing = Effect {
            span: Some(crate::effects::Span { start: 0, len: 500 }),
            ..meteor
        };
        let kept = native_versions(&Lighting::whole(flowing), sl_v4(3));
        assert_eq!(kept.inner.unwrap().kind, EffectKind::Meteor);
    }

    #[test]
    fn drizzle_in_a_flow_stays_strimer_drizzle() {
        let profile = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 116,
            right_attach: false,
        };
        let drizzle = Effect {
            kind: EffectKind::Drizzle,
            colors: vec![[0, 0, 255]],
            span: Some(crate::effects::Span {
                start: 500,
                len: 250,
            }),
            ..Effect::default()
        };
        let swapped = native_versions(&Lighting::whole(drizzle), profile);
        assert_eq!(swapped.inner.unwrap().kind, EffectKind::Lianli);
    }

    #[test]
    fn strimer_lanes_run_their_own_effects() {
        let profile = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 116,
            right_attach: false,
        };
        let mut lighting = Lighting::whole(solid([0, 0, 255]));
        lighting.apply(
            Effect {
                lane: Some(2),
                ..solid([255, 0, 0])
            },
            false,
            4,
        );
        assert_eq!(lighting.lanes.len(), 4);
        let base = vec![[0; 3]; 116];
        let frame = &generic_frames(&lighting, &base, &[116], Some(profile), 40).frames[0];
        assert_eq!(frame[3], [0, 0, 255]);
        assert_eq!(frame[29 + 3], [255, 0, 0]);
        assert_eq!(frame[87 + 3], [0, 0, 255]);

        let native = |mode, color| Effect {
            kind: EffectKind::Lianli,
            mode: Some(mode),
            colors: vec![color],
            ..Effect::default()
        };
        let lianli = Lighting {
            lanes: vec![
                Some(native(lianli_shared::rgb::RgbMode::Static, [0, 255, 0])),
                Some(native(lianli_shared::rgb::RgbMode::Rainbow, [0, 0, 0])),
                None,
                Some(native(lianli_shared::rgb::RgbMode::Breathing, [255, 0, 0])),
            ],
            ..Lighting::default()
        };
        let frames = lianli_frames(&lianli, &base, profile).expect("L-Connect lanes");
        assert!(frames.frames.len() > 1);
        assert_eq!(frames.frames[0][3][0], 0);
        assert!(frames.frames[0][3][1] > 0);

        lighting.apply(solid([9, 9, 9]), false, 4);
        assert!(lighting.lanes.is_empty());
    }

    #[test]
    fn strimer_rows_repeat_the_same_line() {
        let profile = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 116,
            right_attach: false,
        };
        let lighting = Lighting::whole(Effect {
            kind: EffectKind::Wave,
            colors: vec![[255, 0, 0], [0, 0, 255]],
            ..Effect::default()
        });
        let frame =
            &generic_frames(&lighting, &vec![[0; 3]; 116], &[116], Some(profile), 40).frames[3];
        assert_eq!(frame[5], frame[29 + 5]);
        assert_eq!(frame[5], frame[87 + 5]);
    }

    #[test]
    fn drizzle_uses_the_strimers_own_drizzling_and_a_copy_on_fans() {
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 116,
            right_attach: false,
        };
        let drizzle = Lighting::whole(Effect {
            kind: EffectKind::Drizzle,
            colors: vec![[255, 0, 0], [0, 0, 255]],
            ..Effect::default()
        });
        let native = native_versions(&drizzle, strimer);
        assert_eq!(native.inner.as_ref().unwrap().kind, EffectKind::Lianli);
        assert_eq!(
            native.inner.unwrap().mode,
            Some(lianli_shared::rgb::RgbMode::Drizzling)
        );
        assert_eq!(native_versions(&drizzle, sl_v4(3)), drizzle);
        let render = |reverse: bool| {
            let lighting = Lighting::whole(Effect {
                reverse,
                ..drizzle.inner.clone().unwrap()
            });
            lianli_frames(
                &native_versions(&lighting, strimer),
                &[[0; 3]; 116],
                strimer,
            )
            .unwrap()
            .frames
        };
        assert_ne!(render(false), render(true), "reverse is ignored");
        let frames = wireless_frames(
            &drizzle,
            &[[0; 3]; 116],
            &[116],
            Some(strimer),
            6 * 1024,
            640,
            40,
        );
        assert!(frames.unwrap().frames.len() > 1);
    }

    #[test]
    fn warming_takes_blue_out_of_white_and_leaves_red_alone() {
        assert_eq!(balance([255, 255, 255], 0), [255, 255, 255]);
        let warm = balance([255, 255, 255], 30);
        assert!(
            warm[0] == 255 && warm[2] < warm[1] && warm[1] < 255,
            "{warm:?}"
        );
        assert_eq!(balance([255, 0, 0], 50), [255, 0, 0]);
        let cool = balance([255, 255, 255], -30);
        assert!(cool[2] == 255 && cool[0] < cool[1], "{cool:?}");
    }

    #[test]
    fn drizzle_on_color_runs_each_strimer_lane_on_its_own() {
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            led_count: 132,
            fan_count: 0,
            ..sl_v4(1)
        };
        let lighting = Lighting::whole(Effect {
            kind: EffectKind::DrizzleOver,
            colors: vec![[255, 255, 255], [255, 0, 0], [0, 0, 255]],
            ..Effect::default()
        });
        let frames = strimer_drizzle(&lighting, strimer).unwrap();
        let lane = |f: &Vec<[u8; 3]>, l: usize| f[l * 22..(l + 1) * 22].to_vec();
        assert!(frames
            .frames
            .iter()
            .any(|f| (1..6).any(|l| lane(f, l) != lane(f, 0))));
        assert!(
            frames.compressed_len().unwrap() < 3 * 1024,
            "{}",
            frames.compressed_len().unwrap()
        );
    }

    #[test]
    fn drizzle_with_its_own_trail_is_drawn_lane_by_lane_on_a_strimer() {
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            led_count: 132,
            fan_count: 0,
            ..sl_v4(1)
        };
        let drizzle = Effect {
            kind: EffectKind::Drizzle,
            colors: vec![[255, 0, 0], [0, 0, 255]],
            ..Effect::default()
        };
        // Lian Li's own trail: the Strimer plays its built-in Drizzling
        assert_eq!(
            native_versions(&Lighting::whole(drizzle.clone()), strimer)
                .primary()
                .unwrap()
                .kind,
            EffectKind::Lianli
        );
        let long = Lighting::whole(Effect {
            trail: Some(10),
            ..drizzle
        });
        assert_eq!(native_versions(&long, strimer), long);
        let frames = strimer_drizzle(&long, strimer).unwrap();
        assert!(frames.compressed_len().unwrap() < 3 * 1024);
        let lit = |f: &Vec<[u8; 3]>| f[..22].iter().filter(|c| **c != [0, 0, 0]).count();
        assert!(frames.frames.iter().map(lit).max().unwrap() >= 10);
    }

    #[test]
    fn a_colorful_strimer_drizzle_keeps_its_motion_and_fits() {
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            led_count: 116,
            fan_count: 0,
            ..sl_v4(1)
        };
        let lighting = Lighting::whole(Effect {
            kind: EffectKind::DrizzleOver,
            colors: vec![
                [255, 255, 255],
                [255, 0, 0],
                [0, 255, 0],
                [0, 0, 255],
                [255, 0, 255],
            ],
            trail: Some(12),
            ..Effect::default()
        });
        let lane_len = 116 / lane_count(Some(strimer));
        let frames = strimer_drizzle(&lighting, strimer).unwrap();
        let len = frames.compressed_len().unwrap();
        assert!(len <= STRIMER_DRIZZLE_BUDGET, "{len}");
        assert_eq!(frames.frames.len() % (2 * lane_len), 0);
    }

    #[test]
    fn ripple_on_a_strimer_keeps_time_and_color_with_the_fans() {
        let colors = vec![[255, 0, 255], [0, 255, 255], [255, 0, 128], [128, 0, 255]];
        let ripple = Lighting::whole(Effect {
            kind: EffectKind::Ripple,
            colors: colors.clone(),
            ..Effect::default()
        });
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 116,
            right_attach: false,
        };
        let render = |p: RgbRenderProfile| {
            let base = vec![[0u8; 3]; usize::from(p.led_count)];
            wireless_frames(
                &ripple,
                &base,
                &[usize::from(p.led_count)],
                Some(p),
                2900,
                2000,
                20,
            )
            .unwrap()
        };
        let (fans, strip) = (render(sl_v4(3)), render(strimer));
        let loop_ms =
            |f: &Frames| f.frames.len() as u64 * u64::from(f.timing.interval_hundredths) / 160;
        assert!(loop_ms(&fans).abs_diff(loop_ms(&strip)) <= 2);
        // the brightest LED's color at the same moments: the same ring, every color in turn
        let ring = |f: &Frames, at: f64| {
            let frame = &f.frames[(at * f.frames.len() as f64) as usize];
            let c = *frame
                .iter()
                .max_by_key(|c| c.iter().map(|&v| u32::from(v)).sum::<u32>())
                .unwrap();
            // compared by hue (ratios), since the ring's edge is dimmed
            let top = f64::from(*c.iter().max().unwrap());
            let off = |k: &[u8; 3]| {
                (0..3)
                    .map(|i| (f64::from(c[i]) / top - f64::from(k[i]) / 255.0).abs())
                    .sum::<f64>()
            };
            (0..colors.len())
                .min_by(|&a, &b| off(&colors[a]).total_cmp(&off(&colors[b])))
                .unwrap()
        };
        let seen: Vec<_> = (0..4)
            .map(|n| ring(&fans, (n as f64 + 0.3) / 4.0))
            .collect();
        assert_eq!(seen, [0, 1, 2, 3]);
        assert_eq!(
            seen,
            (0..4)
                .map(|n| ring(&strip, (n as f64 + 0.3) / 4.0))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn strimer_ripple_starts_in_the_middle_lanes_and_reaches_the_outer_ones_later() {
        let ripple = Effect {
            kind: EffectKind::Ripple,
            colors: vec![[255, 0, 255], [0, 255, 255]],
            ..Effect::default()
        };
        let gpu = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 174,
            right_attach: false,
        };
        let frames = strimer_ripple(&Lighting::whole(ripple), gpu).unwrap();
        assert!(frames.compressed_len().unwrap() <= 2048);
        assert!(frames.frames.len() >= 60, "{}", frames.frames.len());
        // the first frame an LED lights up, for the middle of a middle lane and an outer one
        let lit_at = |led: usize| {
            frames
                .frames
                .iter()
                .position(|f| f[led].iter().any(|&v| v > 100))
                .unwrap()
        };
        let middle = |lane: usize| lane * 29 + 14;
        assert!(lit_at(middle(2)) < lit_at(middle(0)));
        assert_eq!(lit_at(middle(2)), lit_at(middle(3)));
        assert_eq!(lit_at(middle(0)), lit_at(middle(5)));
        // along a lane it spreads both ways from the middle
        assert!(lit_at(middle(2)) < lit_at(2 * 29));
        assert_eq!(lit_at(2 * 29 + 4), lit_at(2 * 29 + 24));
    }

    #[test]
    fn runway_on_wireless_fans_runs_rgbables_blocks_on_every_fan() {
        let runway = Effect {
            kind: EffectKind::Runway,
            colors: vec![[255, 0, 255], [0, 255, 255]],
            ..Effect::default()
        };
        let p = sl_v4(3);
        let base = vec![[0u8; 3]; 156];
        let f = wireless_frames(
            &Lighting::whole(runway),
            &base,
            &[52, 52, 52],
            Some(p),
            2900,
            2000,
            20,
        )
        .unwrap();
        assert!(f.frames.len() >= 10);
        // each fan's LEDs sit in 26 slots of the first 78
        for fan in 0..3 {
            let lit = |fr: &Vec<[u8; 3]>| {
                fr[fan * 26..(fan + 1) * 26]
                    .iter()
                    .any(|c| c.iter().any(|&v| v > 30))
            };
            assert!(f.frames.iter().all(lit));
        }
        // the blocks move: an LED changes color during the loop
        assert!(f.frames.iter().any(|fr| fr[0] != f.frames[0][0]));
    }

    #[test]
    fn a_wave_on_a_strimer_rounds_its_fades_to_keep_its_frames() {
        let wave = Effect {
            kind: EffectKind::Wave,
            colors: vec![[255, 0, 255], [0, 255, 255]],
            ..Effect::default()
        };
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 174,
            right_attach: false,
        };
        let base = vec![[0u8; 3]; 174];
        let f = wireless_frames(
            &Lighting::whole(wave),
            &base,
            &[174],
            Some(strimer),
            3072,
            2000,
            20,
        )
        .unwrap();
        // it used to drop to 25 frames (160 ms each) to fit
        assert!(f.frames.len() >= 100, "{}", f.frames.len());
        assert!(f.compressed_len().unwrap() <= STRIMER_DRIZZLE_BUDGET);
    }

    #[test]
    fn hourglass_fades_its_leds_on_the_fans() {
        let hourglass = Effect {
            kind: EffectKind::Lianli,
            mode: Some(lianli_shared::rgb::RgbMode::Hourglass),
            colors: vec![[255, 0, 255], [0, 255, 255]],
            ..Effect::default()
        };
        let base = vec![[0u8; 3]; 156];
        let lighting = Lighting::whole(hourglass);
        let raw = lianli_frames(&lighting, &base, sl_v4(3)).unwrap();
        let sent = wireless_frames(
            &lighting,
            &base,
            &[52, 52, 52],
            Some(sl_v4(3)),
            2900,
            2000,
            20,
        )
        .unwrap();
        // fading costs room: it keeps the frame rate Lian Li's own got (half the raw frames)
        assert!(
            sent.frames.len() * 2 >= raw.frames.len(),
            "{}",
            sent.frames.len()
        );
        assert!(sent.compressed_len().unwrap() <= 2900);
        // somewhere an LED sits part way between off and on while it fades
        let partial = sent.frames.iter().flatten().any(|c| {
            let top = *c.iter().max().unwrap();
            top > 40 && top < 200
        });
        assert!(partial);
        let strimer = RgbRenderProfile {
            family: RgbRenderFamily::Strimer,
            fan_count: 0,
            led_count: 174,
            right_attach: false,
        };
        let base = vec![[0u8; 3]; 174];
        let sent =
            wireless_frames(&lighting, &base, &[174], Some(strimer), 2900, 2000, 20).unwrap();
        eprintln!(
            "strimer {} frames {} bytes",
            sent.frames.len(),
            sent.compressed_len().unwrap()
        );
        assert!(sent.compressed_len().unwrap() <= STRIMER_DRIZZLE_BUDGET);
    }

    #[test]
    fn twinkle_on_wireless_fans_is_smooth_fits_and_keeps_rgbables_speed() {
        let twinkle = Effect {
            kind: EffectKind::Twinkle,
            colors: vec![[255, 255, 255], [0, 200, 255]],
            ..Effect::default()
        };
        let frames = wireless_twinkle(&Lighting::whole(twinkle.clone()), sl_v4(3)).unwrap();
        assert!(frames.frames.len() >= 100, "{}", frames.frames.len());
        assert!(frames.compressed_len().unwrap() <= 2400);
        let loop_ms =
            frames.frames.len() as u64 * u64::from(frames.timing.interval_hundredths) / 160;
        assert!(
            loop_ms.abs_diff(u64::from(twinkle.period_ms())) < 50,
            "{loop_ms}"
        );
    }

    #[test]
    fn drizzle_on_sl_flex_fits_with_one_frame_per_led_step() {
        for colors in [1, 3, 6] {
            let drizzle = Lighting::whole(Effect {
                kind: EffectKind::Drizzle,
                colors: vec![
                    [255, 0, 0],
                    [0, 255, 0],
                    [0, 0, 255],
                    [255, 255, 0],
                    [0, 255, 255],
                    [255, 0, 255],
                ][..colors]
                    .to_vec(),
                ..Effect::default()
            });
            let frames = wireless_frames(
                &drizzle,
                &[[0; 3]; 156],
                &[52, 52, 52],
                Some(sl_v4(3)),
                6 * 1024,
                640,
                40,
            )
            .unwrap();
            println!(
                "{colors}: {} frames, {:?}, {} bytes",
                frames.frames.len(),
                frames.timing,
                frames.compressed_len().unwrap()
            );
            // drops run across all three fans: 13 steps per fan along each arc
            assert_eq!(frames.frames.len(), colors * 2 * 39, "{colors} colors");
        }
    }

    #[test]
    fn every_lianli_effect_renders_and_fits_on_sl_flex() {
        for info in lianli_effects().into_iter().filter(|i| i.whole || i.side) {
            let effect = Effect {
                kind: EffectKind::Lianli,
                mode: Some(info.mode),
                colors: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]],
                side: if info.whole { Side::Both } else { Side::Inner },
                ..Effect::default()
            };
            let mut lighting = Lighting::default();
            lighting.apply(effect.clone(), true, 0);
            if !info.whole {
                lighting.apply(
                    Effect {
                        side: Side::Outer,
                        ..effect
                    },
                    true,
                    0,
                );
            }
            let frames = lianli_frames(&lighting, &vec![[0; 3]; 156], sl_v4(3))
                .unwrap_or_else(|| panic!("{:?} did not render", info.mode));
            assert_eq!(frames.frames[0].len(), 156, "{:?}", info.mode);
            let fitted = wireless_frames(
                &lighting,
                &vec![[0; 3]; 156],
                &[52, 52, 52],
                Some(sl_v4(3)),
                6 * 1024,
                640,
                40,
            )
            .unwrap();
            assert!(
                fitted.compressed_len().unwrap() <= 6 * 1024,
                "{:?}",
                info.mode
            );
        }
    }

    #[test]
    fn custom_and_script_effects_preview_and_fit() {
        let layered = Effect {
            kind: EffectKind::Custom,
            name: Some("Neon".into()),
            layers: vec![
                crate::effects::Layer {
                    effect: Effect {
                        kind: EffectKind::RainbowWave,
                        ..Effect::default()
                    },
                    blend: crate::effects::Blend::Over,
                    opacity: 100,
                },
                crate::effects::Layer {
                    effect: Effect {
                        kind: EffectKind::Twinkle,
                        colors: vec![[255, 255, 255]],
                        ..Effect::default()
                    },
                    blend: crate::effects::Blend::Brightest,
                    opacity: 80,
                },
            ],
            ..Effect::default()
        };
        let script = Effect {
            kind: EffectKind::Script,
            script: Some(crate::script::TEMPLATE.into()),
            colors: vec![[255, 0, 128], [0, 200, 255]],
            ..Effect::default()
        };
        for effect in [layered, script] {
            let (frames, interval) = preview(effect.clone()).unwrap();
            assert!(frames.len() > 10 && frames[0].len() == 26 && interval >= 10);
            assert!(frames.iter().any(|f| f.iter().any(|c| *c != [0, 0, 0])));
            let fitted = wireless_frames(
                &Lighting::whole(effect),
                &vec![[0; 3]; 156],
                &[52, 52, 52],
                Some(sl_v4(3)),
                6 * 1024,
                640,
                40,
            )
            .unwrap();
            assert!(fitted.compressed_len().unwrap() <= 6 * 1024);
        }
        let broken = Effect {
            kind: EffectKind::Script,
            script: Some("rgb(1,".into()),
            ..Effect::default()
        };
        assert!(preview(broken).is_err());
    }

    #[test]
    fn lianli_effects_render_through_the_lian_li_renderer() {
        let lighting = Lighting::whole(Effect {
            kind: EffectKind::Lianli,
            mode: Some(lianli_shared::rgb::RgbMode::Meteor),
            colors: vec![[255, 0, 0]],
            ..Effect::default()
        });
        let frames = wireless_frames(
            &lighting,
            &vec![[0; 3]; 156],
            &[52, 52, 52],
            Some(sl_v4(3)),
            6 * 1024,
            640,
            40,
        )
        .unwrap();
        assert!(frames.frames.len() > 1);
        assert_eq!(frames.frames[0].len(), 156);
        assert!(frames.compressed_len().unwrap() <= 6 * 1024);
    }
}
