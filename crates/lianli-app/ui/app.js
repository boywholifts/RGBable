// RGBable app: setup wizard, OLED, monitor, settings, updates and the refresh loop.
// Loaded after core.js, effects.js, lighting.js and library.js.

// ---------------------------------------------------------------- setup wizard

const wizard = { open: false, index: 0, lights: [], entries: new Map() };

function openWizard() {
  $("#group-names").replaceChildren(...(last ? last.groups : []).map((g) => el("option", { value: g.name })));
  if (!last || !last.lights.length) return toast("No devices found yet", true);
  wizard.open = true;
  wizard.index = -1;
  wizard.lights = last.lights.slice();
  wizard.entries = new Map();
  $("#wizard").hidden = false;
  showWizardStep();
}

function closeWizard() {
  wizard.open = false;
  $("#wizard").hidden = true;
}

function groupName(id) {
  const g = last && last.groups.find((g) => g.id === id);
  return g ? g.name : "";
}

function wizardEntry(l) {
  return wizard.entries.get(l.id) || { id: l.id, name: l.name, group: groupName(l.group), sync: l.sync };
}

function showWizardStep() {
  const total = wizard.lights.length;
  const body = $("#wz-body");
  $("#wz-back").disabled = wizard.index < 0;
  $("#wz-back").style.visibility = wizard.index < 0 ? "hidden" : "";
  $("#wz-skip").style.visibility = wizard.index < 0 || wizard.index >= total ? "hidden" : "";

  if (wizard.index < 0) {
    $("#wz-step").textContent = "Setup";
    $("#wz-title").textContent = "Let's find your lights";
    const orgbNote = last.openrgb.connected
      ? `${total} devices found, including OpenRGB devices like RAM, GPU, monitors and sound cards.`
      : `${total} Lian Li devices found. OpenRGB isn't connected yet, so RAM, GPU, motherboard and monitor lighting won't be listed; you can run setup again from Settings once it is.`;
    body.replaceChildren(
      el("p", {}, "Each device will blink white so you can see which one it is. Give it a name you'll recognise, put it in a group, and choose whether All Devices should change it."),
      el("p", { class: "muted small" }, orgbNote),
      el("p", { class: "muted small" }, "Nothing is saved until you click Finish.")
    );
    $("#wz-next").textContent = "Start";
    return;
  }

  if (wizard.index >= total) {
    $("#wz-step").textContent = "Done";
    $("#wz-title").textContent = "Ready to save";
    const rows = wizard.lights.map((l) => {
      const e = wizard.entries.get(l.id);
      const text = e ? `${e.name}${e.group ? " · " + e.group : ""}${e.sync ? "" : " · not in All Devices"}` : `${l.name} · unchanged`;
      return el("li", {}, text);
    });
    body.replaceChildren(el("ul", { class: "wizard-summary" }, rows));
    $("#wz-next").textContent = "Finish";
    return;
  }

  const l = wizard.lights[wizard.index];
  const e = wizardEntry(l);
  $("#wz-step").textContent = `Device ${wizard.index + 1} of ${total}`;
  $("#wz-title").textContent = l.default_name;
  const name = el("input", { class: "text", id: "wz-name", value: e.name, spellcheck: "false" });
  const group = el("input", { class: "text", id: "wz-group", value: e.group, list: "group-names", placeholder: "No group (type a name to create one)" });
  const sync = el("input", { type: "checkbox", class: "toggle", id: "wz-sync" });
  sync.checked = e.sync;
  body.replaceChildren(
    el("div", { class: "meta" }, [el("span", { class: "tag" }, l.kind), l.detail]),
    el("div", { class: "row" }, [
      el("span", { class: "muted small" }, "It should be blinking white now."),
      el("button", { class: "btn mini", onclick: () => call("identify", { id: l.id }) }, "Blink again"),
    ]),
    el("label", { class: "field-col" }, [el("span", {}, "Name"), name]),
    el("label", { class: "field-col" }, [el("span", {}, "Group"), group]),
    el("label", { class: "toggle-row" }, [
      el("div", {}, [el("div", {}, "Include in All Devices"), el("div", { class: "muted small" }, "Turn off for things like monitors you don't want recolored.")]),
      sync,
    ])
  );
  name.addEventListener("keydown", (ev) => ev.key === "Enter" && $("#wz-next").click());
  $("#wz-next").textContent = "Next";
  call("identify", { id: l.id }).catch(() => {});
  setTimeout(() => name.focus(), 0);
}

