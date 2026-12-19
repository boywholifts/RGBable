// Lighting page: everything, groups and devices as compact rows. Choosing one opens the
// effect panel on the right, which edits that target and applies it.

const collapsed = new Set(JSON.parse(localStorage.getItem("rgbable.collapsed") || "[]"));

function saveCollapsed() {
  try {
    localStorage.setItem("rgbable.collapsed", JSON.stringify([...collapsed]));
  } catch (e) {}
}

function rerender() {
  structureKey = "";
  refresh();
}

// ---------------------------------------------------------------- popup menu and dialog

function closeMenu() {
  const open = $(".menu");
  if (open) open.remove();
}

/// Where a right-click opened the next menu, so it appears at the pointer.
let menuPoint = null;

/// Right-clicking anything with a ⋯ button opens that button's menu at the pointer. The
/// webview's own menu (reload, inspect) is kept only for text fields.
document.addEventListener("contextmenu", (e) => {
  if (e.target.closest("input, textarea, [contenteditable]")) return;
  e.preventDefault();
  for (let node = e.target; node && node !== document.body; node = node.parentElement) {
    const more = node.matches(".more-btn") ? node : [...node.querySelectorAll(".more-btn")].find((b) => b.parentElement === node || b.parentElement.parentElement === node);
    if (more) {
      if (more.disabled) return;
      menuPoint = { x: e.clientX, y: e.clientY };
      more.click();
      return;
    }
  }
});

/// items: { label, onClick, checked, danger, header } or "-" for a divider.
function openMenu(anchor, items) {
  closeMenu();
  const menu = el("div", { class: "menu" });
  for (const item of items) {
    if (item === "-") {
      menu.append(el("div", { class: "menu-divider" }));
    } else if (item.header) {
      menu.append(el("div", { class: "menu-header" }, item.header));
    } else {
      const button = el("button", { class: "menu-item" + (item.danger ? " danger" : "") }, [
        el("span", { class: "menu-check" }, item.checked ? "✓" : ""),
        item.label,
      ]);
      button.addEventListener("click", (e) => {
        e.stopPropagation();
        closeMenu();
        item.onClick();
      });
      menu.append(button);
    }
  }
  document.body.append(menu);
  const point = menuPoint;
  menuPoint = null;
  const r = point ? { left: point.x, right: point.x + menu.offsetWidth, top: point.y, bottom: point.y } : anchor.getBoundingClientRect();
  const width = menu.offsetWidth, height = menu.offsetHeight;
  menu.style.left = Math.max(8, Math.min(r.right - width, window.innerWidth - width - 8)) + "px";
  menu.style.top = (r.bottom + height + 8 > window.innerHeight ? r.top - height - 4 : r.bottom + 4) + "px";
}

document.addEventListener("click", (e) => {
  if (!e.target.closest(".menu")) closeMenu();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    closeMenu();
    closeDialog();
    closeDrawer();
  }
});

function closeDialog() {
  const open = $(".dialog-overlay");
  if (open) open.remove();
}

function openDialog(title, body, actions) {
  closeDialog();
  const overlay = el("div", { class: "overlay dialog-overlay" }, [
    el("div", { class: "card dialog" }, [
      el("div", { class: "card-title" }, title),
      ...[].concat(body),
      el("div", { class: "row dialog-actions" }, [el("span", { class: "grow" }), ...actions]),
    ]),
  ]);
  closeOnBackdrop(overlay, closeDialog);
  document.body.append(overlay);
  const first = overlay.querySelector("input, select, textarea");
  if (first) setTimeout(() => first.focus(), 0);
}

function promptName(title, current, onSave) {
  const input = el("input", { class: "text", value: current, maxlength: "40" });
  const save = el("button", { class: "btn primary" }, "Save");
  save.addEventListener("click", () => {
    closeDialog();
    onSave(input.value.trim());
  });
  input.addEventListener("keydown", (e) => e.key === "Enter" && save.click());
  openDialog(title, input, [el("button", { class: "btn", onclick: closeDialog }, "Cancel"), save]);
}

function ledCountDialog(l) {
  const rows = l.zones.map((z) => {
    const input = el("input", { type: "number", class: "text num", min: z.min, max: z.max, value: z.leds });
    const set = el("button", { class: "btn mini" }, "Set");
    set.addEventListener("click", () =>
      call("resize_zone", { id: l.id, zone: z.index, size: Number(input.value) }, `${z.name}: ${input.value} LEDs`).then(rerender)
    );
    input.addEventListener("keydown", (e) => e.key === "Enter" && set.click());
    return el("div", { class: "zone-row" }, [el("span", { class: "zone-name" }, z.name), input, set]);
  });
  openDialog(`LED count · ${l.name}`, [
    el("p", { class: "muted small" }, "How many LEDs are on each addressable header. Raise it until the whole strip lights up."),
    ...rows,
  ], [el("button", { class: "btn", onclick: closeDialog }, "Done")]);
}

// ---------------------------------------------------------------- rows

function effectSummary(l) {
  if (l.lane_effects && l.lane_effects.length) return "Separate lanes: " + l.lane_effects.map((e) => (e ? kindLabelOf(e) : "Color")).join(" · ");
  if (l.outer_effect) return `Inner: ${l.effect ? kindLabelOf(l.effect) : "Color"} · Outer: ${kindLabelOf(l.outer_effect)}`;
  if (l.effect) return kindLabelOf(l.effect) + (l.effect.side && l.effect.side !== "both" ? ` (${l.effect.side} ring)` : "");
  return "Color";
}

/// A device's own white balance, for one that looks too warm or cool next to the rest.
function warmthDialog(l) {
  const global = last ? last.warmth || 0 : 0;
  const own = el("input", { type: "checkbox" });
  own.checked = l.warmth == null;
  const slider = el("input", { type: "range", min: "-50", max: "50", step: "5", value: String(l.warmth ?? global), style: "flex: 1" });
  const label = el("span", { class: "muted small warmth-value" });
  let timer = null;
  const draw = () => {
    slider.disabled = own.checked;
    label.textContent = own.checked ? `${warmthLabel(global)} (the global setting)` : warmthLabel(Number(slider.value));
  };
  const save = () => {
    draw();
    clearTimeout(timer);
    timer = setTimeout(() => call("set_device_warmth", { id: l.id, warmth: own.checked ? null : Number(slider.value) }).then(rerender), 250);
  };
  own.addEventListener("change", save);
  slider.addEventListener("input", save);
  draw();
  openDialog(`Color temperature: ${l.name}`, [
    el("p", { class: "muted small" }, "LEDs differ: one device can look warmer or cooler than the rest. This sets its own white balance; the rest keep the global one from Settings."),
    el("label", { class: "check" }, [own, "Use the global setting"]),
    el("div", { class: "row" }, [el("span", { class: "muted small" }, "Cooler"), slider, el("span", { class: "muted small" }, "Warmer")]),
    label,
  ], [el("button", { class: "btn primary", onclick: closeDialog }, "Done")]);
}

