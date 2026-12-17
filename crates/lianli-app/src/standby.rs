//! Startup lighting: what the PC shows while it's off (and, if chosen, locked), either a
//! lighting profile or everything dark. The Lian Li wireless devices keep a stored effect
//! through a power cycle, so it's saved to them when it's chosen or changed: they show it
//! for a few seconds while it saves, then go back to the lighting from before, and their
//! everyday lighting isn't saved over it. Nothing happens at shutdown, which used to hold
//! Windows up while every device took the profile.

use crate::engine::Engine;
use crate::lighting_profiles;
use crate::openrgb::OpenRgb;
use crate::{lights, render};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

/// How long a save waits for every wireless device to take the startup lighting: with
/// no shutdown waiting on it, long enough for each to land one at a time, with retries.
const CONFIRM_WAIT: Duration = Duration::from_secs(40);

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Windows has started shutting down or restarting: RGBable starts nothing new (OpenRGB,
/// helpers), as Windows lists anything started then as holding it up.
pub fn shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::Relaxed)
}

/// Whether there's startup lighting to put on.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wanted(config: &crate::engine::Config) -> bool {
    config.startup_dark || config.startup_profile.is_some()
}

/// Puts the startup lighting on, keeping the lighting from before, and stores it on the
/// wireless devices. Returns the devices that didn't take it, or None if there was
/// nothing to put on.
pub fn enter(engine: &Engine, openrgb: &OpenRgb, why: &str) -> Option<(String, Vec<String>)> {
    let applied = engine.update_config(|c| {
        if c.before_standby.is_some() {
            return None;
        }
        let profile = if c.startup_dark {
            None
        } else {
            let name = c.startup_profile.clone()?;
            Some(
                c.lighting_profiles
                    .iter()
                    .find(|p| p.name == name)
                    .cloned()?,
            )
        };
        c.before_standby = Some(Box::new(lighting_profiles::capture(c, "before standby")));
        match profile {
            Some(profile) => {
                lighting_profiles::apply(c, &profile);
                Some(format!("the startup profile {}", profile.name))
            }
            None => {
                c.all_off = true;
                Some("everything dark".to_string())
            }
        }
    });
    let what = applied?;
    info!("{why}: showing {what}");
    relight(engine, openrgb);
    let missed = engine.wait_for_lighting(CONFIRM_WAIT);
    engine.store_wireless_lighting();
    Some((what, missed))
}

/// Saves the startup lighting to the wireless devices, then puts the lighting from
/// before back on. Called when the startup lighting is chosen or its profile changes.
pub fn save(engine: &Engine, openrgb: &OpenRgb) {
    let config = engine.config();
    engine.hold_stored_lighting(wanted(&config));
    if !wanted(&config) {
        engine.update_config(|c| c.startup_saved = None);
        return;
    }
    // locked with the startup lighting on: it's already showing, so just store it
    if config.before_standby.is_some() {
        engine.store_wireless_lighting();
        return;
    }
    let Some((what, missed)) = enter(engine, openrgb, "Saving the startup lighting") else {
        return;
    };
    let total = engine.wireless_count();
    let saved = crate::engine::StartupSaved {
        what,
        saved: total.saturating_sub(missed.len()),
        total,
        missed,
        at_ms: crate::engine::now_ms(),
    };
    info!(
        "startup lighting saved on {} of {} wireless devices",
        saved.saved, saved.total
    );
    engine.update_config(|c| c.startup_saved = Some(saved));
    if restore(engine) {
        relight(engine, openrgb);
    }
}

/// Puts back the lighting from before the startup profile went on.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn leave(engine: &Engine, openrgb: &OpenRgb) {
    // with startup lighting set, the devices keep it stored rather than everyday lighting
    engine.hold_stored_lighting(wanted(&engine.config()));
    if restore(engine) {
        info!("back from the startup profile");
        relight(engine, openrgb);
    }
}