function saveWizardStep() {
  const l = wizard.lights[wizard.index];
  if (!l) return;
  wizard.entries.set(l.id, {
    id: l.id,
    name: $("#wz-name").value.trim() || l.default_name,
    group: $("#wz-group").value.trim(),
    sync: $("#wz-sync").checked,
  });
}

$("#wz-next").addEventListener("click", async () => {
  if (wizard.index >= wizard.lights.length) {
    const entries = [...wizard.entries.values()].map((e) => ({ ...e, group: e.group || null }));
    await call("finish_setup", { entries }, "Setup saved");
    closeWizard();
    rerender();
    return;
  }
  if (wizard.index >= 0) saveWizardStep();
  wizard.index++;
  showWizardStep();
});
$("#wz-skip").addEventListener("click", () => {
  wizard.entries.delete(wizard.lights[wizard.index].id);
  wizard.index++;
  showWizardStep();
});
$("#wz-back").addEventListener("click", () => {
  if (wizard.index < wizard.lights.length) saveWizardStep();
  wizard.index--;
  showWizardStep();
});
$("#wz-close").addEventListener("click", closeWizard);
$("#restart-app").addEventListener("click", async () => {
  const button = $("#restart-app");
  button.disabled = true;
  button.textContent = "Restarting…";
  try {
    await invoke("restart_app");
  } catch (e) {
    toast(String(e), true);
    button.disabled = false;
    button.textContent = "Restart RGBable";
  }
});

const startedAt = Date.now();
let wizardOffered = false;
function maybeStartWizard(o) {
  if (REMOTE || wizardOffered || o.setup_done || o.status !== "Ready" || !o.lights.length) return;
  if (!o.openrgb.connected && Date.now() - startedAt < 30000) return;
  wizardOffered = true;
  openWizard();
}

async function reconnect() {
  toast("Looking for OpenRGB…");
  await call("openrgb_connect", {}, "Connected to OpenRGB").catch(() => {});
  refresh();
}


// ---------------------------------------------------------------- settings

$("#autostart").addEventListener("change", (e) =>
  call("set_autostart", { enabled: e.target.checked }, e.target.checked ? "RGBable will start with Windows" : "Autostart off")
);
$("#orgb-connect").addEventListener("click", reconnect);

// ---------------------------------------------------------------- phone control

function renderPhone(s) {
  $("#phone-control").checked = s.enabled;
  const paired = s.enabled && s.url && s.qr_svg;
  $("#phone-pair").hidden = !paired;
  if (paired) {
    $("#phone-qr").innerHTML = s.qr_svg;
    // shown without the key: the code carries it
    $("#phone-url").textContent = s.url.split("#")[0];
  }
  $("#phone-error").hidden = !s.error;
  $("#phone-error").textContent = s.error || "";
}
async function loadPhone() {
  if (REMOTE) return;
  try {
    renderPhone(await invoke("phone_control_status"));
  } catch {}
}
$("#phone-control").addEventListener("change", async (e) => {
  renderPhone(await call("set_phone_control", { enabled: e.target.checked }, e.target.checked ? "Phone control on" : "Phone control off"));
});
$("#phone-new-key").addEventListener("click", async () => {
  renderPhone(await call("new_phone_key", {}, "New code made: phones need to scan it again"));
});
document.querySelector('.nav[data-page="settings"]').addEventListener("click", loadPhone);
loadPhone();

// ---------------------------------------------------------------- OpenRGB setup

function dot(id, state) {
  $(id).className = "dot " + state;
}

async function loadOpenRgbSetup() {
  let s;
  try {
    s = await invoke("openrgb_setup_status");
  } catch (e) {
    return;
  }
  if (!s) return;
  dot("#os-exe-dot", s.exe ? "ok" : "bad");
  $("#os-exe").textContent = s.exe || "Not found. Install it from openrgb.org, or use Locate if it's somewhere else.";
  dot("#os-pawnio-dot", s.pawnio ? "ok" : "bad");
  $("#os-pawnio").textContent = s.pawnio ? "Installed" : "Not installed. Needed for RAM and some motherboard lighting.";
  $("#os-pawnio-install").hidden = s.pawnio;
  $("#os-managed").checked = s.managed;
  dot("#os-managed-dot", s.managed && s.task ? (s.task_running ? "ok" : "warn") : "");
  $("#os-managed-note").textContent = s.managed
    ? s.task
      ? s.task_running ? "OpenRGB is running as administrator." : "Set up. OpenRGB starts with RGBable."
      : "The background task is missing; turn this off and on again."
    : "Starts OpenRGB hidden, as administrator, whenever RGBable starts. Asks for administrator once to set up.";
}