function setOff(l, off) {
  return call("set_off", { id: l.id, off }, off ? `${l.name} off` : `${l.name} on`).then(rerender);
}

/// The button that turns every light off or on, on the Lighting page.
let allOff = false;
function renderAllOff(o) {
  allOff = !!o.all_off;
  for (const b of document.querySelectorAll(".all-off")) {
    b.replaceChildren(icon("power"), allOff ? "Turn lighting on" : "All lighting off");
    b.classList.toggle("on", allOff);
  }
  for (const n of document.querySelectorAll(".all-off-note")) n.hidden = !allOff;
}

function setAllOff(off) {
  return call("set_all_off", { off }, off ? "All lighting off" : "Lighting back on").then(() => {
    renderLightProfiles.key = "";
    refresh();
  });
}
for (const b of document.querySelectorAll(".all-off")) b.addEventListener("click", () => setAllOff(!allOff));
for (const b of document.querySelectorAll(".all-on")) b.addEventListener("click", () => setAllOff(false));

function resyncDevice(l) {
  return call("resync_device", { id: l.id }).then((to) => toast(`${l.name} is back on ${to}'s lighting`)).finally(rerender);
}

function resyncGroup(g) {
  return call("resync_group", { group: g.id }, `${g.name} is back on All Devices' lighting`).finally(rerender);
}

/// A button that puts a device or group back on the lighting it was in step with.
function resyncButton(title, onClick) {
  const b = el("button", { class: "icon-btn resync-btn", title }, icon("resync"));
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    b.disabled = true;
    onClick().catch(() => {}).finally(() => (b.disabled = false));
  });
  return b;
}

function deviceMenu(l, anchor) {
  openMenu(anchor, [
    ...(l.resync ? [{ label: `Resync to ${l.resync}`, onClick: () => resyncDevice(l) }] : []),
    { label: "Change effect…", onClick: () => openDrawer({ type: "dev", id: l.id }) },
    { label: l.off ? "Turn on" : "Turn off", onClick: () => setOff(l, !l.off) },
    { label: "Identify (blink)", onClick: () => call("identify", { id: l.id }, `Blinking ${l.name}`) },
    "-",
    { label: "Timing…", onClick: () => showPage("sequence") },
    { label: "Device settings…", onClick: () => openDeviceSettings(l.id) },
  ]);
}

/// Small marks after a device's name for settings that aren't visible in its color box.
function rowBadges(l) {
  const badges = [];
  const reversed = [l.effect, l.outer_effect].some((e) => e && e.reverse && e.kind !== "static");
  if (reversed) badges.push(el("span", { class: "badge", title: "Effect runs in reverse" }, icon("reverse")));
  if (l.span && l.span.len < 1000) badges.push(el("span", { class: "badge", title: "Part of a chain: moving effects flow through it from the device before" }, icon("chain")));
  else if (l.span) badges.push(el("span", { class: "badge", title: "Moving effects run across all its fans" }, icon("across")));
  if (l.delay_ms) badges.push(el("span", { class: "badge", title: `Starts ${(l.delay_ms / 1000).toFixed(1)} s behind` }, [icon("clock"), `${(l.delay_ms / 1000).toFixed(1)}s`]));
  if (!l.sync) badges.push(el("span", { class: "badge own", title: "Not in All Devices: changing All Devices leaves this device alone" }, icon("unchain")));
  if (l.warmth != null) badges.push(el("span", { class: "tag", title: "Has its own color temperature" }, l.warmth === 0 ? "Neutral" : l.warmth > 0 ? "Warmer" : "Cooler"));
  if (l.off) badges.push(el("span", { class: "tag off", title: "Turned off: its lighting comes back when it's turned on" }, "Off"));
  return badges;
}

function deviceRow(l) {
  const more = el("button", { class: "icon-btn more-btn", title: "More (or right-click)" }, "⋯");
  more.addEventListener("click", (e) => {
    e.stopPropagation();
    deviceMenu(l, more);
  });
  const box = swatch(l.color, null, l.effect || l.outer_effect);
  const power = el("button", { class: "icon-btn switchable power-btn" + (l.off ? "" : " on"), title: l.off ? "Off: click to turn on" : "Turn off" }, icon("power"));
  power.addEventListener("click", (e) => {
    e.stopPropagation();
    setOff(l, !l.off);
  });
  const row = el("div", { class: "device-row" + (l.off ? " is-off" : ""), draggable: "true", "data-id": l.id, title: "Change this device's lighting" }, [
    box,
    el("div", { class: "row-text" }, [
      el("div", { class: "row-name with-badges" }, [el("span", { class: "name-text", title: l.name }, l.name), ...rowBadges(l)]),
      el("div", { class: "row-sub" }, `${l.kind === "header" ? "ARGB header" : l.kind} · ${effectSummary(l)}`),
    ]),
    ...(l.resync ? [resyncButton(`Resync: back to ${l.resync}'s lighting`, () => resyncDevice(l))] : []),
    power,
    more,
  ]);
  row.addEventListener("click", () => openDrawer({ type: "dev", id: l.id }));
  row.addEventListener("dragstart", (e) => {
    e.dataTransfer.setData("text/plain", l.id);
    row.classList.add("dragging");
  });
  row.addEventListener("dragend", () => row.classList.remove("dragging"));
  return row;
}

function dropZone(section, group) {
  section.addEventListener("dragover", (e) => {
    e.preventDefault();
    section.classList.add("drop");
  });
  section.addEventListener("dragleave", (e) => {
    if (!section.contains(e.relatedTarget)) section.classList.remove("drop");
  });
  section.addEventListener("drop", (e) => {
    e.preventDefault();
    section.classList.remove("drop");
    const id = e.dataTransfer.getData("text/plain");
    if (id) call("move_to_group", { id, group }).then(rerender);
  });
}

