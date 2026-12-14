// Cooling page: live readings and the speed setting of each wireless fan device.

const FAN_FLOOR = 20;
const CURVE_T = [20, 60];
const DEFAULT_CURVE = [[28, 30], [32, 45], [36, 70], [40, 100]];
const fanCards = new Map();
let fanIds = "";
let fanProfileKey = "";
let pumpMode = null;
let pumpRange = [1600, 2735];
let profileCount = 0;
let activeProfile = 0;
let profileNames = [];
let profileCustom = false;
/// Fans picked to put on a profile of their own.
const selectedFans = new Set();
let profileRestorable = false;

let cpuStatus = null;
let cpuBusy = false;

/// The CPU temperature, read only while the Cooling page is open (the reading keeps a small
/// administrator helper running). Offers the one-time setup when it isn't done.
async function renderCpuTemp() {
  if (cpuBusy || !$("#page-monitor").classList.contains("active")) return;
  cpuBusy = true;
  try {
    cpuStatus ??= await invoke("cpu_temp_status");
    const unit = $("#m-cpu-unit");
    if (!cpuStatus.supported) {
      $("#m-cpu").textContent = "–";
      unit.textContent = "Intel CPUs only for now";
      return;
    }
    if (!cpuStatus.task || !cpuStatus.pawnio) {
      $("#m-cpu").textContent = "–";
      const setup = el("button", { class: "btn mini ghost" }, "Set up");
      setup.addEventListener("click", async () => {
        setup.disabled = true;
        setup.textContent = "Waiting for the administrator prompt…";
        try {
          await call("setup_cpu_temp", {}, "CPU temperature is set up");
        } finally {
          cpuStatus = null;
        }
      });
      unit.replaceChildren(setup);
      return;
    }
    const r = await invoke("oled_readings", { cpu: true });
    $("#m-cpu").textContent = r.cpu_temp_c ?? "–";
    unit.textContent = "°C";
  } catch {
    // no reading this time
  } finally {
    cpuBusy = false;
  }
}

function renderMonitor(o) {
  $("#m-pump").textContent = o.telemetry.pump_rpm ?? "–";
  $("#m-coolant").textContent = o.telemetry.coolant_c ?? "–";
  renderCpuTemp();
  const anyCustom = o.devices.some((d) => d.fan_custom);
  const onProfiles = o.devices.filter((d) => d.kind === "fans").map((d) => [d.fan_profile, d.fan_custom]);
  const profileKey = JSON.stringify([o.fan_profiles, o.fan_profile, o.all_fans, o.fan_profile_restorable, onProfiles]);
  const switched = profileKey !== fanProfileKey;
  if (switched) {
    fanProfileKey = profileKey;
    profileNames = o.fan_profiles;
    profileCount = o.fan_profiles.length;
    activeProfile = o.fan_profile;
    profileCustom = anyCustom;
    profileRestorable = o.fan_profile_restorable;
    pumpRange = o.pump_range;
    renderProfiles();
    pumpMode = structuredClone(o.pump);
    drawPump();
  }
  const hasPump = o.devices.some((d) => d.kind === "ring");
  $("#m-pump-card").hidden = !hasPump;
  $("#m-pump-head").hidden = !hasPump;
  const fans = o.devices.filter((d) => d.kind === "fans");
  const ids = fans.map((d) => d.id).join(",");
  if (ids !== fanIds || switched) {
    fanIds = ids;
    fanCards.clear();
    const grid = $("#m-fans");
    for (const id of [...selectedFans]) if (!fans.some((d) => d.id === id)) selectedFans.delete(id);
    grid.replaceChildren(...fans.map((d) => fanCard(d)));
    drawSelection();
    if (!fans.length) grid.append(el("div", { class: "empty" }, "No wireless fans connected."));
  }
  for (const d of fans) fanCards.get(d.id)?.update(d, o.telemetry.coolant_c);
}

function sendFanMode(id, mode) {
  call("set_fan_mode", { id, mode });
}

async function profileAction(cmd, args, text) {
  await call(cmd, args, text);
  fanProfileKey = "";
  refresh();
}