async function busyButton(button, text, work) {
  const old = button.textContent;
  button.disabled = true;
  button.textContent = text;
  try {
    await work();
  } finally {
    button.disabled = false;
    button.textContent = old;
    loadOpenRgbSetup();
  }
}

$("#os-locate").addEventListener("click", async () => {
  const path = await call("locate_openrgb");
  if (path) toast("Using " + path);
  loadOpenRgbSetup();
});
$("#os-pawnio-install").addEventListener("click", (e) =>
  busyButton(e.target, "Installing…", () => call("install_pawnio", {}, "PawnIO installed"))
);
$("#os-managed").addEventListener("change", async (e) => {
  const enabled = e.target.checked;
  e.target.disabled = true;
  $("#os-managed-note").textContent = enabled ? "Setting up; approve the administrator prompt…" : "Removing the background task…";
  try {
    await call("set_openrgb_managed", { enabled }, enabled ? "OpenRGB now runs in the background" : "RGBable no longer runs OpenRGB");
  } catch (err) {
    e.target.checked = !enabled;
  } finally {
    e.target.disabled = false;
    loadOpenRgbSetup();
    setTimeout(rerender, 8000);
  }
});
document.querySelector('.nav[data-page="settings"]').addEventListener("click", loadOpenRgbSetup);
if (!REMOTE) loadOpenRgbSetup();

// ---------------------------------------------------------------- updates

let dismissedUpdate = null;