function groupMenu(g, anchor) {
  openMenu(anchor, [
    ...(g.resync ? [{ label: "Resync to All Devices", onClick: () => resyncGroup(g) }] : []),
    { label: "Change effect…", onClick: () => openDrawer({ type: "group", id: g.id }) },
    { label: "Rename…", onClick: () => promptName(`Rename ${g.name}`, g.name, (name) => call("rename_group", { group: g.id, name }).then(rerender)) },
    { label: "Identify all (blink)", onClick: () => g.members.forEach((id) => call("identify", { id }).catch(() => {})) },
    "-",
    { label: "Delete group", danger: true, onClick: () => call("delete_group", { group: g.id }, `Deleted ${g.name}; its devices are ungrouped`).then(rerender) },
  ]);
}

function groupSection(key, title, members, g) {
  const open = !collapsed.has(key);
  const toggle = el("button", { class: "chevron" + (open ? " open" : ""), title: open ? "Collapse" : "Expand" }, "›");
  toggle.addEventListener("click", (e) => {
    e.stopPropagation();
    if (open) collapsed.add(key);
    else collapsed.delete(key);
    saveCollapsed();
    rerender();
  });
  const look = groupLook(members, g);
  const head = el("div", { class: "group-head" }, [toggle]);
  if (g) {
    const box = swatch(look.color, null, look.effect);
    box.addEventListener("click", (e) => {
      e.stopPropagation();
      openDrawer({ type: "group", id: g.id });
    });
    head.append(box);
  }
  head.append(
    el("div", { class: "row-text" }, [
      el("div", { class: "group-title" }, title),
      el("div", { class: "row-sub" }, `${members.length} device${members.length === 1 ? "" : "s"}${g ? " · " + look.label : ""}`),
    ])
  );
  if (g) {
    const change = el("button", { class: "btn mini" }, "Change effect");
    change.addEventListener("click", (e) => {
      e.stopPropagation();
      openDrawer({ type: "group", id: g.id });
    });
    const more = el("button", { class: "icon-btn more-btn", title: "More (or right-click)" }, "⋯");
    more.addEventListener("click", (e) => {
      e.stopPropagation();
      groupMenu(g, more);
    });
    if (g.resync) head.append(resyncButton("Resync: back to All Devices' lighting", () => resyncGroup(g)));
    head.append(change, more);
  }
  head.addEventListener("click", () => toggle.click());
  const section = el("section", { class: "group" + (open ? "" : " closed") }, [head]);
  if (open) {
    section.append(el("div", { class: "rows" }, members.length
      ? members.map(deviceRow)
      : el("div", { class: "empty small" }, "Drag devices here, or use a device's ⋯ menu.")));
  }
  dropZone(section, g ? g.id : null);
  return section;
}

/// The effect shared by every synced device, or null when they differ.
/// What a group's header shows: what its devices are actually running, not the effect the
/// group was last given, since devices can be changed on their own or by All Devices.
function groupLook(members, g) {
  if (!g) return {};
  const key = (l) => JSON.stringify([l.effect || null, l.outer_effect || null, l.effect ? null : l.color]);
  const same = members.length && members.every((l) => key(l) === key(members[0]));
  if (!members.length) return { color: g.color, effect: g.effect, label: g.effect ? kindLabelOf(g.effect) : "Color" };
  if (!same) return { color: g.color, ...mixedLook(members) };
  const l = members[0];
  return { color: l.color, effect: l.effect || l.outer_effect, label: effectSummary(l) };
}

/// How lights running different lighting show: one effect with different colors keeps that
/// effect's icon, different effects show theirs together.
function mixedLook(lights) {
  const effects = lights.map((l) => l.effect || l.outer_effect).filter(Boolean);
  const mixed = iconIdsOf(effects);
  const kinds = new Set(effects.map((e) => kindLabelOf(e)));
  const label = kinds.size === 1 && effects.length === lights.length ? `${[...kinds][0]} · mixed colors` : "Mixed";
  const effect = kinds.size === 1 ? effects[0] : { kind: "rainbow", colors: [], speed: 2, mixed };
  return { effect, label };
}

function commonEffect(lights) {
  const synced = lights.filter((l) => l.sync);
  if (!synced.length) return null;
  const key = (l) => JSON.stringify([l.effect || null, l.outer_effect || null, l.effect ? null : l.color]);
  const first = key(synced[0]);
  return synced.every((l) => key(l) === first) ? synced[0] : null;
}

const TIMING_NAMES = { together: "Together", delays: "Start times", flow: "Flow through" };

/// How the devices' effects are timed, as the Timing page shows it.
function timingOf(o) {
  const lights = o.lights.filter((l) => !l.hidden);
  if (lights.some((l) => l.span && l.span.len < 1000)) return "flow";
  if (lights.some((l) => l.turn && l.turn.len < 1000)) return "flow";
  if (lights.some((l) => l.delay_ms)) return "delays";
  return "together";
}

function renderEverything(o) {
  const shared = commonEffect(o.lights);
  const synced = o.lights.filter((l) => l.sync).length;
  const card = $("#everything");
  const box = swatch(shared ? shared.color : [128, 0, 255], null,
    shared ? shared.effect || shared.outer_effect : mixedLook(o.lights.filter((l) => l.sync)).effect);
  box.classList.add("big");
  card.replaceChildren(
    box,
    el("div", { class: "row-text" }, [
      el("div", { class: "everything-title" }, "All Devices"),
      el("div", { class: "row-sub" }, `${synced} of ${o.lights.length} devices in sync · ${shared ? effectSummary(shared) : "Mixed lighting"}`),
    ]),
    el("button", { class: "btn", title: "How effects play across the devices: together, at their own start times, or flowing through them as one chain", onclick: (e) => { e.stopPropagation(); showPage("sequence"); } }, [icon("clock"), " Timing: ", TIMING_NAMES[timingOf(o)]]),
    el("button", { class: "btn primary", onclick: (e) => { e.stopPropagation(); openDrawer({ type: "all" }); } }, "Change effect")
  );
  card.onclick = () => openDrawer({ type: "all" });
}