/// A profile button: with fans picked it puts just those on it, otherwise every fan.
function pickProfile(index) {
  const name = profileNames[index];
  if (selectedFans.size) {
    const ids = [...selectedFans];
    selectedFans.clear();
    const what = ids.length === 1 ? "1 fan" : `${ids.length} fans`;
    return profileAction("assign_fan_profile", { ids, index }, `${what} on ${name}`);
  }
  profileAction("select_fan_profile", { index }, `All fans on ${name}`);
}

function drawSelection() {
  for (const [id, card] of fanCards) card.select(selectedFans.has(id));
  const n = selectedFans.size;
  const hint = $("#fan-select-hint");
  hint.hidden = n === 0;
  if (n) {
    const clear = el("button", { class: "btn mini ghost", onclick: () => { selectedFans.clear(); drawSelection(); } }, "Clear");
    hint.replaceChildren(el("span", {}, `${n === 1 ? "1 fan" : `${n} fans`} picked: click a profile to put ${n === 1 ? "it" : "them"} on it.`), clear);
  }
  $("#fan-profiles").classList.toggle("picking", n > 0);
  $("#m-fans").classList.toggle("picking", n > 0);
}

function renderProfiles() {
  $("#fan-profiles").replaceChildren(
    ...profileNames.map((name, index) =>
      el("button", { class: index === activeProfile ? "on" : "", title: `Put ${selectedFans.size ? "the picked fans" : "every fan"} on ${name}`, onclick: () => pickProfile(index) }, name),
    ),
  );
  const name = profileNames[activeProfile] ?? "profile";
  $("#fan-profile-save").hidden = !profileCustom;
  $("#fan-profile-save").textContent = "Save custom changes";
  $("#fan-profile-save").title = "Keep each hand-changed fan's setting in the profile it's on";
  $("#fan-profile-restore").hidden = !profileRestorable;
  $("#fan-profile-restore").textContent = `Restore ${name}'s defaults`;
  $("#fan-profile-delete").disabled = profileCount < 2;
}

$("#fan-profile-save").addEventListener("click", () => profileAction("save_fan_custom", {}, "Custom changes saved"));
$("#fan-profile-restore").addEventListener("click", () => profileAction("restore_fan_profile", {}, `${profileNames[activeProfile]} restored`));
$("#fan-profile-new").addEventListener("click", () =>
  promptName("New profile (a copy of this one)", "", (name) => name && profileAction("add_fan_profile", { name }, `${name} added`)),
);
$("#fan-profile-rename").addEventListener("click", () =>
  promptName("Rename profile", profileNames[activeProfile] ?? "", (name) => name && profileAction("rename_fan_profile", { index: activeProfile, name })),
);
$("#fan-profile-delete").addEventListener("click", () => {
  const name = profileNames[activeProfile];
  openDialog(`Delete ${name}?`, el("p", { class: "muted small" }, "Its fan and pump settings will be gone."), [
    el("button", { class: "btn", onclick: closeDialog }, "Cancel"),
    el("button", { class: "btn primary", onclick: () => { closeDialog(); profileAction("delete_fan_profile", { index: activeProfile }, `${name} deleted`); } }, "Delete"),
  ]);
});

function drawPump() {
  const [min, max] = pumpRange;
  document.querySelectorAll("#pump-mode button").forEach((b) => b.classList.toggle("on", b.dataset.mode === pumpMode.mode));
  const fixed = pumpMode.mode === "fixed";
  $("#pump-fixed").hidden = !fixed;
  const range = $("#pump-rpm");
  range.min = String(min);
  range.max = String(max);
  if (fixed) {
    range.value = String(pumpMode.rpm);
    $("#pump-rpm-value").textContent = `${pumpMode.rpm} rpm`;
  }
  $("#pump-hint").textContent = {
    unchanged: "RGBable doesn't touch the pump; it keeps the speed it was last given.",
    motherboard: "Follows the fan header the pump is plugged into.",
    fixed: `Runs at a steady speed, ${min} to ${max} rpm.`,
  }[pumpMode.mode];
}

document.querySelectorAll("#pump-mode button").forEach((b) =>
  b.addEventListener("click", () => {
    if (b.dataset.mode === pumpMode.mode) return;
    pumpMode = b.dataset.mode === "fixed" ? { mode: "fixed", rpm: 2000 } : { mode: b.dataset.mode };
    drawPump();
    call("set_pump_mode", { mode: pumpMode });
  }),
);
$("#pump-rpm").addEventListener("input", (e) => ($("#pump-rpm-value").textContent = `${e.target.value} rpm`));
$("#pump-rpm").addEventListener("change", (e) => {
  pumpMode = { mode: "fixed", rpm: Number(e.target.value) };
  call("set_pump_mode", { mode: pumpMode });
});

