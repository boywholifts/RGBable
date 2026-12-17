use super::convergence::{ConvergenceShared, MasterClock, PendingQueue, TargetSeqMap};
use super::discovery::{
    is_smeared_local_master, is_valid_address, poll_and_discover, traffic_channel, DeviceHealth,
    DeviceHealthMap, DiscoveredDevice, MasterEntryMap, ReceiverState, ACK_FRESHNESS,
    REBIND_DUPLICATE_AFTER, REBIND_FOREIGN_AFTER,
};
use super::mb_sync::MbRgbTargetMap;
use super::recovery::{write_companion_reset, Dongle, DongleFailure};
use super::transport::{
    open_any, release_transport, with_transport_recovery, DongleLink, SharedTransport,
    TransportState,
};
use super::{
    CMD_RX_LCD_MODE, CMD_RX_QUERY_34, CMD_RX_QUERY_37, CMD_VIDEO_START, RF_CHUNKS, RF_CHUNK_SIZE,
    RF_DATA_SIZE, RF_SELECT, RX_IDS, TX_IDS, USB_CMD_GET_MAC, USB_CMD_SEND_RF,
};
use anyhow::{bail, Context, Result};
use lianli_transport::usb::USB_TIMEOUT;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

const TX_FAILURE_THRESHOLD: u32 = 5;
const MAX_MASTER_QUERY_WRITE_FAILURES: u32 = 3;

/// Builds the RF_ClockSync frame byte for byte as L-Connect sends it: rf_data[14..64]
/// carries the vendor 0x14 "unset" sentinel (targeted frames read rx_type and channel
/// from there, and fans that latched sensor values dropped off the receiver), then the
/// date and time, twelve more 0x14 bytes, and zeros.
fn master_clock_rf_data(master_mac: &[u8; 6], payload: &[u8; 220]) -> Vec<u8> {
    let mut rf_data = vec![0u8; RF_DATA_SIZE];
    rf_data[0] = RF_SELECT;
    rf_data[1] = super::RF_CLOCK_SYNC;
    rf_data[8..14].copy_from_slice(master_mac);
    rf_data[14..64].fill(0x14);
    rf_data[64..71].copy_from_slice(&payload[32..39]);
    rf_data[71..83].fill(0x14);
    rf_data
}

pub(super) fn send_master_clock(
    handle: DongleLink<'_>,
    master_mac: &[u8; 6],
    master_ch: u8,
    payload: &[u8; 220],
) -> Result<()> {
    let rf_data = master_clock_rf_data(master_mac, payload);
    handle.paced_frame(&rf_data, || {
        for chunk_idx in 0..RF_CHUNKS as u8 {
            let mut packet = [0u8; 64];
            packet[0] = USB_CMD_SEND_RF;
            packet[1] = chunk_idx;
            packet[2] = master_ch;
            packet[3] = 0xFF;

            let start = chunk_idx as usize * RF_CHUNK_SIZE;
            let end = start + RF_CHUNK_SIZE;
            packet[4..64].copy_from_slice(&rf_data[start..end]);

            handle
                .write(&packet, USB_TIMEOUT)
                .context("sending master clock packet")?;
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    })
}

pub(super) fn record_tx_result<R>(failures: &AtomicU32, stop: &AtomicBool, result: &Result<R>) {
    match result {
        Ok(_) => failures.store(0, Ordering::Relaxed),
        Err(_) if stop.load(Ordering::Acquire) => {}
        Err(_) => {
            let n = failures.fetch_add(1, Ordering::Relaxed) + 1;
            if n == TX_FAILURE_THRESHOLD {
                warn!("Wireless TX: {n} consecutive failures, marking disconnected");
            }
        }
    }
}

struct RuntimeClaim(Arc<AtomicBool>);

impl RuntimeClaim {
    fn acquire(claimed: &Arc<AtomicBool>) -> Result<Self> {
        claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow::anyhow!("wireless runtime already claimed"))?;
        Ok(Self(Arc::clone(claimed)))
    }
}

impl Drop for RuntimeClaim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct WirelessController {
    runtime_claimed: Arc<AtomicBool>,
    runtime_claim: Option<RuntimeClaim>,
    pub(super) tx: Option<SharedTransport>,
    pub(super) rx: Option<SharedTransport>,
    owns_transports: bool,
    pub(super) receiver_state: Arc<ReceiverState>,
    pub(super) rx_running: Arc<AtomicBool>,
    pub(super) poll_stop: Arc<AtomicBool>,
    pub(super) poll_thread: Option<JoinHandle<()>>,
    pub(super) video_mode_active: Arc<AtomicBool>,
    pub(super) master_mac: Arc<Mutex<[u8; 6]>>,
    pub(super) master_channel: Arc<Mutex<u8>>,
    pub(super) discovered_devices: Arc<Mutex<Vec<DiscoveredDevice>>>,
    pub(super) device_health: DeviceHealthMap,
    pub(super) master_entries: MasterEntryMap,
    pub(super) tx_failures: Arc<AtomicU32>,
    pub(super) master_clock: MasterClock,
    pub(super) desired_effects: Arc<Mutex<std::collections::HashMap<[u8; 6], [u8; 4]>>>,
    pub(super) mb_rgb_targets: MbRgbTargetMap,
    pub(super) command_order: Arc<Mutex<()>>,
    pub(super) picture_target: Arc<Mutex<Option<[u8; 6]>>>,
    pub(super) binding_mac: Arc<Mutex<Option<[u8; 6]>>>,
    /// Pending commands awaiting device ack, drained by the convergence loop.
    pub(super) pending_commands: Option<PendingQueue>,
    /// Per-device target `cmd_seq`; incremented per state-changing command.
    pub(super) target_cmd_seqs: Option<TargetSeqMap>,
    pub(super) convergence_thread: Option<JoinHandle<()>>,
    /// Reply counts for the diagnostics page.
    pub(super) link: Arc<Mutex<LinkCounters>>,
}

/// How the receiver has been answering, kept by the polling thread.
#[derive(Default)]
pub(super) struct LinkCounters {
    ok: u64,
    broken: u64,
    /// When recent broken replies came, for the last-minute and last-hour counts.
    recent: std::collections::VecDeque<Instant>,
    last_ok: Option<Instant>,
    last_error: Option<(Instant, String)>,
    waiting: bool,
    resets: u32,
    reconnects: u32,
}

impl LinkCounters {
    const HOUR: Duration = Duration::from_secs(3600);

    fn answered(&mut self) {
        self.ok += 1;
        self.last_ok = Some(Instant::now());
        if self.waiting {
            self.waiting = false;
            self.reconnects += 1;
        }
    }

    fn failed(&mut self, error: String) {
        let now = Instant::now();
        self.broken += 1;
        self.recent.push_back(now);
        while self.recent.front().is_some_and(|t| now - *t > Self::HOUR) {
            self.recent.pop_front();
        }
        self.last_error = Some((now, error));
    }
}

/// A snapshot of how the receiver is answering.
#[derive(Clone, Debug, Default)]
pub struct LinkStats {
    pub connected: bool,
    pub waiting_for_receiver: bool,
    pub replies_ok: u64,
    pub replies_broken: u64,
    pub broken_last_minute: u32,
    pub broken_last_hour: u32,
    pub last_reply_ago: Option<Duration>,
    pub last_error: Option<(Duration, String)>,
    pub resets: u32,
    pub reconnects: u32,
    pub tx_failures: u32,
    pub channel: u8,
    pub master_mac: [u8; 6],
}

/// What the receiver last heard from one device.
#[derive(Clone, Debug)]
pub struct DeviceLink {
    pub mac: [u8; 6],
    pub heard_ago: Duration,
    pub channel: u8,
    pub fans: u8,
    pub fan_rpms: Vec<u16>,
    pub pwm: Vec<u8>,
    /// Ours (bound to this receiver) rather than one it can only hear.
    pub ours: bool,
}