function renderLights(o) {
  renderDevices(o);
  o = { ...o, lights: o.lights.filter((l) => !l.hidden) };
  const orgb = o.openrgb;
  $("#orgb-status").replaceChildren(
    orgb.connected ? `OpenRGB connected` : "OpenRGB not connected · ",
    ...(orgb.connected ? [] : [el("a", { href: "#", onclick: (e) => { e.preventDefault(); reconnect(); } }, "Connect")])
  );
  $("#orgb-status2").textContent = orgb.status;
  if (orgb.icue) {
    $("#os-icue").textContent = orgb.icue;
    const icueDot = orgb.icue.startsWith("Connected") ? "ok" : /isn't installed|Only on/.test(orgb.icue) ? "" : "warn";
    $("#os-icue-dot").className = "dot" + (icueDot ? " " + icueDot : "");
  }
  const noRam = orgb.connected && !o.lights.some((l) => l.source === "openrgb" && l.kind === "ram");
  $("#ram-hint").hidden = !noRam || o.manage_openrgb;

  const key = JSON.stringify([o.lights, o.groups, orgb.connected, [...collapsed]]);
  if (key === structureKey || document.querySelector("#lights .dragging") || document.querySelector(".menu")) return;
  structureKey = key;
  renderEverything(o);

  const root = $("#lights");
  root.replaceChildren();
  if (!o.lights.length) {
    root.append(el("div", { class: "empty" }, "Waiting for devices…"));
    return;
  }
  const byId = new Map(o.lights.map((l) => [l.id, l]));
  for (const g of o.groups) {
    root.append(groupSection("group:" + g.id, g.name, g.members.map((id) => byId.get(id)).filter(Boolean), g));
  }
  const loose = o.lights.filter((l) => !l.group || !o.groups.some((g) => g.id === l.group));
  if (loose.length || !o.groups.length) {
    root.append(groupSection("ungrouped", o.groups.length ? "Not in a group" : "Devices", loose, null));
  }
  if (drawer.open) renderDrawerTitle();
}

$("#group-new").addEventListener("click", () =>
  promptName("New group", "", async (name) => {
    await call("create_group", { name: name || "New group" }, "Group created: drag devices into it");
    rerender();
  })
);

// ---------------------------------------------------------------- effect panel

const drawer = { open: false, target: null, category: "basic", kind: "static", mode: null, custom: null, side: "both", laneMode: false, picked: [], colors: ["#8000ff"], speed: 3, brightness: 100, reverse: false, direction: null, trail: null, background: null };
const drawerPreview = previewPlayer($("#d-preview"), 24);

function targetLights() {
  if (!last || !drawer.target) return [];
  const t = drawer.target;
  if (t.type === "dev") return last.lights.filter((l) => l.id === t.id);
  if (t.type === "group") {
    const g = last.groups.find((x) => x.id === t.id);
    return g ? last.lights.filter((l) => g.members.includes(l.id)) : [];
  }
  return last.lights.filter((l) => l.sync);
}

function targetName() {
  const t = drawer.target;
  if (!t || !last) return "";
  if (t.type === "dev") return (last.lights.find((l) => l.id === t.id) || {}).name || "Device";
  if (t.type === "group") return (last.groups.find((g) => g.id === t.id) || {}).name || "Group";
  return "All Devices";
}

function renderDrawerTitle() {
  $("#d-target").textContent = targetName();
}

function categoryOf(effect) {
  if (!effect) return "basic";
  if (effect.kind === "lianli") return lianliGroup(effect.mode);
  if (isCustom(effect)) return "mine";
  // Drizzle on color is Drizzle with its background switched on
  const kind = effect.kind === "drizzle_over" ? "drizzle" : effect.kind;
  return (CATEGORIES.find((c) => c.kinds && c.kinds.includes(kind)) || CATEGORIES[0]).id;
}

function loadIntoDrawer(effect, color) {
  // a Lian Li effect that has an RGBable twin shows as the twin
  if (effect && effect.kind === "lianli" && MERGED_MODES[effect.mode]) effect = { ...effect, kind: MERGED_MODES[effect.mode], mode: null };
  drawer.kind = effect ? effect.kind : "static";
  drawer.mode = effect && effect.mode ? effect.mode : null;
  drawer.custom = isCustom(effect) ? effect : null;
  drawer.side = (effect && effect.side) || "both";
  drawer.colors = effect && effect.colors && effect.colors.length ? effect.colors.map(rgbToHex) : [rgbToHex(color || [128, 0, 255])];
  drawer.speed = effect ? effect.speed || 3 : 3;
  drawer.brightness = effect ? effect.brightness ?? 100 : 100;
  drawer.reverse = !!(effect && effect.reverse);
  drawer.trail = effect && effect.trail ? effect.trail : null;
  drawer.direction = effect && effect.direction ? effect.direction : null;
  drawer.category = categoryOf(effect);
  // Drizzle on color keeps its background as its first color
  drawer.background = null;
  if (drawer.kind === "drizzle_over" && drawer.colors.length > 1) drawer.background = drawer.colors.shift();
  else if (drawer.kind === "drizzle_over") drawer.background = "#ffffff";
  // a plain color is saved with its brightness mixed in (white at 20% is stored as dark
  // grey): split it back into the color and the brightness it was set at
  if (drawer.kind === "static" && !drawer.custom && drawer.colors.length === 1 && drawer.brightness === 100) {
    const rgb = hexToRgb(drawer.colors[0]);
    const top = Math.max(...rgb);
    if (top > 0 && top < 250) {
      drawer.brightness = Math.max(5, Math.min(100, Math.round(((top / 255) * 100) / 5) * 5));
      drawer.colors = [rgbToHex(rgb.map((c) => Math.round((c * 255) / top)))];
    }
  }
}

function openDrawer(target) {
  closeMenu();
  drawer.live = null;
  drawer.target = target;
  drawer.laneMode = false;
  drawer.picked = [];
  drawer.open = true;
  drawer.activeColor = 0;
  const lights = targetLights();
  if (target.type === "group") {
    const g = last.groups.find((x) => x.id === target.id);
    loadIntoDrawer(g && g.effect, g && g.color);
  } else if (target.type === "dev" && lights[0]) {
    const l = lights[0];
    drawer.laneMode = !!(l.lane_effects && l.lane_effects.length);
    drawer.picked = drawer.laneMode ? [1] : [];
    loadIntoDrawer(drawer.laneMode ? l.lane_effects[0] : l.effect || l.outer_effect, l.color);
  } else if (last && last.all_effect) {
    // what All Devices was last set to, even if some devices have since been changed
    const all = last.all_effect;
    loadIntoDrawer(all.kind === "static" ? null : all, all.kind === "static" && all.colors[0] ? all.colors[0] : null);
    if (all.kind === "static") drawer.brightness = all.brightness ?? drawer.brightness;
  } else {
    const shared = commonEffect(last ? last.lights : []);
    loadIntoDrawer(shared && (shared.effect || shared.outer_effect), shared && shared.color);
  }
  renderDrawerTitle();
  $("#d-openrgb-row").hidden = target.type !== "all";
  $("#drawer").hidden = false;
  $("#drawer-bg").hidden = false;
  requestAnimationFrame(() => $("#drawer").classList.add("open"));
  renderDrawer();
}

