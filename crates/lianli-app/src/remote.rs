//! Phone control: RGBable's own interface served to phones (and other browsers) on the home
//! network, so the lighting, cooling and screen can be changed from the couch.
//!
//! Off until turned on in Settings. RGBable then listens on port 7420 and serves the same
//! pages its window shows; the page sends its commands here instead of to the window's
//! Tauri bridge. Every command needs the key from the pairing QR code, and only addresses
//! on the local network are answered. Commands that open a file dialog or change the PC
//! itself (updates, drivers, start with Windows) stay on the PC.

use crate::AppState;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use std::net::IpAddr;
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tracing::{info, warn};

pub const PORT: u16 = 7420;
const KEY_HEADER: &str = "X-RGBable-Key";

static SERVER: Mutex<Option<Arc<tiny_http::Server>>> = parking_lot::const_mutex(None);
static LAST_ERROR: Mutex<Option<String>> = parking_lot::const_mutex(None);

/// What the Settings card shows.
#[derive(Serialize)]
pub struct PhoneStatus {
    pub enabled: bool,
    pub running: bool,
    pub url: Option<String>,
    pub qr_svg: Option<String>,
    pub error: Option<String>,
}

/// A new random pairing key: 24 bytes as hex.
pub fn new_key() -> String {
    let mut bytes = [0u8; 24];
    if getrandom::fill(&mut bytes).is_err() {
        // never expected; still unguessable enough for a home network
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        bytes[..16].copy_from_slice(&seed.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// This PC's address on the home network: the one its default route goes out of. Nothing
/// is sent; connecting a UDP socket only picks the route.
fn lan_ip() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.168.0.1:9").ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

/// Addresses that can only be on the local network.
fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

pub fn status(app: &AppHandle) -> PhoneStatus {
    let state = app.state::<AppState>();
    let config = state.engine.config();
    let running = SERVER.lock().is_some();
    let url = (config.phone_control && running)
        .then(lan_ip)
        .flatten()
        .map(|ip| format!("http://{ip}:{PORT}/#key={}", config.phone_key));
    let qr_svg = url.as_ref().and_then(|url| {
        let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
        Some(
            code.render::<qrcode::render::svg::Color>()
                .min_dimensions(200, 200)
                .dark_color(qrcode::render::svg::Color("#000000"))
                .light_color(qrcode::render::svg::Color("#ffffff"))
                .build(),
        )
    });
    PhoneStatus {
        enabled: config.phone_control,
        running,
        url,
        qr_svg,
        error: LAST_ERROR.lock().clone(),
    }
}

/// Starts or stops the server to match the settings.
pub fn apply(app: &AppHandle) {
    let state = app.state::<AppState>();
    let config = state.engine.config();
    stop();
    if !config.phone_control {
        return;
    }
    if config.phone_key.is_empty() {
        state.engine.update_config(|c| c.phone_key = new_key());
    }
    match tiny_http::Server::http(("0.0.0.0", PORT)) {
        Ok(server) => {
            *LAST_ERROR.lock() = None;
            let server = Arc::new(server);
            *SERVER.lock() = Some(server.clone());
            let app = app.clone();
            let spawned = std::thread::Builder::new()
                .name("phone-control".into())
                .spawn(move || serve(&app, &server));
            if let Err(e) = spawned {
                warn!("phone control: {e}");
            }
            info!("phone control listening on port {PORT}");
        }
        Err(e) => {
            warn!("phone control: can't listen on port {PORT}: {e}");
            *LAST_ERROR.lock() = Some(format!("Can't listen on port {PORT}: {e}"));
        }
    }
}

pub fn stop() {
    if let Some(server) = SERVER.lock().take() {
        server.unblock();
    }
}

fn serve(app: &AppHandle, server: &Arc<tiny_http::Server>) {
    for request in server.incoming_requests() {
        let app = app.clone();
        // a command can take a while (an effect going out to wireless fans); one thread each
        let _ = std::thread::Builder::new()
            .name("phone-request".into())
            .spawn(move || handle(&app, request));
    }
}

fn header(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("ASCII header")
}

fn json_response(status: u16, body: &Value) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    tiny_http::Response::from_data(serde_json::to_vec(body).unwrap_or_default())
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
        .with_header(header("Cache-Control", "no-store"))
}

fn handle(app: &AppHandle, mut request: tiny_http::Request) {
    if !request.remote_addr().is_some_and(|a| is_local(a.ip())) {
        let _ = request.respond(tiny_http::Response::empty(403));
        return;
    }
    let path = request
        .url()
        .split(['?', '#'])
        .next()
        .unwrap_or("/")
        .to_string();
    if let Some(command) = path.strip_prefix("/api/") {
        let command = command.to_string();
        let key = app.state::<AppState>().engine.config().phone_key;
        let given = request
            .headers()
            .iter()
            .find(|h| h.field.equiv(KEY_HEADER))
            .map(|h| h.value.as_str().to_string())
            .unwrap_or_default();
        if key.is_empty() || !same(&given, &key) {
            let _ = request.respond(json_response(
                401,
                &serde_json::json!({ "error": "not paired" }),
            ));
            return;
        }
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        let args = if body.trim().is_empty() {
            Value::Object(Default::default())
        } else {
            serde_json::from_str(&body).unwrap_or(Value::Object(Default::default()))
        };
        let response = match dispatch(app, &command, args) {
            Ok(value) => json_response(200, &value),
            Err(e) => json_response(400, &serde_json::json!({ "error": e })),
        };
        let _ = request.respond(response);
        return;
    }
    if path == "/thumb" {
        let response = thumbnail(app, request.url());
        let _ = request.respond(response);
        return;
    }
    // the interface itself, from the files built into RGBable
    let file = match path.trim_start_matches('/') {
        "" => "index.html".to_string(),
        other => other.to_string(),
    };
    let asset = app
        .asset_resolver()
        .get(file.clone())
        .or_else(|| app.asset_resolver().get(format!("/{file}")));
    let response = match asset {
        Some(asset) => tiny_http::Response::from_data(asset.bytes)
            .with_header(header("Content-Type", &asset.mime_type))
            .with_header(header("Cache-Control", "no-cache")),
        None => tiny_http::Response::from_data(b"Not found".to_vec()).with_status_code(404),
    };
    let _ = request.respond(response);
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(&text[i + 1..i + 3], 16) {
                Ok(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                Err(_) => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query(url: &str, name: &str) -> Option<String> {
    let (_, query) = url.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| percent_decode(v))
    })
}

/// A library picture or video thumbnail, for the screen page's library. Only files in the
/// thumbnail cache or the library's folders, and only pictures, are given out.
fn thumbnail(app: &AppHandle, url: &str) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let not_found = || tiny_http::Response::from_data(Vec::new()).with_status_code(404);
    let config = app.state::<AppState>().engine.config();
    if config.phone_key.is_empty()
        || !query(url, "key").is_some_and(|k| same(&k, &config.phone_key))
    {
        return tiny_http::Response::from_data(Vec::new()).with_status_code(401);
    }
    let Some(file) = query(url, "path").and_then(|p| std::fs::canonicalize(p).ok()) else {
        return not_found();
    };
    let picture = file
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|e| matches!(e.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp"));
    let allowed = std::iter::once(crate::oled_library::thumbs_folder())
        .chain(config.oled_folders.iter().cloned())
        .filter_map(|folder| std::fs::canonicalize(folder).ok())
        .any(|folder| file.starts_with(folder));
    if !picture || !allowed {
        return not_found();
    }
    match std::fs::read(&file) {
        Ok(bytes) => tiny_http::Response::from_data(bytes)
            .with_header(header("Cache-Control", "max-age=3600")),
        Err(_) => not_found(),
    }
}

/// Compares the keys without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

macro_rules! pre {
    ($app:expr, state) => {
        $app.state::<AppState>()
    };
    ($app:expr, app) => {
        $app.clone()
    };
}

macro_rules! finish {
    (res, $out:expr) => {
        $out.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
    };
    (val, $out:expr) => {
        serde_json::to_value($out).map_err(|e| e.to_string())
    };
    (ares, $out:expr) => {
        tauri::async_runtime::block_on($out)
            .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
    };
}

macro_rules! commands {
    ($app:ident, $cmd:ident, $args:ident;
     $( $name:ident [$($pre:ident),*] { $($arg:ident : $ty:ty),* } $mode:ident; )*) => {
        match $cmd {
            $( stringify!($name) => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args { $( $arg: $ty ),* }
                let _a: Args = serde_json::from_value($args)
                    .map_err(|e| format!("{}: {e}", stringify!($name)))?;
                finish!($mode, crate::$name($( pre!($app, $pre), )* $( _a.$arg ),*))
            } )*
            other => Err(format!("{other} can only be done on the PC")),
        }
    };
}

/// Runs one of the window's commands for a phone. Only the ones listed here can be.
fn dispatch(app: &AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    use crate::effects::Effect;
    commands! { app, cmd, args;
        overview [state] {} res;
        diagnostics [state] {} val;
        radio_tests [] {} val;
        set_radio_tests [] { pwm_keepalive_ms: Option<u64>, poll_ms: Option<u64>, hold: Option<bool> } val;
        radio_recording [] { start: bool } val;
        test_run [state] {} val;
        start_test_run [state] { plan: Option<crate::radio_test::Plan> } val;
        stop_test_run [state] {} val;
        set_across [state] { id: String, across: bool } res;
        set_reverse [state] { id: String, reverse: bool } res;
        set_off [state] { id: String, off: bool } res;
        set_device_warmth [state] { id: String, warmth: Option<i8> } res;
        set_all_off [state] { off: bool } val;
        set_hidden [state] { id: String, hidden: bool } val;
        set_speed [state] { id: String, speed: u8 } res;
        set_delay [state] { id: String, delay_ms: u32 } res;
        set_color [state] { id: String, color: [u8; 3] } res;
        set_effect [state] { id: String, effect: Effect, quiet: Option<bool> } res;
        set_all [state] { effect: Effect, include_openrgb: bool, quiet: Option<bool> } ares;
        set_lane_effects [state] { id: String, lanes: Vec<u8>, effect: Effect } res;
        set_polymo [state] { id: String, polymo: Option<crate::openrgb::Polymo> } res;
        resync_device [state] { id: String } res;
        resync_group [state] { group: String } res;
        set_group_effect [state] { group: String, effect: Effect, quiet: Option<bool> } res;
        rename [state] { id: String, name: String } val;
        identify [state] { id: String } res;
        set_sync [state] { id: String, sync: bool } val;
        create_group [state] { name: String } val;
        rename_group [state] { group: String, name: String } val;
        delete_group [state] { group: String } val;
        move_to_group [state] { id: String, group: Option<String> } res;
        set_group_color [state] { group: String, color: [u8; 3] } res;
        set_sequence [state] { entries: Vec<crate::lights::SequenceEntry>, chain_speed: Option<u8> } res;
        resize_zone [state] { id: String, zone: usize, size: usize } ares;
        oled_palette [state] { file: Option<String>, count: u8 } ares;
        match_oled_now [state] { count: u8 } ares;
        set_oled_match [state] { count: Option<u8> } ares;
        set_color_presets [state] { presets: Vec<String> } val;
        oled_library [app, state] {} ares;
        set_oled [app, state] { file: Option<String>, fit: String, fps: u32 } res;
        set_oled_link [state] { linked: bool } val;
        prepare_oled [app] { file: String, fit: String, fps: u32 } val;
        aio_monitor_status [] {} val;
        show_desktop_on_oled [state] { portrait: bool, flip: bool, fps: u32 } res;
        stop_desktop_on_oled [state] {} val;
        stop_oled [state] {} val;
        oled_readings [state] { cpu: bool } val;
        cpu_temp_status [] {} val;
        set_warmth [state] { warmth: i8 } val;
        set_clean_transitions [state] { enabled: bool } val;
        set_lock_loops [state] { enabled: bool } val;
        set_gpu_encode [state] { enabled: bool } val;
        screen_position [state] {} val;
        calibrate_screen_position [state] {} res;
        move_screen [state] { lift_mm: i8, tilt_deg: u8 } res;
        set_fan_mode [state] { id: String, mode: crate::fans::FanMode } val;
        set_all_fan_modes [state] { mode: crate::fans::FanMode } val;
        set_pump_mode [state] { mode: crate::fans::PumpMode } val;
        save_lighting_profile [state] { name: String, screen: Option<bool> } res;
        apply_lighting_profile [state] { name: String } res;
        set_startup_profile [state] { name: Option<String>, dark: bool, when_locked: bool } val;
        startup_save_plan [state] { name: Option<String>, dark: bool, style: crate::openrgb::PowerOnStyle } val;
        save_startup [state] { name: Option<String>, dark: bool, when_locked: bool, style: crate::openrgb::PowerOnStyle } val;
        rename_lighting_profile [state] { name: String, to: String } res;
        delete_lighting_profile [state] { name: String } val;
        select_fan_profile [state] { index: usize } val;
        save_fan_custom [state] {} val;
        assign_fan_profile [state] { ids: Vec<String>, index: usize } val;
        restore_fan_profile [state] {} val;
        add_fan_profile [state] { name: String } val;
        rename_fan_profile [state] { index: usize, name: String } val;
        delete_fan_profile [state] { index: usize } val;
        preview_effect [] { effect: Effect, strip: Option<u16> } ares;
        custom_effects [state] {} val;
        lianli_effects [] {} val;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_home_network_is_answered() {
        for local in [
            "192.168.10.20",
            "10.0.0.5",
            "172.20.1.1",
            "127.0.0.1",
            "fe80::1",
            "fd00::5",
        ] {
            assert!(is_local(local.parse().unwrap()), "{local}");
        }
        for outside in ["8.8.8.8", "100.64.0.1", "2001:4860::8888"] {
            assert!(!is_local(outside.parse().unwrap()), "{outside}");
        }
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
        assert_eq!(new_key().len(), 48);
        assert_eq!(
            query("/thumb?key=ab&path=C%3A%5CUsers%5Cme%5Ca+b.jpg", "path").as_deref(),
            Some("C:\\Users\\me\\a b.jpg")
        );
    }
}