function fanCard(d) {
  let mode = structuredClone(d.fan_mode);
  const live = el("div", { class: "fanrow" });
  const name = el("div", { class: "card-title" }, d.name);
  const seg = el("div", { class: "seg tabs" });
  const body = el("div", { class: "fan-body" });
  const choices = [
    ["motherboard", "Motherboard"],
    ["fixed", "Fixed"],
    ["curve", "Coolant curve"],
  ];
  for (const [value, label] of choices) {
    seg.append(el("button", { "data-mode": value, onclick: () => choose(value) }, label));
  }
  const custom = el("span", { class: "fan-custom", title: "Changed by hand. Pick a profile to put this fan back on it." }, "Custom");
  const onProfile = el("span", { class: "fan-on-profile" }, d.fan_profile);
  const tick = el("span", { class: "fan-tick", "aria-hidden": "true" });

  let coolant = null;
  let curve = null;

  function toggle() {
    if (selectedFans.has(d.id)) selectedFans.delete(d.id);
    else selectedFans.add(d.id);
    drawSelection();
  }

  function choose(value) {
    if (value === mode.mode) return;
    if (value === "fixed") mode = { mode: "fixed", percent: 60 };
    else if (value === "curve") mode = { mode: "curve", points: structuredClone(DEFAULT_CURVE) };
    else mode = { mode: "motherboard" };
    draw();
    changed();
  }

  function changed() {
    custom.hidden = false;
    onProfile.hidden = true;
    sendFanMode(d.id, mode);
  }

  function draw() {
    seg.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.mode === mode.mode));
    curve = null;
    if (mode.mode === "motherboard") {
      const wireless = /^[0-9a-f]{2}(:[0-9a-f]{2}){5}$/i.test(d.id);
      const source = wireless ? "the fan header the wireless dongle is plugged into" : "the motherboard fan header it's plugged into";
      body.replaceChildren(el("p", { class: "muted small" }, `Follows ${source}, like L-Connect. Never drops below 20%.`));
    } else if (mode.mode === "fixed") {
      const value = el("span", { class: "fan-value" }, `${mode.percent}%`);
      const range = el("input", { type: "range", min: String(FAN_FLOOR), max: "100", step: "5", value: String(Math.max(FAN_FLOOR, mode.percent)) });
      range.addEventListener("input", () => (value.textContent = `${range.value}%`));
      range.addEventListener("change", () => {
        mode = { mode: "fixed", percent: Number(range.value) };
        changed();
      });
      body.replaceChildren(el("div", { class: "fan-fixed" }, [range, value]));
    } else {
      curve = curveEditor(mode.points, (points) => {
        mode = { mode: "curve", points };
        changed();
      });
      curve.marker(coolant);
      body.replaceChildren(
        curve.node,
        el("p", { class: "muted small" }, "Drag the points. Without a coolant reading for 5 seconds the fans run at full speed."),
      );
    }
  }

  const card = el("div", { class: "card fan-card" }, [
    el("div", { class: "fan-head", title: "Click to pick this fan", onclick: toggle }, [el("div", { class: "fan-name" }, [tick, name]), onProfile, custom]),
    live,
    seg,
    body,
  ]);
  fanCards.set(d.id, {
    update(device, celsius) {
      name.textContent = device.name;
      custom.hidden = !device.fan_custom;
      onProfile.hidden = device.fan_custom;
      onProfile.textContent = device.fan_profile;
      coolant = celsius ?? null;
      live.replaceChildren(
        ...device.rpm.map((rpm, i) => el("span", {}, `${rpm} rpm · ${device.speed[i] ?? "–"}%`)),
      );
      curve?.marker(coolant);
    },
    set(next) {
      mode = next;
      draw();
    },
    select(on) {
      card.classList.toggle("picked", on);
    },
  });
  draw();
  return card;
}