function closeDrawer() {
  if (!drawer.open) return;
  drawer.open = false;
  $("#drawer").classList.remove("open");
  $("#drawer-bg").hidden = true;
  drawerPreview.show([], 40);
  setTimeout(() => {
    if (!drawer.open) $("#drawer").hidden = true;
  }, 200);
}

/// What the color, speed and direction controls offer for the chosen effect.
function drawerControls() {
  if (drawer.kind === "custom") return { colors: 0, speed: false, directions: [], reverse: false, hint: "" };
  if (drawer.kind === "script") return { colors: 0, speed: true, directions: [], reverse: false, hint: "" };
  if (drawer.kind === "lianli") {
    const m = lianliInfo(drawer.mode) || { max_colors: 4, directions: [], speed: true };
    if (drawer.laneMode) return { colors: m.lane_colors || 0, speed: m.speed, directions: m.lane_directions || [], reverse: false, hint: "" };
    return { colors: m.per_fan_colors ? 4 : m.max_colors, speed: m.speed, directions: m.directions, reverse: false, hint: m.per_fan_colors ? "Each fan takes the next color." : "" };
  }
  const info = kindInfo(drawer.kind);
  // the background takes one of Drizzle on color's six colors
  return { colors: drawer.kind === "drizzle_over" ? info.colors - 1 : info.colors, speed: drawer.kind !== "static", directions: [], reverse: !!info.reverse, trail: info.trail || null, hint: info.hint || "" };
}

function drawerEffect() {
  if (isCustom(drawer.custom) && (drawer.kind === "custom" || drawer.kind === "script")) {
    return { ...drawer.custom, speed: drawer.kind === "script" ? drawer.speed : drawer.custom.speed, brightness: drawer.brightness, side: drawer.side, lane: drawer.picked[0] || null };
  }
  const c = drawerControls();
  const effect = {
    kind: drawer.kind,
    colors: c.colors === 0 ? [] : (drawer.kind === "drizzle_over" ? [drawer.background || "#ffffff", ...drawer.colors] : drawer.colors).map(hexToRgb),
    speed: drawer.speed,
    brightness: drawer.brightness,
    reverse: drawer.reverse,
    side: drawer.side,
    lane: drawer.laneMode ? drawer.picked[0] || null : null,
  };
  if (c.trail && drawer.trail) effect.trail = drawer.trail;
  if (drawer.kind === "lianli") {
    effect.mode = drawer.mode;
    if (c.directions.length) effect.direction = drawer.direction && c.directions.includes(drawer.direction) ? drawer.direction : c.directions[0];
  }
  return effect;
}

function tile(label, on, onClick, disabled, extra, icon) {
  const b = el("button", { class: "tile" + (on ? " on" : "") }, [label, ...(extra ? [el("span", { class: "tile-sub" }, extra)] : [])]);
  const art = icon && effectIcon(icon, b);
  if (art) {
    b.classList.add("has-icon");
    b.prepend(art);
  }
  b.addEventListener("click", onClick);
  if (disabled) {
    b.disabled = true;
    b.title = disabled;
  }
  return b;
}

/// The colors the rest of the device's group are showing, most common first, so a new effect
/// picked for one device matches its group rather than starting from the effect's defaults.
/// Null for a group or All Devices, or a device on its own.
function groupColors() {
  const t = drawer.target;
  if (!last || !t || t.type !== "dev") return null;
  const g = last.groups.find((x) => x.members.includes(t.id));
  if (!g) return null;
  const counts = new Map();
  for (const l of last.lights) {
    if (l.id === t.id || !g.members.includes(l.id)) continue;
    const e = l.effect || l.outer_effect;
    const colors = e && e.colors && e.colors.length ? e.colors : e ? null : [l.color];
    if (!colors || RAINBOW_KINDS.includes(e && e.kind)) continue;
    const key = JSON.stringify(colors);
    counts.set(key, (counts.get(key) || 0) + 1);
  }
  let best = null;
  for (const [key, n] of counts) if (!best || n > best[1]) best = [key, n];
  return best ? JSON.parse(best[0]).map(rgbToHex) : null;
}

function renderTiles() {
  const tiles = $("#d-tiles");
  const category = drawer.category;
  let items = [];
  if (category === "mine") {
    items = MINE.map((e) =>
      tile(e.name, isCustom(drawer.custom) && drawer.custom.name === e.name && drawer.kind === e.kind, () => {
        drawer.kind = e.kind;
        drawer.custom = e;
        drawer.mode = null;
        drawer.speed = e.speed || 3;
        renderDrawer();
      }, null, customType(e))
    );
    items.push(tile("+ New effect", false, () => {
      closeDrawer();
      openBuilder(null);
    }));
  } else {
    const cat = CATEGORIES.find((c) => c.id === category);
    items = cat.kinds.map((id) =>
      tile(kindInfo(id).label, drawer.kind === id || (id === "drizzle" && drawer.kind === "drizzle_over"), () => {
        if (id === "drizzle" && drawer.kind === "drizzle_over") return;
        if (drawer.kind !== id) drawer.trail = null;
        drawer.background = null;
        drawer.kind = id;
        drawer.mode = null;
        drawer.custom = null;
        const info = kindInfo(id);
        const matched = groupColors();
        if (matched) drawer.colors = matched;
        else if (info.defaults) drawer.colors = info.defaults.slice();
        renderDrawer();
      }, null, null, id)
    );
    const own = LIANLI.filter((m) => !MERGED_MODES[m.mode] && lianliGroup(m.mode) === category);
    items.push(...own.map((m) =>
      tile(modeName(m.mode), drawer.kind === "lianli" && drawer.mode === m.mode, () => {
        drawer.kind = "lianli";
        drawer.mode = m.mode;
        drawer.custom = null;
        const matched = groupColors();
        if (matched) drawer.colors = matched;
        renderDrawer();
      }, lianliUnavailable(m), "Lian Li", `lianli:${m.mode}`)
    ));
  }
  tiles.replaceChildren(...items);
}