function renderUpdate(u) {
  $("#app-version").textContent = u.current;
  const a = u.available;
  let status = "Up to date";
  if (u.installing) status = "Downloading update…";
  else if (u.checking) status = "Checking…";
  else if (u.error) status = "Couldn't check: " + u.error;
  else if (a) status = "Version " + a.version + " is available";
  $("#update-status").textContent = status;
  $("#update-banner").hidden = !a || a.version === dismissedUpdate;
  if (a) {
    $("#update-version").textContent = a.version;
    $("#update-notes").textContent = a.notes.replace(/^#+\s*/gm, "").trim() || "See the release page for what's new.";
  }
  $("#update-install").disabled = u.installing;
  $("#update-install").textContent = u.installing ? "Downloading…" : "Update now";
  $("#update-install2").hidden = !a;
  $("#update-install2").disabled = u.installing;
  $("#update-install2").textContent = u.installing ? "Downloading…" : "Update to " + (a ? a.version : "");
}

$("#update-check").addEventListener("click", async () => renderUpdate(await call("check_update")));
$("#update-auto").addEventListener("change", (e) => call("set_auto_update", { on: e.target.checked }, e.target.checked ? "Updates will install automatically" : undefined));
$("#update-channel").addEventListener("change", async (e) =>
  renderUpdate(await call("set_update_channel", { channel: e.target.value }))
);
$("#update-later").addEventListener("click", () => {
  dismissedUpdate = last && last.update.available ? last.update.available.version : null;
  $("#update-banner").hidden = true;
});
async function installUpdate() {
  for (const b of [$("#update-install"), $("#update-install2")]) {
    b.disabled = true;
    b.textContent = "Downloading…";
  }
  try {
    await call("install_update", {}, "Installing the update, RGBable will reopen");
  } catch (e) {
    refresh();
  }
}
$("#update-install").addEventListener("click", installUpdate);
$("#update-install2").addEventListener("click", installUpdate);

// ---------------------------------------------------------------- refresh loop

async function refresh() {
  let o;
  try {
    o = await invoke("overview");
  } catch (e) {
    return;
  }
  const initial = last === null;
  last = o;
  if (!editingPresets) PRESETS = o.color_presets.length ? o.color_presets : DEFAULT_PRESETS.slice();

  const status = $("#status");
  let text = o.status;
  if (o.lconnect_running && o.status !== "Ready") text = "Waiting for L-Connect to close";
  status.textContent = text;
  status.className = "status " + (o.status === "Ready" ? "ok" : o.status.startsWith("Error") ? "bad" : "");

  renderAllOff(o);
  renderFanScreensNav(o);
  renderLights(o);
  renderLightProfiles(o);
  maybeStartWizard(o);
  renderOled(o.oled, initial);
  renderSequence(o);
  renderMonitor(o);
  renderUpdate(o.update);
  if (initial) {
    $("#autostart").checked = o.autostart;
    $("#autostart-blocked").hidden = !(o.autostart && o.autostart_blocked);
    $("#warmth").value = String(o.warmth || 0);
    $("#clean-transitions").checked = o.clean_transitions;
    $("#lock-loops").checked = !!o.lock_loops;
    // the GPU encode option is gone from the page; one left on goes back to the CPU
    if (o.gpu_encode) invoke("set_gpu_encode", { enabled: false }).catch(() => {});
    $("#warmth-value").textContent = warmthLabel(o.warmth || 0);
    $("#data-dir").textContent = o.data_dir;
    $("#update-channel").value = o.update_channel;
    $("#update-auto").checked = o.auto_update;
    if ($("#diag-notify")) $("#diag-notify").checked = o.notify_missing;
  }
  renderStartupProfile(o);
}

refresh();
let refreshing = false;
setInterval(async () => {
  if (refreshing || document.hidden) return;
  refreshing = true;
  try {
    await refresh();
  } finally {
    refreshing = false;
  }
}, 1500);
$("#ram-hint-link").addEventListener("click", (e) => {
  e.preventDefault();
  document.querySelector('.nav[data-page="settings"]').click();
});

loadEffectCatalogue();

// ---------------------------------------------------------------- white balance

const warmthLabel = (w) => (w === 0 ? "Neutral" : w > 0 ? `Warmer ${w}` : `Cooler ${-w}`);
let warmthTimer = null;
function setWarmth(value) {
  $("#warmth").value = String(value);
  $("#warmth-value").textContent = warmthLabel(value);
  clearTimeout(warmthTimer);
  warmthTimer = setTimeout(() => invoke("set_warmth", { warmth: value }).catch((e) => toast(String(e), true)), 250);
}
$("#warmth").addEventListener("input", (e) => setWarmth(Number(e.target.value)));
$("#warmth-reset").addEventListener("click", () => setWarmth(0));
$("#clean-transitions").addEventListener("change", (e) => invoke("set_clean_transitions", { enabled: e.target.checked }).catch((err) => toast(String(err), true)));
$("#lock-loops").addEventListener("change", (e) => invoke("set_lock_loops", { enabled: e.target.checked }).catch((err) => toast(String(err), true)));

// ------------------------------------------------------------- startup and power-on

/// What's saved now, from the last overview; the selections on the page are compared with it.
let startupSaved = { pick: "", style: "plain" };
/// What a press of Save to devices would write: the devices that don't hold it yet.
let startupPlan = { lian_li: [], other: [] };
let startupSaving = false;

function renderStartupProfile(o) {
  const select = $("#startup-profile");
  const names = (o.lighting_profiles || []).map((p) => p.name);
  const s = o.startup_saved;
  const at = s && new Date(s.at_ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  $("#startup-saved").textContent = !s
    ? ""
    : s.missed.length
      ? `${cap(s.what)} is on ${s.saved} of ${s.total} devices (last save ${at}); ${s.missed.join(", ")} didn't take it.`
      : `${cap(s.what)} is on all ${s.total} devices (last save ${at}).`;
  $("#startup-saved").className = "muted small" + (s && s.missed.length ? " warn-text" : "");
  const pick = o.startup_dark ? DARK_AT_STARTUP : o.startup_profile || "";
  const before = startupSaved;
  startupSaved = { pick, style: o.power_on_style || "plain" };
  startupSaving = !!o.startup_saving;
  const key = JSON.stringify([names, pick, o.startup_profile_when_locked, startupSaved.style]);
  if (select.dataset.key !== key) {
    select.dataset.key = key;
    // a pick the user hasn't saved yet stays picked when the overview refreshes
    const shown = select.options.length && select.value !== before.pick ? select.value : pick;
    select.replaceChildren(
      el("option", { value: "" }, "None: keep my lighting"),
      el("option", { value: DARK_AT_STARTUP }, "Dark until I sign in"),
      ...names.map((n) => el("option", { value: n }, `Profile: ${n}`)),
    );
    select.value = [...select.options].some((x) => x.value === shown) ? shown : pick;
    $("#startup-locked").checked = !!o.startup_profile_when_locked;
    if (powerOnMode === before.style) setPowerOnMode(startupSaved.style);
  }
  $(".startup-locked").hidden = !select.value;
  // only worked out while the card can be seen
  if ($("#page-settings").classList.contains("active")) planStartupSave();
  else markStartupChanges();
}

const cap = (text) => text.charAt(0).toUpperCase() + text.slice(1);
const DARK_AT_STARTUP = "__dark__";

function startupPick() {
  const value = $("#startup-profile").value;
  const dark = value === DARK_AT_STARTUP;
  return { value, name: dark ? null : value || null, dark };
}

/// The pick or the power-on look on the page differs from what's saved.
function startupChanged() {
  return $("#startup-profile").value !== startupSaved.pick || powerOnMode !== startupSaved.style;
}

/// Asks which devices a save would write to, for the selections on the page.
let planAsked = 0;
async function planStartupSave() {
  const asked = ++planAsked;
  const { name, dark } = startupPick();
  try {
    const plan = await invoke("startup_save_plan", { name, dark, style: powerOnMode });
    if (asked === planAsked) startupPlan = plan;
  } catch {
    startupPlan = { lian_li: [], other: [] };
  }
  if (asked === planAsked) markStartupChanges();
}

function markStartupChanges() {
  const button = $("#startup-save");
  const devices = startupPlan.lian_li.length + startupPlan.other.length;
  const needed = startupChanged() || devices > 0;
  button.classList.toggle("primary", needed && !startupSaving);
  button.disabled = !needed || startupSaving;
  button.textContent = startupSaving ? "Saving…" : devices ? `Save to devices (${devices})` : "Save to devices";
  button.title = devices
    ? `Will save to: ${[...startupPlan.lian_li, ...startupPlan.other].join(", ")}`
    : needed
      ? "Saves your choice; no device needs anything new"
      : "Every device already has this";
}

$("#startup-profile").addEventListener("change", (e) => {
  $(".startup-locked").hidden = !e.target.value;
  markStartupChanges();
  planStartupSave();
});
// only decides when it shows, so it applies straight away and needs no save
$("#startup-locked").addEventListener("change", (e) => {
  const dark = startupSaved.pick === DARK_AT_STARTUP;
  call(
    "set_startup_profile",
    { name: dark ? null : startupSaved.pick || null, dark, whenLocked: e.target.checked },
    e.target.checked ? "Shown while locked too" : "Only shown while the PC is off",
  );
});

let powerOnMode = "plain";
function setPowerOnMode(mode) {
  powerOnMode = mode;
  document.querySelectorAll("#power-on-mode button").forEach((x) => x.classList.toggle("on", x.dataset.mode === mode));
}
document.querySelectorAll("#power-on-mode button").forEach((b) =>
  b.addEventListener("click", () => {
    setPowerOnMode(b.dataset.mode);
    markStartupChanges();
    planStartupSave();
  }));

/// Saves the startup pick and power-on look, writing only to the devices that don't hold
/// it yet.
async function saveStartupToDevices() {
  const { value, name, dark } = startupPick();
  const lianLi = startupPlan.lian_li;
  const other = startupPlan.other;
  startupSaving = lianLi.length > 0;
  $("#startup-save").disabled = true;
  $("#power-on-result").textContent = other.length ? "Saving…" : "";
  try {
    const r = await invoke("save_startup", { name, dark, whenLocked: $("#startup-locked").checked, style: powerOnMode });
    if (lianLi.length) toast(`Saving the startup lighting to ${lianLi.join(", ")}: they'll show it for a few seconds`);
    const parts = [];
    if (r.saved.length) parts.push(`Power-on look saved on ${r.saved.join(", ")}.`);
    if (r.unsupported.length)
      parts.push(`RGBable can't save to ${r.unsupported.join(", ")}: they keep whatever they last stored themselves (for example, lighting saved with their maker's app).`);
    if (r.failed.length) parts.push(`Couldn't save on ${r.failed.join(", ")}; see the log.`);
    $("#power-on-result").textContent = parts.join(" ");
    startupSaved = { pick: value, style: powerOnMode };
    startupPlan = { lian_li: lianLi, other: [] };
    markStartupChanges();
    refresh();
  } catch (err) {
    startupSaving = false;
    $("#power-on-result").textContent = "";
    toast(String(err), true);
    markStartupChanges();
  }
}
$("#startup-save").addEventListener("click", saveStartupToDevices);

/// Leaving Settings with unsaved changes asks first.
document.addEventListener(
  "click",
  (e) => {
    const nav = e.target.closest(".nav");
    if (!nav || nav.dataset.page === "settings" || !$("#page-settings").classList.contains("active") || !startupChanged()) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    const go = () => {
      closeDialog();
      showPage(nav.dataset.page);
    };
    const discard = () => {
      // put the page back to what's saved
      $("#startup-profile").value = startupSaved.pick;
      $(".startup-locked").hidden = !startupSaved.pick;
      setPowerOnMode(startupSaved.style);
      markStartupChanges();
      go();
    };
    openDialog(
      "Save the startup lighting?",
      el("p", { class: "muted small" }, "You changed what your lights do when the PC starts, but it isn't saved to your devices yet."),
      [
        el("button", { class: "btn", onclick: discard }, "Discard"),
        el("button", { class: "btn primary", onclick: () => { go(); saveStartupToDevices(); } }, "Save to devices"),
      ],
    );
  },
  true,
);