/// An SVG graph of fan % against coolant °C with draggable points.
function curveEditor(initial, onChange) {
  const W = 300, H = 150, PAD = 26;
  const ns = "http://www.w3.org/2000/svg";
  const svgEl = (tag, attrs) => {
    const n = document.createElementNS(ns, tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    return n;
  };
  let points = initial.map((p) => [...p]).sort((a, b) => a[0] - b[0]);
  const x = (t) => PAD + ((t - CURVE_T[0]) / (CURVE_T[1] - CURVE_T[0])) * (W - PAD - 8);
  const y = (p) => H - PAD - (p / 100) * (H - PAD - 8);
  const fromX = (px) => Math.round(CURVE_T[0] + ((px - PAD) / (W - PAD - 8)) * (CURVE_T[1] - CURVE_T[0]));
  const fromY = (py) => Math.round(((H - PAD - py) / (H - PAD - 8)) * 100);

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, class: "fan-curve" });
  for (let t = CURVE_T[0]; t <= CURVE_T[1]; t += 10) {
    svg.append(svgEl("line", { x1: x(t), x2: x(t), y1: y(0), y2: y(100), class: "grid-line" }));
    const label = svgEl("text", { x: x(t), y: H - 8, class: "axis", "text-anchor": "middle" });
    label.textContent = `${t}°`;
    svg.append(label);
  }
  for (const p of [0, 50, 100]) {
    svg.append(svgEl("line", { x1: x(CURVE_T[0]), x2: x(CURVE_T[1]), y1: y(p), y2: y(p), class: "grid-line" }));
    const label = svgEl("text", { x: PAD - 4, y: y(p) + 4, class: "axis", "text-anchor": "end" });
    label.textContent = `${p}`;
    svg.append(label);
  }
  svg.append(svgEl("rect", { x: x(CURVE_T[0]), y: y(FAN_FLOOR), width: x(CURVE_T[1]) - x(CURVE_T[0]), height: y(0) - y(FAN_FLOOR), class: "floor" }));
  const now = svgEl("line", { y1: y(0), y2: y(100), class: "now" });
  const path = svgEl("polyline", { class: "curve" });
  svg.append(now, path);
  const handles = points.map(() => svgEl("circle", { r: 6, class: "handle" }));
  handles.forEach((h) => svg.append(h));

  const clampT = (t) => Math.min(CURVE_T[1], Math.max(CURVE_T[0], t));
  function layout() {
    const line = [[CURVE_T[0], points[0][1]], ...points, [CURVE_T[1], points[points.length - 1][1]]];
    path.setAttribute("points", line.map(([t, p]) => `${x(clampT(t))},${y(Math.max(FAN_FLOOR, p))}`).join(" "));
    points.forEach(([t, p], i) => {
      handles[i].setAttribute("cx", x(clampT(t)));
      handles[i].setAttribute("cy", y(p));
    });
  }

  handles.forEach((h, i) => {
    h.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      h.setPointerCapture(e.pointerId);
      const box = svg.getBoundingClientRect();
      const move = (ev) => {
        const sx = ((ev.clientX - box.left) / box.width) * W;
        const sy = ((ev.clientY - box.top) / box.height) * H;
        const lo = i > 0 ? points[i - 1][0] + 1 : CURVE_T[0];
        const hi = i < points.length - 1 ? points[i + 1][0] - 1 : CURVE_T[1];
        points[i] = [Math.min(hi, Math.max(lo, fromX(sx))), Math.min(100, Math.max(FAN_FLOOR, fromY(sy)))];
        title.textContent = `${points[i][0]}°C → ${points[i][1]}%`;
        layout();
      };
      const up = () => {
        h.removeEventListener("pointermove", move);
        h.removeEventListener("pointerup", up);
        h.removeEventListener("pointercancel", up);
        title.textContent = "";
        onChange(points.map((p) => [...p]));
      };
      h.addEventListener("pointermove", move);
      h.addEventListener("pointerup", up);
      h.addEventListener("pointercancel", up);
    });
  });

  const title = el("div", { class: "fan-readout muted small" });
  layout();
  return {
    node: el("div", { class: "fan-curve-wrap" }, [svg, title]),
    marker(celsius) {
      const show = celsius != null;
      now.style.display = show ? "" : "none";
      if (show) {
        now.setAttribute("x1", x(clampT(celsius)));
        now.setAttribute("x2", x(clampT(celsius)));
      }
    },
  };
}
