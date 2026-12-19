//! Hardware engine: wireless fans/Strimers, HydroShift II OLED Curve ring,
//! pump telemetry and the OLED video loop. Runs on background threads; the UI
//! talks to it through `Engine`'s methods.

use crate::effects::{Effect, Side};
use crate::fans::{self, Decision, FanMode, FanProfile, PumpMode};
use crate::oled_modules::{self, ModuleKind, OledModule, Readings};
use crate::render::{self, Lighting};
use crate::wired::{self, WiredPart};
use anyhow::{bail, Context, Result};
use lianli_devices::hydroshift_lcd::HydroShiftLcdController;
use lianli_devices::traits::FanDevice;
use lianli_devices::winusb::hs2_oled_led::Hs2OledLedController;
use lianli_devices::wireless::{DiscoveredDevice, WirelessController, WirelessRgbUpload};
use lianli_shared::rgb::RgbRenderProfile;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{debug, error, info, warn};

pub const RING_ID: &str = "oled-ring";
const RING_LEDS: usize = 45;
pub const IDENTIFY_STEPS: u32 = 6;
pub const IDENTIFY_STEP: Duration = Duration::from_millis(700);
const RING_FRAME: Duration = Duration::from_millis(33);
const WIRELESS_FRAME_MS: u32 = 40;
const WIRELESS_SLOWEST_FRAME_MS: u32 = 640;

// ------------------------------------------------------------------ config

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub devices: BTreeMap<String, DeviceConfig>,
    /// Every light off, whatever each device is set to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_off: bool,
    /// What All Devices was last set to, for putting a device or group back in step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_effect: Option<Effect>,
    /// The order of the devices on the Timing page, which chains and spacing follow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sequence_order: Vec<String>,
    /// The speed every device in a Flow through chain runs at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_speed: Option<u8>,
    #[serde(default)]
    pub oled_ring: Option<[u8; 3]>,
    #[serde(default)]
    pub oled: Option<OledConfig>,
    /// Where the HydroShift II OLED's motors have put the screen (screen_position.rs); none
    /// until RGBable has calibrated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oled_position: Option<crate::screen_position::Position>,
    /// Widgets drawn over the screen videos, by video path; `SHARED_WIDGETS` for the rest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub oled_modules: BTreeMap<String, Vec<OledModule>>,
    /// Widget layouts saved or imported by name, to load into the editor.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub widget_layouts: BTreeMap<String, Vec<OledModule>>,
    /// OpenRGB SDK server to read RAM / GPU / motherboard lighting from.
    #[serde(default)]
    pub openrgb_port: Option<u16>,
    #[serde(default)]
    pub update_channel: crate::updater::Channel,
    /// Install updates on the chosen channel without asking.
    #[serde(default)]
    pub auto_update: bool,
    /// The wireless channel a channel sweep picked. The receiver starts on its own each
    /// time, so this is applied again after it connects.
    #[serde(default)]
    pub wireless_channel: Option<u8>,
    /// A Windows notification when a wireless device goes missing or comes back.
    #[serde(default = "yes")]
    pub notify_missing: bool,
    #[serde(default)]
    pub groups: Vec<GroupConfig>,
    #[serde(default)]
    pub setup_done: bool,
    #[serde(default)]
    pub manage_openrgb: bool,
    /// Leave OLEDable's video folders out of the OLED library.
    #[serde(default)]
    pub oled_hide_oledable: bool,
    /// Extra folders the user added to the OLED library.
    #[serde(default)]
    pub oled_folders: Vec<PathBuf>,
    /// Files other apps (OLEDable) sent to the screen from outside the library folders,
    /// newest first, so they show in the library too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oled_sent: Vec<PathBuf>,
    /// What each LCD fan screen plays, by screen.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fan_screens: BTreeMap<String, crate::fan_screens::FanScreenConfig>,
    /// Effects the user built or wrote and saved by name.
    #[serde(default)]
    pub custom_effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openrgb_exe: Option<PathBuf>,
    /// The quick colors in the effect panel, as #rrggbb. Empty means the built-in set.
    #[serde(default)]
    pub color_presets: Vec<String>,
    /// When set, synced lighting takes this many colors from each new OLED video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oled_match: Option<u8>,
    /// Skip going dark before Everything or a group changes lighting (devices then switch
    /// one by one as they are reached).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub instant_changes: bool,
    /// White balance, -50 (cooler) to 50 (warmer).
    #[serde(default, skip_serializing_if = "is_zero_i8")]
    pub warmth: i8,
    /// Fit every Lian Li effect's loop to the fans' loop of it (render::LOCK_LOOPS).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lock_loops: bool,
    /// The screen's live video (widgets, the desktop) encoded on an NVIDIA card's NVENC.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gpu_encode: bool,
    /// Per-device fan modes from before profiles; moved into a profile on load.
    #[serde(default, skip_serializing)]
    fans: BTreeMap<String, FanMode>,
    #[serde(default)]
    pub fan_profiles: Vec<FanProfile>,
    #[serde(default)]
    pub fan_profile: usize,
    /// Fans changed by hand since the active fan profile was picked.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fan_custom: BTreeMap<String, FanMode>,
    /// Fans on a profile of their own (by name) rather than the active one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fan_profile_of: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lighting_profiles: Vec<crate::lighting_profiles::LightingProfile>,
    /// Whether the user wants RGBable to start with Windows: the registry entry is put back
    /// from this on every start, since updates and Windows can remove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_with_windows: Option<bool>,
    /// Phone control (remote.rs): RGBable's interface served to phones on the home network.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub phone_control: bool,
    /// The key paired phones send; a new key unpairs them all.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phone_key: String,
    /// The lighting profile last applied or saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting_profile: Option<String>,
    /// A lighting profile applied every time RGBable starts, instead of the last lighting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_profile: Option<String>,
    /// Every light off from shutdown until sign-in, instead of a startup profile.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub startup_dark: bool,
    /// How the last save of the startup lighting to the devices went.
    #[serde(default)]
    pub startup_saved: Option<StartupSaved>,
    /// The startup lighting changed (a new pick, or its profile edited) and hasn't been
    /// saved to the devices since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub startup_pending: bool,
    /// Which version of the startup lighting each Lian Li wireless device holds (see
    /// `Engine::stored_key`), so a save only goes to those that don't have it yet.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub startup_stored: BTreeMap<String, u64>,
    /// The same for the other devices' power-on look: their style and color.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub power_on_stored: BTreeMap<String, u64>,
    /// What the other devices were last told to show at power-on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_on_style: Option<crate::openrgb::PowerOnStyle>,
    /// Shows the startup profile while the PC is locked too, not only while it's off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub startup_profile_when_locked: bool,
    /// The lighting from before the startup profile was put on for shutdown or the lock
    /// screen, to put back when the user is back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_standby: Option<Box<crate::lighting_profiles::LightingProfile>>,
}

/// The `oled_modules` key of the layout every video without its own uses.
pub const SHARED_WIDGETS: &str = "*";