/// Why an L-Connect effect can't be picked for what the panel is set to, if it can't.
function lianliUnavailable(m) {
  if (drawer.laneMode) return m.lane ? null : "Runs on the whole Strimer only";
  if (!m.whole && !m.side) return "Runs on a single Strimer lane only";
  if (drawer.side !== "both" && !m.side) return "Only runs on both rings together";
  return null;
}

const laneName = (n) => String(n).padStart(2, "0");
const RAINBOW_KINDS = ["rainbow", "rainbow_wave", "color_cycle", "aurora"];

/// A CSS background that hints at what a lane shows.
function laneLook(effect, color) {
  if (!effect) return rgbToHex(color || [0, 0, 0]);
  const rainbow = RAINBOW_KINDS.includes(effect.kind) || (effect.kind === "lianli" && /Rainbow/.test(effect.mode || ""));
  if (rainbow) return "linear-gradient(90deg,#ff0040,#ffb000,#40ff40,#00c8ff,#8040ff,#ff0040)";
  const colors = (effect.colors || []).map(rgbToHex);
  if (!colors.length) return rgbToHex(color || [128, 0, 255]);
  return colors.length === 1 ? colors[0] : `linear-gradient(90deg,${colors.join(",")})`;
}

/// The Strimer picture: one bar per lane, click to pick which lanes the effect goes to.
function renderLanes() {
  const box = $("#d-lanes");
  const total = laneCount();
  if (!total) {
    drawer.laneMode = false;
    drawer.picked = [];
  }
  box.hidden = !total;
  if (!total) return box.replaceChildren();
  const l = targetLights()[0];
  const separate = !!(l.lane_effects && l.lane_effects.length);
  const effectOf = (n) => (separate ? l.lane_effects[n - 1] : l.effect);
  const fixUnavailable = () => {
    if (drawer.kind === "lianli" && lianliUnavailable(lianliInfo(drawer.mode) || {})) {
      drawer.kind = "static";
      drawer.mode = null;
      drawer.category = "basic";
    }
  };
  const mode = segmented([["whole", "Whole"], ["lanes", "Lanes"]], drawer.laneMode ? "lanes" : "whole", (v) => {
    drawer.laneMode = v === "lanes";
    drawer.picked = drawer.laneMode ? [1] : [];
    loadIntoDrawer(drawer.laneMode ? effectOf(1) : l.effect, l.color);
    fixUnavailable();
    renderDrawer();
  });
  const rows = Array.from({ length: total }, (_, i) => {
    const n = i + 1;
    const on = drawer.laneMode && drawer.picked.includes(n);
    const effect = effectOf(n);
    const row = el("button", { class: "lane" + (on ? " on" : ""), title: drawer.laneMode ? "Click to select or deselect" : "Choose Lanes to set lanes separately" }, [
      el("span", { class: "lane-num" }, laneName(n)),
      el("span", { class: "lane-bar", style: `background:${laneLook(effect, l.color)}` }),
      el("span", { class: "lane-name muted small" }, effect ? kindLabelOf(effect) : "Color"),
    ]);
    row.addEventListener("click", () => {
      if (!drawer.laneMode) {
        drawer.laneMode = true;
        drawer.picked = [];
      }
      if (!drawer.picked.length) {
        loadIntoDrawer(effectOf(n), l.color);
        fixUnavailable();
      }
      drawer.picked = on ? drawer.picked.filter((x) => x !== n) : [...drawer.picked, n].sort((a, b) => a - b);
      renderDrawer();
    });
    return row;
  });
  const quick = el("div", { class: "lane-quick" }, [
    el("button", { class: "link", onclick: () => { if (!drawer.laneMode) { drawer.laneMode = true; loadIntoDrawer(effectOf(1), l.color); fixUnavailable(); } drawer.picked = rows.map((_, i) => i + 1); renderDrawer(); } }, "Select all"),
    el("button", { class: "link", onclick: () => { drawer.picked = []; renderDrawer(); } }, "Clear"),
  ]);
  box.replaceChildren(
    el("div", { class: "lane-head" }, [el("span", { class: "fx-label" }, "Strimer"), mode, drawer.laneMode ? quick : null].filter(Boolean)),
    el("div", { class: "strimer" + (drawer.laneMode ? "" : " whole") }, rows)
  );
}

/// How many Strimer lanes the panel's device has, when it is a single Strimer.
function laneCount() {
  const t = drawer.target;
  if (!t || t.type !== "dev") return 0;
  const l = targetLights()[0];
  return l ? l.lanes || 0 : 0;
}

function hasSides() {
  return targetLights().some((l) => l.sides);
}

let drawerTimer = null;
function savePresets(list) {
  PRESETS = list;
  invoke("set_color_presets", { presets: list }).catch((e) => toast(String(e), true));
}

function activeColor() {
  return Math.min(drawer.activeColor || 0, drawer.colors.length - 1);
}

function useColor(hex, index) {
  drawer.colors[index] = hex;
  drawer.activeColor = index;
  renderDrawer();
}

