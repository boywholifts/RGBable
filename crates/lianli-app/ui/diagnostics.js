// ------------------------------------------------------------- diagnostics page
// A live look at the receiver, each device and how its lighting is landing. Refreshes
// every second while the page is open and stops when it isn't.

const diag = { timer: null, history: [], last: null };
const HISTORY_SECONDS = 300;

function ago(ms) {
  if (ms == null) return "never";
  if (ms < 1500) return "just now";
  const s = Math.round(ms / 1000);
  if (s < 90) return `${s}s ago`;
  const m = Math.round(s / 60);
  return m < 90 ? `${m} min ago` : `${Math.round(m / 60)} h ago`;
}

function uptime(s) {
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60);
  return h ? `${h} h ${m} min` : `${m} min`;
}

function tileStat(label, value, sub, tone) {
  return el("div", { class: "diag-tile" + (tone ? " " + tone : "") }, [
    el("div", { class: "diag-label" }, label),
    el("div", { class: "diag-value" }, value),
    el("div", { class: "diag-sub" }, sub || ""),
  ]);
}

/// Replies per second over the last five minutes: green answered, red broken.
function drawReplies(canvas) {
  const w = canvas.clientWidth, h = canvas.clientHeight, dpr = devicePixelRatio || 1;
  canvas.width = w * dpr;
  canvas.height = h * dpr;
  const g = canvas.getContext("2d");
  g.scale(dpr, dpr);
  const bars = diag.history;
  const bw = w / HISTORY_SECONDS;
  const top = Math.max(2, ...bars.map((b) => b.ok + b.broken));
  bars.forEach((b, i) => {
    const x = w - (bars.length - i) * bw;
    const okH = (b.ok / top) * (h - 2), badH = (b.broken / top) * (h - 2);
    g.fillStyle = "#3ddc97";
    g.fillRect(x, h - okH, Math.max(1, bw - 0.5), okH);
    if (b.broken) {
      g.fillStyle = "#ff4d6d";
      g.fillRect(x, h - okH - Math.max(2, badH), Math.max(1, bw - 0.5), Math.max(2, badH));
    }
    if (b.gone) {
      g.fillStyle = "rgba(224,176,64,.5)";
      g.fillRect(x, 0, Math.max(1, bw - 0.5), h);
    }
  });
}

const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

function lightingState(d) {
  if (!d.wireless) return ["Driven live", "ok"];
  if (!d.uploads) return ["Not sent yet", ""];
  if (!d.showing) return ["Sending…", "warn"];
  if (d.shrink >= 3) return ["Still frame", "warn"];
  if (d.shrink) return [`Showing, simplified (level ${d.shrink})`, "warn"];
  return ["Showing", "ok"];
}

function heardTone(ms) {
  if (ms == null) return "bad";
  return ms < 3000 ? "ok" : ms < 15000 ? "warn" : "bad";
}

