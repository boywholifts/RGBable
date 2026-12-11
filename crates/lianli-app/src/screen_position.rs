//! The HydroShift II OLED's motorized lift and tilt, as L-Connect's Hardware Position
//! Adjustment drives them (from USB captures of L-Connect 3).
//!
//! Motor 1 tilts the screen: 6 steps a degree, direction 2 towards 45°, 0° at its end stop.
//! Motor 2 lifts it: 791 steps for 8 mm, direction 1 up, 0 mm 980 steps above the bottom
//! stop (-10 mm). Calibration drives both against their stops and back to 0 mm and 0°.
//! The motors can't report where they are, so RGBable keeps the position from its last
//! calibration and only ever moves within the range.

use crate::engine::Engine;
use anyhow::{bail, Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const TILT: u8 = 1;
const LIFT: u8 = 2;
const UP: u8 = 1;
const DOWN: u8 = 2;
const TILT_TOWARD_45: u8 = 2;
const TILT_TOWARD_0: u8 = 1;
const STEPS_PER_DEGREE: u32 = 6;
const LIFT_STEPS_FOR_8_MM: i32 = 791;
pub const LIFT_RANGE_MM: (i8, i8) = (-10, 8);
pub const TILT_RANGE_DEG: (u8, u8) = (0, 45);
const SPEED_MOVE: u8 = 1;
const SPEED_CALIBRATE: u8 = 2;
const RETRY_EVERY: Duration = Duration::from_millis(500);
const GIVE_UP_AFTER: Duration = Duration::from_secs(40);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub lift_mm: i8,
    pub tilt_deg: u8,
}

/// One move at a time: the MCU drops a command sent while a motor is moving.
static MOVING: Mutex<()> = parking_lot::const_mutex(());

fn lift_steps(mm: i8) -> i32 {
    i32::from(mm) * LIFT_STEPS_FOR_8_MM / 8
}

/// Sends one move, again every half second while the MCU says a motor is still moving.
fn send(engine: &Engine, motor: u8, dir: u8, steps: u32, speed: u8) -> Result<()> {
    if steps == 0 {
        return Ok(());
    }
    let ring = engine
        .ring_controller()
        .context("the HydroShift II OLED isn't connected")?;
    let start = Instant::now();
    loop {
        if ring.try_motor(motor, dir, steps, speed)? {
            return Ok(());
        }
        if start.elapsed() > GIVE_UP_AFTER {
            bail!("the screen's motors stayed busy");
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

/// Drives both motors against their stops and back to 0 mm and 0°, as L-Connect's
/// Position Calibration does.
pub fn calibrate(engine: &Engine) -> Result<Position> {
    let _one = MOVING.lock();
    send(engine, TILT, TILT_TOWARD_0, 315, SPEED_CALIBRATE)?;
    send(engine, LIFT, DOWN, 1800, SPEED_CALIBRATE)?;
    send(engine, LIFT, UP, 980, SPEED_CALIBRATE)?;
    let home = Position::default();
    engine.update_config(|c| c.oled_position = Some(home));
    Ok(home)
}

/// Moves the screen to `target`, clamped to the range. Needs a calibration first, since
/// that's the only way to know where the screen is.
pub fn move_to(engine: &Engine, target: Position) -> Result<Position> {
    let _one = MOVING.lock();
    let Some(mut now) = engine.config().oled_position else {
        bail!("calibrate the screen's position first");
    };
    let target = Position {
        lift_mm: target.lift_mm.clamp(LIFT_RANGE_MM.0, LIFT_RANGE_MM.1),
        tilt_deg: target.tilt_deg.clamp(TILT_RANGE_DEG.0, TILT_RANGE_DEG.1),
    };
    let lift = lift_steps(target.lift_mm) - lift_steps(now.lift_mm);
    if lift != 0 {
        let dir = if lift > 0 { UP } else { DOWN };
        send(engine, LIFT, dir, lift.unsigned_abs(), SPEED_MOVE)?;
        now.lift_mm = target.lift_mm;
        engine.update_config(|c| c.oled_position = Some(now));
    }
    let tilt = i32::from(target.tilt_deg) - i32::from(now.tilt_deg);
    if tilt != 0 {
        let dir = if tilt > 0 {
            TILT_TOWARD_45
        } else {
            TILT_TOWARD_0
        };
        send(
            engine,
            TILT,
            dir,
            tilt.unsigned_abs() * STEPS_PER_DEGREE,
            SPEED_MOVE,
        )?;
        now.tilt_deg = target.tilt_deg;
        engine.update_config(|c| c.oled_position = Some(now));
    }
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_match_l_connects_moves() {
        // L-Connect: a 2 mm click is 197 steps, typing 8 mm from 0 is 791, a 5° click is 30
        assert_eq!(lift_steps(2) - lift_steps(0), 197);
        assert_eq!(lift_steps(8) - lift_steps(0), 791);
        assert_eq!(5 * STEPS_PER_DEGREE, 30);
        assert_eq!(45 * STEPS_PER_DEGREE, 270);
        // the full lift fits inside calibration's 1800-step run to the bottom stop
        assert!(980 + lift_steps(LIFT_RANGE_MM.1) < 1800);
    }
}
