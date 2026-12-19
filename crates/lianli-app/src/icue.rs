//! Corsair devices through iCUE: with iCUE running and its SDK turned on (Settings → SDK),
//! RGBable sends their colors to iCUE, which drives them, instead of OpenRGB reaching the
//! hardware itself (for RAM, over the memory bus that iCUE also uses).
//!
//! The SDK's library isn't shipped with RGBable: Corsair's licence doesn't let others hand
//! it on, so it's fetched from Corsair's own release, checked against a known checksum,
//! and kept in RGBable's data folder.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use parking_lot::{Mutex, RwLock};
use tracing::{info, warn};

/// Corsair's iCUE SDK release, and the checksum of its zip.
const SDK_URL: &str =
    "https://github.com/CorsairOfficial/cue-sdk/releases/download/v4.0.84/iCUESDK_4.0.84.zip";
const SDK_ZIP_SHA256: &str = "eb4414cf505145f3e507dc839ad587bf7ca684d64be3d9a834f416a136736d5d";
const SDK_DLL_SHA256: &str = "d72fd819b91fd1d3b0c3db2ea17a47dcfe3b38e26269aa967ecfee10d2e93884";
const SDK_DLL: &str = "iCUESDK.x64_2019.dll";
const SDK_DLL_IN_ZIP: &str = "iCUESDK/redist/x64/iCUESDK.x64_2019.dll";

/// A Corsair device iCUE offers for control.
#[derive(Debug, Clone, PartialEq)]
pub struct IcueDevice {
    /// RGBable's id for it: iCUE's, with `#n` added for one stick of a RAM kit.
    pub id: String,
    /// iCUE's id for the device it belongs to.
    pub sdk_id: String,
    pub model: String,
    pub serial: String,
    /// The kind of device, as OpenRGB names them ("ram", "keyboard", …).
    pub kind: &'static str,
    /// Its LEDs, in the order colors are given.
    pub leds: Vec<u32>,
}

/// Session states, as the SDK numbers them.
const STATE_CONNECTED: u32 = 6;
static SESSION_STATE: AtomicU32 = AtomicU32::new(0);

pub struct Icue {
    devices: RwLock<Vec<IcueDevice>>,
    status: RwLock<String>,
    sdk: Mutex<Option<sdk::Sdk>>,
    /// Bumped whenever the device list changes, for the OpenRGB side to merge it in.
    generation: AtomicU32,
    /// The kinds of device iCUE has offered since it connected. They stay iCUE's while it's
    /// connected, even when it stops offering them (in Device Memory Mode it writes their
    /// stored lighting itself), so OpenRGB doesn't drive them meanwhile.
    held_kinds: RwLock<std::collections::BTreeSet<&'static str>>,
}

impl Icue {
    pub fn new() -> Self {
        Self {
            devices: RwLock::new(Vec::new()),
            status: RwLock::new("Not started".into()),
            sdk: Mutex::new(None),
            generation: AtomicU32::new(0),
            held_kinds: RwLock::new(Default::default()),
        }
    }