function renderDiagnostics(data) {
  const r = data.receiver;
  const tiles = [];
  if (!r) tiles.push(tileStat("Receiver", "Not found", "Plug in the wireless receiver", "bad"));
  else {
    const state = r.waiting ? ["Not answering", "Checking every 3 s until it's back", "bad"] : r.connected ? ["Connected", `Channel ${r.channel} · ${r.master_mac}`, "ok"] : ["Reconnecting", `Channel ${r.channel}`, "warn"];
    tiles.push(tileStat("Receiver", state[0], state[1], state[2]));
    tiles.push(tileStat("Last reply", ago(r.last_reply_ms), `${r.replies_ok.toLocaleString()} answered since start`, heardTone(r.last_reply_ms)));
    const total = r.replies_ok + r.replies_broken;
    const pct = total ? ((r.replies_broken / total) * 100).toFixed(r.replies_broken / total < 0.01 ? 2 : 1) : "0";
    tiles.push(tileStat("Broken replies", `${r.broken_last_minute} / min`, `${r.broken_last_hour} in the last hour · ${pct}% overall`, r.broken_last_minute > 5 ? "bad" : r.broken_last_hour > 30 ? "warn" : "ok"));
    tiles.push(tileStat("Recoveries", plural(r.resets, "reset"), `${plural(r.reconnects, "reconnect")} after the receiver went quiet${r.tx_failures ? ` · ${plural(r.tx_failures, "failed send")} in a row` : ""}`, r.resets ? "warn" : ""));
  }
  tiles.push(tileStat("OpenRGB", data.openrgb_connected ? "Connected" : "Not connected", data.openrgb_connected ? `${data.openrgb_devices} devices${data.openrgb_for_s != null ? " · list read " + ago(data.openrgb_for_s * 1000) : ""}` : "", data.openrgb_connected ? "ok" : "warn"));
  tiles.push(tileStat("HydroShift screen", data.screen || "Off", ""));
  tiles.push(tileStat("RGBable", data.version, `Up ${uptime(data.uptime_s)} · ${data.status}`));
  $("#diag-tiles").replaceChildren(...tiles);

  const err = r && r.last_error ? `Last receiver error ${ago(r.last_error_ms)}: ${r.last_error}` : "No receiver errors since RGBable started.";
  $("#diag-error").textContent = err;

  const rows = data.devices.map((d) => {
    const [lit, tone] = lightingState(d);
    const upload = d.frames ? `${d.frames} frames × ${d.frame_ms} ms · ${(d.bytes / 1024).toFixed(1)} KB` : "—";
    const sends = d.uploads ? `${plural(d.uploads, "upload")}${d.missed ? ` · ${d.missed} not confirmed` : ""}${d.confirmed_ms != null ? ` · confirmed ${ago(d.confirmed_ms)}` : ""}` : "";
    const fans = d.rpm.length ? d.rpm.map((rpm, i) => `${rpm} rpm${d.pwm[i] != null ? ` (${Math.round((d.pwm[i] / 255) * 100)}%)` : ""}`).join(" · ") : "—";
    const clock = d.drift_ms == null ? "—" : `${d.drift_ms > 0 ? "+" : ""}${d.drift_ms} ms`;
    return el("tr", {}, [
      el("td", {}, [el("div", { class: "diag-name" }, d.name), el("div", { class: "diag-sub" }, d.wireless ? `${d.model} · ${d.id}` : `${d.model} · wired`)]),
      el("td", { class: d.wireless ? heardTone(d.heard_ms) : "" }, d.wireless ? ago(d.heard_ms) : "—"),
      el("td", { class: d.drift_ms != null && Math.abs(d.drift_ms) > 1000 ? "bad" : "" }, clock),
      el("td", { class: tone }, lit),
      el("td", {}, [el("div", {}, upload), el("div", { class: "diag-sub" }, sends)]),
      el("td", {}, fans),
    ]);
  });
  $("#diag-devices").replaceChildren(...rows);
  $("#diag-nearby-card").hidden = !data.nearby.length;
  $("#diag-nearby").replaceChildren(...data.nearby.map((n) => el("li", {}, `${n.mac} · channel ${n.channel} · heard ${ago(n.heard_ms)}`)));
}

function renderTests(t) {
  $("#test-pwm").value = String(t.pwm_keepalive_ms);
  $("#test-poll").value = String(t.poll_ms);
  $("#test-hold").checked = t.hold;
  $("#rec-toggle").textContent = t.recording ? "Stop recording" : "Start recording";
  $("#rec-status").textContent = t.recording
    ? `Recording for ${uptime(t.recorded_s || 0)}: ${t.events.toLocaleString()} events so far.`
    : t.events
      ? `Last recording: ${t.events.toLocaleString()} events.`
      : "Records every frame and reply, then sorts the receiver's replies by what went out just before each.";
  const rows = t.breakdown.filter((r) => r.replies);
  $("#rec-table").hidden = !rows.length;
  $("#rec-rows").replaceChildren(
    ...rows.map((r) =>
      el("tr", {}, [
        el("td", {}, r.condition),
        el("td", {}, r.replies.toLocaleString()),
        el("td", {}, r.broken.toLocaleString()),
        el("td", { class: r.broken / r.replies > 0.05 ? "bad" : r.broken ? "warn" : "ok" }, `${((r.broken / r.replies) * 100).toFixed(1)}%`),
      ]),
    ),
  );
}

async function setTest(args) {
  try {
    renderTests(await invoke("set_radio_tests", args));
  } catch {}
}

$("#test-pwm").addEventListener("change", (e) => setTest({ pwmKeepaliveMs: Number(e.target.value) }));
$("#test-poll").addEventListener("change", (e) => setTest({ pollMs: Number(e.target.value) }));
$("#test-hold").addEventListener("change", (e) => setTest({ hold: e.target.checked }));
$("#rec-toggle").addEventListener("click", async () => {
  try {
    const now = await invoke("radio_tests");
    renderTests(await invoke("radio_recording", { start: !now.recording }));
  } catch {}
});

function renderRun(v) {
  $("#run-toggle").textContent = v.running ? "Stop test run" : "Run all tests";
  $("#run-plan").disabled = v.running;
  if (v.running) {
    const m = Math.ceil(v.phase_left_s / 60);
    $("#run-status").textContent = `Running phase ${v.phase_index + 1} of ${v.phases}: ${v.phase} (${m} min left in it).`;
  }
  $("#run-table").hidden = !v.results.length;
  $("#run-rows").replaceChildren(
    ...v.results.map((r) =>
      el("tr", {}, [
        el("td", {}, r.name),
        el("td", {}, r.replies.toLocaleString()),
        el("td", { class: r.replies && r.broken / r.replies > 0.02 ? "bad" : r.broken ? "warn" : "ok" }, `${r.broken} (${r.replies ? ((r.broken / r.replies) * 100).toFixed(2) : 0}%)`),
        el("td", {}, String(r.uploads)),
        el("td", { class: r.unconfirmed ? "warn" : "ok" }, String(r.unconfirmed)),
        el("td", { class: r.fan_swing_pct > 10 ? "bad" : "" }, `${r.fan_swing_pct.toFixed(1)}%`),
      ]),
    ),
  );
}

