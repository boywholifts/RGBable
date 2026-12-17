//! Test switches for the wireless link and a recorder of what goes over it, so changes to
//! the traffic can be measured on real hardware before they become defaults. Nothing here
//! is saved: every switch is back to its default when the app restarts.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub struct Tuning {
    pwm_keepalive_ms: AtomicU64,
    poll_ms: AtomicU64,
    hold_during_uploads: AtomicBool,
}

/// Two test runs on real hardware: the fans held their speed with 5 s between unchanged
/// fan speed messages, and the receiver gave fewer broken replies. A change is still sent
/// at once.
pub const DEFAULT_PWM_KEEPALIVE: Duration = Duration::from_secs(5);
pub const DEFAULT_POLL: Duration = Duration::from_millis(500);
pub const DEFAULT_HOLD: bool = true;
/// How long after an upload the hold keeps traffic back, for the last frames to land.
pub(super) const UPLOAD_TAIL: Duration = Duration::from_millis(150);

pub fn tuning() -> &'static Tuning {
    static TUNING: OnceLock<Tuning> = OnceLock::new();
    TUNING.get_or_init(|| Tuning {
        pwm_keepalive_ms: AtomicU64::new(DEFAULT_PWM_KEEPALIVE.as_millis() as u64),
        poll_ms: AtomicU64::new(DEFAULT_POLL.as_millis() as u64),
        // on by default since the same test runs: no unconfirmed uploads with it
        hold_during_uploads: AtomicBool::new(DEFAULT_HOLD),
    })
}