impl Clone for WirelessController {
    fn clone(&self) -> Self {
        Self {
            runtime_claimed: Arc::clone(&self.runtime_claimed),
            runtime_claim: None,
            tx: self.tx.clone(),
            rx: self.rx.clone(),
            owns_transports: false,
            receiver_state: Arc::clone(&self.receiver_state),
            rx_running: Arc::clone(&self.rx_running),
            poll_stop: Arc::clone(&self.poll_stop),
            poll_thread: None,
            video_mode_active: Arc::clone(&self.video_mode_active),
            master_mac: Arc::clone(&self.master_mac),
            master_channel: Arc::clone(&self.master_channel),
            discovered_devices: Arc::clone(&self.discovered_devices),
            device_health: Arc::clone(&self.device_health),
            master_entries: Arc::clone(&self.master_entries),
            tx_failures: Arc::clone(&self.tx_failures),
            master_clock: Arc::clone(&self.master_clock),
            desired_effects: Arc::clone(&self.desired_effects),
            mb_rgb_targets: Arc::clone(&self.mb_rgb_targets),
            command_order: Arc::clone(&self.command_order),
            picture_target: Arc::clone(&self.picture_target),
            binding_mac: Arc::clone(&self.binding_mac),
            pending_commands: self.pending_commands.clone(),
            target_cmd_seqs: self.target_cmd_seqs.clone(),
            convergence_thread: None,
            link: Arc::clone(&self.link),
        }
    }
}

impl WirelessController {
    pub fn new() -> Self {
        let pending_commands: PendingQueue = Arc::new(Mutex::new(Default::default()));
        let target_cmd_seqs: TargetSeqMap = Arc::new(Mutex::new(Default::default()));
        Self {
            runtime_claimed: Arc::new(AtomicBool::new(false)),
            runtime_claim: None,
            tx: None,
            rx: None,
            owns_transports: false,
            receiver_state: Arc::new(ReceiverState::default()),
            rx_running: Arc::new(AtomicBool::new(false)),
            poll_stop: Arc::new(AtomicBool::new(false)),
            poll_thread: None,
            video_mode_active: Arc::new(AtomicBool::new(false)),
            master_mac: Arc::new(Mutex::new([0u8; 6])),
            master_channel: Arc::new(Mutex::new(8)),
            discovered_devices: Arc::new(Mutex::new(Vec::new())),
            device_health: Arc::new(Mutex::new(Default::default())),
            master_entries: Arc::new(Mutex::new(Default::default())),
            tx_failures: Arc::new(AtomicU32::new(0)),
            master_clock: Arc::new(Mutex::new(None)),
            desired_effects: Arc::new(Mutex::new(std::collections::HashMap::new())),
            mb_rgb_targets: Arc::new(Mutex::new(Default::default())),
            command_order: Arc::new(Mutex::new(())),
            picture_target: Arc::new(Mutex::new(None)),
            binding_mac: Arc::new(Mutex::new(None)),
            pending_commands: Some(pending_commands),
            target_cmd_seqs: Some(target_cmd_seqs),
            convergence_thread: None,
            link: Arc::default(),
        }
    }

    pub fn connect(&mut self) -> Result<()> {
        self.connect_with_cancel(&AtomicBool::new(false))
    }

    pub(super) fn connect_with_cancel(&mut self, cancel: &AtomicBool) -> Result<()> {
        self.stop();
        let _claim = RuntimeClaim::acquire(&self.runtime_claimed)?;
        self.poll_stop = Arc::new(AtomicBool::new(false));
        self.receiver_state.pages.store(1, Ordering::Relaxed);
        for health in self.device_health.lock().values_mut() {
            health.channel_correction = Default::default();
        }
        let cancelled = || cancel.load(Ordering::Acquire);
        // Where every receiver half is plugged in, so two receivers can be told apart.
        for (half, ids) in [("TX", &TX_IDS), ("RX", &RX_IDS)] {
            for &(vid, pid) in ids.iter() {
                for at in lianli_transport::usb_context::locations(vid, pid) {
                    info!("wireless receiver {half} {vid:04x}:{pid:04x} at {at}");
                }
            }
        }
        let mut tx = None;
        let max_retries = 3;

        for attempt in 1..=max_retries {
            match open_any(&TX_IDS) {
                Ok(device) => {
                    tx = Some(device);
                    break;
                }
                Err(e) if attempt < max_retries && !cancelled() => {
                    debug!("TX device not found (attempt {attempt}/{max_retries}): {e}");
                    wait_for_poll(cancel, Duration::from_millis(1000 * attempt as u64));
                }
                Err(e) => {
                    return Err(e)
                        .context(DongleFailure::new(Dongle::Tx, "opening wireless TX dongle"));
                }
            }
        }

        let mut tx = tx.context("TX device failed to open after retries")?;
        tx.detach_and_configure_with_cancel("TX", cancelled)
            .context(DongleFailure::new(
                Dongle::Tx,
                "claiming wireless TX dongle",
            ))?;
        let tx_arc = Arc::new(Mutex::new(TransportState::new(tx)));

        let mut rx = open_any(&RX_IDS)
            .context(DongleFailure::new(Dongle::Rx, "opening wireless RX dongle"))?;
        rx.detach_and_configure_with_cancel("RX", cancelled)
            .context(DongleFailure::new(
                Dongle::Rx,
                "claiming wireless RX dongle",
            ))?;
        rx.read_flush();
        self.tx = Some(tx_arc);
        self.rx = Some(Arc::new(Mutex::new(TransportState::new(rx))));
        self.owns_transports = true;
        self.tx_failures.store(0, Ordering::Relaxed);

        if let Err(error) = self.discover_master_mac(cancel) {
            self.stop();
            return Err(error.context(DongleFailure::new(
                Dongle::Tx,
                "querying the wireless TX master",
            )));
        }
        Ok(())
    }

    /// Discovers master MAC address and channel by querying TX with USB_GetMac.
    /// Tries the default channel first, then scans even, then odd as fallback.
    fn discover_master_mac(&self, cancel: &AtomicBool) -> Result<()> {
        let tx = self.tx.as_ref().context("TX device not available")?;
        info!("Discovering master MAC address and wireless channel...");

        let channels_to_try: Vec<u8> = std::iter::once(8u8)
            .chain((2..=38).filter(|&ch| ch != 8 && ch % 2 == 0))
            .chain((1..=39).filter(|&ch| ch % 2 == 1))
            .collect();

        let mut last_transport_error = None;
        let mut write_failures = 0;
        for channel in channels_to_try {
            let attempts = if channel == 8 { 3 } else { 1 };
            for attempt in 1..=attempts {
                anyhow::ensure!(
                    !cancel.load(Ordering::Acquire),
                    "wireless master discovery cancelled"
                );
                let mut cmd = [0u8; 64];
                cmd[0] = USB_CMD_GET_MAC;
                cmd[1] = channel;

                let transport = tx.lock();
                let handle = transport.get()?;
                let mut stale = [0u8; 64];
                for _ in 0..16 {
                    match handle.read(&mut stale, Duration::from_millis(5)) {
                        Ok(len) if len > 0 => {
                            debug!(
                                channel,
                                attempt, len, "Discarding stale TX reply before master query"
                            );
                        }
                        _ => break,
                    }
                }
                if let Err(error) = handle.write(&cmd, USB_TIMEOUT) {
                    debug!(channel, attempt, %error, "Master query write failed");
                    let error = anyhow::anyhow!(error).context("writing master MAC query");
                    write_failures += 1;
                    // A rejected USB write does not depend on the channel, so
                    // scanning further only delays the TX reset.
                    if write_failures >= MAX_MASTER_QUERY_WRITE_FAILURES {
                        return Err(error).context("Wireless TX is not accepting USB writes");
                    }
                    last_transport_error = Some(error);
                    continue;
                }
                write_failures = 0;

                let mut response = [0u8; 64];
                let len = match handle.read(&mut response, Duration::from_millis(500)) {
                    Ok(len) => len,
                    Err(error) => {
                        debug!(channel, attempt, %error, "Master query read failed");
                        last_transport_error =
                            Some(anyhow::anyhow!(error).context("reading master MAC reply"));
                        continue;
                    }
                };
                drop(transport);

                if !valid_master_response(&response[..len]) {
                    debug!(channel, attempt, len, header = ?&response[..len.min(13)], "Rejected master query reply");
                    continue;
                }
                let mut mac = self.master_mac.lock();
                mac.copy_from_slice(&response[1..7]);
                *self.master_channel.lock() = channel;
                info!(
                    "Master MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} channel={}",
                    mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], channel
                );
                let fw_ver = u16::from_be_bytes([response[11], response[12]]);
                debug!("Master firmware version: {fw_ver}");
                return Ok(());
            }
        }