$("#run-toggle").addEventListener("click", async () => {
  try {
    const now = await invoke("test_run");
    renderRun(await invoke(now.running ? "stop_test_run" : "start_test_run", now.running ? {} : { plan: $("#run-plan").value }));
  } catch {}
});

const clock = (ms) => new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

function renderPresence(data) {
  $("#diag-presence").replaceChildren(
    ...data.presence.map((p) =>
      el("tr", {}, [
        el("td", {}, [el("div", { class: "diag-name" }, p.name), el("div", { class: "diag-sub" }, p.id)]),
        el("td", { class: p.missing ? "bad" : "ok" }, p.missing ? "Missing" : "Heard"),
        el("td", {}, ago(p.heard_ms)),
        el("td", { class: p.drops ? "warn" : "" }, p.drops ? plural(p.drops, "time") : "Never"),
        el("td", {}, p.last_drop_ms ? clock(p.last_drop_ms) : "—"),
      ]),
    ),
  );
  $("#diag-events").replaceChildren(
    ...data.presence_events.slice(0, 20).map((e) =>
      el("li", { class: e.missing ? "bad" : "ok" }, `${clock(e.at_ms)}  ${e.name} ${e.note || (e.missing ? `went missing (not heard for ${e.unheard_s} s)` : "came back")}`),
    ),
  );
}

$("#diag-notify").addEventListener("change", (e) => call("set_notify_missing", { on: e.target.checked }));

async function refreshDiagnostics() {
  let data;
  try {
    data = await invoke("diagnostics");
  } catch {
    return;
  }
  const r = data.receiver;
  if (r && diag.last) {
    diag.history.push({
      ok: Math.max(0, r.replies_ok - diag.last.replies_ok),
      broken: Math.max(0, r.replies_broken - diag.last.replies_broken),
      gone: r.waiting,
    });
    if (diag.history.length > HISTORY_SECONDS) diag.history.shift();
  }
  diag.last = r;
  renderDiagnostics(data);
  renderPresence(data);
  drawReplies($("#diag-replies"));
  invoke("radio_tests").then(renderTests, () => ($("#diag-tests").hidden = true));
  invoke("test_run").then(renderRun, () => {});
}

document.addEventListener("page-changed", (e) => {
  clearInterval(diag.timer);
  diag.timer = null;
  if (e.detail !== "diagnostics") return;
  refreshDiagnostics();
  diag.timer = setInterval(refreshDiagnostics, 1000);
});

$("#diag-show-log").addEventListener("click", () => call("show_log"));

// ------------------------------------------------------------- test-run banner
// Shown on every page while a test run goes, since changing lighting by hand then would
// skew its results.
const testBanner = el("div", { class: "test-banner", hidden: "" }, [
  el("span", { class: "test-banner-text" }),
  el("button", { class: "btn", onclick: () => showPage("diagnostics") }, "View"),
  el("button", {
    class: "btn",
    onclick: async () => {
      try {
        renderRun(await invoke("stop_test_run"));
      } catch {}
      checkTestBanner();
    },
  }, "Stop test"),
]);
document.querySelector("main").prepend(testBanner);

async function checkTestBanner() {
  let v;
  try {
    v = await invoke("test_run");
  } catch {
    testBanner.hidden = true;
    return;
  }
  testBanner.hidden = !v.running;
  if (v.running) {
    const m = Math.ceil(v.phase_left_s / 60);
    testBanner.querySelector(".test-banner-text").textContent =
      `A wireless test is running (phase ${v.phase_index + 1} of ${v.phases}, ${m} min left in it). Changing lighting now will skew its results; stopping keeps what it has measured and puts your lighting back.`;
  }
}
checkTestBanner();
setInterval(checkTestBanner, 5000);

// ------------------------------------------------------------- missing-device banner
const missingBanner = el("div", { class: "test-banner missing-banner", hidden: "" }, [
  el("span", { class: "test-banner-text" }),
  el("button", { class: "btn", onclick: () => showPage("diagnostics") }, "View"),
]);
document.querySelector("main").prepend(missingBanner);

async function checkMissing() {
  let data;
  try {
    data = await invoke("diagnostics");
  } catch {
    return;
  }
  const gone = data.presence.filter((p) => p.missing);
  missingBanner.hidden = !gone.length;
  if (gone.length) {
    missingBanner.querySelector(".test-banner-text").textContent =
      gone.map((p) => `${p.name} is missing (last heard ${ago(p.heard_ms)})`).join(" · ") +
      ". It keeps its last effect but won't take changes; if it stays missing, switch the PSU off for 10 seconds.";
  }
}
checkMissing();
setInterval(checkMissing, 10000);
