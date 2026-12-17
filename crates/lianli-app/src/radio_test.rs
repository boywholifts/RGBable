//! The automatic wireless test run: it tries each test switch in turn for a while, with a
//! radio recording running, and writes what it found to radio-tests.txt beside the log, so
//! a change to the traffic can be judged on real hardware with nobody at the PC.

use crate::effects::{Effect, EffectKind};
use crate::engine::Engine;
use crate::openrgb::OpenRgb;
use lianli_devices::wireless::tuning::{
    self, tuning, DEFAULT_HOLD, DEFAULT_POLL, DEFAULT_PWM_KEEPALIVE,
};
use parking_lot::Mutex;
use serde::Serialize;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// Long enough for a few hundred replies and several uploads per phase.
const PHASE: Duration = Duration::from_secs(6 * 60);
/// Every device gets its lighting again this often, so each phase has uploads to watch.
const RELIGHT_EVERY: Duration = Duration::from_secs(60);
const SAMPLE_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
struct Phase {
    name: &'static str,
    pwm: Duration,
    poll: Duration,
    hold: bool,
}

/// The settings before the first test runs: fan speed every second, no hold.
const NORMAL: Phase = Phase {
    name: "Old settings",
    pwm: Duration::from_secs(1),
    poll: DEFAULT_POLL,
    hold: false,
};
/// Today's defaults: hold traffic during uploads, fan speed every 5 s.
const CANDIDATE: Phase = Phase {
    name: "Current defaults",
    pwm: DEFAULT_PWM_KEEPALIVE,
    poll: DEFAULT_POLL,
    hold: DEFAULT_HOLD,
};

/// Normal and the candidate taking turns, so a change in the room over the run (the
/// first run's two baselines differed fivefold) hits both alike.
const STEADY: [Phase; 8] = [
    NORMAL, CANDIDATE, NORMAL, CANDIDATE, NORMAL, CANDIDATE, NORMAL, CANDIDATE,
];
const SWITCHING: [Phase; 6] = [NORMAL, CANDIDATE, NORMAL, CANDIDATE, NORMAL, CANDIDATE];

/// Which test run: the same lighting re-sent, or a new effect every 90 seconds.
#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Plan {
    #[default]
    Steady,
    Switching,
    Channels,
}

impl Plan {
    fn phases(self) -> &'static [Phase] {
        match self {
            Plan::Steady => &STEADY,
            Plan::Switching => &SWITCHING,
            Plan::Channels => &[],
        }
    }
}

const SWITCH_EVERY: Duration = Duration::from_secs(45);
/// The name the lighting from before a switching run is saved under, so it can be put
/// back by hand if RGBable stops part way.
pub const SAVED_PROFILE: &str = "Before wireless test";

/// A spread of effects for the switching run: RGBable's own and Lian Li's, small uploads
/// and large, the ones with their own Strimer versions, and some that fill a device.
fn switching_effects() -> Vec<Effect> {
    let purple = [160, 60, 255];
    let cyan = [0, 220, 255];
    let pink = [255, 40, 160];
    let effect = |kind, colors: &[[u8; 3]]| Effect {
        kind,
        colors: colors.to_vec(),
        ..Effect::default()
    };
    let lianli = |mode| Effect {
        kind: EffectKind::Lianli,
        mode: Some(mode),
        colors: vec![purple, cyan],
        ..Effect::default()
    };
    use lianli_shared::rgb::RgbMode;
    vec![
        effect(EffectKind::Rainbow, &[]),
        effect(EffectKind::Meteor, &[purple, cyan]),
        effect(EffectKind::Drizzle, &[cyan, pink, purple]),
        effect(EffectKind::Breathing, &[pink]),
        effect(EffectKind::Twinkle, &[[255, 255, 255], cyan]),
        effect(EffectKind::Ripple, &[purple, cyan, pink]),
        lianli(RgbMode::Hourglass),
        effect(EffectKind::Runway, &[purple, cyan]),
        effect(EffectKind::Wave, &[cyan, purple]),
        effect(EffectKind::Static, &[purple]),
    ]
}