impl Tuning {
    /// How often an unchanged fan speed is sent again (1 s to 30 s).
    pub fn pwm_keepalive(&self) -> Duration {
        Duration::from_millis(self.pwm_keepalive_ms.load(Ordering::Relaxed))
    }
    pub fn set_pwm_keepalive(&self, every: Duration) {
        let ms = every.as_millis().clamp(1000, 30_000) as u64;
        self.pwm_keepalive_ms.store(ms, Ordering::Relaxed);
    }
    /// How often the receiver is asked what it hears (250 ms to 2 s).
    pub fn poll(&self) -> Duration {
        Duration::from_millis(self.poll_ms.load(Ordering::Relaxed))
    }
    pub fn set_poll(&self, every: Duration) {
        let ms = every.as_millis().clamp(250, 2000) as u64;
        self.poll_ms.store(ms, Ordering::Relaxed);
    }
    /// Hold fan speed messages and receiver questions back while an effect uploads.
    pub fn hold_during_uploads(&self) -> bool {
        self.hold_during_uploads.load(Ordering::Relaxed)
    }
    pub fn set_hold_during_uploads(&self, hold: bool) {
        self.hold_during_uploads.store(hold, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------------ uploads in flight

static UPLOADING: AtomicBool = AtomicBool::new(false);
static UPLOAD_ENDED: Mutex<Option<Instant>> = Mutex::new(None);

/// Marks an effect upload as going out until the guard drops.
pub(super) struct UploadGuard;

impl UploadGuard {
    pub(super) fn start() -> Self {
        UPLOADING.store(true, Ordering::Release);
        record(RadioEvent::UploadStart);
        UploadGuard
    }
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        UPLOADING.store(false, Ordering::Release);
        *UPLOAD_ENDED.lock() = Some(Instant::now());
        record(RadioEvent::UploadEnd);
    }
}

/// Whether other traffic should wait: the hold is on and an upload is going out or just
/// finished.
pub(super) fn holding_for_upload() -> bool {
    if !tuning().hold_during_uploads() {
        return false;
    }
    UPLOADING.load(Ordering::Acquire)
        || UPLOAD_ENDED
            .lock()
            .is_some_and(|t| t.elapsed() < UPLOAD_TAIL)
}

// ------------------------------------------------------------------ the recorder

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioEvent {
    /// A frame went out, by its command byte (0x20 lighting, 0x10 fan speed, 0x14 clock).
    Sent(u8),
    /// The receiver answered a question, whole or broken.
    Reply {
        ok: bool,
    },
    UploadStart,
    UploadEnd,
}

/// About an hour of traffic, so a forgotten recording can't grow without end.
const MAX_EVENTS: usize = 200_000;

static RECORDING: AtomicBool = AtomicBool::new(false);
static EVENTS: Mutex<Vec<(Instant, RadioEvent)>> = Mutex::new(Vec::new());
static STARTED: Mutex<Option<Instant>> = Mutex::new(None);

pub(super) fn record(event: RadioEvent) {
    if !RECORDING.load(Ordering::Relaxed) {
        return;
    }
    let mut events = EVENTS.lock();
    if events.len() < MAX_EVENTS {
        events.push((Instant::now(), event));
    }
}

pub fn start_recording() {
    EVENTS.lock().clear();
    *STARTED.lock() = Some(Instant::now());
    RECORDING.store(true, Ordering::Release);
}

pub fn stop_recording() {
    RECORDING.store(false, Ordering::Release);
}

/// Whether a recording is running, and for how long it has run (or ran).
pub fn recording() -> (bool, Option<Duration>, usize) {
    let started = *STARTED.lock();
    (
        RECORDING.load(Ordering::Relaxed),
        started.map(|t| t.elapsed()),
        EVENTS.lock().len(),
    )
}

/// The receiver's replies sorted by what went out just before each one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplyBreakdown {
    pub condition: &'static str,
    pub replies: u32,
    pub broken: u32,
}

/// How recent a frame has to be to count as "just before" a reply.
const JUST_BEFORE: Duration = Duration::from_millis(250);

/// Splits the recorded replies by what was on the air just before each: an upload, a fan
/// speed message, the clock signal, or nothing. If broken replies cluster after one of
/// them, that traffic is what to change.
pub fn breakdown() -> Vec<ReplyBreakdown> {
    breakdown_of(&EVENTS.lock())
}

pub(super) fn breakdown_of(events: &[(Instant, RadioEvent)]) -> Vec<ReplyBreakdown> {
    const CONDITIONS: [&str; 4] = [
        "During or just after an upload",
        "Just after a fan speed message",
        "Just after the clock signal",
        "Nothing else on the air",
    ];
    let mut rows: Vec<ReplyBreakdown> = CONDITIONS
        .iter()
        .map(|c| ReplyBreakdown {
            condition: c,
            ..Default::default()
        })
        .collect();
    let mut uploading = false;
    let mut last_upload_end: Option<Instant> = None;
    let mut last_pwm: Option<Instant> = None;
    let mut last_clock: Option<Instant> = None;
    let recent = |t: Option<Instant>, now: Instant| {
        t.is_some_and(|t| now.saturating_duration_since(t) <= JUST_BEFORE)
    };
    for &(at, event) in events {
        match event {
            RadioEvent::UploadStart => uploading = true,
            RadioEvent::UploadEnd => {
                uploading = false;
                last_upload_end = Some(at);
            }
            RadioEvent::Sent(super::RF_PWM_CMD) => last_pwm = Some(at),
            RadioEvent::Sent(super::RF_CLOCK_SYNC) => last_clock = Some(at),
            RadioEvent::Sent(_) => {}
            RadioEvent::Reply { ok } => {
                let row = if uploading || recent(last_upload_end, at) {
                    0
                } else if recent(last_pwm, at) {
                    1
                } else if recent(last_clock, at) {
                    2
                } else {
                    3
                };
                rows[row].replies += 1;
                rows[row].broken += u32::from(!ok);
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_sorted_by_what_went_out_just_before_them() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let events = [
            (at(0), RadioEvent::Reply { ok: true }),
            (at(100), RadioEvent::UploadStart),
            (at(150), RadioEvent::Sent(super::super::RF_SET_RGB)),
            (at(200), RadioEvent::Reply { ok: false }),
            (at(300), RadioEvent::UploadEnd),
            (at(400), RadioEvent::Reply { ok: false }),
            (at(1000), RadioEvent::Sent(super::super::RF_PWM_CMD)),
            (at(1100), RadioEvent::Reply { ok: true }),
            (at(2000), RadioEvent::Sent(super::super::RF_CLOCK_SYNC)),
            (at(2050), RadioEvent::Reply { ok: false }),
            (at(3000), RadioEvent::Reply { ok: true }),
        ];
        let rows = breakdown_of(&events);
        let counts: Vec<(u32, u32)> = rows.iter().map(|r| (r.replies, r.broken)).collect();
        assert_eq!(counts, [(2, 2), (1, 0), (1, 1), (2, 0)]);
    }

    #[test]
    fn switches_stay_within_safe_limits() {
        let t = Tuning {
            pwm_keepalive_ms: AtomicU64::new(1000),
            poll_ms: AtomicU64::new(500),
            hold_during_uploads: AtomicBool::new(false),
        };
        t.set_pwm_keepalive(Duration::from_secs(600));
        t.set_poll(Duration::from_millis(10));
        assert_eq!(t.pwm_keepalive(), Duration::from_secs(30));
        assert_eq!(t.poll(), Duration::from_millis(250));
    }
}