/// First click on a color box selects it (presets then replace it); a click on the selected box opens the picker.
function selectableColors(row) {
  row.querySelectorAll(".fx-color").forEach((wrap, i) => {
    const box = wrap.querySelector(".swatch");
    wrap.classList.toggle("active", i === activeColor());
    box.addEventListener("click", (e) => {
      if (i === activeColor()) return;
      e.preventDefault();
      drawer.activeColor = i;
      row.querySelectorAll(".fx-color").forEach((w, j) => w.classList.toggle("active", j === i));
    });
    wrap.addEventListener("dragover", (e) => {
      e.preventDefault();
      wrap.classList.add("drop");
    });
    wrap.addEventListener("dragleave", () => wrap.classList.remove("drop"));
    wrap.addEventListener("drop", (e) => {
      e.preventDefault();
      const hex = e.dataTransfer.getData("text/plain");
      if (/^#[0-9a-f]{6}$/i.test(hex)) useColor(hex, i);
    });
  });
  return row;
}

function presetRow() {
  const row = el("div", { class: "presets" });
  if (!editingPresets) {
    for (const hex of PRESETS) {
      const p = el("button", { class: "preset", title: "Click to use for the selected color, or drag onto a color", draggable: "true" });
      p.style.background = hex;
      p.addEventListener("click", () => useColor(hex, activeColor()));
      p.addEventListener("dragstart", (e) => {
        e.dataTransfer.setData("text/plain", hex);
        e.dataTransfer.effectAllowed = "copy";
      });
      row.append(p);
    }
    row.append(el("button", { class: "btn mini ghost", title: "Change these quick colors", onclick: () => { editingPresets = true; renderDrawer(); } }, "Edit"));
    return row;
  }
  const list = PRESETS.slice();
  list.forEach((hex, i) => {
    const input = el("input", { type: "color", value: hex });
    input.addEventListener("change", () => { list[i] = input.value; savePresets(list.slice()); });
    const box = el("label", { class: "preset editable", title: "Pick a color" }, input);
    box.style.background = hex;
    input.addEventListener("input", () => (box.style.background = input.value));
    const wrap = el("div", { class: "fx-color" }, box);
    if (list.length > 1) {
      wrap.append(el("button", { class: "remove", title: "Remove", onclick: () => { list.splice(i, 1); savePresets(list); renderDrawer(); } }, "×"));
    }
    row.append(wrap);
  });
  if (list.length < 12) {
    row.append(el("button", { class: "btn mini", title: "Add the last color above", onclick: () => { list.push(drawer.colors[drawer.colors.length - 1] || "#ffffff"); savePresets(list); renderDrawer(); } }, "+"));
  }
  row.append(
    el("button", { class: "btn mini ghost", title: "Use the colors above as the quick colors", onclick: () => { savePresets(drawer.colors.slice()); renderDrawer(); } }, "Save current"),
    el("button", { class: "btn mini ghost", title: "Back to the built-in colors", onclick: () => { savePresets([]); PRESETS = DEFAULT_PRESETS.slice(); renderDrawer(); } }, "Reset"),
    el("button", { class: "btn mini", onclick: () => { editingPresets = false; renderDrawer(); } }, "Done"),
  );
  return row;
}

function oledColorsRow(max) {
  const saved = Number(localStorage.getItem("rgbable.oledColors")) || 4;
  const count = el("select", { title: "How many colors to take" },
    Array.from({ length: max }, (_, i) => el("option", { value: i + 1 }, `${i + 1} color${i ? "s" : ""}`)));
  count.value = String(Math.min(saved, max));
  count.addEventListener("change", () => localStorage.setItem("rgbable.oledColors", count.value));
  const button = el("button", { class: "btn mini", title: "Take the main colors from what's on the OLED" }, "Colors from OLED");
  button.addEventListener("click", async () => {
    button.disabled = true;
    button.textContent = "Reading the video…";
    try {
      drawer.colors = await invoke("oled_palette", { file: null, count: Number(count.value) });
      renderDrawer();
    } catch (e) {
      toast(String(e), true);
      button.disabled = false;
      button.textContent = "Colors from OLED";
    }
  });
  return el("div", { class: "oled-colors" }, [button, count]);
}

function renderDrawer() {
  if (!hasSides()) drawer.side = "both";
  const keyboard = targetLights().some((l) => l.kind === "keyboard");
  const tabs = keyboard ? [CATEGORIES.find((c) => c.id === "keyboard"), ...CATEGORIES.filter((c) => c.id !== "keyboard")] : CATEGORIES;
  $("#d-tabs").replaceChildren(
    ...tabs.map((c) =>
      el("button", { class: drawer.category === c.id ? "on" : "", onclick: () => { drawer.category = c.id; renderDrawer(); } }, c.label)
    )
  );
  renderTiles();
  const ring = $("#d-ring");
  ring.hidden = !hasSides();
  ring.replaceChildren(
    el("span", { class: "fx-label" }, "SL Flex rings"),
    segmented([["both", "Both"], ["inner", "Inner"], ["outer", "Outer"]], drawer.side, (v) => {
      drawer.side = v;
      if (drawer.kind === "lianli" && v !== "both" && !(lianliInfo(drawer.mode) || {}).side) {
        drawer.kind = "static";
        drawer.mode = null;
        drawer.category = "basic";
      }
      renderDrawer();
    })
  );

  renderLanes();

  const c = drawerControls();
  drawer.colors = drawer.colors.slice(0, Math.max(1, c.colors));
  const settings = $("#d-settings");
  settings.replaceChildren();
  if (c.colors > 0) {
    settings.append(el("div", { class: "setting" }, [
      el("span", { class: "fx-label" }, "Colors"),
      selectableColors(colorRow(drawer.colors, c.colors, (structural) => (structural ? renderDrawer() : schedulePreview()))),
    ]));
    settings.append(el("div", { class: "setting" }, [el("span", { class: "fx-label" }, ""), presetRow()]));
    settings.append(el("div", { class: "setting" }, [el("span", { class: "fx-label" }, ""), oledColorsRow(c.colors)]));
  }
  if (c.speed) {
    const speed = el("input", { type: "range", min: 1, max: 5, value: drawer.speed });
    speed.addEventListener("input", () => { drawer.speed = Number(speed.value); schedulePreview(); });
    settings.append(el("label", { class: "setting" }, [el("span", { class: "fx-label" }, "Speed"), speed]));
  }
  const bright = el("input", { type: "range", min: 5, max: 100, step: 5, value: drawer.brightness });
  const brightVal = el("span", { class: "muted small" }, drawer.brightness + "%");
  bright.addEventListener("input", () => {
    drawer.brightness = Number(bright.value);
    brightVal.textContent = bright.value + "%";
    schedulePreview();
    liveBrightness();
  });
  settings.append(el("label", { class: "setting" }, [el("span", { class: "fx-label" }, "Brightness"), bright, brightVal]));
  if (c.directions.length) {
    const dir = el("select", {}, c.directions.map((d) => el("option", { value: d }, DIRECTIONS[d] || d)));
    dir.value = c.directions.includes(drawer.direction) ? drawer.direction : c.directions[0];
    dir.addEventListener("change", () => { drawer.direction = dir.value; schedulePreview(); });
    settings.append(el("label", { class: "setting" }, [el("span", { class: "fx-label" }, "Direction"), dir]));
  }
  if (drawer.kind === "drizzle" || drawer.kind === "drizzle_over") {
    // Drizzle on color is Drizzle with a lit background behind the drops
    const on = drawer.kind === "drizzle_over";
    const box = el("input", { type: "checkbox" });
    box.checked = on;
    box.addEventListener("change", () => {
      drawer.kind = box.checked ? "drizzle_over" : "drizzle";
      drawer.background = box.checked ? drawer.background || "#ffffff" : null;
      drawer.trail = null;
      renderDrawer();
    });
    const pick = el("input", { type: "color", class: "bg-color", value: drawer.background || "#ffffff", title: "Background color" });
    pick.hidden = !on;
    pick.addEventListener("input", () => {
      drawer.background = pick.value;
      schedulePreview();
    });
    settings.append(el("label", { class: "setting check" }, [el("span", { class: "fx-label" }, "Background"), box, "Light the lanes behind the drops", pick]));
  }
  if (c.trail) {
    const value = drawer.trail || c.trail.default;
    const trail = el("input", { type: "range", min: c.trail.min, max: 12, value });
    const shown = (v) => (v === 0 ? "Lian Li's" : `${v} LEDs`);
    const trailVal = el("span", { class: "muted small" }, shown(value));
    trail.addEventListener("input", () => {
      const v = Number(trail.value);
      drawer.trail = v === 0 ? null : v;
      trailVal.textContent = shown(v);
      schedulePreview();
    });
    settings.append(el("label", { class: "setting" }, [el("span", { class: "fx-label" }, "Trail"), trail, trailVal]));
  }
  if (c.reverse) {
    const rev = el("input", { type: "checkbox" });
    rev.checked = drawer.reverse;
    rev.addEventListener("change", () => { drawer.reverse = rev.checked; schedulePreview(); });
    settings.append(el("label", { class: "setting check" }, [el("span", { class: "fx-label" }, ""), rev, "Reverse direction"]));
  }

  const notes = [];
  if (c.hint && drawer.kind === "lianli") notes.push(c.hint);
  if (drawer.laneMode) notes.push("Only the selected lanes change, and the panel stays open for the next ones. Whole puts one effect back on the entire Strimer.");
  if (drawer.side !== "both") notes.push(`Only the ${drawer.side} ring of SL Flex fans changes; other devices get the whole effect.`);
  if (drawer.target && drawer.target.type === "all") notes.push("Devices with Include in All Devices turned off (on the Devices page) are left alone.");
  $("#d-note").textContent = notes.join(" ");
  const picked = drawer.picked.length;
  $("#d-apply").textContent = !drawer.laneMode ? "Apply" : picked === 1 ? `Apply to lane ${laneName(drawer.picked[0])}` : `Apply to ${picked} lanes`;
  $("#d-apply").disabled = drawer.laneMode && !picked;
  $("#d-cancel").textContent = drawer.laneMode ? "Done" : "Cancel";
  $("#d-effect-name").textContent = drawer.kind === "lianli" ? modeName(drawer.mode || "") : isCustom(drawer.custom) && (drawer.kind === "custom" || drawer.kind === "script") ? drawer.custom.name : kindInfo(drawer.kind).label;
  const iconId = iconIdOf({ kind: drawer.kind, mode: drawer.mode });
  const head = $("#d-effect-icon");
  head.replaceChildren(...[effectIcon(iconId, head)].filter(Boolean));
  head.hidden = !head.childElementCount;
  $("#d-effect-about").textContent = drawer.kind === "lianli" ? "Lian Li's own effect" : (kindInfo(drawer.kind)?.hint || "");
  schedulePreview();
}

function schedulePreview() {
  clearTimeout(drawerTimer);
  drawerTimer = setTimeout(() => drawerPreview.load(drawerEffect()), 120);
}

$("#d-close").addEventListener("click", closeDrawer);
$("#d-cancel").addEventListener("click", closeDrawer);
closeOnBackdrop($("#drawer-bg"), closeDrawer);
/// Sends the panel's effect to the lights as it is, without going dark first or closing.
async function sendEffect(effect, quiet, note) {
  const t = drawer.target;
  if (t.type === "dev" && drawer.laneMode) return call("set_lane_effects", { id: t.id, lanes: drawer.picked.slice(), effect }, note);
  if (t.type === "dev") return call("set_effect", { id: t.id, effect, quiet }, note);
  if (t.type === "group") return call("set_group_effect", { group: t.id, effect, quiet }, note);
  return call("set_all", { effect, includeOpenrgb: $("#d-openrgb").checked, quiet }, note);
}

// Brightness changes show on the lights while you drag, with no blackout in between.
let liveTimer = null;
function liveBrightness() {
  clearTimeout(liveTimer);
  liveTimer = setTimeout(async () => {
    if (!drawer.open || (drawer.laneMode && !drawer.picked.length)) return;
    const effect = drawerEffect();
    try {
      await sendEffect(effect, true);
      drawer.live = JSON.stringify(effect);
    } catch (e) {}
  }, 250);
}

$("#d-apply").addEventListener("click", async () => {
  const effect = drawerEffect();
  const t = drawer.target;
  // already on the lights from dragging the brightness
  if (drawer.live === JSON.stringify(effect) && !drawer.laneMode) {
    closeDrawer();
    return rerender();
  }
  const label = $("#d-effect-name").textContent;
  const button = $("#d-apply");
  button.disabled = true;
  try {
    if (t.type === "dev" && drawer.laneMode) {
      const lanes = drawer.picked.slice();
      const where = lanes.length === 1 ? `lane ${laneName(lanes[0])}` : `lanes ${lanes.map(laneName).join(", ")}`;
      await call("set_lane_effects", { id: t.id, lanes, effect }, `${label} applied to ${where}`);
      await refresh();
      if (drawer.open) renderDrawer();
      return;
    }
    if (t.type === "dev") await call("set_effect", { id: t.id, effect }, `${label} applied to ${targetName()}`);
    else if (t.type === "group") await call("set_group_effect", { group: t.id, effect }, `${label} applied to ${targetName()}`);
    else await call("set_all", { effect, includeOpenrgb: $("#d-openrgb").checked }, `${label} applied to all devices`);
    closeDrawer();
  } catch (e) {
  } finally {
    button.disabled = false;
    rerender();
  }
});

document.addEventListener("effects-changed", () => {
  if (drawer.open) renderDrawer();
});