        if let Some(error) = last_transport_error {
            return Err(error).context("Failed to discover master MAC on any channel (tried 1-39)");
        }
        bail!("Failed to discover master MAC on any channel (tried 1-39)");
    }

    pub fn start_polling(&mut self) -> Result<()> {
        self.start_polling_with_cancel(&AtomicBool::new(false))
    }

    pub(super) fn start_polling_with_cancel(&mut self, cancel: &AtomicBool) -> Result<()> {
        anyhow::ensure!(
            self.poll_thread.is_none() && self.convergence_thread.is_none(),
            "wireless workers already started"
        );
        let claim = RuntimeClaim::acquire(&self.runtime_claimed)?;
        anyhow::ensure!(
            !self.poll_stop.load(Ordering::Acquire),
            "wireless connection stopped; reconnect before polling"
        );
        match self.start_workers(cancel) {
            Ok(()) => {
                self.runtime_claim = Some(claim);
                Ok(())
            }
            Err(error) => {
                self.stop();
                self.rx_running.store(false, Ordering::Release);
                Err(error)
            }
        }
    }

    fn start_workers(&mut self, cancel: &AtomicBool) -> Result<()> {
        let tx = self
            .tx
            .as_ref()
            .cloned()
            .context("TX device must be connected before polling")?;
        let rx = self
            .rx
            .as_ref()
            .cloned()
            .context("RX device must be connected for device discovery")?;

        wait_for_poll(cancel, Duration::from_millis(500));
        anyhow::ensure!(
            !cancel.load(Ordering::Acquire),
            "wireless polling start cancelled"
        );

        self.video_mode_active.store(false, Ordering::Release);

        let stop_flag = self.poll_stop.clone();
        let discovered_devices = Arc::clone(&self.discovered_devices);
        let device_health = Arc::clone(&self.device_health);
        let master_entries = Arc::clone(&self.master_entries);
        let receiver_state = Arc::clone(&self.receiver_state);
        let master_mac = Arc::clone(&self.master_mac);
        let retarget_ctrl = self.clone();
        let rx_running = Arc::clone(&self.rx_running);
        rx_running.store(true, Ordering::Release);
        let link = Arc::clone(&self.link);

        let discovery_done = Arc::new(AtomicBool::new(false));
        let discovery_signal = discovery_done.clone();

        let poll_worker = thread::Builder::new().name("wireless-discovery".into());
        self.poll_thread = Some(poll_worker.spawn(move || {
            let mut found_devices = false;
            let mut consecutive_errors = 0u32;
            let mut consecutive_successes = 0u32;
            let mut total_resets = 0u32;
            let mut last_retarget = Instant::now();
            let mut waiting_for_receiver = false;
            const MAX_RESETS: u32 = 3;
            const RECEIVER_RECHECK: Duration = Duration::from_secs(3);
            while !stop_flag.load(Ordering::SeqCst) {
                if super::tuning::holding_for_upload() {
                    wait_for_poll(&stop_flag, Duration::from_millis(20));
                    continue;
                }
                if let Err(err) = poll_and_discover(
                    &rx,
                    &discovered_devices,
                    &device_health,
                    &master_entries,
                    &receiver_state,
                    &stop_flag,
                    &master_mac,
                ) {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    link.lock().failed(format!("{err:#}"));
                    super::tuning::record(super::tuning::RadioEvent::Reply { ok: false });
                    consecutive_errors += 1;
                    consecutive_successes = 0;
                    if consecutive_errors == 1 {
                        info!("RX polling failed: {err:#}, continuing");
                    } else {
                        debug!("RX polling ({consecutive_errors}): {err:#}, continuing");
                    }
                    if consecutive_errors >= 5 {
                        // Unplugged or wedged: resets didn't help, so keep checking slowly
                        // rather than giving up, and pick the receiver up when it's back.
                        if total_resets >= MAX_RESETS {
                            if !waiting_for_receiver {
                                error!(
                                    "RX polling still failing after {MAX_RESETS} TX resets; \
                                     checking every {}s until the receiver answers",
                                    RECEIVER_RECHECK.as_secs()
                                );
                                waiting_for_receiver = true;
                                link.lock().waiting = true;
                            }
                            wait_for_poll(&stop_flag, RECEIVER_RECHECK);
                            continue;
                        }
                        total_resets += 1;
                        link.lock().resets += 1;
                        warn!(
                            "5 consecutive RX errors, resetting the TX through the RX ({total_resets}/{MAX_RESETS})"
                        );
                        let handle = rx.lock();
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                        if let Ok(handle) = handle.get() {
                            if write_companion_reset(handle).is_ok() {
                                let mut resp = [0u8; 64];
                                let _ = handle.read(&mut resp, Duration::from_millis(2000));
                            }
                        }
                        drop(handle);
                        wait_for_poll(&stop_flag, super::tuning::tuning().poll());
                        consecutive_errors = 0;
                        continue;
                    }
                    let backoff = if consecutive_successes == 0
                        && !discovery_signal.load(Ordering::Acquire)
                    {
                        Duration::from_millis(200)
                    } else {
                        Duration::from_secs((1 << consecutive_errors.min(5)).min(30))
                    };
                    wait_for_poll(&stop_flag, backoff);
                    continue;
                }
                link.lock().answered();
                super::tuning::record(super::tuning::RadioEvent::Reply { ok: true });
                if waiting_for_receiver {
                    info!("wireless receiver answering again, resuming");
                    waiting_for_receiver = false;
                }
                consecutive_errors = 0;
                consecutive_successes += 1;
                total_resets = 0;
                if consecutive_successes >= 2 && !discovery_signal.load(Ordering::Acquire) {
                    discovery_signal.store(true, Ordering::Release);
                }
                if !found_devices && !discovered_devices.lock().is_empty() {
                    found_devices = true;
                }
                if last_retarget.elapsed() >= Duration::from_secs(1) {
                    last_retarget = Instant::now();
                    retarget_ctrl.retarget_mischannelled_devices();
                }
                wait_for_poll(&stop_flag, super::tuning::tuning().poll());
            }
            rx_running.store(false, Ordering::Release);
        }).context("spawning wireless discovery thread")?);

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if discovery_done.load(Ordering::Acquire) {
                info!("Wireless discovery stable, proceeding with device list");
                break;
            }
            if std::time::Instant::now() >= deadline {
                warn!("Wireless discovery timed out (5s) — will retry in background");
                break;
            }
            if cancel.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        anyhow::ensure!(
            !cancel.load(Ordering::Acquire),
            "wireless polling start cancelled"
        );

        if let Some(queue) = self.pending_commands.clone() {
            self.convergence_thread = Some(Self::spawn_convergence_loop(ConvergenceShared {
                tx: Arc::clone(&tx),
                queue,
                health_map: Arc::clone(&self.device_health),
                rgb_targets: Arc::clone(&self.desired_effects),
                binding_mac: Arc::clone(&self.binding_mac),
                picture_target: Arc::clone(&self.picture_target),
                master_clock: Arc::clone(&self.master_clock),
                master_mac: Arc::clone(&self.master_mac),
                master_channel: Arc::clone(&self.master_channel),
                tx_failures: Arc::clone(&self.tx_failures),
                stop: self.poll_stop.clone(),
            })?);
        }

        Ok(())
    }

    pub fn ensure_video_mode(&self) -> Result<()> {
        if self.video_mode_active.load(Ordering::Acquire) {
            return Ok(());
        }

        if self.tx.is_some() {
            let device_count = self.discovered_devices.lock().len().max(1);
            let master_ch = *self.master_channel.lock();
            self.tx_recover(|handle| {
                handle
                    .write(&CMD_VIDEO_START, USB_TIMEOUT)
                    .context("sending TX video start")?;
                thread::sleep(Duration::from_millis(2));
                handle.paced_frame(&[0; RF_CHUNK_SIZE], || {
                    for device_idx in 0..device_count {
                        let mut cmd = vec![0u8; 64];
                        cmd[0] = USB_CMD_SEND_RF;
                        cmd[1] = device_idx as u8;
                        cmd[2] = master_ch;
                        cmd[3] = 0xFF;
                        handle
                            .write(&cmd, USB_TIMEOUT)
                            .context("sending TX prep command")?;
                        thread::sleep(Duration::from_millis(1));
                    }
                    Ok(())
                })
            })?;
            self.video_mode_active.store(true, Ordering::Release);
            info!("Video mode activated with {device_count} device(s)");
        }
        Ok(())
    }

    /// Queues the master clock sync packet (RF sub-command 0x14) for the
    /// convergence thread, which sends the latest payload. Callers must queue
    /// one every second; missing it appears to put the fan firmware into an
    /// autonomous fallback that occasionally spikes RPM.
    pub fn queue_master_clock(&self, payload: &[u8; 220]) -> Result<()> {
        anyhow::ensure!(self.tx.is_some(), "TX device not connected");
        anyhow::ensure!(
            !self.poll_stop.load(Ordering::Acquire),
            "wireless controller is stopping"
        );
        *self.master_clock.lock() = Some(*payload);
        Ok(())
    }

    pub fn send_rx_sequence(&self) -> Result<()> {
        if let Some(rx) = &self.rx {
            for (cmd, capture) in [
                (&*CMD_RX_QUERY_34, true),
                (&*CMD_RX_QUERY_37, true),
                (&*CMD_RX_LCD_MODE, false),
            ] {
                with_transport_recovery(rx, &RX_IDS, "RX", &self.poll_stop, |handle| {
                    handle
                        .write(cmd, USB_TIMEOUT)
                        .context("sending RX command")?;
                    Ok(())
                })?;
                thread::sleep(Duration::from_millis(2));
                if capture {
                    let mut buf = [0u8; 64];
                    let handle = rx.lock();
                    if let Ok(len) = handle
                        .get()
                        .and_then(|h| h.read(&mut buf, USB_TIMEOUT).map_err(Into::into))
                    {
                        debug!("RX resp: {:02x?}", &buf[..len.min(8)]);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        self.tx.is_some()
            && self.rx.is_some()
            && !self.poll_stop.load(Ordering::Acquire)
            && self.rx_running.load(Ordering::Acquire)
            && self.tx_failures.load(Ordering::Relaxed) < TX_FAILURE_THRESHOLD
    }

    /// Returns true if any wireless device's currently-running effect_index
    /// drifted away from what we last sent. Indicates the device firmware
    /// reset its lighting state (e.g. idle watchdog) and we should re-apply.
    pub fn rgb_drifted(&self) -> bool {
        let desired = self.desired_effects.lock();
        if desired.is_empty() {
            return false;
        }
        let devices = self.discovered_devices.lock();
        devices.iter().any(|d| match desired.get(&d.mac) {
            Some(want) => d.effect_index != *want,
            None => false,
        })
    }

    pub(super) fn tx_recover<F, R>(&self, op: F) -> Result<R>
    where
        F: FnMut(DongleLink<'_>) -> Result<R>,
    {
        let tx = self.tx.as_ref().context("TX device not connected")?;
        let result = with_transport_recovery(tx, &TX_IDS, "TX", &self.poll_stop, op);
        record_tx_result(&self.tx_failures, &self.poll_stop, &result);
        result
    }

    /// How the receiver has been answering, for the diagnostics page.
    pub fn link_stats(&self) -> LinkStats {
        let now = Instant::now();
        let link = self.link.lock();
        let within =
            |span: Duration| link.recent.iter().filter(|t| now - **t <= span).count() as u32;
        LinkStats {
            connected: self.is_connected(),
            waiting_for_receiver: link.waiting,
            replies_ok: link.ok,
            replies_broken: link.broken,
            broken_last_minute: within(Duration::from_secs(60)),
            broken_last_hour: within(LinkCounters::HOUR),
            last_reply_ago: link.last_ok.map(|t| now - t),
            last_error: link.last_error.as_ref().map(|(t, e)| (now - *t, e.clone())),
            resets: link.resets,
            reconnects: link.reconnects,
            tx_failures: self.tx_failures.load(Ordering::Relaxed),
            channel: *self.master_channel.lock(),
            master_mac: *self.master_mac.lock(),
        }
    }

    /// What the receiver last heard from each device it can hear.
    pub fn device_links(&self) -> Vec<DeviceLink> {
        let now = Instant::now();
        let ours: Vec<[u8; 6]> = self.devices().iter().map(|d| d.mac).collect();
        self.device_health
            .lock()
            .iter()
            .filter(|(_, h)| !h.dead)
            .map(|(mac, h)| {
                let d = &h.published;
                let fans = usize::from(d.fan_count.min(4));
                DeviceLink {
                    mac: *mac,
                    heard_ago: now - h.raw_seen,
                    channel: h.raw_channel,
                    fans: d.fan_count,
                    fan_rpms: d.fan_rpms[..fans].to_vec(),
                    pwm: d.current_pwm[..fans].to_vec(),
                    ours: ours.contains(mac),
                }
            })
            .collect()
    }

    pub fn has_discovered_devices(&self) -> bool {
        !self.discovered_devices.lock().is_empty()
    }

    pub fn discovered_device_count(&self) -> usize {
        self.discovered_devices.lock().len()
    }

    /// Snapshot of devices considered ours: binding intent or dongle-reported
    /// master match, restricted to live entries.
    pub fn devices(&self) -> Vec<DiscoveredDevice> {
        let local_mac = *self.master_mac.lock();
        self.discovered_devices
            .lock()
            .iter()
            .filter(|d| d.bind_intent || d.master_mac == local_mac)
            .cloned()
            .collect()
    }

    pub fn coolant_reading(&self, mac: &[u8; 6]) -> Option<lianli_shared::sensors::SensorReading> {
        let health = self.device_health.lock();
        let entry = health.get(mac)?;
        if entry.dead {
            return None;
        }
        entry
            .published
            .coolant_temp_c
            .map(|value| lianli_shared::sensors::SensorReading {
                value: f32::from(value),
                observed_at: entry.last_seen,
            })
    }

    /// Whether the user explicitly unbound this device and it has not been
    /// bound again since. `unbound_devices()` does not check this - a manual
    /// "bind all" is meant to override it - but automatic recovery must not,
    /// or it silently rebinds a device the user deliberately left detached.
    pub fn is_manually_unbound(&self, mac: &[u8; 6]) -> bool {
        self.device_health
            .lock()
            .get(mac)
            .is_some_and(|h| h.man_unbind)
    }

    /// Snapshot of devices available for binding (observed foreign, no intent).
    pub fn unbound_devices(&self) -> Vec<DiscoveredDevice> {
        let local_mac = *self.master_mac.lock();
        self.discovered_devices
            .lock()
            .iter()
            .filter(|d| !d.bind_intent && d.master_mac != local_mac)
            .cloned()
            .collect()
    }

    /// The caller must restrict recovery to configured devices.
    pub fn rebind_candidates(&self) -> Vec<[u8; 6]> {
        let local = *self.master_mac.lock();
        if local == [0; 6] {
            return Vec::new();
        }
        let online_masters = self.online_master_macs();
        self.device_health
            .lock()
            .iter()
            .filter(|(_, h)| wants_auto_rebind(h, &local, &online_masters))
            .map(|(mac, _)| *mac)
            .collect()
    }

    /// A device bound here that stopped following this dongle and that a
    /// manual bind can reach.
    pub fn needs_rebind(&self, mac: &[u8; 6]) -> bool {
        let local = *self.master_mac.lock();
        if local == [0; 6] {
            return false;
        }
        let online_masters = self.online_master_macs();
        self.device_health.lock().get(mac).is_some_and(|h| {
            h.bind_intent
                && (wants_auto_rebind(h, &local, &online_masters)
                    || lost_to_offline_master(h, &local, &online_masters))
        })
    }

    fn online_master_macs(&self) -> Vec<[u8; 6]> {
        self.master_entries.lock().keys().copied().collect()
    }

    pub fn reports_valid_address(&self, mac: &[u8; 6]) -> bool {
        let local = *self.master_mac.lock();
        self.device_health.lock().get(mac).is_some_and(|h| {
            !h.dead
                && h.raw_master == local
                && h.raw_seen.elapsed() <= ACK_FRESHNESS
                && is_valid_address(h.raw_channel, h.raw_rx)
                && h.confirmed_invalid_address != Some((h.raw_channel, h.raw_rx))
        })
    }

    pub(super) fn confirm_binding(&self, mac: &[u8; 6], intent: bool) {
        let mut health = self.device_health.lock();
        let Some(h) = health.get_mut(mac) else { return };
        h.bind_intent = intent;
        h.man_unbind = !intent;
        h.foreign_since = None;
        h.observed_master = h.raw_master;
        h.published.bind_intent = intent;
        h.published.master_mac = h.raw_master;
        if !intent || super::discovery::is_valid_address(h.raw_channel, h.raw_rx) {
            h.publish_rx(h.raw_rx);
        }
        h.confirmed_invalid_address = None;
        h.duplicate_since = None;
        if super::discovery::is_valid_channel(h.raw_channel) {
            h.published.channel = h.raw_channel;
        }
        if let Some(device) = self
            .discovered_devices
            .lock()
            .iter_mut()
            .find(|d| d.mac == *mac)
        {
            *device = h.published.clone();
        }
    }

    /// True when the given master MAC belongs to another dongle that is
    /// currently live on our channel.
    pub fn foreign_master_online(&self, master: &[u8; 6]) -> bool {
        let local = *self.master_mac.lock();
        if *master == [0u8; 6] || *master == local {
            return false;
        }
        self.master_entries.lock().contains_key(master)
    }

    /// MAC of the master a device currently reports, straight from the last
    /// GetDev sighting.
    pub(super) fn observed_master_of(&self, mac: &[u8; 6]) -> Option<[u8; 6]> {
        self.device_health.lock().get(mac).map(|h| h.raw_master)
    }

    /// Channel our dongle should occupy given the masters visible via
    /// GetDev. Masters sort by MAC and take channels 8, 12, 16 ... so two
    /// controllers in radio range never share one. Our own dongle also
    /// appears as a master record, so a move is only warranted when at
    /// least one FOREIGN master is live. A lone dongle stays on whatever
    /// channel the pair runs on.
    pub fn arbitration_target(&self) -> Option<u8> {
        let current = *self.master_channel.lock();
        if !current.is_multiple_of(2) {
            return None;
        }
        let ours = *self.master_mac.lock();
        if ours == [0u8; 6] {
            return None;
        }
        let mut macs: Vec<[u8; 6]> = {
            let masters = self.master_entries.lock();
            masters.keys().copied().filter(|m| *m != ours).collect()
        };
        if macs.is_empty() {
            return None;
        }
        let others: Vec<([u8; 6], u8)> = {
            let masters = self.master_entries.lock();
            macs.iter()
                .filter_map(|m| masters.get(m).map(|e| (*m, e.channel)))
                .collect()
        };
        macs.push(ours);
        macs.sort_unstable();
        let idx = macs.iter().position(|m| *m == ours)?;
        let target = (8 + idx * 4) as u8;
        if target > 38 || target == current {
            return None;
        }
        info!(
            "{:?} foreign master dongles in range {:02x?}, moving to channel {target}",
            others.len(),
            others
        );
        Some(target)
    }

    /// Schedules bounded channel correction without waiting for confirmation.
    /// RF commands continue to use each device's reported channel during migration.
    pub fn switch_channel(&self, target: u8) -> Result<()> {
        let _order = self.command_order.lock();
        anyhow::ensure!(
            self.picture_target.lock().is_none(),
            "Wait for the wireless image upload before changing channels"
        );
        if !super::discovery::is_valid_channel(target) {
            bail!("invalid channel {target}");
        }
        let current = *self.master_channel.lock();
        if current == target {
            return Ok(());
        }
        *self.master_channel.lock() = target;
        drop(_order);
        info!("switching wireless channel {current} -> {target}");
        self.retarget_mischannelled_devices();
        Ok(())
    }

    pub(super) fn retarget_mischannelled_devices(&self) {
        if self.binding_mac.lock().is_some() || self.picture_target.lock().is_some() {
            return;
        }
        let master_mac = *self.master_mac.lock();
        let master_ch = *self.master_channel.lock();
        let now = Instant::now();
        let targets: Vec<([u8; 6], u8)> = {
            let mut health = self.device_health.lock();
            health.iter_mut().filter_map(|(mac, h)| {
                match h.channel_correction_action(master_mac, master_ch, now) {
                    super::discovery::ChannelCorrectionAction::Send => Some((*mac, h.raw_rx)),
                    super::discovery::ChannelCorrectionAction::Exhausted => {
                        warn!(device = %h.published.mac_str(), observed_channel = h.raw_channel,
                            target_channel = master_ch,
                            "Wireless channel correction stopped after 5 attempts; device still reports another channel");
                        None
                    }
                    super::discovery::ChannelCorrectionAction::Wait => None,
                }
            }).collect()
        };
        for (mac, rx) in targets {
            if let Err(e) = self.send_bind_packet(&mac, &master_mac, rx) {
                debug!("channel retarget for {:02x?} failed: {e:#}", mac);
            }
        }
    }

    pub fn device_by_mac(&self, mac: &[u8; 6]) -> Option<DiscoveredDevice> {
        self.discovered_devices
            .lock()
            .iter()
            .find(|d| &d.mac == mac)
            .cloned()
    }

    /// Current motherboard PWM duty cycle (0-255), or `None` if unavailable.
    /// Extracted from RX GetDev response bytes [2:3] during polling.
    pub fn motherboard_pwm(&self) -> Option<u8> {
        match self.receiver_state.pwm.load(Ordering::Relaxed) {
            0xFFFF => None,
            v => Some(v as u8),
        }
    }

    /// Enable/disable FgSync mode. When enabled, the GetDev polling command
    /// includes the current fan RPM so the RX dongle can measure motherboard
    /// PWM duty from the FG signal.
    pub fn set_fg_sync(&self, enabled: bool) {
        self.receiver_state
            .fg_sync
            .store(enabled, Ordering::Relaxed);
    }

    /// Send a 240-byte RF packet as 4× 64-byte USB chunks.
    pub(super) fn send_rf_packet(
        &self,
        handle: DongleLink<'_>,
        device: &DiscoveredDevice,
        rf_data: &[u8],
    ) -> Result<()> {
        let channel = traffic_channel(device.channel, *self.master_channel.lock());
        self.send_rf_packet_addressed(handle, channel, device.rx_type, rf_data)
    }

    /// Send an RF frame with an explicit RX target in the USB header.
    ///
    /// `rx_target` is the slot the dongle addresses the frame to; `0xFF`
    /// broadcasts to every device, leaving the destination MAC inside the frame
    /// to select the recipient. Recovery paths need this: a device that latched
    /// an out-of-range slot is not listening on the slot we have published for
    /// it, and the guard that withholds a slot publishes `0` - so a frame
    /// addressed from the published value reaches nothing at all.
    pub(super) fn send_rf_packet_addressed(
        &self,
        handle: DongleLink<'_>,
        channel: u8,
        rx_target: u8,
        rf_data: &[u8],
    ) -> Result<()> {
        anyhow::ensure!(
            rf_data.len() == RF_DATA_SIZE,
            "invalid RGB RF packet length"
        );
        handle.paced_frame(rf_data, || {
            for chunk_idx in 0..RF_CHUNKS as u8 {
                let mut packet = [0u8; 64];
                packet[0] = USB_CMD_SEND_RF;
                packet[1] = chunk_idx;
                packet[2] = channel;
                packet[3] = rx_target;

                let start = chunk_idx as usize * RF_CHUNK_SIZE;
                let end = start + RF_CHUNK_SIZE;
                packet[4..64].copy_from_slice(&rf_data[start..end]);

                let written = handle
                    .write(&packet, USB_TIMEOUT)
                    .context("sending RGB RF packet")?;
                anyhow::ensure!(
                    written == packet.len(),
                    "short RGB RF packet write: {written}/64 bytes"
                );
                thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        })
    }

    pub(super) fn next_slot_index(&self, device: &DiscoveredDevice) -> u8 {
        let devices = self.discovered_devices.lock();
        let master_mac = *self.master_mac.lock();
        let mut next_slot = 1u8;
        for bound in devices
            .iter()
            .filter(|d| (d.bind_intent || d.master_mac == master_mac) && d.device_type != 0xFF)
        {
            if bound.mac == device.mac {
                return next_slot;
            }
            next_slot = next_slot.saturating_add(1);
        }
        next_slot
    }

    pub(super) fn device_by_mac_snapshot(&self, mac: &[u8; 6]) -> Result<DiscoveredDevice> {
        let devices = self.discovered_devices.lock();
        devices
            .iter()
            .find(|d| &d.mac == mac)
            .cloned()
            .with_context(|| {
                format!(
                    "Device MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} not found in discovery",
                    mac[0], mac[1], mac[2], mac[3], mac[4], mac[5],
                )
            })
    }

    pub fn stop(&mut self) {
        let owns_runtime = self.poll_thread.is_some() || self.convergence_thread.is_some();
        if owns_runtime {
            self.mb_rgb_targets.lock().clear();
            self.poll_stop.store(true, Ordering::SeqCst);
            for handle in [&self.poll_thread, &self.convergence_thread]
                .into_iter()
                .flatten()
            {
                handle.thread().unpark();
            }
            if let Some(handle) = self.poll_thread.take() {
                let _ = handle.join();
            }
            if let Some(handle) = self.convergence_thread.take() {
                let _ = handle.join();
            }
            self.rx_running.store(false, Ordering::Release);
            self.receiver_state.pwm.store(0xFFFF, Ordering::Relaxed);
            if let Some(queue) = &self.pending_commands {
                queue.lock().clear();
            }
            *self.master_clock.lock() = None;
        }
        if std::mem::take(&mut self.owns_transports) {
            self.poll_stop.store(true, Ordering::SeqCst);
            for transport in [&self.tx, &self.rx].into_iter().flatten() {
                release_transport(transport);
            }
        }
        self.tx.take();
        self.rx.take();
        self.runtime_claim.take();
    }

    /// How many times `mac`'s reported layout has changed; a change means the device may have
    /// restarted and needs its lighting again.
    pub fn identity_changes(&self, mac: &[u8; 6]) -> u32 {
        self.device_health
            .lock()
            .get(mac)
            .map_or(0, |health| health.identity_changes)
    }

    /// Whether the receiver has reported this device in the last few seconds. When it
    /// hasn't (RX polls failing, the dongle being reset), whether an upload landed can't be
    /// told either way.
    pub fn heard_recently(&self, mac: &[u8; 6]) -> bool {
        self.device_health
            .lock()
            .get(mac)
            .is_some_and(|h| h.raw_seen.elapsed() <= ACK_FRESHNESS)
    }

    pub fn rgb_upload_applied(&self, mac: &[u8; 6], effect_index: [u8; 4]) -> bool {
        // A matching firmware index can survive a daemon restart without a local upload.
        if self.desired_effects.lock().get(mac) != Some(&effect_index) {
            return false;
        }
        let observed = self.device_health.lock().get(mac).is_some_and(|health| {
            health.raw_seen.elapsed() <= ACK_FRESHNESS
                && !health.published.is_sync_mb_light
                && health.published.effect_index == effect_index
        });
        observed && !self.has_pending_mb_rgb_transition(mac)
    }
}

fn reachable(h: &DeviceHealth) -> bool {
    !h.dead && !h.man_unbind && h.raw_seen.elapsed() <= ACK_FRESHNESS
}

fn wants_auto_rebind(h: &DeviceHealth, local: &[u8; 6], online_masters: &[[u8; 6]]) -> bool {
    if !reachable(h) {
        return false;
    }
    if h.observed_master == *local && h.raw_master == *local {
        return h.bind_intent
            && h.confirmed_invalid_address == Some((h.raw_channel, h.raw_rx))
            && h.duplicate_since
                .is_none_or(|t| t.elapsed() >= REBIND_DUPLICATE_AFTER);
    }
    if h.observed_master == h.raw_master
        && is_smeared_local_master(&h.raw_master, local, h.raw_channel, h.raw_rx)
    {
        return h.bind_intent
            && !online_masters.contains(&h.raw_master)
            && h.foreign_since
                .is_some_and(|t| t.elapsed() >= REBIND_FOREIGN_AFTER);
    }
    h.observed_master == [0; 6]
        && h.raw_master == [0; 6]
        && (!h.bind_intent
            || h.foreign_since
                .is_some_and(|t| t.elapsed() >= REBIND_FOREIGN_AFTER))
}

fn lost_to_offline_master(h: &DeviceHealth, local: &[u8; 6], online_masters: &[[u8; 6]]) -> bool {
    reachable(h)
        && h.observed_master == h.raw_master
        && h.raw_master != *local
        && h.raw_master != [0; 6]
        && !online_masters.contains(&h.raw_master)
        && h.foreign_since
            .is_some_and(|t| t.elapsed() >= REBIND_FOREIGN_AFTER)
}

fn valid_master_response(response: &[u8]) -> bool {
    response.len() >= 13
        && response[0] == USB_CMD_GET_MAC
        && response[1..7].iter().any(|&b| b != 0)
        && u32::from_be_bytes(response[7..11].try_into().unwrap()) > 1
}

fn wait_for_poll(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Acquire) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::park_timeout(remaining);
    }
}

impl Default for WirelessController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WirelessController {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wireless::discovery::{DeviceHealth, DiscoveredDevice};
    use crate::wireless::WirelessFanType;
    use std::collections::BTreeMap;

    #[test]
    fn clones_cannot_start_or_connect_while_runtime_is_claimed() {
        let mut owner = WirelessController::new();
        owner.runtime_claim = Some(RuntimeClaim::acquire(&owner.runtime_claimed).unwrap());
        owner.poll_stop.store(true, Ordering::Release);
        let mut clone = owner.clone();

        assert!(clone
            .start_polling()
            .unwrap_err()
            .to_string()
            .contains("already claimed"));
        assert!(clone
            .connect()
            .unwrap_err()
            .to_string()
            .contains("already claimed"));
        drop(clone);
        assert!(owner.runtime_claimed.load(Ordering::Acquire));
        assert!(owner.poll_stop.load(Ordering::Acquire));
    }

    #[test]
    fn master_clock_never_puts_sensor_data_in_addressing_bytes() {
        let mut payload = [0u8; 220];
        payload[0] = 82;
        payload[1] = 0;
        payload[32..39].copy_from_slice(&[0x07, 0xea, 11, 11, 1, 3, 16]);
        payload[50] = 0xAB;
        let rf_data = master_clock_rf_data(&[1, 2, 3, 4, 5, 6], &payload);

        assert_eq!(rf_data.len(), RF_DATA_SIZE);
        assert_eq!(&rf_data[8..14], &[1, 2, 3, 4, 5, 6]);
        assert!(rf_data[14..64].iter().all(|&b| b == 0x14));
        assert_eq!(&rf_data[64..71], &[0x07, 0xea, 11, 11, 1, 3, 16]);
        assert!(rf_data[71..83].iter().all(|&b| b == 0x14));
        assert!(rf_data[83..].iter().all(|&b| b == 0));
    }

    #[test]
    fn failed_start_releases_runtime_claim() {
        let mut controller = WirelessController::new();
        assert!(controller
            .start_polling()
            .unwrap_err()
            .to_string()
            .contains("TX device"));
        assert!(!controller.runtime_claimed.load(Ordering::Acquire));
        let mut clone = controller.clone();
        assert!(clone
            .start_polling()
            .unwrap_err()
            .to_string()
            .contains("TX device"));
    }

    #[test]
    fn stopped_clone_cannot_restart_old_connection() {
        let controller = WirelessController::new();
        let mut clone = controller.clone();
        controller.poll_stop.store(true, Ordering::Release);
        assert!(clone
            .start_polling()
            .unwrap_err()
            .to_string()
            .contains("reconnect"));
        assert!(controller.poll_stop.load(Ordering::Acquire));
        assert!(!controller.runtime_claimed.load(Ordering::Acquire));
    }

    #[test]
    fn runtime_claim_is_exclusive_across_concurrent_callers() {
        let claimed = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let claimed = Arc::clone(&claimed);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    let claim = RuntimeClaim::acquire(&claimed);
                    barrier.wait();
                    claim.is_ok()
                })
            })
            .collect();
        let winners = workers
            .into_iter()
            .map(|worker| usize::from(worker.join().unwrap()))
            .sum::<usize>();
        assert_eq!(winners, 1);
        assert!(RuntimeClaim::acquire(&claimed).is_ok());
    }

    #[test]
    fn ownership_outlives_poll_exit_and_is_released_after_convergence_join() {
        let mut controller = WirelessController::new();
        controller.runtime_claim =
            Some(RuntimeClaim::acquire(&controller.runtime_claimed).unwrap());
        controller.poll_thread = Some(thread::spawn(|| {}));
        let stop = Arc::clone(&controller.poll_stop);
        let claimed = Arc::clone(&controller.runtime_claimed);
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        controller.convergence_thread = Some(thread::spawn(move || {
            wait_for_poll(&stop, Duration::from_secs(30));
            result_tx.send(claimed.load(Ordering::Acquire)).unwrap();
        }));
        let mut clone = controller.clone();
        assert!(!controller.rx_running.load(Ordering::Acquire));
        assert!(clone
            .start_polling()
            .unwrap_err()
            .to_string()
            .contains("already claimed"));
        controller.stop();
        assert!(result_rx.recv().unwrap());
        assert!(!controller.runtime_claimed.load(Ordering::Acquire));
    }

    #[test]
    fn new_binding_uses_next_slot_without_claiming_ownership_first() {
        let controller = WirelessController::new();
        *controller.master_mac.lock() = [9; 6];
        let first = entry([9; 6]).published;
        let mut second = first.clone();
        second.mac = [2; 6];
        let mut unbound = entry([0; 6]).published;
        unbound.mac = [3; 6];
        *controller.discovered_devices.lock() =
            vec![first.clone(), second.clone(), unbound.clone()];
        assert_eq!(controller.next_slot_index(&first), 1);
        assert_eq!(controller.next_slot_index(&second), 2);
        assert_eq!(controller.next_slot_index(&unbound), 3);
        assert!(!unbound.bind_intent);
    }

    #[test]
    fn stop_joins_both_workers_and_clone_drop_does_not_stop_owner() {
        let mut controller = WirelessController::new();
        let finished = Arc::new(AtomicU32::new(0));
        for slot in [
            &mut controller.poll_thread,
            &mut controller.convergence_thread,
        ] {
            let stop = Arc::clone(&controller.poll_stop);
            let finished = Arc::clone(&finished);
            *slot = Some(thread::spawn(move || {
                wait_for_poll(&stop, Duration::from_secs(30));
                finished.fetch_add(1, Ordering::Release);
            }));
        }
        drop(controller.clone());
        assert!(!controller.poll_stop.load(Ordering::Acquire));
        controller.stop();
        assert_eq!(finished.load(Ordering::Acquire), 2);
        assert!(controller.poll_thread.is_none());
        assert!(controller.convergence_thread.is_none());
        controller.stop();
    }

    #[test]
    fn convergence_only_runtime_is_stopped_and_joined() {
        let mut controller = WirelessController::new();
        let stop = Arc::clone(&controller.poll_stop);
        controller.convergence_thread = Some(thread::spawn(move || {
            wait_for_poll(&stop, Duration::from_secs(30));
        }));
        controller.stop();
        assert!(controller.poll_stop.load(Ordering::Acquire));
        assert!(controller.convergence_thread.is_none());
    }

    #[test]
    fn link_counters_count_broken_replies_and_a_receiver_coming_back() {
        let mut link = LinkCounters::default();
        link.answered();
        link.failed("truncated GetDev response".into());
        link.failed("truncated GetDev response".into());
        // an hour-old failure drops out of the recent list on the next one
        link.recent[0] -= LinkCounters::HOUR + Duration::from_secs(1);
        link.failed("timeout".into());
        assert_eq!((link.ok, link.broken, link.recent.len()), (1, 3, 2));
        link.waiting = true;
        link.answered();
        assert!(!link.waiting);
        assert_eq!(link.reconnects, 1);
    }

    #[test]
    fn master_discovery_rejects_missing_clock_and_truncated_identity() {
        let mut response = [0x11, 1, 2, 3, 4, 5, 6, 0, 0, 0, 2, 1, 2];
        assert!(valid_master_response(&response));
        assert!(!valid_master_response(&response[..7]));
        response[10] = 0;
        assert!(!valid_master_response(&response));
        response[10] = 1;
        assert!(!valid_master_response(&response));
        response[10] = 2;
        response[1..7].fill(0);
        assert!(!valid_master_response(&response));
    }

    fn entry(master: [u8; 6]) -> DeviceHealth {
        let rec = DiscoveredDevice {
            mac: [1, 2, 3, 4, 5, 6],
            master_mac: master,
            channel: 8,
            rx_type: 1,
            device_type: 0,
            fan_count: 3,
            is_inf_right_attach: false,
            fan_types: [0; 4],
            fan_rpms: [0; 4],
            current_pwm: [0; 4],
            cmd_seq: 0,
            fan_type: WirelessFanType::Slv3Led,
            list_index: 0,
            coolant_temp_c: None,
            effect_index: [0; 4],
            clock: None,
            is_sync_mb_light: false,
            is_pwm_line_on: false,
            bind_intent: false,
        };
        let mut h = DeviceHealth::new(rec);
        h.observed_master = master;
        h.raw_master = master;
        h
    }

    #[test]
    fn matching_effect_is_not_applied_during_motherboard_sync_or_transition() {
        let controller = WirelessController::new();
        controller
            .desired_effects
            .lock()
            .insert([1, 2, 3, 4, 5, 6], [7; 4]);
        let mut health = entry([9; 6]);
        health.published.effect_index = [7; 4];
        health.published.is_sync_mb_light = true;
        health.raw_seen = Instant::now();
        controller
            .device_health
            .lock()
            .insert([1, 2, 3, 4, 5, 6], health);

        assert!(!controller.rgb_upload_applied(&[1, 2, 3, 4, 5, 6], [7; 4]));
        controller
            .device_health
            .lock()
            .get_mut(&[1, 2, 3, 4, 5, 6])
            .unwrap()
            .published
            .is_sync_mb_light = false;
        assert!(controller.rgb_upload_applied(&[1, 2, 3, 4, 5, 6], [7; 4]));

        let now = Instant::now();
        controller.reserve_mb_rgb_transition(&[1, 2, 3, 4, 5, 6], false, true, 0, now);
        assert!(!controller.rgb_upload_applied(&[1, 2, 3, 4, 5, 6], [7; 4]));
    }

    #[test]
    fn retained_firmware_effect_requires_an_upload_in_this_session() {
        let controller = WirelessController::new();
        let mac = [1, 2, 3, 4, 5, 6];
        let mut health = entry([9; 6]);
        health.published.effect_index = [7; 4];
        health.raw_seen = Instant::now();
        controller.device_health.lock().insert(mac, health);

        assert!(!controller.rgb_upload_applied(&mac, [7; 4]));
        controller.desired_effects.lock().insert(mac, [7; 4]);
        assert!(controller.rgb_upload_applied(&mac, [7; 4]));
        assert!(!controller.rgb_upload_applied(&mac, [8; 4]));
        controller.clear_rgb_targets();
        assert!(!controller.rgb_upload_applied(&mac, [7; 4]));
    }

    fn controller_with_health(entries: Vec<([u8; 6], DeviceHealth)>) -> WirelessController {
        let c = WirelessController::new();
        *c.master_mac.lock() = [9u8; 6];
        let mut health: BTreeMap<[u8; 6], DeviceHealth> = BTreeMap::new();
        for (mac, h) in entries {
            health.insert(mac, h);
        }
        *c.device_health.lock() = health;
        c
    }

    fn mac() -> [u8; 6] {
        [1, 2, 3, 4, 5, 6]
    }

    #[test]
    fn coolant_snapshot_retains_receiver_observation_time() {
        let mut health = entry([9; 6]);
        health.published.coolant_temp_c = Some(42);
        let observed_at = std::time::Instant::now() - Duration::from_secs(10);
        health.last_seen = observed_at;
        let controller = controller_with_health(vec![(mac(), health)]);
        for _ in 0..2 {
            let reading = controller.coolant_reading(&mac()).unwrap();
            assert_eq!(reading.value, 42.0);
            assert_eq!(reading.observed_at, observed_at);
        }
        controller
            .device_health
            .lock()
            .get_mut(&mac())
            .unwrap()
            .dead = true;
        assert!(controller.coolant_reading(&mac()).is_none());
    }

    #[test]
    fn invalid_rx_recovery_rejects_stale_foreign_dead_and_manually_unbound_devices() {
        let mut healthy = entry([9; 6]);
        healthy.bind_intent = true;
        healthy.raw_rx = 41;
        healthy.raw_channel = 8;
        healthy.confirmed_invalid_address = Some((8, 41));
        let c = controller_with_health(vec![(mac(), healthy)]);
        assert_eq!(c.rebind_candidates(), vec![mac()]);
        for blocked in 0..5 {
            {
                let mut health = c.device_health.lock();
                let h = health.get_mut(&mac()).unwrap();
                h.man_unbind = blocked == 0;
                h.dead = blocked == 1;
                h.raw_master = if blocked == 2 { [7; 6] } else { [9; 6] };
                h.observed_master = if blocked == 3 { [7; 6] } else { [9; 6] };
                h.raw_seen = if blocked == 4 {
                    Instant::now() - ACK_FRESHNESS - Duration::from_secs(1)
                } else {
                    Instant::now()
                };
            }
            assert!(c.rebind_candidates().is_empty(), "blocked case {blocked}");
        }
    }

    #[test]
    fn masterless_intent_needs_timer() {
        let mut h = entry([0u8; 6]);
        h.bind_intent = true;
        h.foreign_since = Some(std::time::Instant::now());
        let c = controller_with_health(vec![(mac(), h)]);
        assert!(c.rebind_candidates().is_empty());

        let mut h = entry([0u8; 6]);
        h.bind_intent = true;
        h.foreign_since = Some(
            std::time::Instant::now()
                .checked_sub(REBIND_FOREIGN_AFTER + Duration::from_secs(1))
                .unwrap(),
        );
        let c = controller_with_health(vec![(mac(), h)]);
        assert_eq!(c.rebind_candidates(), vec![mac()]);
    }

    #[test]
    fn masterless_at_startup_is_available_for_configured_recovery() {
        let c = controller_with_health(vec![(mac(), entry([0u8; 6]))]);
        assert_eq!(c.rebind_candidates(), vec![mac()]);
        c.device_health
            .lock()
            .get_mut(&mac())
            .unwrap()
            .foreign_since = Some(Instant::now() - REBIND_FOREIGN_AFTER - Duration::from_secs(1));
        assert_eq!(c.rebind_candidates(), vec![mac()]);
    }

    #[test]
    fn recovery_requires_a_fresh_masterless_sighting() {
        let mut h = entry([0; 6]);
        h.bind_intent = true;
        h.foreign_since = Some(Instant::now() - REBIND_FOREIGN_AFTER - Duration::from_secs(1));
        h.raw_master = [7; 6];
        let c = controller_with_health(vec![(mac(), h)]);
        assert!(c.rebind_candidates().is_empty());
        let mut health = c.device_health.lock();
        let h = health.get_mut(&mac()).unwrap();
        h.raw_master = [0; 6];
        h.raw_seen = Instant::now() - ACK_FRESHNESS - Duration::from_secs(1);
        drop(health);
        assert!(c.rebind_candidates().is_empty());
    }

    #[test]
    fn foreign_owned_and_manual_unbind_are_not_candidates() {
        let mut foreign = entry([7u8; 6]);
        foreign.foreign_since = Some(
            std::time::Instant::now()
                .checked_sub(REBIND_FOREIGN_AFTER + Duration::from_secs(1))
                .unwrap(),
        );

        let mut unbound = entry([0u8; 6]);
        unbound.man_unbind = true;

        let mut dead = entry([0u8; 6]);
        dead.dead = true;

        let healthy = entry([9u8; 6]);

        let c = controller_with_health(vec![
            ([1, 2, 3, 4, 5, 6], foreign),
            ([2, 2, 3, 4, 5, 6], unbound),
            ([3, 2, 3, 4, 5, 6], dead),
            ([4, 2, 3, 4, 5, 6], healthy),
        ]);
        assert!(c.rebind_candidates().is_empty());
    }

    #[test]
    fn needs_rebind_flags_bound_devices_that_lost_this_dongle() {
        let aged = || Some(Instant::now() - REBIND_FOREIGN_AFTER - Duration::from_secs(1));
        let bound = |master: [u8; 6]| {
            let mut h = entry(master);
            h.bind_intent = true;
            h
        };

        let mut invalid = bound([9; 6]);
        (invalid.raw_channel, invalid.raw_rx) = (78, 78);
        invalid.confirmed_invalid_address = Some((78, 78));
        let mut offline = bound([7; 6]);
        offline.foreign_since = aged();
        let mut settling = bound([7; 6]);
        settling.foreign_since = Some(Instant::now());
        let mut online = bound([6; 6]);
        online.foreign_since = aged();
        let mut unbound = bound([7; 6]);
        unbound.man_unbind = true;
        unbound.foreign_since = aged();
        let mut never_ours = entry([7; 6]);
        never_ours.foreign_since = aged();
        let healthy = bound([9; 6]);

        let expected = [
            ([1; 6], true),
            ([2; 6], true),
            ([3; 6], false),
            ([4; 6], false),
            ([5; 6], false),
            ([6; 6], false),
            ([8; 6], false),
        ];
        let c = controller_with_health(vec![
            ([1; 6], invalid),
            ([2; 6], offline),
            ([3; 6], settling),
            ([4; 6], online),
            ([5; 6], unbound),
            ([6; 6], never_ours),
            ([8; 6], healthy),
        ]);
        c.master_entries.lock().insert(
            [6; 6],
            crate::wireless::discovery::MasterEntry {
                channel: 8,
                last_seen: Instant::now(),
            },
        );
        for (mac, expected) in expected {
            assert_eq!(c.needs_rebind(&mac), expected, "{mac:02x?}");
        }
    }

    #[test]
    fn is_manually_unbound_reads_man_unbind() {
        let mut unbound = entry([0u8; 6]);
        unbound.man_unbind = true;
        let c = controller_with_health(vec![(mac(), unbound), ([9u8; 6], entry([0u8; 6]))]);
        assert!(c.is_manually_unbound(&mac()));
        assert!(!c.is_manually_unbound(&[9u8; 6]));
        assert!(!c.is_manually_unbound(&[8, 8, 8, 8, 8, 8]));
    }

    #[test]
    fn observed_master_of_reads_raw_master() {
        let c = controller_with_health(vec![(mac(), entry([7u8; 6]))]);
        assert_eq!(c.observed_master_of(&mac()), Some([7u8; 6]));
        assert_eq!(c.observed_master_of(&[9, 9, 9, 9, 9, 9]), None);
    }

    #[test]
    fn arbitration_targets_spread_masters_by_mac() {
        let c = WirelessController::new();
        *c.master_mac.lock() = [9u8; 6];
        assert_eq!(c.arbitration_target(), None);

        let mut masters = c.master_entries.lock();
        masters.insert(
            [7u8; 6],
            crate::wireless::discovery::MasterEntry {
                channel: 8,
                last_seen: std::time::Instant::now(),
            },
        );
        drop(masters);
        assert_eq!(c.arbitration_target(), Some(12));

        *c.master_channel.lock() = 12;
        assert_eq!(c.arbitration_target(), None);

        *c.master_channel.lock() = 7;
        assert_eq!(c.arbitration_target(), None);
    }

    #[test]
    fn lone_dongle_is_never_moved() {
        let c = WirelessController::new();
        *c.master_mac.lock() = [9u8; 6];
        *c.master_channel.lock() = 2;
        assert_eq!(c.arbitration_target(), None);

        // Defense in depth: merge skips our own record now, but a stale or
        // directly inserted own entry must not count as a conflict either.
        c.master_entries.lock().insert(
            [9u8; 6],
            crate::wireless::discovery::MasterEntry {
                channel: 2,
                last_seen: std::time::Instant::now(),
            },
        );
        assert_eq!(c.arbitration_target(), None);
    }

    #[test]
    fn arbitration_slot_follows_mac_order() {
        let c = WirelessController::new();
        *c.master_mac.lock() = [8u8; 6];
        let mut masters = c.master_entries.lock();
        for m in [[7u8; 6], [9u8; 6]] {
            masters.insert(
                m,
                crate::wireless::discovery::MasterEntry {
                    channel: 8,
                    last_seen: std::time::Instant::now(),
                },
            );
        }
        drop(masters);
        assert_eq!(c.arbitration_target(), Some(12));
    }
}