/// At start, before anything is shown: the lighting from before the PC went off.
pub fn restore(engine: &Engine) -> bool {
    engine.update_config(|c| {
        let Some(before) = c.before_standby.take() else {
            return false;
        };
        lighting_profiles::apply(c, &before);
        true
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
fn relight(engine: &Engine, openrgb: &OpenRgb) {
    render::WARMTH.store(engine.config().warmth, std::sync::atomic::Ordering::Relaxed);
    render::LOCK_LOOPS.store(
        engine.config().lock_loops,
        std::sync::atomic::Ordering::Relaxed,
    );
    render::restart_clock(500);
    engine.reload_lighting();
    lights::sync_openrgb_effects(engine, openrgb);
}

/// Watches Windows for shutdown, restart, sign-out and the lock screen.
#[cfg(windows)]
pub fn watch(engine: Arc<Engine>, openrgb: Arc<OpenRgb>) {
    let _ = WATCHED.set((engine, openrgb));
    let _ = std::thread::Builder::new()
        .name("session-watch".into())
        .spawn(windows_watch::run);
}

#[cfg(not(windows))]
pub fn watch(_engine: Arc<Engine>, _openrgb: Arc<OpenRgb>) {}

#[cfg(windows)]
static WATCHED: std::sync::OnceLock<(Arc<Engine>, Arc<OpenRgb>)> = std::sync::OnceLock::new();

#[cfg(windows)]
mod windows_watch {
    use super::WATCHED;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, MSG, WM_ENDSESSION, WM_QUERYENDSESSION, WM_WTSSESSION_CHANGE, WNDCLASSW,
        WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A hidden top-level window: Windows only tells those about the session ending.
    pub fn run() {
        let class = wide("RGBableSessionWatch");
        unsafe {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                tracing::warn!("couldn't watch for shutdown and the lock screen");
                return;
            }
            WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let Some((engine, openrgb)) = WATCHED.get() else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        match msg {
            // The startup lighting is already stored on the devices, so shutdown has nothing
            // to wait for: RGBable only stops starting things Windows would list as open.
            WM_QUERYENDSESSION => {
                super::SHUTTING_DOWN.store(true, super::Ordering::Relaxed);
                tracing::info!("Windows is shutting down");
                1
            }
            WM_ENDSESSION => {
                // the shutdown was called off (another app refused)
                if wparam == 0 {
                    super::SHUTTING_DOWN.store(false, super::Ordering::Relaxed);
                }
                0
            }
            WM_WTSSESSION_CHANGE => {
                match wparam as u32 {
                    WTS_SESSION_LOCK if engine.config().startup_profile_when_locked => {
                        // off the message loop: it waits for every device to take it
                        let (engine, openrgb) = (engine.clone(), openrgb.clone());
                        std::thread::spawn(move || {
                            super::enter(&engine, &openrgb, "the PC is locked");
                        });
                    }
                    WTS_SESSION_UNLOCK => super::leave(engine, openrgb),
                    _ => {}
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DeviceConfig;

    #[test]
    fn startup_profile_goes_on_and_the_lighting_from_before_comes_back() {
        let dir = std::env::temp_dir().join(format!("rgbable-standby-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = Engine::new(dir.join("config.json"));
        let openrgb = OpenRgb::new();
        engine.update_config(|c| {
            c.devices.insert(
                "fan".into(),
                DeviceConfig {
                    name: Some("Top".into()),
                    color: Some([0, 0, 255]),
                    ..DeviceConfig::default()
                },
            );
            c.devices.get_mut("fan").unwrap().color = Some([255, 0, 0]);
            let profile = lighting_profiles::capture(c, "Boot");
            c.lighting_profiles.push(profile);
            c.devices.get_mut("fan").unwrap().color = Some([0, 0, 255]);
            c.startup_profile = Some("Boot".into());
        });

        enter(&engine, &openrgb, "test");
        let during = engine.config();
        assert_eq!(during.devices["fan"].color, Some([255, 0, 0]));
        assert!(during.before_standby.is_some());
        // a second shutdown message doesn't overwrite what to come back to
        enter(&engine, &openrgb, "test");

        // the next start puts it back, as if the PC had been off
        let restarted = Engine::new(dir.join("config.json"));
        assert!(restore(&restarted));
        let after = restarted.config();
        assert_eq!(after.devices["fan"].color, Some([0, 0, 255]));
        assert_eq!(after.devices["fan"].name.as_deref(), Some("Top"));
        assert!(after.before_standby.is_none());
        assert!(!restore(&restarted));

        // dark instead of a profile: everything off, then back as it was
        restarted.update_config(|c| c.startup_dark = true);
        enter(&restarted, &openrgb, "test");
        assert!(restarted.config().all_off);
        leave(&restarted, &openrgb);
        let back = restarted.config();
        assert!(!back.all_off);
        assert_eq!(back.devices["fan"].color, Some([0, 0, 255]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