#[derive(Clone, Serialize, Default)]
pub struct PhaseResult {
    pub name: &'static str,
    pub replies: u64,
    pub broken: u64,
    pub uploads: u32,
    pub unconfirmed: u32,
    /// The widest swing of any fan's RPM during the phase, as a share of its median.
    pub fan_swing_pct: f64,
    pub by_condition: Vec<(&'static str, u32, u32)>,
    /// In a switching run: how each effect's turn went.
    pub by_effect: Vec<EffectTurn>,
}

/// One effect's 90 seconds on every device in a switching run.
#[derive(Clone, Serialize, Default)]
pub struct EffectTurn {
    pub effect: String,
    pub uploads: u32,
    pub unconfirmed: u32,
    /// Devices left showing a cut-down version (or a still frame) at the end of the turn.
    pub cut_down: u32,
    /// The furthest any device's clock got from the others during the turn: an effect
    /// that runs slow on a device shows up here.
    pub out_of_step_ms: i64,
}

/// The effect on every device now, and how its turn is going.
struct Turn {
    effect: String,
    start: (u32, u32),
    out_of_step_ms: i64,
}

/// How far the device furthest out of step is from the others' middle, in ms.
fn out_of_step(diag: &crate::engine::Diagnostics) -> i64 {
    let mut drifts: Vec<i64> = diag.devices.iter().filter_map(|d| d.drift_ms).collect();
    if drifts.len() < 2 {
        return 0;
    }
    drifts.sort_unstable();
    let middle = drifts[drifts.len() / 2];
    drifts.iter().map(|d| (d - middle).abs()).max().unwrap_or(0)
}

fn effect_name(effect: &Effect) -> String {
    match (effect.kind, effect.mode) {
        (EffectKind::Lianli, Some(mode)) => format!("{mode:?} (Lian Li)"),
        (kind, _) => format!("{kind:?}"),
    }
}

/// Totals for the devices' uploads so far: (uploads, unconfirmed).
fn upload_totals(engine: &Engine) -> (u32, u32) {
    engine
        .diagnostics()
        .devices
        .iter()
        .fold((0, 0), |(u, m), d| (u + d.uploads, m + d.missed))
}

fn close_turn(engine: &Engine, turn: Option<Turn>, into: &mut Vec<EffectTurn>) {
    let Some(Turn {
        effect,
        start: (uploads0, missed0),
        out_of_step_ms,
    }) = turn
    else {
        return;
    };
    let diag = engine.diagnostics();
    let (uploads, missed) = upload_totals(engine);
    into.push(EffectTurn {
        effect,
        uploads: uploads.saturating_sub(uploads0),
        unconfirmed: missed.saturating_sub(missed0),
        cut_down: diag
            .devices
            .iter()
            .filter(|d| d.wireless && d.shrink > 0)
            .count() as u32,
        out_of_step_ms,
    });
}

#[derive(Serialize, Default, Clone)]
pub struct TestRunView {
    pub running: bool,
    pub phase: Option<&'static str>,
    pub phase_index: usize,
    pub phases: usize,
    pub phase_left_s: u64,
    pub results: Vec<PhaseResult>,
}

#[derive(Default)]
pub struct TestRun {
    running: AtomicBool,
    stop: AtomicBool,
    state: Mutex<TestRunView>,
}

impl TestRun {
    pub fn view(&self) -> TestRunView {
        self.state.lock().clone()
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn start(
        self: &Arc<Self>,
        engine: Arc<Engine>,
        openrgb: Arc<OpenRgb>,
        plan: Plan,
        out: PathBuf,
    ) -> bool {
        if self.running.swap(true, Ordering::AcqRel) {
            return false;
        }
        let phases = plan.phases();
        // a switching run changes everyone's lighting, so keep what was there to put back
        if plan == Plan::Switching {
            engine.update_config(|c| {
                let saved = crate::lighting_profiles::capture(c, SAVED_PROFILE);
                c.lighting_profiles.retain(|p| p.name != SAVED_PROFILE);
                c.lighting_profiles.push(saved);
            });
        }
        self.stop.store(false, Ordering::Release);
        *self.state.lock() = TestRunView {
            running: true,
            phases: phases.len(),
            ..Default::default()
        };
        let run = self.clone();
        std::thread::Builder::new()
            .name("radio-test".into())
            .spawn(move || {
                if plan == Plan::Channels {
                    run.channel_sweep(&engine, &out);
                    run.finish();
                    return;
                }
                info!("Wireless test run ({plan:?}) started: {} phases of {} min", phases.len(), PHASE.as_secs() / 60);
                let mut effects = switching_effects().into_iter().cycle();
                for (index, phase) in phases.iter().enumerate() {
                    let switch = (plan == Plan::Switching)
                        .then_some((&*openrgb, &mut effects as &mut dyn Iterator<Item = Effect>));
                    let (result, stopped) = run.phase(&engine, index, *phase, switch);
                    info!(
                        "Wireless test {}: {} replies, {} broken, {} uploads, {} not confirmed, fans swung {:.1}%",
                        result.name, result.replies, result.broken, result.uploads, result.unconfirmed, result.fan_swing_pct
                    );
                    run.state.lock().results.push(result);
                    let _ = std::fs::write(&out, report(&run.state.lock().results));
                    if stopped {
                        info!("Wireless test run stopped part way");
                        break;
                    }
                }
                restore();
                if plan == Plan::Switching {
                    put_lighting_back(&engine, &openrgb);
                }
                let mut state = run.state.lock();
                state.running = false;
                state.phase = None;
                drop(state);
                run.running.store(false, Ordering::Release);
                info!("Wireless test run finished; results in {}", out.display());
            })
            .is_ok()
    }

    fn finish(&self) {
        restore();
        let mut state = self.state.lock();
        state.running = false;
        state.phase = None;
        drop(state);
        self.running.store(false, Ordering::Release);
    }

    /// Tries the receiver on a few channels, a few minutes each with normal traffic, and
    /// keeps the one with the fewest broken replies. After each move every device has to
    /// be heard on the new channel, or the sweep goes back to where it started and stops.
    fn channel_sweep(&self, engine: &Engine, out: &std::path::Path) {
        let Some(wireless) = engine.wireless() else {
            info!("Channel sweep: no receiver");
            return;
        };
        let start = wireless.link_stats().channel;
        let mut channels = vec![start];
        channels.extend(SWEEP_CHANNELS.iter().copied().filter(|c| *c != start));
        self.state.lock().phases = channels.len();
        info!("Channel sweep started from channel {start}: trying {channels:?}");
        let mut scores: Vec<(u8, u64, u64)> = Vec::new();
        for (index, &channel) in channels.iter().enumerate() {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            if !move_to(&wireless, channel) {
                warn!("Channel sweep: not every device followed to channel {channel}; going back to {start}");
                move_to(&wireless, start);
                break;
            }
            let name = channel_name(channel, start);
            let (result, stopped) = self.phase(engine, index, Phase { name, ..CANDIDATE }, None);
            info!(
                "Channel sweep {name}: {} replies, {} broken",
                result.replies, result.broken
            );
            scores.push((channel, result.replies, result.broken));
            self.state.lock().results.push(result);
            let _ = std::fs::write(out, report(&self.state.lock().results));
            if stopped {
                break;
            }
        }
        let share = |&(_, n, b): &(u8, u64, u64)| {
            if n == 0 {
                f64::MAX
            } else {
                b as f64 / n as f64
            }
        };
        let here = scores
            .iter()
            .find(|s| s.0 == start)
            .map(share)
            .unwrap_or(f64::MAX);
        let best = scores
            .iter()
            .min_by(|a, b| share(a).total_cmp(&share(b)))
            .copied();
        // only worth moving for a clear win, as one burst of interference can tip a phase
        let pick = match best {
            Some(best) if best.0 != start && share(&best) < here * 0.6 => best.0,
            _ => start,
        };
        if move_to(&wireless, pick) {
            engine.set_wireless_channel(
                (pick != start || engine.config().wireless_channel.is_some()).then_some(pick),
            );
            info!("Channel sweep finished: staying on channel {pick}");
        } else {
            move_to(&wireless, start);
            warn!("Channel sweep finished: back on channel {start}");
        }
    }

    fn phase(
        &self,
        engine: &Engine,
        index: usize,
        phase: Phase,
        mut switch: Option<(&OpenRgb, &mut dyn Iterator<Item = Effect>)>,
    ) -> (PhaseResult, bool) {
        let t = tuning();
        t.set_pwm_keepalive(phase.pwm);
        t.set_poll(phase.poll);
        t.set_hold_during_uploads(phase.hold);
        let before = engine.diagnostics();
        tuning::start_recording();
        let started = Instant::now();
        let mut last_relight = Instant::now() - RELIGHT_EVERY;
        let mut last_sample = Instant::now() - SAMPLE_EVERY;
        let mut by_effect = Vec::new();
        let mut turn: Option<Turn> = None;
        let mut stopped = false;
        // each fan's RPM readings, by device and fan
        let mut rpms: std::collections::BTreeMap<(String, usize), Vec<u16>> = Default::default();
        while started.elapsed() < PHASE {
            // a stopped run keeps what this phase measured so far
            if self.stop.load(Ordering::Acquire) {
                stopped = true;
                break;
            }
            {
                let mut state = self.state.lock();
                state.phase = Some(phase.name);
                state.phase_index = index;
                state.phase_left_s = PHASE.saturating_sub(started.elapsed()).as_secs();
            }
            match switch.as_mut() {
                Some((openrgb, effects)) if last_relight.elapsed() >= SWITCH_EVERY => {
                    if let Some(effect) = effects.next() {
                        close_turn(engine, turn.take(), &mut by_effect);
                        let name = effect_name(&effect);
                        info!("Wireless test: every device to {name}");
                        turn = Some(Turn {
                            effect: name,
                            start: upload_totals(engine),
                            out_of_step_ms: 0,
                        });
                        if let Err(e) = crate::lights::set_all(engine, openrgb, effect, false, true)
                        {
                            tracing::warn!("Wireless test: switching effect: {e:#}");
                        }
                    }
                    last_relight = Instant::now();
                }
                None if last_relight.elapsed() >= RELIGHT_EVERY => {
                    engine.relight_all();
                    last_relight = Instant::now();
                }
                _ => {}
            }
            if last_sample.elapsed() >= SAMPLE_EVERY {
                let diag = engine.diagnostics();
                if let Some(turn) = turn.as_mut() {
                    turn.out_of_step_ms = turn.out_of_step_ms.max(out_of_step(&diag));
                }
                for d in diag.devices {
                    for (fan, rpm) in d.rpm.iter().enumerate() {
                        if *rpm > 0 {
                            rpms.entry((d.id.clone(), fan)).or_default().push(*rpm);
                        }
                    }
                }
                last_sample = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        tuning::stop_recording();
        close_turn(engine, turn.take(), &mut by_effect);
        let after = engine.diagnostics();
        let sum = |d: &crate::engine::Diagnostics,
                   f: fn(&crate::engine::DeviceDiag) -> u32|
         -> u32 { d.devices.iter().map(f).sum() };
        let link = |d: &crate::engine::Diagnostics| {
            d.receiver
                .as_ref()
                .map_or((0, 0), |r| (r.replies_ok, r.replies_broken))
        };
        let ((ok0, bad0), (ok1, bad1)) = (link(&before), link(&after));
        let result = PhaseResult {
            name: if stopped {
                "Stopped part way"
            } else {
                phase.name
            },
            replies: (ok1 + bad1).saturating_sub(ok0 + bad0),
            broken: bad1.saturating_sub(bad0),
            uploads: sum(&after, |d| d.uploads).saturating_sub(sum(&before, |d| d.uploads)),
            unconfirmed: sum(&after, |d| d.missed).saturating_sub(sum(&before, |d| d.missed)),
            fan_swing_pct: rpms.values().map(|r| swing(r)).fold(0.0, f64::max),
            by_effect,
            by_condition: tuning::breakdown()
                .into_iter()
                .map(|r| (r.condition, r.replies, r.broken))
                .collect(),
        };
        (result, stopped)
    }
}

/// Puts back the lighting saved before a switching run.
fn put_lighting_back(engine: &Engine, openrgb: &OpenRgb) {
    let back = engine.update_config(|c| {
        let saved = c
            .lighting_profiles
            .iter()
            .find(|p| p.name == SAVED_PROFILE)
            .cloned();
        if let Some(saved) = &saved {
            crate::lighting_profiles::apply(c, saved);
            c.lighting_profiles.retain(|p| p.name != SAVED_PROFILE);
        }
        saved.is_some()
    });
    if back {
        crate::render::restart_clock(1500);
        engine.reload_lighting();
        crate::lights::sync_openrgb_effects(engine, openrgb);
        info!("Wireless test: lighting put back as it was");
    }
}

/// At start: a switching run that never finished (RGBable closed or crashed part way)
/// left its saved lighting behind, so put it back before anything is shown.
pub fn recover(engine: &Engine) {
    let back = engine.update_config(|c| {
        let saved = c
            .lighting_profiles
            .iter()
            .find(|p| p.name == SAVED_PROFILE)
            .cloned();
        if let Some(saved) = &saved {
            crate::lighting_profiles::apply(c, saved);
            c.lighting_profiles.retain(|p| p.name != SAVED_PROFILE);
        }
        saved.is_some()
    });
    if back {
        info!("A wireless test run didn't finish; put the lighting back as it was before it");
    }
}

/// Even channels spread across the band (the receiver's own is tried first).
const SWEEP_CHANNELS: [u8; 4] = [8, 18, 28, 38];

fn channel_name(channel: u8, start: u8) -> &'static str {
    const NAMES: [&str; 40] = [
        "Channel 0",
        "Channel 1",
        "Channel 2",
        "Channel 3",
        "Channel 4",
        "Channel 5",
        "Channel 6",
        "Channel 7",
        "Channel 8",
        "Channel 9",
        "Channel 10",
        "Channel 11",
        "Channel 12",
        "Channel 13",
        "Channel 14",
        "Channel 15",
        "Channel 16",
        "Channel 17",
        "Channel 18",
        "Channel 19",
        "Channel 20",
        "Channel 21",
        "Channel 22",
        "Channel 23",
        "Channel 24",
        "Channel 25",
        "Channel 26",
        "Channel 27",
        "Channel 28",
        "Channel 29",
        "Channel 30",
        "Channel 31",
        "Channel 32",
        "Channel 33",
        "Channel 34",
        "Channel 35",
        "Channel 36",
        "Channel 37",
        "Channel 38",
        "Channel 39",
    ];
    if channel == start {
        "Your channel (start)"
    } else {
        NAMES
            .get(usize::from(channel))
            .copied()
            .unwrap_or("Channel ?")
    }
}

/// Moves the receiver and every device to `channel`, then waits (up to 45 s) until every
/// device is heard on it. False if one didn't follow.
fn move_to(wireless: &lianli_devices::wireless::WirelessController, channel: u8) -> bool {
    if let Err(e) = wireless.switch_channel(channel) {
        warn!("Channel sweep: moving to channel {channel}: {e:#}");
        return false;
    }
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        let links = wireless.device_links();
        let ours: Vec<_> = links.iter().filter(|l| l.ours).collect();
        if !ours.is_empty()
            && ours
                .iter()
                .all(|l| l.channel == channel && l.heard_ago < Duration::from_secs(3))
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// Puts every switch back to its default.
fn restore() {
    let t = tuning();
    t.set_pwm_keepalive(DEFAULT_PWM_KEEPALIVE);
    t.set_poll(DEFAULT_POLL);
    t.set_hold_during_uploads(DEFAULT_HOLD);
}

/// The spread of one fan's readings (10th to 90th percentile, so one odd reading doesn't
/// count) as a share of its median.
fn swing(readings: &[u16]) -> f64 {
    if readings.len() < 3 {
        return 0.0;
    }
    let mut r = readings.to_vec();
    r.sort_unstable();
    let at = |p: f64| f64::from(r[((r.len() - 1) as f64 * p).round() as usize]);
    let median = at(0.5).max(1.0);
    (at(0.9) - at(0.1)) / median * 100.0
}

fn report(results: &[PhaseResult]) -> String {
    let mut out = String::from("RGBable wireless test run\n\nTotals by setting\n");
    let mut names: Vec<&str> = results.iter().map(|r| r.name).collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        let runs: Vec<&PhaseResult> = results.iter().filter(|r| r.name == name).collect();
        let (replies, broken) = runs
            .iter()
            .fold((0, 0), |(a, b), r| (a + r.replies, b + r.broken));
        let (uploads, missed) = runs
            .iter()
            .fold((0, 0), |(a, b), r| (a + r.uploads, b + r.unconfirmed));
        let share = |b: u64, n: u64| {
            if n > 0 {
                b as f64 / n as f64 * 100.0
            } else {
                0.0
            }
        };
        let each: Vec<String> = runs
            .iter()
            .map(|r| format!("{:.2}%", share(r.broken, r.replies)))
            .collect();
        let _ = writeln!(
            out,
            "  {name:<30} {} phases: {broken}/{replies} broken ({:.2}%), {missed}/{uploads} uploads not confirmed; by phase {}",
            runs.len(),
            share(broken, replies),
            each.join(", ")
        );
    }
    out.push('\n');
    let _ = writeln!(
        out,
        "{:<30} {:>8} {:>8} {:>8} {:>8} {:>12} {:>10}",
        "Phase", "Replies", "Broken", "Broken%", "Uploads", "Unconfirmed", "Fan swing"
    );
    for r in results {
        let pct = if r.replies > 0 {
            r.broken as f64 / r.replies as f64 * 100.0
        } else {
            0.0
        };
        let _ = writeln!(
            out,
            "{:<30} {:>8} {:>8} {:>7.2}% {:>8} {:>12} {:>9.1}%",
            r.name, r.replies, r.broken, pct, r.uploads, r.unconfirmed, r.fan_swing_pct
        );
    }
    let turns: Vec<&EffectTurn> = results.iter().flat_map(|r| &r.by_effect).collect();
    if !turns.is_empty() {
        out.push_str("\nBy effect (all phases)\n");
        let _ = writeln!(
            out,
            "  {:<24} {:>6} {:>8} {:>12} {:>16} {:>20}",
            "Effect", "Turns", "Uploads", "Unconfirmed", "Left cut down", "Most out of step"
        );
        let mut names: Vec<&str> = turns.iter().map(|t| t.effect.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            let mine: Vec<&&EffectTurn> = turns.iter().filter(|t| t.effect == name).collect();
            let sum = |f: fn(&EffectTurn) -> u32| mine.iter().map(|t| f(t)).sum::<u32>();
            let _ = writeln!(
                out,
                "  {name:<24} {:>6} {:>8} {:>12} {:>16} {:>17} ms",
                mine.len(),
                sum(|t| t.uploads),
                sum(|t| t.unconfirmed),
                sum(|t| t.cut_down),
                mine.iter().map(|t| t.out_of_step_ms).max().unwrap_or(0)
            );
        }
    }
    out.push_str("\nBroken replies by what went out just before them\n");
    for r in results {
        let _ = writeln!(out, "\n{}", r.name);
        for (condition, replies, broken) in &r.by_condition {
            if *replies > 0 {
                let _ = writeln!(
                    out,
                    "  {:<34} {:>7} replies {:>6} broken ({:.2}%)",
                    condition,
                    replies,
                    broken,
                    *broken as f64 / *replies as f64 * 100.0
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fan_swing_ignores_one_odd_reading() {
        let steady: Vec<u16> = std::iter::repeat_n(1200, 20).chain([3000]).collect();
        assert!(swing(&steady) < 1.0);
        let drifting: Vec<u16> = (0..20).map(|n| 1000 + n * 20).collect();
        assert!(swing(&drifting) > 20.0);
    }
}