impl Config {
    /// A video's own widgets, or the shared layout.
    pub fn widgets_for(&self, file: &str) -> Vec<OledModule> {
        self.oled_modules
            .get(file)
            .or_else(|| self.oled_modules.get(SHARED_WIDGETS))
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_fan_profile(&self) -> Option<&FanProfile> {
        self.fan_profiles.get(self.fan_profile)
    }

    pub fn fan_modes(&self) -> fans::FanModes {
        fans::FanModes {
            profile: self.active_fan_profile().cloned(),
            assigned: self
                .fan_profile_of
                .iter()
                .filter_map(|(id, name)| {
                    let profile = self.fan_profiles.iter().find(|p| &p.name == name)?;
                    Some((id.clone(), profile.clone()))
                })
                .collect(),
            custom: self.fan_custom.clone(),
        }
    }

    /// Whether the active profile is a starter one that has been changed since.
    pub fn fan_profile_restorable(&self) -> bool {
        self.active_fan_profile().is_some_and(|p| {
            fans::starter_profile(&p.name)
                .is_some_and(|s| s.all_fans != p.all_fans || !p.fans.is_empty() || s.pump != p.pump)
        })
    }

    fn add_fan_profiles(&mut self) {
        if self.fan_profiles.is_empty() {
            self.fan_profiles = fans::starter_profiles();
            self.fan_profile = fans::STARTER_ACTIVE;
        }
        if !self.fans.is_empty() {
            self.fan_profiles.push(FanProfile {
                name: "Custom".into(),
                all_fans: FanMode::Motherboard,
                fans: std::mem::take(&mut self.fans),
                pump: PumpMode::Unchanged,
            });
            self.fan_profile = self.fan_profiles.len() - 1;
        }
        self.fan_profile = self.fan_profile.min(self.fan_profiles.len() - 1);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceConfig {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    /// SL Flex outer-ring effect when it differs from `effect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer_effect: Option<Effect>,
    /// OpenRGB addressable zone sizes the user set, by zone index.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub zone_sizes: BTreeMap<usize, usize>,
    /// How far behind the others this device runs its effect, so identical devices don't move in step.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay_ms: u32,
    /// Runs moving effects across the device's fans, or through a chain of devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<crate::effects::Span>,
    /// This device's time slot when devices take turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<crate::effects::Span>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Runs effects the other way to everything else, kept when Sync everything sets a new one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversed: bool,
    /// Lights off; the saved lighting stays for when it's turned back on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// Its own white balance (-50 cooler to 50 warmer) instead of the global one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmth: Option<i8>,
    /// For an ASUS board's first header: the Polymo panel picture the lighting shows on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polymo: Option<crate::openrgb::Polymo>,
    /// A Strimer's lanes when they run their own effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lanes: Vec<Option<Effect>>,
}

impl DeviceConfig {
    /// The delay the device actually starts with: none while it's in a chain, which keeps
    /// its start-times delay for when it leaves.
    pub fn start_delay(&self) -> u32 {
        let chained = |s: &Option<crate::effects::Span>| s.is_some_and(|s| s.len < 1000);
        // these always flow through, so a start time would only break them up
        let whole = [&self.effect, &self.outer_effect]
            .into_iter()
            .flatten()
            .any(Effect::flow_only);
        if chained(&self.span) || chained(&self.turn) || whole {
            0
        } else {
            self.delay_ms
        }
    }

    pub fn lighting(&self) -> Lighting {
        Lighting::from_saved(
            self.effect.clone(),
            self.outer_effect.clone(),
            self.lanes.clone(),
        )
    }
}

fn is_zero_i8(value: &i8) -> bool {
    *value == 0
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl DeviceConfig {
    pub fn in_sync(&self) -> bool {
        !self.hidden && self.sync.unwrap_or(true)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OledConfig {
    pub file: PathBuf,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_fit")]
    pub fit: String,
    /// Showing a Windows monitor (aio_monitor) instead of `file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<OledMonitor>,
}

/// The OLED as a monitor: landscape or portrait, and turned the other way up if it's
/// mounted that way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct OledMonitor {
    #[serde(default)]
    pub portrait: bool,
    #[serde(default)]
    pub flip: bool,
}

fn default_fps() -> u32 {
    30
}
fn default_fit() -> String {
    "cover".into()
}

pub fn load_config(path: &Path) -> Config {
    let mut config = read_config(path);
    config.add_fan_profiles();
    config
}

/// The copy kept from the last good save, for when the settings file is lost (a power cut
/// while it was being written leaves it empty).
fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn parse_config(path: &Path) -> Option<Result<Config, serde_json::Error>> {
    let text = std::fs::read_to_string(path).ok()?;
    // Windows PowerShell writes UTF-8 with a byte-order mark; serde_json rejects it.
    Some(serde_json::from_str(text.trim_start_matches('\u{feff}')))
}

fn read_config(path: &Path) -> Config {
    match parse_config(path) {
        Some(Ok(config)) => config,
        found => {
            if let Some(Err(e)) = &found {
                error!("{} is not valid: {e}", path.display());
                // kept, not overwritten, in case it can be mended by hand
                let broken = path.with_extension("json.broken");
                if let Err(e) = std::fs::copy(path, &broken) {
                    warn!("keeping {}: {e}", broken.display());
                }
            }
            let backup = backup_path(path);
            match parse_config(&backup) {
                Some(Ok(config)) => {
                    warn!("using the last good settings, {}", backup.display());
                    config
                }
                _ => {
                    if found.is_some() {
                        error!("no usable backup either; starting with defaults");
                    }
                    Config::default()
                }
            }
        }
    }
}

/// Writes the settings so a power cut can't leave them empty: to a temporary file, flushed
/// to disk, then swapped in. The file being replaced is kept as the backup first.
fn write_config_safely(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let temp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    if parse_config(path).is_some_and(|parsed| parsed.is_ok()) {
        let _ = std::fs::copy(path, backup_path(path));
    }
    std::fs::rename(&temp, path)
}

// ------------------------------------------------------------------ public view types

#[derive(Serialize)]
pub struct Diagnostics {
    pub version: &'static str,
    pub uptime_s: u64,
    pub status: String,
    pub screen: String,
    pub receiver: Option<ReceiverDiag>,
    pub devices: Vec<DeviceDiag>,
    /// Devices the receiver hears that belong to another receiver.
    pub nearby: Vec<NearbyDiag>,
    /// Every wireless device we know of: heard now or missing, and how often it dropped.
    pub presence: Vec<PresenceDiag>,
    /// Devices going missing and coming back, newest first.
    pub presence_events: Vec<PresenceEvent>,
}

#[derive(Serialize)]
pub struct ReceiverDiag {
    pub connected: bool,
    pub waiting: bool,
    pub channel: u8,
    pub master_mac: String,
    pub replies_ok: u64,
    pub replies_broken: u64,
    pub broken_last_minute: u32,
    pub broken_last_hour: u32,
    pub last_reply_ms: Option<u64>,
    pub last_error: Option<String>,
    pub last_error_ms: Option<u64>,
    pub resets: u32,
    pub reconnects: u32,
    pub tx_failures: u32,
}

#[derive(Serialize)]
pub struct DeviceDiag {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub model: String,
    pub wireless: bool,
    pub heard_ms: Option<u64>,
    pub channel: Option<u8>,
    pub rpm: Vec<u16>,
    pub pwm: Vec<u8>,
    pub showing: bool,
    pub frames: usize,
    pub bytes: usize,
    pub frame_ms: u32,
    pub shrink: u8,
    pub uploads: u32,
    pub missed: u32,
    pub sent_ms: Option<u64>,
    pub confirmed_ms: Option<u64>,
    pub drift_ms: Option<i64>,
}

#[derive(Serialize)]
pub struct NearbyDiag {
    pub mac: String,
    pub channel: u8,
    pub heard_ms: u64,
}

/// How the startup lighting's save to the devices went, shown in Settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StartupSaved {
    pub what: String,
    pub saved: usize,
    pub total: usize,
    /// Devices that didn't confirm it.
    pub missed: Vec<String>,
    pub at_ms: u64,
}

pub fn now_ms() -> u64 {
    epoch_ms(SystemTime::now())
}

fn yes() -> bool {
    true
}

/// A device counts as missing after the receiver hasn't heard it for this long.
const MISSING_AFTER: Duration = Duration::from_secs(30);
const PRESENCE_EVENTS: usize = 100;

#[derive(Default)]
struct Presence {
    devices: BTreeMap<String, Seen>,
    events: std::collections::VecDeque<PresenceEvent>,
}

#[derive(Clone)]
struct Seen {
    name: String,
    last_heard: Option<Instant>,
    missing: bool,
    drops: u32,
    last_drop: Option<SystemTime>,
}

/// A device going missing or coming back, for the diagnostics history and notifications.
#[derive(Clone, Serialize)]
pub struct PresenceEvent {
    pub id: String,
    pub name: String,
    pub missing: bool,
    /// Milliseconds since 1970, for the page to show as a local time.
    pub at_ms: u64,
    /// When it went missing: how long it had been since it was last heard.
    pub unheard_s: u64,
    /// Something else that happened to it, such as a save it missed, instead of going
    /// missing or coming back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct PresenceDiag {
    pub id: String,
    pub name: String,
    pub missing: bool,
    pub heard_ms: Option<u64>,
    pub drops: u32,
    pub last_drop_ms: Option<u64>,
}

fn epoch_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn is_mac_id(id: &str) -> bool {
    id.len() == 17
        && id
            .split(':')
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
#[test]
fn only_mac_ids_count_as_wireless_devices() {
    assert!(is_mac_id("70:88:e3:e5:66:e1"));
    assert!(!is_mac_id("keyboard"));
    assert!(!is_mac_id("70:88:e3:e5:66"));
}

fn mac_text(mac: &[u8; 6]) -> String {
    mac.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub default_name: String,
    /// "fans", "strimer" or "ring"
    pub kind: &'static str,
    pub model: String,
    pub fans: u8,
    pub leds: usize,
    pub color: Option<[u8; 3]>,
    pub rpm: Vec<u16>,
    /// Current speed of each fan, in percent.
    pub speed: Vec<u8>,
    pub fan_mode: FanMode,
    /// Changed by hand since the fan profile was picked.
    pub fan_custom: bool,
    /// The fan profile it's on.
    pub fan_profile: String,
    pub effect: Option<Effect>,
    pub outer_effect: Option<Effect>,
    pub lane_effects: Vec<Option<Effect>>,
    pub sides: bool,
    pub lanes: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Telemetry {
    pub pump_rpm: Option<u16>,
    pub coolant_c: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OledView {
    pub file: Option<String>,
    pub fit: String,
    pub fps: u32,
    pub state: String,
    pub modules: BTreeMap<String, Vec<OledModule>>,
    pub layouts: BTreeMap<String, Vec<OledModule>>,
    pub monitor: Option<OledMonitor>,
}

// ------------------------------------------------------------------ controllers

enum Target {
    Wireless { mac: [u8; 6] },
    Ring(Arc<Hs2OledLedController>),
    Wired(Arc<WiredPart>),
}

struct Controller {
    id: String,
    /// The name shown until the user names it, when the id doesn't make a good one.
    default_name: Option<String>,
    kind: &'static str,
    model: String,
    fans: u8,
    leds: usize,
    zones: Vec<usize>,
    target: Target,
    profile: Option<RgbRenderProfile>,
    lighting: Mutex<Lighting>,
    colors: Mutex<Vec<[u8; 3]>>,
    dirty: AtomicBool,
    identifying: AtomicBool,
    /// Turned off: shows black whatever its lighting is.
    dark: AtomicBool,
    /// Its own white balance, or render::GLOBAL_WARMTH.
    warmth: std::sync::atomic::AtomicI8,
    /// The device has confirmed (or was given up on for) its latest lighting.
    settled: AtomicBool,
    /// How its lighting uploads have gone, for the diagnostics page.
    diag: Mutex<LightingDiag>,
    /// While it's being shown the startup lighting to store: that lighting's start time
    /// and chain, which can differ from the everyday ones in the settings.
    preview: Mutex<Option<Layout>>,
    /// Being saved to: its effect may only lose a few shades to fit, never frames.
    saving: AtomicBool,
    /// It confirmed its latest lighting (rather than being given up on).
    confirmed: AtomicBool,
    /// How far that confirmed lighting was cut down (0 is full size).
    landed_level: std::sync::atomic::AtomicU8,
    /// Frames in the full-size version of what it was last given (0 until one is drawn).
    full_frames: std::sync::atomic::AtomicUsize,
}

/// A device's start time and chain settings, as prepared uploads use them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    delay: u32,
    span: Option<crate::effects::Span>,
    turn: Option<crate::effects::Span>,
    chain_speed: Option<u8>,
}

impl Layout {
    fn of(config: &Config, id: &str) -> Self {
        let (delay, span, turn) = config
            .devices
            .get(id)
            .map_or((0, None, None), |d| (d.start_delay(), d.span, d.turn));
        Layout {
            delay,
            span,
            turn,
            chain_speed: config.chain_speed,
        }
    }
}

/// The largest cut a stored startup effect may have: level 1 only uses fewer shades in its
/// fades, while level 2 and up drop frames (choppy) or end on a still frame.
const STORE_LEVEL: u8 = 1;

#[derive(Default, Clone)]
struct LightingDiag {
    frames: usize,
    bytes: usize,
    frame_ms: u32,
    /// How far the effect had to be cut down to land (0 is full size).
    shrink: u8,
    uploads: u32,
    /// Uploads the device never confirmed.
    missed: u32,
    sent_at: Option<Instant>,
    confirmed_at: Option<Instant>,
    drift_ms: Option<i64>,
}

impl Controller {
    fn set_all(&self, color: [u8; 3]) {
        *self.colors.lock() = vec![color; self.leds];
        self.dirty.store(true, Ordering::Release);
    }

    fn is_dark(&self) -> bool {
        self.dark.load(Ordering::Acquire) && !self.identifying.load(Ordering::Acquire)
    }

    /// The lighting to send: none while it's turned off.
    fn shown_lighting(&self) -> Lighting {
        if self.is_dark() {
            Lighting::default()
        } else {
            self.lighting.lock().clone()
        }
    }

    fn shown_colors(&self) -> Vec<[u8; 3]> {
        if self.is_dark() {
            vec![[0, 0, 0]; self.leds]
        } else {
            self.colors.lock().clone()
        }
    }
}

// ------------------------------------------------------------------ engine

pub struct Engine {
    config_path: PathBuf,
    config: Mutex<Config>,
    status: RwLock<String>,
    wireless: RwLock<Option<Arc<WirelessController>>>,
    hold_stored: AtomicBool,
    ring: RwLock<Option<Arc<Hs2OledLedController>>>,
    started: Instant,
    /// When each wireless device was last heard and how often it dropped out.
    presence: Mutex<Presence>,
    /// One settings write at a time: two at once share the temporary file, and the one
    /// that finishes second could put older settings back.
    save_lock: Mutex<()>,
    wired: RwLock<Vec<Arc<WiredPart>>>,
    aios: RwLock<Vec<Arc<HydroShiftLcdController>>>,
    controllers: RwLock<Vec<Arc<Controller>>>,
    telemetry: RwLock<Telemetry>,
    last_coolant: RwLock<Option<(u8, Instant)>>,
    oled_state: RwLock<String>,
    pub fan_screens: crate::fan_screens::FanScreens,
    oled_stop: Mutex<Arc<AtomicBool>>,
    oled_thread: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Engine {
    pub fn new(config_path: PathBuf) -> Arc<Self> {
        let config = load_config(&config_path);
        Arc::new(Self {
            config_path,
            config: Mutex::new(config),
            status: RwLock::new("Starting".into()),
            wireless: RwLock::new(None),
            hold_stored: AtomicBool::new(false),
            ring: RwLock::new(None),
            started: Instant::now(),
            presence: Mutex::default(),
            save_lock: Mutex::new(()),
            wired: RwLock::new(Vec::new()),
            aios: RwLock::new(Vec::new()),
            controllers: RwLock::new(Vec::new()),
            telemetry: RwLock::new(Telemetry::default()),
            last_coolant: RwLock::new(None),
            oled_state: RwLock::new("Off".into()),
            fan_screens: Default::default(),
            oled_stop: Mutex::new(Arc::new(AtomicBool::new(false))),
            oled_thread: Mutex::new(None),
        })
    }

    pub fn config(&self) -> Config {
        self.config.lock().clone()
    }

    /// Notes which wireless devices the receiver can hear, and returns the ones that went
    /// missing or came back since the last call. Called every few seconds.
    pub fn track_presence(&self) -> Vec<PresenceEvent> {
        let Some(wireless) = self.wireless() else {
            return Vec::new();
        };
        let now = Instant::now();
        let links = wireless.device_links();
        let views = self.devices();
        let config = self.config();
        // every wireless device we know of: the ones heard now and the ones set up before
        let mut known: Vec<String> = config
            .devices
            .keys()
            .filter(|id| is_mac_id(id))
            .cloned()
            .collect();
        for link in links.iter().filter(|l| l.ours) {
            let id = mac_text(&link.mac);
            if !known.contains(&id) {
                known.push(id);
            }
        }
        let mut presence = self.presence.lock();
        let mut events = Vec::new();
        for id in known {
            let heard = links
                .iter()
                .find(|l| mac_text(&l.mac) == id)
                .map(|l| now.checked_sub(l.heard_ago).unwrap_or(now));
            let name = views
                .iter()
                .find(|v| v.id == id)
                .map(|v| v.name.clone())
                .or_else(|| config.devices.get(&id).and_then(|d| d.name.clone()))
                .unwrap_or_else(|| format!("Wireless device {id}"));
            let seen = presence.devices.entry(id.clone()).or_insert(Seen {
                name: name.clone(),
                last_heard: None,
                missing: false,
                drops: 0,
                last_drop: None,
            });
            seen.name = name;
            if heard.is_some() {
                seen.last_heard = heard;
            }
            // a device never heard this session counts from when RGBable started
            let since = seen.last_heard.unwrap_or(self.started);
            let missing = now.duration_since(since) > MISSING_AFTER;
            if missing != seen.missing {
                seen.missing = missing;
                if missing {
                    seen.drops += 1;
                    seen.last_drop = Some(SystemTime::now());
                }
                events.push(PresenceEvent {
                    id: id.clone(),
                    name: seen.name.clone(),
                    missing,
                    at_ms: epoch_ms(SystemTime::now()),
                    unheard_s: now.duration_since(since).as_secs(),
                    note: None,
                });
            }
        }
        for event in &events {
            if event.missing {
                warn!(
                    "{} ({}) went missing: not heard for {} s",
                    event.name, event.id, event.unheard_s
                );
            } else {
                info!("{} ({}) is back", event.name, event.id);
            }
            presence.events.push_back(event.clone());
            if presence.events.len() > PRESENCE_EVENTS {
                presence.events.pop_front();
            }
        }
        events
    }

    fn presence_diag(&self) -> (Vec<PresenceDiag>, Vec<PresenceEvent>) {
        let presence = self.presence.lock();
        let devices = presence
            .devices
            .iter()
            .map(|(id, seen)| PresenceDiag {
                id: id.clone(),
                name: seen.name.clone(),
                missing: seen.missing,
                heard_ms: seen.last_heard.map(|t| t.elapsed().as_millis() as u64),
                drops: seen.drops,
                last_drop_ms: seen.last_drop.map(epoch_ms),
            })
            .collect();
        (devices, presence.events.iter().rev().cloned().collect())
    }

    /// A live picture of the receiver, the devices and how their lighting is landing, for
    /// the diagnostics page.
    pub fn diagnostics(&self) -> Diagnostics {
        let ms = |d: Duration| d.as_millis() as u64;
        let wireless = self.wireless.read().clone();
        let receiver = wireless.as_ref().map(|w| {
            let link = w.link_stats();
            ReceiverDiag {
                connected: link.connected,
                waiting: link.waiting_for_receiver,
                channel: link.channel,
                master_mac: mac_text(&link.master_mac),
                replies_ok: link.replies_ok,
                replies_broken: link.replies_broken,
                broken_last_minute: link.broken_last_minute,
                broken_last_hour: link.broken_last_hour,
                last_reply_ms: link.last_reply_ago.map(ms),
                last_error: link.last_error.as_ref().map(|(_, e)| e.clone()),
                last_error_ms: link.last_error.as_ref().map(|(ago, _)| ms(*ago)),
                resets: link.resets,
                reconnects: link.reconnects,
                tx_failures: link.tx_failures,
            }
        });
        let links = wireless
            .as_ref()
            .map(|w| w.device_links())
            .unwrap_or_default();
        let views = self.devices();
        let controllers = self.controllers.read().clone();
        let mut devices: Vec<DeviceDiag> = controllers
            .iter()
            .map(|ctl| {
                let view = views.iter().find(|v| v.id == ctl.id);
                let diag = ctl.diag.lock().clone();
                let link = match &ctl.target {
                    Target::Wireless { mac } => links.iter().find(|l| &l.mac == mac),
                    _ => None,
                };
                DeviceDiag {
                    id: ctl.id.clone(),
                    name: view.map_or_else(|| ctl.id.clone(), |v| v.name.clone()),
                    kind: ctl.kind,
                    model: ctl.model.clone(),
                    wireless: matches!(ctl.target, Target::Wireless { .. }),
                    heard_ms: link.map(|l| ms(l.heard_ago)),
                    channel: link.map(|l| l.channel),
                    rpm: link.map(|l| l.fan_rpms.clone()).unwrap_or_default(),
                    pwm: link.map(|l| l.pwm.clone()).unwrap_or_default(),
                    showing: ctl.settled.load(Ordering::Acquire),
                    frames: diag.frames,
                    bytes: diag.bytes,
                    frame_ms: diag.frame_ms,
                    shrink: diag.shrink,
                    uploads: diag.uploads,
                    missed: diag.missed,
                    sent_ms: diag.sent_at.map(|t| ms(t.elapsed())),
                    confirmed_ms: diag.confirmed_at.map(|t| ms(t.elapsed())),
                    drift_ms: diag.drift_ms,
                }
            })
            .collect();
        devices.sort_by_key(|d| !d.wireless);
        let ours: Vec<String> = devices.iter().map(|d| d.id.clone()).collect();
        let nearby = links
            .iter()
            .filter(|l| !l.ours && !ours.contains(&mac_text(&l.mac)))
            .map(|l| NearbyDiag {
                mac: mac_text(&l.mac),
                channel: l.channel,
                heard_ms: ms(l.heard_ago),
            })
            .collect();
        let (presence, presence_events) = self.presence_diag();
        Diagnostics {
            version: env!("CARGO_PKG_VERSION"),
            uptime_s: self.started.elapsed().as_secs(),
            status: self.status(),
            screen: self.oled_state.read().clone(),
            receiver,
            devices,
            nearby,
            presence,
            presence_events,
        }
    }

    pub fn status(&self) -> String {
        self.status.read().clone()
    }

    fn set_status(&self, status: impl Into<String>) {
        let status = status.into();
        info!("status: {status}");
        *self.status.write() = status;
    }

    fn save_config(&self) {
        let _one = self.save_lock.lock();
        // taken inside the lock, so the last write is always the newest settings
        let config = self.config.lock().clone();
        match serde_json::to_string_pretty(&config) {
            Ok(text) => {
                if let Err(e) = write_config_safely(&self.config_path, &text) {
                    warn!("saving {}: {e}", self.config_path.display());
                }
            }
            Err(e) => warn!("serialising config: {e}"),
        }
    }

    /// Bring hardware up on a background thread. The UI is usable immediately
    /// and shows `status()` while this runs.
    pub fn start(self: &Arc<Self>) {
        let engine = self.clone();
        thread::Builder::new()
            .name("engine-start".into())
            .spawn(move || {
                if let Err(e) = engine.bring_up() {
                    error!("start-up failed: {e:#}");
                    engine.set_status(format!("Error: {e:#}"));
                }
            })
            .expect("spawn engine thread");
    }

    const FAN_KEEPER_TICK: Duration = Duration::from_secs(1);
    const PUMP_REFRESH: Duration = Duration::from_secs(30);
    const FAN_REFRESH: Duration = Duration::from_secs(10);

    /// Wireless fans keep whatever speed they were last given, and one that resets comes back
    /// stopped, so each second every fan device not at its speed is given it. Motherboard mode follows
    /// the board's fan signal, which the dongle measures on its fan cable; SL V3 fans do that
    /// themselves once told to.
    fn keep_fans_spinning(&self, wireless: &WirelessController) {
        wireless.set_fg_sync(true);
        let mut warned_no_signal = false;
        let mut pump_sent: Option<(PumpMode, Instant)> = None;
        // Speeds go out when a fan isn't at its speed, and now and then regardless: sending
        // every fan its speed every second crowded out lighting uploads on the radio.
        let mut last_sent: BTreeMap<[u8; 6], Instant> = BTreeMap::new();
        loop {
            master_clock(wireless);
            let board = wireless.motherboard_pwm();
            let coolant = self.last_coolant.read().map(|(c, at)| (c, at.elapsed()));
            let modes = self.config.lock().fan_modes();
            let mut needs_board = false;
            for device in wireless.devices().into_iter().filter(|d| d.fan_count > 0) {
                let mode = modes.get(&device.mac_str());
                let board_driven =
                    mode == FanMode::Motherboard && device.fan_type.supports_hw_mobo_sync();
                let result = match fans::decide(&mode, board, coolant, self.started.elapsed()) {
                    _ if board_driven => wireless.set_hardware_pwm_sync(&device.mac),
                    Decision::Duty(duty) => {
                        let running = &device.current_pwm[..usize::from(device.fan_count.min(4))];
                        let due = last_sent
                            .get(&device.mac)
                            .is_none_or(|at| at.elapsed() >= Self::FAN_REFRESH);
                        if due || running.iter().any(|&pwm| pwm.abs_diff(duty) > 2) {
                            last_sent.insert(device.mac, Instant::now());
                            wireless.set_fan_speeds_by_mac(&device.mac, &[duty; 4])
                        } else {
                            Ok(())
                        }
                    }
                    Decision::KeepUnlessStopped => {
                        // a curve waiting for its first reading keeps the speed it has
                        needs_board |= mode == FanMode::Motherboard;
                        let running = &device.current_pwm[..usize::from(device.fan_count.min(4))];
                        if running.contains(&0) {
                            wireless.set_fan_speeds_by_mac(&device.mac, &[255; 4])
                        } else {
                            Ok(())
                        }
                    }
                };
                if let Err(e) = result {
                    debug!("{}: fan speed: {e:#}", device.mac_str());
                }
            }
            if needs_board && !warned_no_signal {
                warn!("the wireless dongle reports no motherboard fan signal; stopped fans run at full speed");
            }
            warned_no_signal = needs_board;

            let pump = modes.profile.as_ref().map(|p| p.pump).unwrap_or_default();
            let due = pump_sent
                .as_ref()
                .is_none_or(|(sent, at)| *sent != pump || at.elapsed() >= Self::PUMP_REFRESH);
            let ring = self.ring.read().clone();
            if let (true, Some(ring)) = (due, ring) {
                let result = match pump {
                    PumpMode::Unchanged => Ok(()),
                    PumpMode::Motherboard => ring.set_mb_sync(true),
                    PumpMode::Fixed { rpm } => ring.set_pump_rpm(rpm),
                };
                match result {
                    Ok(()) => pump_sent = Some((pump, Instant::now())),
                    Err(e) => {
                        debug!("pump speed: {e:#}");
                        pump_sent = None;
                    }
                }
            }
            thread::sleep(Self::FAN_KEEPER_TICK);
        }
    }

    fn edit_fan_profile(&self, change: impl FnOnce(&mut FanProfile)) {
        self.update_config(|c| {
            let index = c.fan_profile;
            if let Some(profile) = c.fan_profiles.get_mut(index) {
                change(profile);
            }
        });
    }

    /// A fan changed by hand: a custom setting on top of the profile, which the profile
    /// itself keeps as it was.
    pub fn set_fan_mode(&self, id: &str, mode: FanMode) {
        let mode = fans::clean_fan_mode(mode);
        self.update_config(|c| {
            let profile = c.fan_modes().profile_of(id).map(|p| p.fan_mode(id));
            if profile.as_ref() == Some(&mode) {
                c.fan_custom.remove(id);
            } else {
                c.fan_custom.insert(id.to_string(), mode);
            }
        });
    }

    /// Makes the hand-changed fans part of the active profile.
    /// Makes each hand-changed fan's setting part of the profile that fan is on.
    pub fn save_fan_custom(&self) {
        self.update_config(|c| {
            let custom = std::mem::take(&mut c.fan_custom);
            let active = c.fan_profile;
            for (id, mode) in custom {
                let index = c
                    .fan_profile_of
                    .get(&id)
                    .and_then(|name| c.fan_profiles.iter().position(|p| &p.name == name))
                    .unwrap_or(active);
                if let Some(profile) = c.fan_profiles.get_mut(index) {
                    if mode == profile.all_fans {
                        profile.fans.remove(&id);
                    } else {
                        profile.fans.insert(id, mode);
                    }
                }
            }
        });
    }

    /// Puts these fans on a profile of their own; the active profile puts them back on it.
    pub fn assign_fan_profile(&self, ids: &[String], index: usize) {
        self.update_config(|c| {
            let Some(name) = c.fan_profiles.get(index).map(|p| p.name.clone()) else {
                return;
            };
            for id in ids {
                c.fan_custom.remove(id);
                if index == c.fan_profile {
                    c.fan_profile_of.remove(id);
                } else {
                    c.fan_profile_of.insert(id.clone(), name.clone());
                }
            }
        });
    }

    /// Puts a starter profile (Quiet, Standard, Performance) back as a new install has it.
    pub fn restore_fan_profile(&self) {
        self.update_config(|c| {
            let index = c.fan_profile;
            if let Some(profile) = c.fan_profiles.get_mut(index) {
                if let Some(starter) = fans::starter_profile(&profile.name) {
                    *profile = starter;
                    c.fan_custom.clear();
                }
            }
        });
    }

    pub fn set_all_fan_modes(&self, mode: FanMode) {
        let mode = fans::clean_fan_mode(mode);
        self.edit_fan_profile(|p| {
            p.fans.clear();
            p.all_fans = mode;
        });
    }

    pub fn set_pump_mode(&self, mode: PumpMode) {
        let (min, max) = Hs2OledLedController::PUMP_RPM_RANGE;
        let mode = match mode {
            PumpMode::Fixed { rpm } => PumpMode::Fixed {
                rpm: rpm.clamp(min, max),
            },
            other => other,
        };
        self.edit_fan_profile(|p| p.pump = mode);
    }

    /// Picking a profile, the active one included, puts every fan on it again.
    pub fn select_fan_profile(&self, index: usize) {
        self.update_config(|c| {
            if index < c.fan_profiles.len() {
                c.fan_profile = index;
                c.fan_custom.clear();
                c.fan_profile_of.clear();
            }
        });
    }

    /// Adds a copy of the active profile under `name` and makes it active.
    pub fn add_fan_profile(&self, name: &str) {
        self.update_config(|c| {
            let mut profile = c
                .active_fan_profile()
                .cloned()
                .unwrap_or_else(|| FanProfile {
                    name: String::new(),
                    all_fans: FanMode::Motherboard,
                    fans: BTreeMap::new(),
                    pump: PumpMode::Unchanged,
                });
            profile.name = name.trim().chars().take(40).collect();
            // the copy takes the fans as they run now: hand changes and fans on other
            // profiles included
            let modes = c.fan_modes();
            let ids: Vec<String> = c
                .fan_custom
                .keys()
                .chain(c.fan_profile_of.keys())
                .cloned()
                .collect();
            c.fan_custom.clear();
            c.fan_profile_of.clear();
            for id in ids {
                let mode = modes.get(&id);
                if mode == profile.all_fans {
                    profile.fans.remove(&id);
                } else {
                    profile.fans.insert(id, mode);
                }
            }
            c.fan_profiles.push(profile);
            c.fan_profile = c.fan_profiles.len() - 1;
        });
    }

    pub fn rename_fan_profile(&self, index: usize, name: &str) {
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return;
        }
        self.update_config(|c| {
            if let Some(profile) = c.fan_profiles.get_mut(index) {
                let old = std::mem::replace(&mut profile.name, name.clone());
                for assigned in c.fan_profile_of.values_mut() {
                    if *assigned == old {
                        *assigned = name.clone();
                    }
                }
            }
        });
    }

    /// The last profile can't be deleted.
    pub fn delete_fan_profile(&self, index: usize) {
        self.update_config(|c| {
            if c.fan_profiles.len() > 1 && index < c.fan_profiles.len() {
                let gone = c.fan_profiles.remove(index);
                c.fan_profile_of.retain(|_, name| *name != gone.name);
                if c.fan_profile > index || c.fan_profile == c.fan_profiles.len() {
                    c.fan_profile = c.fan_profile.saturating_sub(1);
                }
            }
        });
    }

    /// Pairs devices RGBable already knows (they are in the config) that have reset and
    /// paired with no dongle at all, as fans do after a crash. Devices paired with another
    /// dongle, or unpaired by the user, are left alone.
    fn repair_pairing(&self, wireless: &WirelessController) {
        let known: Vec<String> = self.config().devices.keys().cloned().collect();
        let mut repaired = 0;
        for device in wireless.unbound_devices() {
            let id = device.mac_str();
            if device.master_mac != [0; 6]
                || !known.contains(&id)
                || wireless.is_manually_unbound(&device.mac)
            {
                continue;
            }
            match wireless.bind_device(&device.mac) {
                Ok(()) => {
                    info!("{id}: lost its pairing, paired it with this dongle again");
                    repaired += 1;
                }
                Err(e) => warn!("{id}: pairing again failed: {e:#}"),
            }
        }
        if repaired > 0 {
            thread::sleep(Duration::from_secs(2));
        }
    }

    fn bring_up(self: &Arc<Self>) -> Result<()> {
        self.wait_for_lconnect();

        self.set_status("Looking for devices");
        let ring = match find_wired(0x0416, 0x8051) {
            Ok(det) => match Hs2OledLedController::new(det.device) {
                Ok(led) => Some(Arc::new(led)),
                Err(e) => {
                    warn!("OLED LED MCU unavailable: {e:#}");
                    None
                }
            },
            Err(_) => None,
        };
        *self.ring.write() = ring.clone();
        let wired = wired::discover();
        let has_wired = !wired.parts.is_empty();
        *self.wired.write() = wired.parts;
        *self.aios.write() = wired.aios;
        self.build_controllers(&[], ring.clone());
        self.restore_lighting();
        if has_wired {
            let engine = self.clone();
            thread::Builder::new()
                .name("wired-lighting".into())
                .spawn(move || engine.wired_lighting())?;
            let engine = self.clone();
            thread::Builder::new()
                .name("wired-fans".into())
                .spawn(move || engine.keep_wired_fans())?;
        }
        {
            let engine = self.clone();
            thread::Builder::new()
                .name("telemetry".into())
                .spawn(move || engine.telemetry_loop())?;
        }
        if self.config().oled.is_some() {
            self.restart_oled();
        }
        {
            let engine = self.clone();
            thread::Builder::new()
                .name("fan-screens".into())
                .spawn(move || engine.fan_screens.watch(|| engine.config().fan_screens))?;
        }

        // Without a dongle this waits for one to be plugged in; wired devices already work.
        if has_wired || ring.is_some() {
            self.set_status("Ready");
        } else {
            self.set_status("Connecting to the wireless dongle");
        }
        let wireless = Arc::new(connect_wireless());
        if let Some(channel) = self.config().wireless_channel {
            info!("moving the wireless to channel {channel}, picked by a channel sweep");
            if let Err(e) = wireless.switch_channel(channel) {
                warn!("moving the wireless to channel {channel}: {e:#}");
            }
        }
        self.repair_pairing(&wireless);
        let devices = wireless.devices();
        info!("{} wireless device(s) online", devices.len());
        *self.wireless.write() = Some(wireless.clone());
        self.build_controllers(&devices, ring);
        self.restore_lighting();

        {
            let (engine, wireless) = (self.clone(), wireless.clone());
            thread::Builder::new()
                .name("fan-keeper".into())
                .spawn(move || engine.keep_fans_spinning(&wireless))?;
        }
        {
            let wireless = wireless.clone();
            thread::Builder::new()
                .name("rf-heartbeat".into())
                .spawn(move || rf_heartbeat(&wireless))?;
        }
        {
            let wireless = wireless.clone();
            thread::Builder::new()
                .name("rf-channel".into())
                .spawn(move || rf_channel_supervisor(&wireless))?;
        }
        {
            let engine = self.clone();
            thread::Builder::new()
                .name("rgb-writer".into())
                .spawn(move || engine.rgb_writer(&wireless))?;
        }
        self.set_status("Ready");
        Ok(())
    }

    /// Gives every device its saved color or effect.
    fn restore_lighting(&self) {
        let config = self.config();
        for ctl in self.controllers.read().iter() {
            let saved = if ctl.id == RING_ID {
                config.oled_ring
            } else {
                config.devices.get(&ctl.id).and_then(|d| d.color)
            };
            if let Some(color) = saved {
                ctl.set_all(color);
            }
            let lighting = config
                .devices
                .get(&ctl.id)
                .map(DeviceConfig::lighting)
                .unwrap_or_default();
            if !lighting.is_static() {
                *ctl.lighting.lock() = lighting;
                ctl.dirty.store(true, Ordering::Release);
            }
        }
        self.apply_darkness();
    }

    /// Wired devices animate their lighting themselves: each gets its effect (or color)
    /// once, when it changes.
    fn wired_lighting(&self) {
        let mut failing: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        loop {
            let controllers = self.controllers.read().clone();
            for ctl in &controllers {
                let Target::Wired(part) = &ctl.target else {
                    continue;
                };
                if part.leds == 0 || !ctl.dirty.swap(false, Ordering::AcqRel) {
                    continue;
                }
                let lighting = ctl.shown_lighting().primary().cloned();
                let color = ctl
                    .shown_colors()
                    .first()
                    .copied()
                    .unwrap_or([255, 255, 255]);
                let effect =
                    wired::hardware_effect(lighting.as_ref(), color, &part.rgb.supported_modes());
                let result = match part.zone {
                    Some(zone) => part.rgb.set_zone_effect(zone, &effect),
                    None => part.rgb.set_all_effects(&effect),
                };
                match result {
                    Ok(()) => {
                        failing.remove(&part.id);
                    }
                    Err(e) => {
                        if failing.insert(part.id.clone()) {
                            warn!("{}: lighting: {e:#}", part.name);
                        }
                        // tried again on a later pass
                        ctl.dirty.store(true, Ordering::Release);
                    }
                }
            }
            let wait = if failing.is_empty() { 150 } else { 2000 };
            thread::sleep(Duration::from_millis(wait));
        }
    }

    /// Wired fans and AIO pumps keep their speed until told otherwise, so speeds go out when
    /// they change and every few seconds besides (the AIOs, like L-Connect, expect regular
    /// updates). Curves follow the coolant temperature from whichever AIO reports one.
    fn keep_wired_fans(&self) {
        const RESEND: Duration = Duration::from_secs(5);
        const READ_RPM: Duration = Duration::from_secs(2);
        let mut sent: BTreeMap<String, (Option<u8>, Instant)> = BTreeMap::new();
        let mut pump_sent: Option<(PumpMode, Instant)> = None;
        let mut last_read = Instant::now() - READ_RPM;
        loop {
            let coolant = self.last_coolant.read().map(|(c, at)| (c, at.elapsed()));
            let modes = self.config.lock().fan_modes();
            let parts = self.wired.read().clone();
            let read_now = last_read.elapsed() >= READ_RPM;
            for part in &parts {
                let Some(fan) = &part.fan else { continue };
                if !fan.ready() {
                    continue;
                }
                if read_now {
                    *part.rpm.lock() = fan.rpm();
                }
                let mode = modes.get(&part.id);
                let duty = match fans::decide(&mode, None, coolant, self.started.elapsed()) {
                    Decision::Duty(duty) => Some(duty),
                    Decision::KeepUnlessStopped => None,
                };
                let due = sent
                    .get(&part.id)
                    .is_none_or(|(last, at)| *last != duty || at.elapsed() >= RESEND);
                if !due {
                    continue;
                }
                let result = match duty {
                    Some(duty) => fan.set_duty(duty),
                    None if mode == FanMode::Motherboard => fan.follow_board().map(|_| ()),
                    None => continue,
                };
                match result {
                    Ok(()) => {
                        sent.insert(part.id.clone(), (duty, Instant::now()));
                    }
                    Err(e) => debug!("{}: fan speed: {e:#}", part.name),
                }
            }
            if read_now {
                last_read = Instant::now();
            }

            let pump = modes.profile.as_ref().map(|p| p.pump).unwrap_or_default();
            let due = pump_sent
                .as_ref()
                .is_none_or(|(last, at)| *last != pump || at.elapsed() >= RESEND);
            if due && pump != PumpMode::Unchanged {
                let mut ok = true;
                for aio in self.aios.read().iter().filter(|a| a.is_ready_for_control()) {
                    let result = match pump {
                        PumpMode::Unchanged => Ok(()),
                        PumpMode::Motherboard => aio.set_mb_rpm_sync(0, true),
                        PumpMode::Fixed { rpm } => {
                            let envelope = aio.variant().pump_envelope();
                            let span = f32::from(envelope.max_rpm.saturating_sub(envelope.min_rpm))
                                .max(1.0);
                            let percent =
                                f32::from(rpm.saturating_sub(envelope.min_rpm)) / span * 100.0;
                            aio.set_pump_curve_percent(0, percent)
                        }
                    };
                    if let Err(e) = result {
                        debug!("AIO pump speed: {e:#}");
                        ok = false;
                    }
                }
                pump_sent = ok.then(|| (pump, Instant::now()));
            }
            thread::sleep(Self::FAN_KEEPER_TICK);
        }
    }

    fn wait_for_lconnect(&self) {
        let mut announced = false;
        while lconnect_running() {
            if !announced {
                self.set_status("Waiting for L-Connect to close");
                announced = true;
            }
            thread::sleep(Duration::from_secs(3));
        }
    }

    fn build_controllers(
        &self,
        devices: &[DiscoveredDevice],
        ring: Option<Arc<Hs2OledLedController>>,
    ) {
        let mut list = Vec::new();
        let mut sorted: Vec<&DiscoveredDevice> = devices.iter().collect();
        sorted.sort_by_key(|d| d.mac);
        for device in sorted {
            let zones = device.fan_type.rgb_zone_led_counts(device.fan_count);
            let leds: usize = zones.iter().sum();
            if leds == 0 {
                continue;
            }
            list.push(Arc::new(Controller {
                id: device.mac_str(),
                default_name: None,
                kind: if device.fan_count > 0 {
                    "fans"
                } else {
                    "strimer"
                },
                model: device.fan_type.display_name().to_string(),
                fans: device.fan_count,
                leds,
                profile: device.fan_type.rgb_render_profile(device.fan_count),
                zones,
                target: Target::Wireless { mac: device.mac },
                lighting: Mutex::new(Lighting::default()),
                colors: Mutex::new(vec![[0, 0, 0]; leds]),
                dirty: AtomicBool::new(false),
                identifying: AtomicBool::new(false),
                dark: AtomicBool::new(false),
                warmth: std::sync::atomic::AtomicI8::new(render::GLOBAL_WARMTH),
                settled: AtomicBool::new(true),
                preview: Mutex::new(None),
                saving: AtomicBool::new(false),
                confirmed: AtomicBool::new(false),
                landed_level: std::sync::atomic::AtomicU8::new(0),
                full_frames: std::sync::atomic::AtomicUsize::new(0),
                diag: Default::default(),
            }));
        }
        if let Some(ring) = ring {
            list.push(Arc::new(Controller {
                id: RING_ID.into(),
                default_name: None,
                kind: "ring",
                model: "HydroShift II OLED Curve ambient ring".into(),
                fans: 0,
                leds: RING_LEDS,
                profile: None,
                zones: vec![RING_LEDS],
                target: Target::Ring(ring),
                lighting: Mutex::new(Lighting::default()),
                colors: Mutex::new(vec![[0, 0, 0]; RING_LEDS]),
                dirty: AtomicBool::new(false),
                identifying: AtomicBool::new(false),
                dark: AtomicBool::new(false),
                warmth: std::sync::atomic::AtomicI8::new(render::GLOBAL_WARMTH),
                settled: AtomicBool::new(true),
                preview: Mutex::new(None),
                saving: AtomicBool::new(false),
                confirmed: AtomicBool::new(false),
                landed_level: std::sync::atomic::AtomicU8::new(0),
                full_frames: std::sync::atomic::AtomicUsize::new(0),
                diag: Default::default(),
            }));
        }
        for part in self.wired.read().iter() {
            let leds = part.leds.max(1);
            list.push(Arc::new(Controller {
                id: part.id.clone(),
                default_name: Some(part.name.clone()),
                kind: part.kind,
                model: part.model.clone(),
                fans: part.fans,
                leds,
                profile: None,
                zones: vec![leds],
                target: Target::Wired(Arc::clone(part)),
                lighting: Mutex::new(Lighting::default()),
                colors: Mutex::new(vec![[0, 0, 0]; leds]),
                dirty: AtomicBool::new(false),
                identifying: AtomicBool::new(false),
                dark: AtomicBool::new(false),
                warmth: std::sync::atomic::AtomicI8::new(render::GLOBAL_WARMTH),
                settled: AtomicBool::new(true),
                preview: Mutex::new(None),
                saving: AtomicBool::new(false),
                confirmed: AtomicBool::new(false),
                landed_level: std::sync::atomic::AtomicU8::new(0),
                full_frames: std::sync::atomic::AtomicUsize::new(0),
                diag: Default::default(),
            }));
        }
        *self.controllers.write() = list;
    }

    // -------------------------------------------------------------- UI API

    /// The pump speeds the pump settings offer: the OLED's pump, or a wired AIO's.
    pub fn pump_range(&self) -> (u16, u16) {
        if self.ring.read().is_some() {
            return Hs2OledLedController::PUMP_RPM_RANGE;
        }
        self.aios
            .read()
            .first()
            .map(|aio| {
                let envelope = aio.variant().pump_envelope();
                (envelope.min_rpm, envelope.max_rpm)
            })
            .unwrap_or(Hs2OledLedController::PUMP_RPM_RANGE)
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        let config = self.config();
        let fan_modes = config.fan_modes();
        let live: BTreeMap<String, DiscoveredDevice> = self
            .wireless
            .read()
            .as_ref()
            .map(|w| w.devices().into_iter().map(|d| (d.mac_str(), d)).collect())
            .unwrap_or_default();
        self.controllers
            .read()
            .iter()
            .map(|ctl| {
                let saved = config.devices.get(&ctl.id);
                let default_name = match ctl.kind {
                    _ if ctl.default_name.is_some() => ctl.default_name.clone().unwrap_or_default(),
                    "ring" => "OLED ring".to_string(),
                    "strimer" => format!("Strimer {}", &ctl.id[..5]),
                    _ => format!(
                        "{} fan{} {}",
                        ctl.fans,
                        if ctl.fans == 1 { "" } else { "s" },
                        &ctl.id[..5]
                    ),
                };
                let color = if ctl.id == RING_ID {
                    config.oled_ring
                } else {
                    saved.and_then(|s| s.color)
                };
                let fan_count = |d: &DiscoveredDevice| usize::from(d.fan_count.min(4));
                let rpm = match &ctl.target {
                    Target::Wired(part) => part.rpm.lock().clone(),
                    _ => live
                        .get(&ctl.id)
                        .map(|d| d.fan_rpms[..fan_count(d)].to_vec())
                        .unwrap_or_default(),
                };
                let speed = live
                    .get(&ctl.id)
                    .map(|d| {
                        d.current_pwm[..fan_count(d)]
                            .iter()
                            .map(|&duty| fans::duty_percent(duty))
                            .collect()
                    })
                    .unwrap_or_default();
                DeviceView {
                    id: ctl.id.clone(),
                    name: saved
                        .and_then(|s| s.name.clone())
                        .unwrap_or_else(|| default_name.clone()),
                    default_name,
                    kind: ctl.kind,
                    model: ctl.model.clone(),
                    fans: ctl.fans,
                    leds: ctl.leds,
                    color,
                    rpm,
                    speed,
                    fan_mode: fan_modes.get(&ctl.id),
                    fan_custom: config.fan_custom.contains_key(&ctl.id),
                    fan_profile: fan_modes
                        .profile_of(&ctl.id)
                        .map(|p| p.name.clone())
                        .unwrap_or_default(),
                    effect: saved.and_then(|s| s.effect.clone()),
                    outer_effect: saved.and_then(|s| s.outer_effect.clone()),
                    lane_effects: saved.map(|s| s.lanes.clone()).unwrap_or_default(),
                    sides: render::has_sides(ctl.profile),
                    lanes: render::lane_count(ctl.profile),
                }
            })
            .collect()
    }

    pub fn set_color(&self, id: &str, color: [u8; 3]) -> Result<()> {
        let ctl = self
            .controllers
            .read()
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .with_context(|| format!("no device {id}"))?;
        *ctl.lighting.lock() = Lighting::default();
        ctl.set_all(color);
        let mut config = self.config.lock();
        let entry = config.devices.entry(id.to_string()).or_default();
        entry.effect = None;
        entry.outer_effect = None;
        entry.lanes.clear();
        if id == RING_ID {
            config.oled_ring = Some(color);
        } else {
            entry.color = Some(color);
        }
        drop(config);
        self.save_config();
        Ok(())
    }

    /// A whole-device static effect becomes a plain color, so the device keeps a single saved color.
    pub fn set_effect(&self, id: &str, effect: Effect) -> Result<()> {
        if !effect.is_animated() && effect.side == Side::Both && effect.lane.is_none() {
            return self.set_color(id, effect.frame(&[1], 0.0)[0]);
        }
        self.apply_effects(id, vec![effect])
    }

    /// Gives each of a Strimer's chosen lanes (numbered from 1) the same effect.
    pub fn set_lane_effects(&self, id: &str, lanes: &[u8], effect: Effect) -> Result<()> {
        let effects = lanes
            .iter()
            .map(|&lane| Effect {
                lane: Some(lane),
                ..effect.clone()
            })
            .collect();
        self.apply_effects(id, effects)
    }

    fn apply_effects(&self, id: &str, effects: Vec<Effect>) -> Result<()> {
        let ctl = self
            .controllers
            .read()
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .with_context(|| format!("no device {id}"))?;
        // built on the saved lighting: going dark first leaves the device blank
        let before = self
            .config
            .lock()
            .devices
            .get(id)
            .map(DeviceConfig::lighting)
            .unwrap_or_default();
        let (saved, outer, lanes) = {
            let mut lighting = ctl.lighting.lock();
            *lighting = before;
            for effect in effects {
                lighting.apply(
                    effect,
                    render::has_sides(ctl.profile),
                    render::lane_count(ctl.profile),
                );
            }
            let (saved, outer) = lighting.to_saved();
            (saved, outer, lighting.lanes.clone())
        };
        ctl.dirty.store(true, Ordering::Release);
        self.update_config(|c| {
            let entry = c.devices.entry(id.to_string()).or_default();
            entry.effect = saved;
            entry.outer_effect = outer;
            entry.lanes = lanes;
        });
        Ok(())
    }

    /// Turns devices off without touching their saved lighting, then waits (at most
    /// `timeout`) until the wireless ones have confirmed it, so a new effect can start on
    /// all of them from dark instead of replacing the old one device by device.
    /// Waits until every wireless device has confirmed the lighting it was last given.
    #[cfg_attr(not(windows), allow(dead_code))]
    /// Waits for every wireless device to confirm its lighting, and returns the names of
    /// those that didn't in time.
    pub fn wait_for_lighting(&self, timeout: Duration) -> Vec<String> {
        let targets: Vec<Arc<Controller>> = self
            .controllers
            .read()
            .iter()
            .filter(|c| matches!(c.target, Target::Wireless { .. }))
            .cloned()
            .collect();
        for ctl in targets.iter().filter(|c| c.dirty.load(Ordering::Acquire)) {
            ctl.settled.store(false, Ordering::Release);
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if targets
                .iter()
                .all(|c| c.settled.load(Ordering::Acquire) && !c.dirty.load(Ordering::Acquire))
            {
                return Vec::new();
            }
            thread::sleep(Duration::from_millis(100));
        }
        warn!("not every wireless device confirmed its lighting in time");
        let views = self.devices();
        targets
            .iter()
            .filter(|c| !c.settled.load(Ordering::Acquire) || c.dirty.load(Ordering::Acquire))
            .map(|c| {
                views
                    .iter()
                    .find(|v| v.id == c.id)
                    .map_or_else(|| c.id.clone(), |v| v.name.clone())
            })
            .collect()
    }

    pub fn blank_and_wait(&self, ids: &[String], timeout: Duration) {
        let targets: Vec<Arc<Controller>> = self
            .controllers
            .read()
            .iter()
            .filter(|c| ids.contains(&c.id))
            .cloned()
            .collect();
        for ctl in &targets {
            *ctl.lighting.lock() = Lighting::default();
            ctl.settled.store(false, Ordering::Release);
            ctl.set_all([0, 0, 0]);
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let done = targets.iter().all(|c| {
                matches!(c.target, Target::Ring(_) | Target::Wired(_))
                    || (c.settled.load(Ordering::Acquire) && !c.dirty.load(Ordering::Acquire))
            });
            if done {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Sends every Lian Li device its lighting again (after the white balance changed).
    /// Gives every device the lighting the settings now hold (after a lighting profile
    /// replaced it), effects starting over together.
    pub fn reload_lighting(&self) {
        let config = self.config();
        for ctl in self.controllers.read().iter() {
            let saved = if ctl.id == RING_ID {
                config.oled_ring
            } else {
                config.devices.get(&ctl.id).and_then(|d| d.color)
            };
            if let Some(color) = saved {
                *ctl.colors.lock() = vec![color; ctl.leds];
            }
            *ctl.lighting.lock() = config
                .devices
                .get(&ctl.id)
                .map(DeviceConfig::lighting)
                .unwrap_or_default();
            ctl.dirty.store(true, Ordering::Release);
        }
        self.apply_darkness();
    }

    /// Turns devices off or back on to match the settings: each device's own switch and
    /// the switch for all of them.
    pub fn apply_darkness(&self) {
        let config = self.config();
        for ctl in self.controllers.read().iter() {
            let dark = config.all_off || config.devices.get(&ctl.id).is_some_and(|d| d.off);
            let warmth = config
                .devices
                .get(&ctl.id)
                .and_then(|d| d.warmth)
                .unwrap_or(render::GLOBAL_WARMTH);
            let changed = ctl.dark.swap(dark, Ordering::AcqRel)
                != dark | (ctl.warmth.swap(warmth, Ordering::AcqRel) != warmth);
            if changed {
                ctl.settled.store(false, Ordering::Release);
                ctl.dirty.store(true, Ordering::Release);
            }
        }
    }

    pub fn relight_all(&self) {
        for ctl in self.controllers.read().iter() {
            ctl.dirty.store(true, Ordering::Release);
        }
    }

    /// Sends a wireless device its lighting again (after a setting such as its delay changed).
    pub fn relight(&self, id: &str) {
        if let Some(ctl) = self.controllers.read().iter().find(|c| c.id == id) {
            ctl.dirty.store(true, Ordering::Release);
        }
    }

    pub fn set_all_effect(&self, effect: &Effect) {
        let config = self.config();
        let ids: Vec<String> = self
            .controllers
            .read()
            .iter()
            .map(|c| c.id.clone())
            .filter(|id| config.devices.get(id).is_none_or(DeviceConfig::in_sync))
            .collect();
        for id in ids {
            let reversed = config.devices.get(&id).is_some_and(|d| d.reversed);
            let _ = self.set_effect(&id, effect.clone().reversed_if(reversed));
        }
    }

    pub fn update_config<R>(&self, change: impl FnOnce(&mut Config) -> R) -> R {
        let result = change(&mut self.config.lock());
        self.save_config();
        result
    }

    fn saved_color(&self, id: &str) -> Option<[u8; 3]> {
        let config = self.config.lock();
        if id == RING_ID {
            config.oled_ring
        } else {
            config.devices.get(id).and_then(|d| d.color)
        }
    }

    /// Blinks a device white so the user can tell which one it is, then restores its color.
    pub fn identify(self: &Arc<Self>, id: &str) -> Result<()> {
        let ctl = self
            .controllers
            .read()
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .with_context(|| format!("no device {id}"))?;
        if ctl.identifying.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let engine = self.clone();
        thread::Builder::new()
            .name("identify".into())
            .spawn(move || {
                for step in 0..IDENTIFY_STEPS {
                    ctl.set_all(if step % 2 == 0 {
                        [255, 255, 255]
                    } else {
                        [0, 0, 0]
                    });
                    thread::sleep(IDENTIFY_STEP);
                }
                ctl.identifying.store(false, Ordering::Release);
                ctl.set_all(engine.saved_color(&ctl.id).unwrap_or([0, 0, 0]));
            })?;
        Ok(())
    }

    pub fn set_update_channel(&self, channel: crate::updater::Channel) {
        self.config.lock().update_channel = channel;
        self.save_config();
    }

    /// The receiver, once connected.
    pub fn wireless(&self) -> Option<Arc<WirelessController>> {
        self.wireless.read().clone()
    }

    pub fn set_notify_missing(&self, on: bool) {
        self.config.lock().notify_missing = on;
        self.save_config();
    }

    pub fn set_wireless_channel(&self, channel: Option<u8>) {
        self.config.lock().wireless_channel = channel;
        self.save_config();
    }

    pub fn set_auto_update(&self, on: bool) {
        self.config.lock().auto_update = on;
        self.save_config();
    }

    pub fn telemetry(&self) -> Telemetry {
        self.telemetry.read().clone()
    }

    pub fn oled(&self) -> OledView {
        let config = self.config();
        let oled = config.oled.as_ref();
        OledView {
            file: oled
                .filter(|o| o.monitor.is_none())
                .map(|o| o.file.to_string_lossy().into_owned()),
            monitor: oled.and_then(|o| o.monitor),
            fit: oled.map_or_else(default_fit, |o| o.fit.clone()),
            fps: oled.map_or(30, |o| o.fps),
            state: self.oled_state.read().clone(),
            modules: config.oled_modules.clone(),
            layouts: config.widget_layouts.clone(),
        }
    }

    pub fn set_oled(self: &Arc<Self>, file: Option<PathBuf>, fit: String, fps: u32) -> Result<()> {
        if !matches!(fit.as_str(), "cover" | "contain") {
            bail!("fit must be cover or contain");
        }
        let fps = fps.clamp(1, 60);
        {
            let mut config = self.config.lock();
            config.oled = match file {
                Some(file) => Some(OledConfig {
                    file,
                    fps,
                    fit,
                    monitor: None,
                }),
                None => config.oled.take().map(|mut o| {
                    o.fit = fit;
                    o.fps = fps;
                    o
                }),
            };
        }
        self.save_config();
        self.restart_oled();
        Ok(())
    }

    pub fn stop_oled(&self) {
        self.oled_stop.lock().store(true, Ordering::Release);
        self.config.lock().oled = None;
        self.save_config();
        *self.oled_state.write() = "Off".into();
    }

    /// Puts the Windows desktop on the OLED: the virtual monitor comes on and is copied there.
    pub fn show_desktop(self: &Arc<Self>, monitor: OledMonitor, fps: u32) {
        {
            let mut config = self.config.lock();
            let fit = config
                .oled
                .as_ref()
                .map_or_else(default_fit, |o| o.fit.clone());
            // what was playing is kept, to go back to when the desktop is taken off
            let previous = config
                .oled
                .as_ref()
                .map(|o| o.file.clone())
                .unwrap_or_default();
            config.oled = Some(OledConfig {
                file: previous,
                fps: fps.clamp(1, 60),
                fit,
                monitor: Some(monitor),
            });
        }
        self.save_config();
        self.restart_oled();
    }

    /// Takes the desktop off the OLED (the virtual monitor goes off) and goes back to what
    /// was playing before, if anything.
    pub fn stop_desktop(self: &Arc<Self>) {
        let previous = {
            let mut config = self.config.lock();
            match config.oled.as_mut() {
                Some(oled) if oled.monitor.is_some() && !oled.file.as_os_str().is_empty() => {
                    oled.monitor = None;
                    true
                }
                _ => false,
            }
        };
        if previous {
            self.save_config();
            self.restart_oled();
        } else {
            self.stop_oled();
        }
    }

    /// The HydroShift II OLED's LED MCU, which also drives the screen's motors.
    pub fn ring_controller(&self) -> Option<Arc<Hs2OledLedController>> {
        self.ring.read().clone()
    }

    /// Starts the screen's stream again, as after a change to how it's encoded.
    pub fn replay_oled(self: &Arc<Self>) {
        if self.config.lock().oled.is_some() {
            self.restart_oled();
        }
    }

    fn restart_oled(self: &Arc<Self>) {
        let Some(oled) = self.config().oled else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let previous = std::mem::replace(&mut *self.oled_stop.lock(), stop.clone());
        previous.store(true, Ordering::Release);
        let engine = self.clone();
        let mut thread = self.oled_thread.lock();
        let before = thread.take();
        // the screen takes one stream at a time: the new one waits for the old one to let go
        *thread = Some(
            thread::Builder::new()
                .name("oled-video".into())
                .spawn(move || {
                    if let Some(before) = before {
                        let _ = before.join();
                    }
                    if !stop.load(Ordering::Acquire) {
                        engine.oled_loop(&oled, &stop);
                    }
                })
                .expect("spawn oled thread"),
        );
    }

    // -------------------------------------------------------------- workers

    /// Wireless lighting goes out one device at a time and is confirmed through the
    /// receiver's status polls (about every 500 ms). An upload the device didn't take is
    /// resent, and a device in motherboard-sync mode is switched out of it first.
    /// The ring is USB: static colors are sent once, effects are streamed.
    fn rgb_writer(self: &Arc<Self>, wireless: &WirelessController) {
        const SPACING: Duration = Duration::from_millis(150);
        const CONFIRM_WAIT: Duration = Duration::from_millis(1500);
        // A bigger upload takes the device longer to take in, so it gets longer to confirm
        // before it counts as missed (test runs: the big effects missed most).
        let confirm_wait = |upload: &WirelessRgbUpload| {
            CONFIRM_WAIT + Duration::from_millis(upload.byte_len() as u64 * 400 / 1024)
        };
        // A new upload waits for the one before (to any device) to land, up to this long,
        // so every device switching at once doesn't fill the radio with overlapping uploads.
        const ONE_AT_A_TIME: Duration = Duration::from_millis(900);
        const RESENDS: u8 = 4;
        const MB_SYNC_WAIT: Duration = Duration::from_millis(250);
        const ERROR_BACKOFF: Duration = Duration::from_secs(1);
        const VERIFY_EVERY: Duration = Duration::from_secs(20);
        // A confirmed device only counts as having lost its lighting after several
        // checks in a row, so stale discovery data cannot trigger a re-send storm.
        const STRIKES: u8 = 2;
        const UNHEARD_WAIT: Duration = Duration::from_secs(15);
        const SHRINK_AFTER_SENDS: u8 = 2;
        // every device takes its lighting at once just after startup, when the radio is
        // busiest: a miss then says little about the effect's size, so it's sent again full
        const STARTUP_FULL: Duration = Duration::from_secs(60);
        let writer_started = Instant::now();
        // the same goes for any moment several devices get new lighting together
        // (a profile, a new effect for all of them)
        let mut busy_since = writer_started;
        // A shrunk effect usually comes from a crowded radio (every device uploading at
        // once, as on start or when the lighting follows a new OLED video), so the full one
        // is tried again soon; each retry that fails again waits twice as long.
        const RETRY_FULL_FIRST: Duration = Duration::from_secs(30);
        const RETRY_FULL_LONGEST: Duration = Duration::from_secs(300);
        // Like L-Connect, the receivers store their lighting once it has stopped changing,
        // so it is what they show after a full power-off.
        const SAVE_AFTER: Duration = Duration::from_secs(10);
        let mut unsaved: Option<Instant> = None;

        enum State {
            Pending {
                upload: WirelessRgbUpload,
                sent: Instant,
                sends: u8,
            },
            Settled {
                upload: WirelessRgbUpload,
                strikes: u8,
            },
        }
        let mut states: BTreeMap<[u8; 6], State> = BTreeMap::new();
        let mut not_before: BTreeMap<[u8; 6], Instant> = BTreeMap::new();
        // devices whose upload error was already logged, so an unplugged receiver
        // isn't reported every second until it's back
        let mut upload_error_said: BTreeMap<[u8; 6], String> = BTreeMap::new();
        // How far each device's effects had to be shrunk before it accepted them.
        let mut shrink: BTreeMap<[u8; 6], u8> = BTreeMap::new();
        let mut shrunk_at: BTreeMap<[u8; 6], Instant> = BTreeMap::new();
        // each device's layout-change count when last seen (see identity_changes)
        let mut identity_seen: BTreeMap<[u8; 6], u32> = BTreeMap::new();
        let mut full_retries: BTreeMap<[u8; 6], u32> = BTreeMap::new();
        // The size each device's lighting last landed at, by device and lighting, so a
        // device that needed a smaller version starts there next time instead of failing
        // first (the full one is still tried again later, as for any shrunk effect).
        let mut fits_at: BTreeMap<([u8; 6], u64), u8> = BTreeMap::new();
        // devices whose next upload is a retry of the full effect, so it doesn't start from
        // the smaller size remembered in fits_at (which used to undo every retry)
        let mut retrying_full: std::collections::BTreeSet<[u8; 6]> = Default::default();
        let lighting_key = |ctl: &Controller| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            format!("{:?}", ctl.shown_lighting()).hash(&mut h);
            h.finish()
        };
        let mut last_verify = Instant::now();
        let mut last_ring_frame = Instant::now();
        // Each device reports its own RF clock; under L-Connect they stay within a few ms
        // of the dongle's. One that wanders off plays its loop out of step with the rest.
        const DRIFT_LIMIT_MS: i64 = 1000;
        const DRIFT_RESEND_GAP: Duration = Duration::from_secs(300);
        const DRIFT_REPORT_EVERY: Duration = Duration::from_secs(600);
        let mut drift_strikes: BTreeMap<[u8; 6], u8> = BTreeMap::new();
        let mut drift_resent: BTreeMap<[u8; 6], Instant> = BTreeMap::new();
        let mut drift_reported: Option<Instant> = None;

        loop {
            let controllers = self.controllers.read().clone();
            let mut sent_any = false;
            let waiting = controllers
                .iter()
                .filter(|c| {
                    matches!(c.target, Target::Wireless { .. }) && c.dirty.load(Ordering::Acquire)
                })
                .count();
            if waiting >= 3 {
                busy_since = Instant::now();
            }
            for ctl in &controllers {
                let mac = match &ctl.target {
                    Target::Ring(ring) => {
                        self.drive_ring(ctl, ring, &mut last_ring_frame);
                        continue;
                    }
                    Target::Wired(_) => continue,
                    Target::Wireless { mac } => *mac,
                };
                if not_before.get(&mac).is_some_and(|t| Instant::now() < *t) {
                    continue;
                }

                let resend = match states.get(&mac) {
                    Some(State::Pending {
                        upload,
                        sent,
                        sends,
                    }) if !ctl.dirty.load(Ordering::Acquire) => {
                        if wireless.rgb_upload_applied(&mac, upload.effect_index()) {
                            if !shrink.contains_key(&mac) {
                                full_retries.remove(&mac);
                            }
                            let key = (mac, lighting_key(ctl));
                            match shrink.get(&mac) {
                                Some(&level) => fits_at.insert(key, level),
                                None => fits_at.remove(&key),
                            };
                            let upload = upload.clone();
                            states.insert(mac, State::Settled { upload, strikes: 0 });
                            ctl.landed_level
                                .store(shrink.get(&mac).copied().unwrap_or(0), Ordering::Release);
                            ctl.confirmed.store(true, Ordering::Release);
                            ctl.settled.store(true, Ordering::Release);
                            ctl.diag.lock().confirmed_at = Some(Instant::now());
                            None
                        } else if sent.elapsed() < confirm_wait(upload) {
                            None
                        } else if !wireless.heard_recently(&mac) && sent.elapsed() < UNHEARD_WAIT {
                            // the receiver hasn't reported it lately, so whether it landed
                            // can't be told: wait for word rather than count a miss
                            None
                        } else if *sends >= SHRINK_AFTER_SENDS
                            && busy_since.elapsed() >= STARTUP_FULL
                            && wireless.heard_recently(&mac)
                            && !ctl.shown_lighting().is_static()
                            && shrink.get(&mac).copied().unwrap_or(0)
                                < if ctl.saving.load(Ordering::Acquire) {
                                    STORE_LEVEL
                                } else {
                                    MAX_SHRINK
                                }
                        {
                            let level = shrink.get(&mac).copied().unwrap_or(0) + 1;
                            shrink.insert(mac, level);
                            shrunk_at.insert(mac, Instant::now());
                            warn!(
                                "{}: effect not confirmed, retrying it smaller (level {level})",
                                ctl.id
                            );
                            ctl.diag.lock().missed += 1;
                            // counted afresh at the new size, so an upload that can't even
                            // be prepared doesn't shrink it again a moment later
                            let upload = upload.clone();
                            states.insert(
                                mac,
                                State::Pending {
                                    upload,
                                    sent: Instant::now(),
                                    sends: 0,
                                },
                            );
                            Some((None, 0))
                        } else if *sends > RESENDS && busy_since.elapsed() >= STARTUP_FULL {
                            warn!("{}: lighting not confirmed after {sends} sends, checking again later", ctl.id);
                            ctl.diag.lock().missed += 1;
                            let upload = upload.clone();
                            states.insert(mac, State::Settled { upload, strikes: 0 });
                            ctl.settled.store(true, Ordering::Release);
                            None
                        } else {
                            Some((Some(upload.clone()), *sends))
                        }
                    }
                    _ => None,
                };
                let dirty = ctl.dirty.load(Ordering::Acquire);
                if resend.is_none() && !dirty {
                    continue;
                }
                // A device still taking in one upload can freeze on a frame if the next one
                // starts over it, as when an inner and an outer effect change back to back.
                // The newer lighting waits for the first to land (or time out).
                if let Some(State::Pending { upload, sent, .. }) = states.get(&mac) {
                    if dirty
                        && sent.elapsed() < confirm_wait(upload)
                        && !wireless.rgb_upload_applied(&mac, upload.effect_index())
                    {
                        continue;
                    }
                }
                let busy = states.iter().any(|(other, state)| {
                    *other != mac
                        && matches!(state, State::Pending { upload, sent, .. }
                            if sent.elapsed() < ONE_AT_A_TIME
                                && !wireless.rgb_upload_applied(other, upload.effect_index()))
                });
                if busy {
                    continue;
                }

                match wireless.mb_rgb_ready_for_upload(&mac) {
                    Ok(true) => {
                        upload_error_said.remove(&mac);
                    }
                    Ok(false) => {
                        not_before.insert(mac, Instant::now() + MB_SYNC_WAIT);
                        continue;
                    }
                    Err(e) => {
                        let message = format!("{e:#}");
                        if upload_error_said.get(&mac) != Some(&message) {
                            warn!("{}: preparing lighting upload: {message}", ctl.id);
                            upload_error_said.insert(mac, message);
                        }
                        not_before.insert(mac, Instant::now() + ERROR_BACKOFF);
                        continue;
                    }
                }

                let prepare = |level: u8| {
                    let layout = (*ctl.preview.lock())
                        .unwrap_or_else(|| Layout::of(&self.config(), &ctl.id));
                    let chain = (layout.span, layout.turn, layout.chain_speed);
                    prepare_lighting(wireless, ctl, &mac, level, layout.delay, chain)
                };
                let (upload, sends) = match resend {
                    // prepared again rather than re-sent as is: the loop's starting point
                    // depends on when it lands, and a stale one puts the device out of step
                    Some((Some(_), sends)) if !dirty => {
                        (prepare(shrink.get(&mac).copied().unwrap_or(0)), sends)
                    }
                    _ => {
                        ctl.dirty.store(false, Ordering::Release);
                        ctl.settled.store(false, Ordering::Release);
                        ctl.confirmed.store(false, Ordering::Release);
                        // A missed confirmation can be radio trouble rather than size, so a
                        // new effect starts at full size instead of inheriting a still frame.
                        if dirty {
                            shrink.remove(&mac);
                            shrunk_at.remove(&mac);
                            unsaved = Some(Instant::now());
                            // a save, or a retry of the full effect, starts at full size
                            let full_first =
                                ctl.saving.load(Ordering::Acquire) || retrying_full.remove(&mac);
                            if let Some(&level) = fits_at
                                .get(&(mac, lighting_key(ctl)))
                                .filter(|_| !full_first)
                            {
                                info!("{}: starting at level {level}, where this lighting fit last time", ctl.id);
                                shrink.insert(mac, level);
                                shrunk_at.insert(mac, Instant::now());
                            }
                        }
                        (prepare(shrink.get(&mac).copied().unwrap_or(0)), 0)
                    }
                };
                let result = upload.and_then(|u| wireless.send_rgb_upload(&mac, &u, 4).map(|()| u));
                sent_any = true;
                match result {
                    Ok(upload) => {
                        {
                            let mut diag = ctl.diag.lock();
                            diag.uploads += 1;
                            diag.sent_at = Some(Instant::now());
                        }
                        states.insert(
                            mac,
                            State::Pending {
                                upload,
                                sent: Instant::now(),
                                sends: sends + 1,
                            },
                        );
                    }
                    Err(e) => {
                        warn!("{}: lighting upload failed: {e:#}", ctl.id);
                        ctl.dirty.store(true, Ordering::Release);
                        not_before.insert(mac, Instant::now() + ERROR_BACKOFF);
                    }
                }
                thread::sleep(SPACING);
            }

            if last_verify.elapsed() >= VERIFY_EVERY {
                last_verify = Instant::now();
                let master = master_clock(wireless);
                let devices = wireless.devices();
                let mut drifts = Vec::new();
                let typical_drift = master.and_then(|master| {
                    let mut all: Vec<i64> = devices
                        .iter()
                        .filter_map(|d| clock_drift_ms(d, master))
                        .collect();
                    all.sort_unstable();
                    (all.len() >= 3).then(|| all[all.len() / 2])
                });
                for ctl in &controllers {
                    let Target::Wireless { mac } = &ctl.target else {
                        continue;
                    };
                    let drift = master.and_then(|master| {
                        clock_drift_ms(devices.iter().find(|d| &d.mac == mac)?, master)
                    });
                    ctl.diag.lock().drift_ms = drift;
                    if let Some(ms) = drift {
                        drifts.push(format!("{} {ms:+} ms", ctl.id));
                        // all off by the same is the dongle's reading being stale (as after
                        // a reset), not the devices: only one off from the rest counts
                        let ms = ms - typical_drift.unwrap_or(0);
                        if ms.abs() <= DRIFT_LIMIT_MS {
                            if drift_strikes.remove(mac).is_some_and(|s| s >= 2) {
                                info!("{}: its clock is back in step with the dongle", ctl.id);
                            }
                        } else {
                            let strikes = drift_strikes.entry(*mac).or_default();
                            *strikes = strikes.saturating_add(1);
                            if *strikes == 2
                                && drift_resent
                                    .get(mac)
                                    .is_none_or(|at| at.elapsed() >= DRIFT_RESEND_GAP)
                            {
                                warn!(
                                    "{}: its clock is {ms:+} ms off the dongle's, re-sending its lighting",
                                    ctl.id
                                );
                                drift_resent.insert(*mac, Instant::now());
                                ctl.dirty.store(true, Ordering::Release);
                                continue;
                            }
                        }
                    }
                    // A fan controller that dropped its fans for a moment restarted and plays
                    // the effect stored for power-on, which can match what was sent and so
                    // pass as shown; it gets its lighting again, freshly drawn.
                    let changes = wireless.identity_changes(mac);
                    if identity_seen
                        .insert(*mac, changes)
                        .is_some_and(|seen| seen != changes)
                    {
                        info!("{} restarted, re-sending its lighting", ctl.id);
                        let name = self
                            .config()
                            .devices
                            .get(&ctl.id)
                            .and_then(|d| d.name.clone())
                            .unwrap_or_else(|| ctl.id.clone());
                        self.note_device(
                            &ctl.id,
                            &name,
                            "reported no fans for a moment (a restart or a loose fan cable); its lighting was sent again".into(),
                            true,
                        );
                        ctl.dirty.store(true, Ordering::Release);
                        continue;
                    }
                    let Some(State::Settled { upload, strikes }) = states.get_mut(mac) else {
                        continue;
                    };
                    // A shrunk effect (or a still frame) came from a bad spell on the radio,
                    // so the full effect is tried again after a while rather than kept.
                    let tries = full_retries.get(mac).copied().unwrap_or(0);
                    let retry_after = RETRY_FULL_FIRST
                        .saturating_mul(1 << tries.min(4))
                        .min(RETRY_FULL_LONGEST);
                    if shrunk_at
                        .get(mac)
                        .is_some_and(|at| at.elapsed() >= retry_after)
                    {
                        shrunk_at.remove(mac);
                        full_retries.insert(*mac, tries + 1);
                        info!("{}: trying its full effect again", ctl.id);
                        retrying_full.insert(*mac);
                        ctl.dirty.store(true, Ordering::Release);
                        continue;
                    }
                    if wireless.rgb_upload_applied(mac, upload.effect_index()) {
                        *strikes = 0;
                        continue;
                    }
                    // not heard from lately is no sign it lost its lighting
                    if !wireless.heard_recently(mac) {
                        continue;
                    }
                    *strikes += 1;
                    if *strikes >= STRIKES {
                        // drawn again rather than the old upload re-sent, so it starts in step
                        // with the clock instead of where it was when first drawn
                        info!("{} stopped showing its lighting, re-sending", ctl.id);
                        *strikes = 0;
                        ctl.dirty.store(true, Ordering::Release);
                    }
                }
                if !drifts.is_empty()
                    && drift_reported.is_none_or(|at| at.elapsed() >= DRIFT_REPORT_EVERY)
                {
                    drift_reported = Some(Instant::now());
                    info!("Wireless clocks vs the dongle: {}", drifts.join(", "));
                }
            }

            if unsaved.is_some_and(|at| at.elapsed() >= SAVE_AFTER)
                && !self.hold_stored.load(Ordering::Acquire)
                && shrink.is_empty()
                && controllers.iter().all(|c| {
                    !matches!(c.target, Target::Wireless { .. })
                        || (c.settled.load(Ordering::Acquire) && !c.dirty.load(Ordering::Acquire))
                })
            {
                unsaved = None;
                match wireless.save_rf_config() {
                    Ok(()) => info!("stored the wireless lighting for power-on"),
                    Err(e) => warn!("storing the wireless lighting: {e:#}"),
                }
            }

            // keeps the PC's effects (OpenRGB) in step with the wireless loops, which play on
            // the dongle's clock, even when nothing has been uploaded for a while
            master_clock(wireless);

            if !sent_any {
                thread::sleep(Duration::from_millis(30));
            }
        }
    }

    /// What a device shows under `view` (the settings with the startup lighting put on), as
    /// a number: equal numbers mean the device needs nothing new stored.
    pub fn stored_key(view: &Config, id: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let device = view.devices.get(id);
        let dark = view.all_off || device.is_some_and(|d| d.off);
        let lighting = if dark {
            Lighting::default()
        } else {
            device.map(DeviceConfig::lighting).unwrap_or_default()
        };
        let warmth = device.and_then(|d| d.warmth);
        let color = device.and_then(|d| d.color).filter(|_| !dark);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!(
            "{lighting:?} {color:?} {warmth:?} {:?}",
            Layout::of(view, id)
        )
        .hash(&mut h);
        h.finish()
    }

    /// The Lian Li wireless devices here now, by id and name.
    pub fn wireless_devices(&self) -> Vec<(String, String)> {
        let views = self.devices();
        self.controllers
            .read()
            .iter()
            .filter(|c| matches!(c.target, Target::Wireless { .. }))
            .map(|c| {
                let name = views
                    .iter()
                    .find(|v| v.id == c.id)
                    .map_or_else(|| c.id.clone(), |v| v.name.clone());
                (c.id.clone(), name)
            })
            .collect()
    }

    /// Shows the wireless devices `ids` their lighting from `view` without changing the
    /// settings, ready to store; the others carry on as they are.
    pub fn preview_lighting(&self, ids: &[String], view: &Config) {
        for ctl in self
            .controllers
            .read()
            .iter()
            .filter(|c| ids.contains(&c.id))
        {
            let device = view.devices.get(&ctl.id);
            if let Some(color) = device.and_then(|d| d.color) {
                *ctl.colors.lock() = vec![color; ctl.leds];
            }
            *ctl.lighting.lock() = device.map(DeviceConfig::lighting).unwrap_or_default();
            ctl.dark.store(
                view.all_off || device.is_some_and(|d| d.off),
                Ordering::Release,
            );
            ctl.warmth.store(
                device
                    .and_then(|d| d.warmth)
                    .unwrap_or(render::GLOBAL_WARMTH),
                Ordering::Release,
            );
            *ctl.preview.lock() = Some(Layout::of(view, &ctl.id));
            ctl.full_frames.store(0, Ordering::Release);
            ctl.saving.store(true, Ordering::Release);
            ctl.confirmed.store(false, Ordering::Release);
            ctl.settled.store(false, Ordering::Release);
            ctl.dirty.store(true, Ordering::Release);
        }
    }

    /// Waits (at most `timeout`) for the previewed devices `ids` to take their lighting, and
    /// returns those that did at a size fit to store, and those that didn't.
    pub fn wait_for_preview(
        &self,
        ids: &[String],
        timeout: Duration,
    ) -> (Vec<String>, Vec<String>) {
        let targets: Vec<Arc<Controller>> = self
            .controllers
            .read()
            .iter()
            .filter(|c| ids.contains(&c.id))
            .cloned()
            .collect();
        let done =
            |c: &Controller| c.settled.load(Ordering::Acquire) && !c.dirty.load(Ordering::Acquire);
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && !targets.iter().all(|c| done(c)) {
            thread::sleep(Duration::from_millis(100));
        }
        // fewer shades is fine to store, fewer frames (choppy) or a still frame isn't
        let landed = |c: &Controller| {
            let full = c.full_frames.load(Ordering::Acquire);
            done(c)
                && c.confirmed.load(Ordering::Acquire)
                && c.landed_level.load(Ordering::Acquire) <= STORE_LEVEL
                && full > 0
                && c.diag.lock().frames >= full
        };
        let (ok, missed): (Vec<_>, Vec<_>) = targets.iter().partition(|c| landed(c));
        (
            ok.iter().map(|c| c.id.clone()).collect(),
            missed.iter().map(|c| c.id.clone()).collect(),
        )
    }

    /// Stores what each of the wireless devices `ids` is showing now, one at a time.
    pub fn store_lighting_on(&self, ids: &[String]) -> Vec<String> {
        let Some(wireless) = self.wireless.read().clone() else {
            return Vec::new();
        };
        let mut stored = Vec::new();
        for ctl in self
            .controllers
            .read()
            .iter()
            .filter(|c| ids.contains(&c.id))
        {
            let Target::Wireless { mac } = ctl.target else {
                continue;
            };
            match wireless.save_rf_config_to(Some(mac)) {
                Ok(()) => stored.push(ctl.id.clone()),
                Err(e) => warn!("{}: storing its lighting: {e:#}", ctl.id),
            }
        }
        if !stored.is_empty() {
            info!("stored the startup lighting on {}", stored.join(", "));
        }
        stored
    }

    /// Puts the previewed devices `ids` back on their everyday lighting.
    pub fn end_preview(&self, ids: &[String]) {
        let config = self.config();
        for ctl in self
            .controllers
            .read()
            .iter()
            .filter(|c| ids.contains(&c.id))
        {
            *ctl.preview.lock() = None;
            ctl.saving.store(false, Ordering::Release);
            if let Some(color) = config.devices.get(&ctl.id).and_then(|d| d.color) {
                *ctl.colors.lock() = vec![color; ctl.leds];
            }
            *ctl.lighting.lock() = config
                .devices
                .get(&ctl.id)
                .map(DeviceConfig::lighting)
                .unwrap_or_default();
            ctl.dark.store(
                config.all_off || config.devices.get(&ctl.id).is_some_and(|d| d.off),
                Ordering::Release,
            );
            ctl.warmth.store(
                config
                    .devices
                    .get(&ctl.id)
                    .and_then(|d| d.warmth)
                    .unwrap_or(render::GLOBAL_WARMTH),
                Ordering::Release,
            );
            ctl.dirty.store(true, Ordering::Release);
        }
    }

    /// Whether the wireless device `id` is answering and showing its lighting, so a save
    /// it missed can be tried again.
    pub fn answering(&self, id: &str) -> bool {
        let Some(wireless) = self.wireless.read().clone() else {
            return false;
        };
        self.controllers.read().iter().any(|c| {
            c.id == id
                && matches!(&c.target, Target::Wireless { mac } if wireless.heard_recently(mac))
                && c.settled.load(Ordering::Acquire)
                && !c.dirty.load(Ordering::Acquire)
        })
    }

    /// A line in a device's history on the diagnostics page, such as a save it missed.
    pub fn note_device(&self, id: &str, name: &str, note: String, problem: bool) {
        let mut presence = self.presence.lock();
        presence.events.push_back(PresenceEvent {
            id: id.to_string(),
            name: name.to_string(),
            missing: problem,
            at_ms: epoch_ms(SystemTime::now()),
            unheard_s: 0,
            note: Some(note),
        });
        if presence.events.len() > PRESENCE_EVENTS {
            presence.events.pop_front();
        }
    }

    /// While held, lighting changes aren't stored, so what was stored for power-on stays.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn hold_stored_lighting(&self, hold: bool) {
        self.hold_stored.store(hold, Ordering::Release);
    }

    /// Stores the wireless devices' current lighting so they show it after a full power-off.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn store_wireless_lighting(&self) {
        let Some(wireless) = self.wireless.read().clone() else {
            return;
        };
        match wireless.save_rf_config() {
            Ok(()) => info!("stored the wireless lighting for power-on"),
            Err(e) => warn!("storing the wireless lighting: {e:#}"),
        }
    }

    fn drive_ring(&self, ctl: &Controller, ring: &Hs2OledLedController, last_frame: &mut Instant) {
        let shown = ctl.shown_lighting().primary().cloned();
        let effect = shown.as_ref().map(Effect::generic);
        if let Some(effect) = effect.filter(|_| !ctl.identifying.load(Ordering::Acquire)) {
            ctl.dirty.store(false, Ordering::Release);
            if last_frame.elapsed() < RING_FRAME {
                return;
            }
            *last_frame = Instant::now();
            let (delay, span, turn) = self
                .config
                .lock()
                .devices
                .get(&ctl.id)
                .map_or((0, None, None), |d| {
                    (i64::from(d.start_delay()), d.span, d.turn)
                });
            let effect = Effect {
                span,
                turn,
                ..effect
            };
            let behind = render::clock_ms() - delay;
            // Lian Li's own effects play L-Connect's frames, as on the other devices
            let native = shown
                .map(|s| Effect { span, turn, ..s })
                .and_then(|s| render::ring_frames(&s, RING_LEDS));
            let mut frame = match native {
                Some(strip) => strip.frame_at(behind).to_vec(),
                None => {
                    let period = u64::from(effect.period_ms().max(1));
                    let phase = behind.rem_euclid(period as i64) as f32 / period as f32;
                    effect.frame(&ctl.zones, phase)
                }
            };
            render::balance_with(&mut frame, ctl.warmth.load(Ordering::Relaxed));
            if let Err(e) = ring.send_rgb_frame(&frame) {
                warn_ring(&e);
            }
        } else if ctl.dirty.swap(false, Ordering::AcqRel) {
            let mut colors = ctl.shown_colors();
            render::balance_with(&mut colors, ctl.warmth.load(Ordering::Relaxed));
            if let Err(e) = ring.send_rgb_frame(&colors) {
                warn_ring(&e);
            }
        }
    }

    fn telemetry_loop(&self) {
        loop {
            let ring = self.ring.read().clone();
            let aio = self.aios.read().first().cloned();
            if let (None, Some(aio)) = (&ring, aio) {
                let coolant = aio
                    .poll_coolant_temp()
                    .map(|c| c.round().clamp(0.0, 255.0) as u8);
                if let Some(celsius) = coolant.filter(|c| (1..=100).contains(c)) {
                    *self.last_coolant.write() = Some((celsius, Instant::now()));
                }
                *self.telemetry.write() = Telemetry {
                    pump_rpm: FanDevice::read_pump_rpm(aio.as_ref()),
                    coolant_c: coolant,
                };
            }
            if let Some(ring) = ring {
                let pump = ring.read_pump_rpm_raw().ok();
                let coolant = ring.read_temps().ok().map(|(c, _)| c);
                if let Some(celsius) = coolant.filter(|c| (1..=100).contains(c)) {
                    *self.last_coolant.write() = Some((celsius, Instant::now()));
                }
                *self.telemetry.write() = Telemetry {
                    pump_rpm: pump,
                    coolant_c: coolant,
                };
            }
            thread::sleep(Duration::from_secs(2));
        }
    }

    /// What the screen's widgets show right now.
    /// `cpu` asks for the CPU temperature too, which starts its administrator helper.
    pub fn readings(&self, gpu: Option<&mut oled_modules::Gpu>, cpu: bool) -> Readings {
        let telemetry = self.telemetry.read().clone();
        let rpms: Vec<u32> = self
            .wireless
            .read()
            .as_ref()
            .map(|w| {
                w.devices()
                    .iter()
                    .flat_map(|d| d.fan_rpms[..usize::from(d.fan_count.min(4))].to_vec())
                    .filter(|&rpm| rpm > 0)
                    .map(u32::from)
                    .collect()
            })
            .unwrap_or_default();
        let gpu = gpu.map(|g| g.read()).unwrap_or_default();
        Readings {
            coolant_c: telemetry.coolant_c,
            cpu_temp_c: cpu
                .then(|| crate::cpu_temp::read(self.config_path.parent()?))
                .flatten(),
            pump_rpm: telemetry.pump_rpm,
            gpu_temp_c: gpu.temp_c,
            gpu_load: gpu.load,
            gpu_power_w: gpu.power_w,
            gpu_clock_mhz: gpu.clock_mhz,
            gpu_mem: gpu.mem_percent,
            gpu_mem_clock_mhz: gpu.mem_clock_mhz,
            cpu_load: crate::system_load::cpu_load(),
            ram_load: crate::system_load::ram_load(),
            fans_rpm: (!rpms.is_empty()).then(|| rpms.iter().sum::<u32>() / rpms.len() as u32),
        }
    }

    pub fn set_oled_modules(self: &Arc<Self>, file: String, modules: Vec<OledModule>) {
        let modules: Vec<OledModule> = modules
            .into_iter()
            .take(oled_modules::MAX_MODULES)
            .map(OledModule::cleaned)
            .collect();
        let playing = self.update_config(|c| {
            if modules.is_empty() {
                c.oled_modules.remove(&file);
            } else {
                c.oled_modules.insert(file.clone(), modules);
            }
            c.oled.as_ref().is_some_and(|o| {
                let playing = o.file.to_string_lossy();
                playing == file.as_str()
                    || file == SHARED_WIDGETS && !c.oled_modules.contains_key(playing.as_ref())
            })
        });
        if playing {
            self.restart_oled();
        }
    }

    fn oled_loop(&self, oled: &OledConfig, stop: &AtomicBool) {
        // no HydroShift II OLED but an AIO with a square LCD: play on that
        if find_wired(0x1CBE, 0xA068).is_err() {
            if let Some(aio) = self.aios.read().first().cloned() {
                return self.aio_screen_loop(&aio, oled, stop);
            }
        }
        if let Some(monitor) = oled.monitor {
            return self.oled_monitor_loop(oled, monitor, stop);
        }
        let modules = self.config.lock().widgets_for(&oled.file.to_string_lossy());
        // an animated widget is a second video, which only the live encode can lay on
        if modules
            .iter()
            .any(|m| m.kind == ModuleKind::Video && Path::new(&m.file).is_file())
        {
            return self.oled_live_loop(oled, &modules, stop);
        }
        use lianli_devices::winusb::lcd::WinUsbLcdDevice;
        *self.oled_state.write() = "Encoding".into();
        let encoded = match encode_for_oled(oled) {
            Ok(path) => path,
            Err(e) => {
                error!("OLED media: {e:#}");
                *self.oled_state.write() = format!("Error: {e:#}");
                return;
            }
        };
        // quick failures with the overlay on: past two, the widgets are drawn into the video
        let mut overlay_failures = 0;
        while !stop.load(Ordering::Acquire) {
            *self.oled_state.write() = "Playing".into();
            let started = Instant::now();
            let result = find_wired(0x1CBE, 0xA068)
                .and_then(|det| WinUsbLcdDevice::open(det.device, 0xA068))
                .and_then(|mut lcd| {
                    let link = lcd.shared_transport();
                    if modules.is_empty() {
                        link.set_overlay(None);
                        return lcd.stream_h264(&encoded, true, stop, oled.fps as f32);
                    }
                    // like L-Connect: the panel plays the video itself and the widgets
                    // go over it as a see-through picture once a second
                    let done = AtomicBool::new(false);
                    thread::scope(|scope| {
                        scope.spawn(|| self.feed_png_overlay(&modules, &link, stop, &done));
                        let streamed = lcd.stream_h264(&encoded, true, stop, oled.fps as f32);
                        done.store(true, Ordering::Release);
                        streamed
                    })
                });
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Err(e) = result {
                warn!("OLED stream stopped: {e:#}; retrying in 5 s");
                *self.oled_state.write() = "Reconnecting".into();
                // a screen that dropped off USB says nothing about the overlay
                let lost = lianli_devices::winusb::lcd::lost_lcd_handle(&e);
                if lost {
                    info!("the screen dropped off USB; opening it again");
                }
                if !lost && !modules.is_empty() && started.elapsed() < Duration::from_secs(30) {
                    overlay_failures += 1;
                    if overlay_failures >= 2 {
                        warn!("the screen won't play with the widget overlay; drawing the widgets into the video instead");
                        return self.oled_live_loop(oled, &modules, stop);
                    }
                }
            } else {
                overlay_failures = 0;
            }
            sleep_unless_stopped(Duration::from_secs(5), stop);
        }
    }
}

impl Engine {
    /// Plays the video with its widgets drawn on, encoding it as it plays: one ffmpeg reads
    /// the video and an overlay image this sends once a second, and its output goes straight
    /// to the screen.
    fn oled_live_loop(&self, oled: &OledConfig, modules: &[OledModule], stop: &AtomicBool) {
        use lianli_devices::winusb::lcd::WinUsbLcdDevice;
        while !stop.load(Ordering::Acquire) {
            *self.oled_state.write() = "Playing".into();
            let gpu = self.config.lock().gpu_encode;
            let result = live_ffmpeg(oled, modules, gpu).and_then(|mut ffmpeg| {
                let overlay_in = ffmpeg.stdin.take().context("ffmpeg's input")?;
                let mut video_out = ffmpeg.stdout.take().context("ffmpeg's output")?;
                let streamed = thread::scope(|scope| {
                    // closing ffmpeg's overlay input when stopped is what lets it run on
                    // and unblock the reader below
                    scope.spawn(move || self.feed_overlay(modules, overlay_in, stop));
                    let streamed = find_wired(0x1CBE, 0xA068)
                        .and_then(|det| WinUsbLcdDevice::open(det.device, 0xA068))
                        .and_then(|mut lcd| {
                            lcd.shared_transport().set_overlay(None);
                            lcd.stream_h264_reader(&mut video_out, stop, oled.fps as f32)
                        });
                    let _ = ffmpeg.kill();
                    streamed
                });
                let finished = ffmpeg.wait_with_output();
                if let Ok(output) = finished.as_ref() {
                    let errors = String::from_utf8_lossy(&output.stderr);
                    if !errors.trim().is_empty() && !stop.load(Ordering::Acquire) {
                        warn!("ffmpeg (screen widgets): {}", errors.trim());
                        note_encoder_errors(gpu, &errors);
                    }
                }
                streamed
            });
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Err(e) = result {
                warn!("OLED stream with widgets stopped: {e:#}; retrying in 5 s");
                *self.oled_state.write() = "Reconnecting".into();
            }
            sleep_unless_stopped(Duration::from_secs(5), stop);
        }
    }

    /// Plays the screen page's video, GIF or picture on an AIO's 480 × 480 LCD (Galahad II
    /// LCD or Vision, HydroShift LCD). Widgets and the monitor mode are the OLED's only.
    fn aio_screen_loop(&self, aio: &HydroShiftLcdController, oled: &OledConfig, stop: &AtomicBool) {
        if oled.monitor.is_some() {
            *self.oled_state.write() = "Error: only the HydroShift II OLED can be a monitor".into();
            return;
        }
        *self.oled_state.write() = "Encoding".into();
        let encoded = match encode_for_screen(oled, true) {
            Ok(path) => path,
            Err(e) => {
                error!("AIO screen media: {e:#}");
                *self.oled_state.write() = format!("Error: {e:#}");
                return;
            }
        };
        while !stop.load(Ordering::Acquire) {
            if !aio.is_ready_for_control() {
                *self.oled_state.write() = "Waiting for the AIO".into();
                sleep_unless_stopped(Duration::from_secs(1), stop);
                continue;
            }
            *self.oled_state.write() = "Playing".into();
            let result = std::fs::File::open(&encoded)
                .context("opening the encoded video")
                .and_then(|file| {
                    let mut reader = std::io::BufReader::new(file);
                    aio.stream_h264_reader(&mut reader, stop, oled.fps.min(24) as f32)
                });
            if let Err(e) = result {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                warn!("AIO screen stream stopped: {e:#}; retrying in 5 s");
                *self.oled_state.write() = "Reconnecting".into();
                sleep_unless_stopped(Duration::from_secs(5), stop);
            }
            // a finished pass starts again from the top: the video loops
        }
    }

    /// Copies the virtual monitor to the OLED until stopped, then switches the monitor off.
    fn oled_monitor_loop(&self, oled: &OledConfig, monitor: OledMonitor, stop: &AtomicBool) {
        use lianli_devices::winusb::lcd::WinUsbLcdDevice;
        while !stop.load(Ordering::Acquire) {
            *self.oled_state.write() = "Starting the monitor".into();
            let gpu = self.config.lock().gpu_encode;
            let result = (|| -> Result<()> {
                crate::aio_monitor::set_orientation(monitor.portrait)?;
                crate::aio_monitor::switch(true)?;
                let (_, w, h) =
                    crate::aio_monitor::display().context("the virtual monitor went away")?;
                let output = crate::aio_monitor::capture_output((w, h))
                    .context("couldn't find the virtual monitor to copy it")?;
                let mut ffmpeg = desktop_ffmpeg(output, (w, h), monitor, oled.fps, gpu)?;
                let mut video_out = ffmpeg.stdout.take().context("ffmpeg's output")?;
                *self.oled_state.write() = "Showing the desktop".into();
                let streamed = find_wired(0x1CBE, 0xA068)
                    .and_then(|det| WinUsbLcdDevice::open(det.device, 0xA068))
                    .and_then(|mut lcd| {
                        lcd.shared_transport().set_overlay(None);
                        lcd.stream_h264_reader(&mut video_out, stop, oled.fps as f32)
                    });
                let _ = ffmpeg.kill();
                if let Ok(output) = ffmpeg.wait_with_output() {
                    let errors = String::from_utf8_lossy(&output.stderr);
                    if !errors.trim().is_empty() && !stop.load(Ordering::Acquire) {
                        warn!("ffmpeg (desktop): {}", errors.trim());
                        note_encoder_errors(gpu, &errors);
                    }
                }
                streamed
            })();
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Err(e) = result {
                warn!("OLED monitor stopped: {e:#}; retrying in 5 s");
                *self.oled_state.write() = format!("Error: {e:#}");
            }
            sleep_unless_stopped(Duration::from_secs(5), stop);
        }
        if let Err(e) = crate::aio_monitor::switch(false) {
            warn!("switching the AIO monitor off: {e:#}");
        }
    }

    /// Sends ffmpeg the widgets as an upright overlay frame once a second until stopped or
    /// ffmpeg goes away. The frames' timing is what paces the video to real time.
    fn feed_overlay(
        &self,
        modules: &[OledModule],
        mut into: impl std::io::Write,
        stop: &AtomicBool,
    ) {
        let mut gpu = modules
            .iter()
            .any(|m| m.reading().uses_gpu())
            .then(oled_modules::Gpu::new);
        let cpu = modules.iter().any(|m| m.reading().uses_cpu());
        let mut next = Instant::now();
        while !stop.load(Ordering::Acquire) {
            let readings = self.readings(gpu.as_mut(), cpu);
            let frame = oled_modules::render(modules, &readings, chrono::Local::now());
            if into
                .write_all(&oled_modules::rotate_clockwise(&frame))
                .is_err()
            {
                return;
            }
            next += Duration::from_secs(1);
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
}

impl Engine {
    /// Hands the screen the widgets as a transparent PNG once a second until stopped.
    fn feed_png_overlay(
        &self,
        modules: &[OledModule],
        link: &lianli_devices::winusb::lcd::LcdLink,
        stop: &AtomicBool,
        done: &AtomicBool,
    ) {
        let mut gpu = modules
            .iter()
            .any(|m| m.reading().uses_gpu())
            .then(oled_modules::Gpu::new);
        let cpu = modules.iter().any(|m| m.reading().uses_cpu());
        let mut next = Instant::now();
        while !stop.load(Ordering::Acquire) && !done.load(Ordering::Acquire) {
            let readings = self.readings(gpu.as_mut(), cpu);
            let frame = oled_modules::render(modules, &readings, chrono::Local::now());
            match overlay_png(&oled_modules::rotate_clockwise(&frame)) {
                Ok(png) => link.set_overlay(Some(png)),
                Err(e) => debug!("drawing the widget overlay: {e:#}"),
            }
            next += Duration::from_secs(1);
            while Instant::now() < next
                && !stop.load(Ordering::Acquire)
                && !done.load(Ordering::Acquire)
            {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// How far a device's own RF clock is from the dongle's master clock, in ms (positive:
/// ahead). Both count 0.625 ms ticks.
fn clock_drift_ms(device: &DiscoveredDevice, master: (u32, Instant)) -> Option<i64> {
    Some(drift_ms(device.clock?, master))
}

fn drift_ms((ticks, at): (u32, Instant), (master, read_at): (u32, Instant)) -> i64 {
    const TICKS_PER_SEC: f64 = 1600.0;
    let since = if at >= read_at {
        (at - read_at).as_secs_f64()
    } else {
        -(read_at - at).as_secs_f64()
    };
    // the clocks count ticks of the day and start again at midnight, so a device on one
    // side of midnight and the dongle on the other read a whole day apart: fold that away
    const DAY: i64 = 86_400 * TICKS_PER_SEC as i64;
    let expected = master.wrapping_add_signed((since * TICKS_PER_SEC).round() as i32);
    let off = i64::from(ticks.wrapping_sub(expected) as i32).rem_euclid(DAY);
    let off = if off > DAY / 2 { off - DAY } else { off };
    (off as f64 * 1000.0 / TICKS_PER_SEC).round() as i64
}

/// The upright overlay frame (1080 × 2288, as the panel stands) as a PNG.
fn overlay_png(rgba: &[u8]) -> Result<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            rgba,
            oled_modules::HEIGHT,
            oled_modules::WIDTH,
            image::ExtendedColorType::Rgba8,
        )
        .context("encoding the overlay")?;
    Ok(png)
}

fn sleep_unless_stopped(duration: Duration, stop: &AtomicBool) {
    let until = Instant::now() + duration;
    while !stop.load(Ordering::Acquire) && Instant::now() < until {
        thread::sleep(Duration::from_millis(100));
    }
}

fn live_ffmpeg(
    oled: &OledConfig,
    modules: &[OledModule],
    gpu: bool,
) -> Result<std::process::Child> {
    anyhow::ensure!(
        oled.file.is_file(),
        "{} does not exist",
        oled.file.display()
    );
    let fps = oled.fps.clamp(1, 60);
    let fit = match oled.fit.as_str() {
        "contain" => "scale=2288:1080:force_original_aspect_ratio=decrease,pad=2288:1080:(ow-iw)/2:(oh-ih)/2:color=black",
        _ => "scale=2288:1080:force_original_aspect_ratio=increase,crop=2288:1080",
    };
    let still = is_still_image(&oled.file);
    let mut ffmpeg = std::process::Command::new(crate::oled_library::ffmpeg());
    ffmpeg.args(["-loglevel", "error"]);
    if still {
        ffmpeg.args(["-loop", "1"]);
    } else {
        ffmpeg.args(["-stream_loop", "-1"]);
    }
    ffmpeg
        .arg("-i")
        .arg(&oled.file)
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
        .arg(format!("{}x{}", oled_modules::HEIGHT, oled_modules::WIDTH))
        .args(["-framerate", "1", "-i", "-"]);
    let upright = crate::oled_library::upright(&oled.file);
    // one animated overlay at most: each is another video to decode alongside
    let animation = modules
        .iter()
        .find(|m| m.kind == ModuleKind::Video && Path::new(&m.file).is_file());
    let base = match animation {
        Some(module) => {
            ffmpeg.args(["-stream_loop", "-1", "-i"]).arg(&module.file);
            let (left, top, w, h) = oled_modules::pixel_box(module);
            let turn = crate::oled_library::upright(Path::new(&module.file));
            let alpha = f32::from(module.opacity.clamp(10, 100)) / 100.0;
            format!(
                "[0:v]{upright}{fit}[back];\
                 [2:v]{turn}scale={w}:{h},format=rgba,colorchannelmixer=aa={alpha:.2}[animation];\
                 [back][animation]overlay={left}:{top}:format=auto,"
            )
        }
        None => format!("[0:v]{upright}{fit},"),
    };
    ffmpeg
        .args([
            "-filter_complex",
            &format!(
                "{base}transpose=1,fps={fps}[video];[1:v]fps={fps}[readouts];\
                 [video][readouts]overlay=format=auto:repeatlast=1"
            ),
        ])
        .args(["-r", &fps.to_string()])
        .args(h264_encoder(gpu, fps))
        .args(["-color_range", "pc", "-an", "-f", "h264", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    no_window(&mut ffmpeg);
    info!("Playing {} on the OLED with widgets", oled.file.display());
    ffmpeg
        .spawn()
        .context("running ffmpeg (install it with: winget install Gyan.FFmpeg)")
}

/// Set when NVENC couldn't start (no NVIDIA card, an old driver or ffmpeg), so the screen
/// goes on with the CPU until GPU encoding is switched off and on again.
pub static NVENC_FAILED: AtomicBool = AtomicBool::new(false);

/// The H.264 encoder settings for the screen's live stream: NVENC when asked for and
/// working, otherwise x264 as before. NVENC is held to what x264's ultrafast makes, which
/// the panel decodes: constrained baseline (no B-frames, CAVLC) with one reference frame.
fn h264_encoder(gpu: bool, fps: u32) -> Vec<String> {
    let args: &[&str] = if gpu && !NVENC_FAILED.load(Ordering::Relaxed) {
        &[
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p1",
            "-tune",
            "ull",
            "-bf",
            "0",
            "-profile:v",
            "baseline",
            "-coder",
            "cavlc",
            "-refs",
            "1",
            "-rc",
            "vbr",
            "-cq",
            "23",
            "-pix_fmt",
            "yuv420p",
        ]
    } else {
        &[
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-x264opts",
            "bframes=0",
            "-threads",
            "4",
            "-pix_fmt",
            "yuv420p",
        ]
    };
    let mut args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    if gpu {
        args.extend(["-g".to_string(), (fps * 2).to_string()]);
    }
    args
}

/// Falls back to the CPU when ffmpeg says NVENC can't be used.
fn note_encoder_errors(gpu: bool, errors: &str) {
    let lower = errors.to_ascii_lowercase();
    if gpu
        && (lower.contains("nvenc") || lower.contains("nvcuda") || lower.contains("cuda"))
        && !NVENC_FAILED.swap(true, Ordering::Relaxed)
    {
        warn!(
            "GPU encoding isn't available, using the CPU: {}",
            errors.trim()
        );
    }
}

/// ffmpeg copying Desktop Duplication output `output` (`size`) to H.264 for the OLED, whose
/// stream is the panel's own way up, 1080 × 2288.
fn desktop_ffmpeg(
    output: u32,
    size: (u32, u32),
    monitor: OledMonitor,
    fps: u32,
    gpu: bool,
) -> Result<std::process::Child> {
    let fps = fps.clamp(1, 60);
    let landscape = size.0 > size.1;
    let turn = match (landscape, monitor.flip) {
        (true, false) => "transpose=1,",
        (true, true) => "transpose=2,",
        (false, false) => "",
        (false, true) => "hflip,vflip,",
    };
    let mut ffmpeg = std::process::Command::new(crate::oled_library::ffmpeg());
    ffmpeg
        .args(["-loglevel", "error", "-f", "lavfi", "-i"])
        .arg(format!(
            "ddagrab=output_idx={output}:framerate={fps}:draw_mouse=1,hwdownload,format=bgra"
        ))
        .args([
            "-vf",
            &format!("{turn}scale=1080:2288,format=yuv420p"),
            "-r",
            &fps.to_string(),
        ])
        .args(h264_encoder(gpu, fps))
        .args(["-color_range", "pc", "-an", "-f", "h264", "-"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    no_window(&mut ffmpeg);
    info!("Copying the AIO monitor to the OLED");
    ffmpeg
        .spawn()
        .context("running ffmpeg (install it with: winget install Gyan.FFmpeg)")
}

pub(crate) fn is_still_image(file: &Path) -> bool {
    let lower = file.to_string_lossy().to_lowercase();
    [".png", ".jpg", ".jpeg", ".bmp", ".webp", ".tif", ".tiff"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

// ------------------------------------------------------------------ helpers

pub(crate) fn no_window(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = command;
}

pub fn lconnect_running() -> bool {
    if !cfg!(windows) {
        return false;
    }
    let mut tasklist = std::process::Command::new("tasklist");
    tasklist.args(["/FI", "IMAGENAME eq L-Connect 3.exe", "/NH"]);
    no_window(&mut tasklist);
    tasklist
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("L-Connect"))
        .unwrap_or(false)
}

/// The ring is written 30 times a second, so a USB drop-out would log as often: once a
/// minute is enough.
fn warn_ring(e: &anyhow::Error) {
    static LAST: Mutex<Option<Instant>> = parking_lot::const_mutex(None);
    let mut last = LAST.lock();
    if last.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
        *last = Some(Instant::now());
        warn!("OLED ring: {e:#} (repeats are logged once a minute)");
    }
}

/// The master clock broadcast (RF 0x14) L-Connect sends about once a second. Without it
/// the fans' firmware drifts into a fallback of its own: their effects slow down, some
/// restart into their stored effect, and RPM can spike. Ends when the dongle goes away.
fn rf_heartbeat(wireless: &WirelessController) {
    use lianli_devices::wireless::{build_payload, SensorSnapshot};
    let mut failures = 0;
    while failures < 30 {
        match wireless.queue_master_clock(&build_payload(&SensorSnapshot::default())) {
            Ok(()) => failures = 0,
            Err(e) => {
                failures += 1;
                debug!("master clock not queued: {e:#}");
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Moves this PC's wireless off a channel another Lian Li dongle in range also uses, so two
/// PCs in one room don't share one. Every dongle sorts the masters it hears the same way and
/// takes its own slot (8, 12, 16…), so neighbours spread out without talking to each other;
/// the fans are told to follow. A clash has to last 15 s, so a neighbour that's only briefly
/// on reshuffles nothing. A channel picked by hand (odd) is left alone.
fn rf_channel_supervisor(wireless: &WirelessController) {
    let mut streak: Option<(u8, u8)> = None;
    loop {
        thread::sleep(Duration::from_secs(5));
        let Some(target) = wireless.arbitration_target() else {
            streak = None;
            continue;
        };
        let seen = match streak {
            Some((t, n)) if t == target => n + 1,
            _ => 1,
        };
        streak = Some((target, seen));
        if seen < 3 {
            continue;
        }
        streak = None;
        if let Err(e) = wireless.switch_channel(target) {
            warn!("moving the wireless to channel {target}: {e:#}");
        }
    }
}

fn connect_wireless() -> WirelessController {
    // a PC without a dongle would log the same miss every 10 s: said once, then quietly
    let mut said = None::<String>;
    loop {
        let mut wireless = WirelessController::new();
        match wireless
            .connect()
            .and_then(|()| wireless.start_polling())
            .context("starting the wireless dongle")
        {
            Ok(()) => {
                let deadline = Instant::now() + Duration::from_secs(10);
                while wireless.discovered_device_count() == 0 && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(200));
                }
                return wireless;
            }
            Err(e) => {
                let message = format!("{e:#}");
                if said.as_ref() != Some(&message) {
                    warn!("{message}; retrying every 10 s");
                    said = Some(message);
                } else {
                    tracing::debug!("{message}; retrying in 10 s");
                }
                wireless.stop();
                thread::sleep(Duration::from_secs(10));
            }
        }
    }
}

fn find_wired(vid: u16, pid: u16) -> Result<lianli_devices::detect::DetectedDevice> {
    lianli_devices::detect::enumerate_devices()?
        .into_iter()
        .find(|d| d.vid == vid && d.pid == pid)
        .with_context(|| format!("{vid:04x}:{pid:04x} not found"))
}

pub(crate) static ENCODING: Mutex<()> = parking_lot::const_mutex(());
static PREPARE_WANTED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn oled_cache_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("RGBable").join("oled-cache"))
        .unwrap_or_else(|| std::env::temp_dir().join("rgbable"))
}

/// Encodes in the background so a later Play starts at once. Only the newest request
/// is kept: older ones that haven't started yet are skipped.
pub fn prepare_oled(oled: OledConfig) {
    let ticket = PREPARE_WANTED.fetch_add(1, Ordering::AcqRel) + 1;
    thread::spawn(move || {
        if PREPARE_WANTED.load(Ordering::Acquire) != ticket {
            return;
        }
        if let Err(e) = encode_for_oled(&oled) {
            warn!("Preparing {} for the OLED: {e:#}", oled.file.display());
        }
    });
}

/// Fit to the 2288x1080 landscape screen, rotate 90 into the panel's
/// 1080x2288 frame and encode the way the Linux daemon does. The panel takes raw
/// H.264 without B-frames, so files from OLEDable are encoded too, but only once:
/// the result is kept in %LOCALAPPDATA%\RGBable\oled-cache.
fn encode_for_oled(oled: &OledConfig) -> Result<PathBuf> {
    encode_for_screen(oled, false)
}

/// [`encode_for_oled`], or with `square` for an AIO's 480 × 480 LCD (Galahad II LCD and
/// Vision, HydroShift LCD), which plays up to 24 fps and isn't turned.
fn encode_for_screen(oled: &OledConfig, square: bool) -> Result<PathBuf> {
    let _one_at_a_time = ENCODING.lock();
    anyhow::ensure!(
        oled.file.is_file(),
        "{} does not exist",
        oled.file.display()
    );
    let fps = oled.fps.clamp(1, if square { 24 } else { 60 });
    let source = std::fs::metadata(&oled.file)?;
    let source_modified = source.modified()?;
    let cache_dir = oled_cache_dir();
    std::fs::create_dir_all(&cache_dir)?;
    let stem = oled
        .file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "media".into());
    let upright = crate::oled_library::upright(&oled.file);
    let turned = if upright.is_empty() { "" } else { "-u" };
    let output = cache_dir.join(format!(
        "{stem}-{:x}-{}-{fps}{turned}{}.h264",
        source.len(),
        oled.fit,
        if square { "-480" } else { "" }
    ));
    let partial = output.with_extension("partial");
    if let Ok(meta) = std::fs::metadata(&output) {
        if meta.modified().is_ok_and(|m| m >= source_modified) && meta.len() > 0 {
            return Ok(output);
        }
    }
    let (w, h) = if square { (480, 480) } else { (2288, 1080) };
    let fit = match oled.fit.as_str() {
        "contain" => format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black"),
        _ => format!("scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}"),
    };
    let turn = if square { "" } else { "transpose=1," };
    let lower = oled.file.to_string_lossy().to_lowercase();
    let still = [".png", ".jpg", ".jpeg", ".bmp", ".webp", ".tif", ".tiff"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    let mut ffmpeg = std::process::Command::new(crate::oled_library::ffmpeg());
    ffmpeg.args(["-y", "-loglevel", "error"]);
    if still {
        ffmpeg.args(["-loop", "1", "-t", "1"]);
    }
    ffmpeg
        .arg("-i")
        .arg(&oled.file)
        .args(["-vf", &format!("{upright}{fit},{turn}fps={fps}")])
        .args([
            "-r",
            &fps.to_string(),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
        ])
        .args([
            "-x264opts",
            "bframes=0",
            "-threads",
            "4",
            "-pix_fmt",
            "yuv420p",
        ])
        .args(["-color_range", "pc", "-an", "-f", "h264"])
        .arg(&partial);
    no_window(&mut ffmpeg);
    info!(
        "Encoding {} for the {}",
        oled.file.display(),
        if square { "AIO screen" } else { "OLED" }
    );
    let result = ffmpeg
        .output()
        .context("running ffmpeg (install it with: winget install Gyan.FFmpeg)")?;
    if !result.status.success() {
        let _ = std::fs::remove_file(&partial);
        bail!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    std::fs::rename(&partial, &output)?;
    Ok(output)
}

/// Compressed bytes an effect loop may use at shrink level 0. The protocol allows 12 KB, but
/// with seven devices on the radio, loops of 5 KB went unconfirmed on every one of them, so
/// loops start at a quarter of it and are halved again for each level a device needed.
const UPLOAD_BUDGET: usize = 3 * 1024;
/// At this level an effect is shown as a still frame.
const MAX_SHRINK: u8 = 3;

/// Static colors go up as one frame; effects as a loop the device plays by itself, drawn
/// on the device's real layout and made smaller until it fits the size budget.
/// A recent reading of the dongle's RF master clock that wireless loops play on. Read again
/// every so often, so a difference in speed between it and the PC's clock can't build up.
fn master_clock(wireless: &WirelessController) -> Option<(u32, Instant)> {
    const REREAD: Duration = Duration::from_secs(30);
    static READING: Mutex<Option<(u32, Instant)>> = Mutex::new(None);
    let mut reading = READING.lock();
    if reading.is_none_or(|(_, at)| at.elapsed() >= REREAD) {
        match wireless.read_rgb_clock() {
            Ok(clock) if clock.0 != 0 => {
                render::note_master_clock(clock.0, clock.1);
                *reading = Some(clock);
            }
            Ok(_) => {}
            Err(e) => debug!("reading the RF master clock: {e:#}"),
        }
    }
    *reading
}

fn prepare_lighting(
    wireless: &WirelessController,
    ctl: &Controller,
    mac: &[u8; 6],
    shrink: u8,
    delay_ms: u32,
    (span, turn, chain_speed): (
        Option<crate::effects::Span>,
        Option<crate::effects::Span>,
        Option<u8>,
    ),
) -> Result<WirelessRgbUpload> {
    let mut lighting = ctl.shown_lighting();
    for effect in [&mut lighting.inner, &mut lighting.outer]
        .into_iter()
        .flatten()
    {
        effect.span = span;
        effect.turn = turn;
        *effect = effect.clone().at_chain_speed(chain_speed);
    }
    let base = ctl.shown_colors();
    if lighting.is_static() || ctl.identifying.load(Ordering::Acquire) {
        let mut base = base;
        render::balance_with(&mut base, ctl.warmth.load(Ordering::Relaxed));
        return wireless.prepare_rgb_upload(mac, &[base], 5000);
    }
    let frames = if shrink < MAX_SHRINK {
        render::wireless_frames(
            &lighting,
            &base,
            &ctl.zones,
            ctl.profile,
            UPLOAD_BUDGET >> shrink,
            WIRELESS_SLOWEST_FRAME_MS,
            WIRELESS_FRAME_MS,
        )?
    } else {
        warn!("{}: showing its effect as a still frame", ctl.id);
        render::still(&lighting, &base, &ctl.zones, ctl.profile)?
    };
    let bytes = frames.compressed_len().unwrap_or(0);
    info!(
        "{}: {} frames, {} bytes",
        ctl.id,
        frames.frames.len(),
        bytes
    );
    {
        let mut diag = ctl.diag.lock();
        diag.frames = frames.frames.len();
        diag.bytes = bytes;
        diag.frame_ms = frames.timing.interval_hundredths / 160;
        diag.shrink = shrink;
    }
    if shrink == 0 {
        ctl.full_frames
            .store(frames.frames.len(), Ordering::Release);
    }
    let frames = frames.on_clock(delay_ms, master_clock(wireless));
    let mut frames = frames;
    for frame in &mut frames.frames {
        render::balance_with(frame, ctl.warmth.load(Ordering::Relaxed));
    }
    wireless.prepare_rgb_animation(mac, &frames.frames, frames.timing)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_clock_just_past_midnight_is_not_a_day_off() {
        let now = Instant::now();
        let day = 86_400 * 1600;
        // the dongle reads just before midnight, the device just after
        assert_eq!(drift_ms((80, now), (day - 80, now)), 100);
        assert_eq!(drift_ms((day - 80, now), (80, now)), -100);
    }

    #[test]
    fn clock_drift_matches_l_connects_capture() {
        // dongle 0x206f03 at 19.93 ms, top fans 0x206f10 at 34.42 ms: in step
        let start = std::time::Instant::now();
        let master = (0x0020_6f03, start);
        let fan = (
            0x0020_6f10,
            start + std::time::Duration::from_micros(14_490),
        );
        assert_eq!(super::drift_ms(fan, master), -6);
        let behind = (0x0020_6f03, start + std::time::Duration::from_secs(2));
        assert_eq!(super::drift_ms(behind, master), -2000);
        let wrapped = (5, start);
        assert_eq!(super::drift_ms(wrapped, (u32::MAX - 10, start)), 10);
    }

    #[test]
    #[ignore]
    fn overlay_size_probe() {
        use super::oled_modules::{self, ModuleKind, OledModule};
        let modules = vec![
            OledModule {
                size: 120,
                ..OledModule::new(ModuleKind::Clock)
            },
            OledModule {
                size: 120,
                y: 800,
                label: "CPU Temp".into(),
                ..OledModule::new(ModuleKind::GpuLoad)
            },
        ];
        let frame = oled_modules::render(&modules, &Default::default(), chrono::Local::now());
        let up = oled_modules::rotate_clockwise(&frame);
        let t = std::time::Instant::now();
        let png = super::overlay_png(&up).unwrap();
        eprintln!("png {} bytes in {:?}", png.len(), t.elapsed());
    }

    #[test]
    fn widget_overlay_is_a_portrait_png() {
        let frame =
            vec![0u8; (super::oled_modules::WIDTH * super::oled_modules::HEIGHT * 4) as usize];
        let png = super::overlay_png(&frame).unwrap();
        assert_eq!(&png[..4], b"\x89PNG");
        assert_eq!(&png[16..24], &[0, 0, 0x04, 0x38, 0, 0, 0x08, 0xf0]);
    }

    #[test]
    fn settings_survive_a_save_cut_short() {
        let dir = std::env::temp_dir().join(format!("rgbable-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let mut config = Config {
            setup_done: true,
            ..Default::default()
        };
        write_config_safely(&path, &serde_json::to_string(&config).unwrap()).unwrap();
        config.start_with_windows = Some(true);
        write_config_safely(&path, &serde_json::to_string(&config).unwrap()).unwrap();
        // a power cut mid-write leaves the file empty or full of zeros
        std::fs::write(&path, [0u8; 64]).unwrap();
        let read = read_config(&path);
        assert!(read.setup_done, "the backup was used");
        assert!(dir.join("config.json.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    fn loaded(json: &str) -> Config {
        let mut config: Config = serde_json::from_str(json).unwrap();
        config.add_fan_profiles();
        config
    }

    #[test]
    fn a_new_config_starts_on_the_standard_profile() {
        let config = loaded("{}");
        let active = config.active_fan_profile().unwrap();
        assert_eq!(active.name, "Standard");
        assert_eq!(active.fan_mode("aa"), FanMode::Motherboard);
        assert_eq!(active.pump, PumpMode::Unchanged);
    }

    #[test]
    fn fan_settings_from_before_profiles_become_the_active_profile() {
        let config = loaded(r#"{"fans":{"aa":{"mode":"fixed","percent":40}}}"#);
        let active = config.active_fan_profile().unwrap();
        assert_eq!(active.name, "Custom");
        assert_eq!(active.fan_mode("aa"), FanMode::Fixed { percent: 40 });
        assert_eq!(active.fan_mode("bb"), FanMode::Motherboard);
        let saved = serde_json::to_string(&config).unwrap();
        assert_eq!(loaded(&saved).fan_profiles.len(), config.fan_profiles.len());
    }
}