    pub fn held_kinds(&self) -> std::collections::BTreeSet<&'static str> {
        self.held_kinds.read().clone()
    }

    pub fn devices(&self) -> Vec<IcueDevice> {
        self.devices.read().clone()
    }

    pub fn status(&self) -> String {
        self.status.read().clone()
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    fn set_status(&self, status: impl Into<String>) {
        let status = status.into();
        let mut current = self.status.write();
        if *current != status {
            info!("iCUE: {status}");
            *current = status;
        }
    }

    fn set_devices(&self, devices: Vec<IcueDevice>, connected: bool) {
        {
            let mut held = self.held_kinds.write();
            if connected {
                held.extend(devices.iter().map(|d| d.kind));
            } else {
                held.clear();
            }
        }
        let mut current = self.devices.write();
        if *current != devices {
            for d in &devices {
                info!(
                    "iCUE offers {} ({}, {} LEDs) as {}",
                    d.model,
                    d.kind,
                    d.leds.len(),
                    d.id
                );
            }
            *current = devices;
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Writes one color per LED of the device `id`.
    pub fn set_leds(&self, id: &str, colors: &[[u8; 3]]) -> Result<()> {
        let leds = self
            .devices
            .read()
            .iter()
            .find(|d| d.id == id)
            .map(|d| (d.sdk_id.clone(), d.leds.clone()))
            .context("iCUE no longer offers this device")?;
        let guard = self.sdk.lock();
        let sdk = guard.as_ref().context("iCUE isn't connected")?;
        sdk.set_leds(&leds.0, &leds.1, colors)
    }

    /// Fetches the SDK if needed, connects to iCUE and keeps the device list current;
    /// gives up quietly where there's no iCUE (and on systems other than Windows).
    pub fn start(self: &Arc<Self>, data_dir: &Path) {
        let icue = self.clone();
        let dir = data_dir.join("icue");
        std::thread::Builder::new()
            .name("icue".into())
            .spawn(move || icue.run(&dir))
            .expect("spawn iCUE thread");
    }

    fn run(&self, dir: &Path) {
        if !cfg!(windows) {
            self.set_status("Only on Windows");
            return;
        }
        if !sdk::icue_installed() {
            self.set_status("iCUE isn't installed");
            return;
        }
        let dll = match fetch_sdk(dir) {
            Ok(dll) => dll,
            Err(e) => {
                warn!("iCUE SDK: {e:#}");
                self.set_status(format!("Couldn't get Corsair's SDK: {e}"));
                return;
            }
        };
        let sdk = match sdk::Sdk::load(&dll) {
            Ok(sdk) => sdk,
            Err(e) => {
                warn!("iCUE SDK: {e:#}");
                self.set_status(format!("Couldn't load Corsair's SDK: {e}"));
                return;
            }
        };
        if let Err(e) = sdk.connect() {
            self.set_status(format!("Couldn't start talking to iCUE: {e}"));
            return;
        }
        *self.sdk.lock() = Some(sdk);
        let mut was_connected = false;
        loop {
            let state = SESSION_STATE.load(Ordering::Acquire);
            let connected = state == STATE_CONNECTED;
            if connected {
                let listed = self.sdk.lock().as_ref().map(sdk::Sdk::devices);
                match listed {
                    Some(Ok(devices)) => {
                        if !was_connected || devices != self.devices() {
                            if let Some(sdk) = self.sdk.lock().as_ref() {
                                let mut taken = std::collections::BTreeSet::new();
                                for device in
                                    devices.iter().filter(|d| taken.insert(d.sdk_id.clone()))
                                {
                                    if let Err(e) = sdk.take_control(&device.sdk_id) {
                                        warn!("iCUE: taking control of {}: {e:#}", device.model);
                                    }
                                }
                            }
                        }
                        let names: Vec<String> = devices.iter().map(|d| d.model.clone()).collect();
                        self.set_status(if names.is_empty() {
                            "Connected; iCUE offers no devices".to_string()
                        } else {
                            format!("Connected: {}", names.join(", "))
                        });
                        self.set_devices(devices, true);
                    }
                    Some(Err(e)) => warn!("iCUE: listing devices: {e:#}"),
                    None => {}
                }
            } else {
                self.set_devices(Vec::new(), false);
                self.set_status(match state {
                    2 => "Connecting to iCUE…",
                    3 => "iCUE isn't answering (is it running?)",
                    4 => "iCUE refused: allow RGBable in iCUE → Settings → SDK",
                    5 => "Lost iCUE; reconnecting",
                    _ => "iCUE isn't running, or its SDK is off (Settings → SDK)",
                });
            }
            was_connected = connected;
            std::thread::sleep(Duration::from_secs(if connected { 5 } else { 2 }));
        }
    }
}

impl Default for Icue {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK library in `dir`, fetched from Corsair's release the first time.
fn fetch_sdk(dir: &Path) -> Result<PathBuf> {
    let dll = dir.join(SDK_DLL);
    if dll.is_file() && sha256_file(&dll)? == SDK_DLL_SHA256 {
        return Ok(dll);
    }
    std::fs::create_dir_all(dir)?;
    info!("iCUE: fetching Corsair's SDK from {SDK_URL}");
    let response = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .build()
        .get(SDK_URL)
        .call()
        .context("downloading")?;
    let mut zip = Vec::new();
    response
        .into_reader()
        .take(16 << 20)
        .read_to_end(&mut zip)?;
    if sha256(&zip) != SDK_ZIP_SHA256 {
        bail!("the download didn't match Corsair's release");
    }
    let zip_path = dir.join("iCUESDK.zip");
    std::fs::write(&zip_path, &zip)?;
    // Windows' own tar reads zips
    let output = crate::openrgb_host::run(
        "tar",
        &[
            "-xf",
            &zip_path.to_string_lossy(),
            "-C",
            &dir.to_string_lossy(),
            SDK_DLL_IN_ZIP,
        ],
    )?;
    let _ = std::fs::remove_file(&zip_path);
    if !output.status.success() {
        bail!(
            "unpacking: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let unpacked = dir.join(SDK_DLL_IN_ZIP);
    if sha256_file(&unpacked)? != SDK_DLL_SHA256 {
        bail!("the unpacked library didn't match Corsair's release");
    }
    std::fs::rename(&unpacked, &dll)?;
    let _ = std::fs::remove_dir_all(dir.join("iCUESDK"));
    Ok(dll)
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sha256_file(path: &Path) -> Result<String> {
    Ok(sha256(&std::fs::read(path)?))
}

/// A RAM kit's LEDs split into its sticks: they sit side by side, each stick's LEDs at
/// one horizontal position (`cx`, in mm), a slot's width from the next stick's.
#[cfg_attr(not(windows), allow(dead_code))]
fn sticks(leds: &[(u32, f64)]) -> Vec<Vec<u32>> {
    const SAME_STICK_MM: f64 = 3.0;
    let mut sorted = leds.to_vec();
    sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut sticks: Vec<(f64, Vec<(u32, f64)>)> = Vec::new();
    for led in sorted {
        match sticks.last_mut() {
            Some((x, stick)) if led.1 - *x <= SAME_STICK_MM => {
                *x = led.1;
                stick.push(led);
            }
            _ => sticks.push((led.1, vec![led])),
        }
    }
    // in each stick, its LEDs in the order iCUE gave them
    sticks
        .into_iter()
        .map(|(_, stick)| {
            leds.iter()
                .filter(|l| stick.iter().any(|s| s.0 == l.0))
                .map(|l| l.0)
                .collect()
        })
        .collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
/// The OpenRGB name for an iCUE device type.
fn kind_of(device_type: i32) -> &'static str {
    match device_type {
        0x0001 => "keyboard",
        0x0002 => "mouse",
        0x0004 => "mousemat",
        0x0008 => "headset",
        0x0010 => "headset-stand",
        0x0020 | 0x0040 => "ledstrip",
        0x0080 => "ram",
        0x0100 => "cooler",
        0x0200 => "motherboard",
        0x0400 => "gpu",
        0x1000 => "gamepad",
        _ => "light",
    }
}

#[cfg(windows)]
mod sdk {
    use super::{kind_of, IcueDevice, SESSION_STATE};
    use anyhow::{bail, Context, Result};
    use std::ffi::{c_char, c_void, CStr};
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    const DEVICE_COUNT_MAX: usize = 64;
    const LED_COUNT_MAX: usize = 512;
    const ACCESS_EXCLUSIVE_LIGHTING: i32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Version {
        major: i32,
        minor: i32,
        patch: i32,
    }

    #[repr(C)]
    struct SessionDetails {
        client: Version,
        server: Version,
        host: Version,
    }

    #[repr(C)]
    struct StateChanged {
        state: i32,
        details: SessionDetails,
    }

    #[repr(C)]
    struct DeviceInfo {
        device_type: i32,
        id: [c_char; 128],
        serial: [c_char; 128],
        model: [c_char; 128],
        led_count: i32,
        channel_count: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct LedPosition {
        id: u32,
        cx: f64,
        cy: f64,
    }

    #[repr(C)]
    struct DeviceFilter {
        type_mask: i32,
    }

    #[repr(C)]
    struct LedColor {
        id: u32,
        r: u8,
        g: u8,
        b: u8,
        a: u8,
    }

    type StateHandler = extern "C" fn(*mut c_void, *const StateChanged);
    type Connect = unsafe extern "C" fn(StateHandler, *mut c_void) -> i32;
    type GetDevices =
        unsafe extern "C" fn(*const DeviceFilter, i32, *mut DeviceInfo, *mut i32) -> i32;
    type GetLedPositions =
        unsafe extern "C" fn(*const c_char, i32, *mut LedPosition, *mut i32) -> i32;
    type SetLedColors = unsafe extern "C" fn(*const c_char, i32, *const LedColor) -> i32;
    type RequestControl = unsafe extern "C" fn(*const c_char, i32) -> i32;

    pub struct Sdk {
        connect: Connect,
        get_devices: GetDevices,
        get_led_positions: GetLedPositions,
        set_led_colors: SetLedColors,
        request_control: RequestControl,
    }

    extern "C" fn on_state(_context: *mut c_void, data: *const StateChanged) {
        if let Some(data) = unsafe { data.as_ref() } {
            SESSION_STATE.store(data.state.max(0) as u32, Ordering::Release);
        }
    }

    /// iCUE's own program is on this PC.
    pub fn icue_installed() -> bool {
        ["ProgramFiles", "ProgramFiles(x86)"].iter().any(|var| {
            // its folder is named differently by version ("Corsair iCUE5 Software", ...)
            std::env::var_os(var).is_some_and(|dir| {
                let corsair = std::path::PathBuf::from(dir).join("Corsair");
                std::fs::read_dir(corsair).is_ok_and(|entries| {
                    entries.flatten().any(|e| {
                        e.path().is_dir()
                            && e.file_name()
                                .to_string_lossy()
                                .to_lowercase()
                                .contains("icue")
                    })
                })
            })
        })
    }

    fn device_id(id: &str) -> Result<[c_char; 128]> {
        let mut out = [0 as c_char; 128];
        let bytes = id.as_bytes();
        if bytes.len() >= out.len() {
            bail!("device id too long");
        }
        for (slot, b) in out.iter_mut().zip(bytes) {
            *slot = *b as c_char;
        }
        Ok(out)
    }

    fn text(raw: &[c_char]) -> String {
        unsafe { CStr::from_ptr(raw.as_ptr()) }
            .to_string_lossy()
            .trim()
            .to_string()
    }

    fn check(what: &str, code: i32) -> Result<()> {
        match code {
            0 => Ok(()),
            1 => bail!("{what}: not connected to iCUE"),
            2 => bail!("{what}: another program has control"),
            3 => bail!("{what}: this iCUE is too old or too new for the SDK"),
            6 => bail!("{what}: the device is gone"),
            7 => bail!("{what}: not allowed in iCUE's settings"),
            other => bail!("{what}: error {other}"),
        }
    }

    impl Sdk {
        pub fn load(path: &Path) -> Result<Self> {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let module = unsafe { LoadLibraryW(wide.as_ptr()) };
            if module.is_null() {
                bail!("Windows couldn't load {}", path.display());
            }
            let symbol = |name: &[u8]| {
                unsafe { GetProcAddress(module, name.as_ptr()) }.with_context(|| {
                    format!(
                        "the SDK has no {}",
                        String::from_utf8_lossy(&name[..name.len() - 1])
                    )
                })
            };
            unsafe {
                Ok(Self {
                    connect: std::mem::transmute::<unsafe extern "system" fn() -> isize, Connect>(
                        symbol(b"CorsairConnect\0")?,
                    ),
                    get_devices: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        GetDevices,
                    >(symbol(b"CorsairGetDevices\0")?),
                    get_led_positions: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        GetLedPositions,
                    >(symbol(b"CorsairGetLedPositions\0")?),
                    set_led_colors: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        SetLedColors,
                    >(symbol(b"CorsairSetLedColors\0")?),
                    request_control: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        RequestControl,
                    >(symbol(b"CorsairRequestControl\0")?),
                })
            }
        }

        pub fn connect(&self) -> Result<()> {
            check("connecting", unsafe {
                (self.connect)(on_state, std::ptr::null_mut())
            })
        }

        pub fn devices(&self) -> Result<Vec<IcueDevice>> {
            let filter = DeviceFilter { type_mask: -1 };
            let mut infos: Vec<DeviceInfo> = (0..DEVICE_COUNT_MAX)
                .map(|_| DeviceInfo {
                    device_type: 0,
                    id: [0; 128],
                    serial: [0; 128],
                    model: [0; 128],
                    led_count: 0,
                    channel_count: 0,
                })
                .collect();
            let mut count = 0;
            check("listing devices", unsafe {
                (self.get_devices)(
                    &filter,
                    DEVICE_COUNT_MAX as i32,
                    infos.as_mut_ptr(),
                    &mut count,
                )
            })?;
            let mut devices = Vec::new();
            for info in infos.iter().take(count.max(0) as usize) {
                let mut positions = vec![
                    LedPosition {
                        id: 0,
                        cx: 0.0,
                        cy: 0.0
                    };
                    LED_COUNT_MAX
                ];
                let mut leds = 0;
                if check("reading LEDs", unsafe {
                    (self.get_led_positions)(
                        info.id.as_ptr(),
                        LED_COUNT_MAX as i32,
                        positions.as_mut_ptr(),
                        &mut leds,
                    )
                })
                .is_err()
                {
                    continue;
                }
                positions.truncate(leds.max(0) as usize);
                let sdk_id = text(&info.id);
                let kind = kind_of(info.device_type);
                let points: Vec<(u32, f64)> = positions.iter().map(|p| (p.id, p.cx)).collect();
                // iCUE shows a RAM kit as one device; each stick gets its own entry, as in
                // OpenRGB, so they can be lit and named separately
                let parts = if kind == "ram" {
                    super::sticks(&points)
                } else {
                    vec![points.iter().map(|p| p.0).collect()]
                };
                let split = parts.len() > 1;
                for (n, leds) in parts.into_iter().enumerate() {
                    devices.push(IcueDevice {
                        id: if split {
                            format!("{sdk_id}#{}", n + 1)
                        } else {
                            sdk_id.clone()
                        },
                        sdk_id: sdk_id.clone(),
                        model: text(&info.model),
                        serial: text(&info.serial),
                        kind,
                        leds,
                    });
                }
            }
            Ok(devices)
        }

        pub fn take_control(&self, id: &str) -> Result<()> {
            let id = device_id(id)?;
            check("taking control", unsafe {
                (self.request_control)(id.as_ptr(), ACCESS_EXCLUSIVE_LIGHTING)
            })
        }

        pub fn set_leds(&self, id: &str, leds: &[u32], colors: &[[u8; 3]]) -> Result<()> {
            let id = device_id(id)?;
            let colors: Vec<LedColor> = leds
                .iter()
                .zip(colors.iter().chain(std::iter::repeat(&[0, 0, 0])))
                .map(|(&led, c)| LedColor {
                    id: led,
                    r: c[0],
                    g: c[1],
                    b: c[2],
                    a: 255,
                })
                .collect();
            check("setting colors", unsafe {
                (self.set_led_colors)(id.as_ptr(), colors.len() as i32, colors.as_ptr())
            })
        }
    }
}

#[cfg(not(windows))]
mod sdk {
    use super::IcueDevice;
    use anyhow::{bail, Result};
    use std::path::Path;

    pub struct Sdk;

    pub fn icue_installed() -> bool {
        false
    }

    impl Sdk {
        pub fn load(_path: &Path) -> Result<Self> {
            bail!("only on Windows")
        }
        pub fn connect(&self) -> Result<()> {
            bail!("only on Windows")
        }
        pub fn devices(&self) -> Result<Vec<IcueDevice>> {
            Ok(Vec::new())
        }
        pub fn take_control(&self, _id: &str) -> Result<()> {
            Ok(())
        }
        pub fn set_leds(&self, _id: &str, _leds: &[u32], _colors: &[[u8; 3]]) -> Result<()> {
            bail!("only on Windows")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_types_map_to_openrgb_kinds() {
        assert_eq!(kind_of(0x0080), "ram");
        assert_eq!(kind_of(0x0001), "keyboard");
        assert_eq!(kind_of(0x4000), "light");
    }

    #[test]
    fn a_ram_kit_splits_into_its_sticks_by_position() {
        let leds: Vec<(u32, f64)> = (0..24)
            .map(|i| (i, if i < 12 { 30.0 } else { 45.5 } + (i % 2) as f64 * 0.4))
            .collect();
        let sticks = sticks(&leds);
        assert_eq!(sticks.len(), 2);
        assert_eq!(sticks[0], (0..12).collect::<Vec<_>>());
        assert_eq!(sticks[1], (12..24).collect::<Vec<_>>());
        // one stick stays one device
        assert_eq!(super::sticks(&leds[..12]).len(), 1);
    }

    #[test]
    fn checksums_are_lowercase_hex() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
