// Timing page (from the All Devices card): every device in the order its effect starts, top
// first, with its timing, speed, direction and whether moving effects run across its fans.
// Timing is one of:
//   delays    start times: each device runs its own loop, started a set time after the
//             top one; all at 0 is every device together
//   flow      the devices form one chain: a meteor or wave travels through each fan and on into
//             the next device, and effects that can't travel (breathing, a color) take their
//             turn instead. The whole chain runs at one speed so it stays in step.
// The order is saved, so it stays put even when every delay is 0.

const seq = { group: "all", items: [], dirty: false, step: 300, auto: false, mode: "delays", speed: 3, key: "" };

const isAnimated = (l) => [l.effect, l.outer_effect].some((e) => e && e.kind !== "static");
// Fill, Scanner and Wave fall apart when each device plays them at its own time, so they
// always flow through (the app puts the devices in a chain when one is picked). Lian Li's
// Render only works on each device on its own, so it stays out of a chain.
const kindsOf = (l) => [l.effect, l.outer_effect].filter(Boolean).map((e) => e.kind);
const noStartTime = (l) => kindsOf(l).some((k) => ["fill", "scanner", "wave"].includes(k));
const noChain = (l) => [l.effect, l.outer_effect].some((e) => e && e.kind === "lianli" && e.mode === "Render");
const flowOnly = () => seq.items.some((i) => i.fills && i.animated);
const multiZone = (l) => /fans$/.test(l.kind) || l.kind === "Strimer" || (l.zones && l.zones.length > 1);
const partial = (span) => span && span.len < 1000;

const SPEEDS = [[1, "Slowest"], [2, "Slow"], [3, "Normal"], [4, "Fast"], [5, "Fastest"]];

function seqLights(o) {
  const lights = o.lights.filter((l) => !l.hidden && (seq.group === "all" || l.group === seq.group));
  const order = o.sequence_order || [];
  const place = (id) => {
    const n = order.indexOf(id);
    return n < 0 ? Infinity : n;
  };
  return lights
    .map((l) => ({
      id: l.id,
      name: l.name,
      sub: `${l.kind === "header" ? "ARGB header" : l.kind} · ${effectSummary(l)}`,
      color: l.color ? rgbToHex(l.color) : "#444",
      animated: isAnimated(l),
      fills: noStartTime(l),
      solo: noChain(l),
      delay: noStartTime(l) ? 0 : l.delay_ms || 0,
      reversed: [l.effect, l.outer_effect].some((e) => e && e.reverse && e.kind !== "static"),
      speed: [l.effect, l.outer_effect].find((e) => e && e.kind !== "static")?.speed || 3,
      across: !!l.span && l.span.len >= 1000,
      slot: partial(l.span) ? l.span.start : partial(l.turn) ? l.turn.start : null,
      flow: partial(l.span),
      turns: partial(l.turn),
      chained: partial(l.span) || partial(l.turn),
      multi: multiZone(l),
      off: !!l.off,
      light: l,
    }))
    .sort((a, b) =>
      (place(a.id) === Infinity && place(b.id) === Infinity ? 0 : place(a.id) - place(b.id)) ||
      b.animated - a.animated ||
      (a.slot ?? 0) - (b.slot ?? 0) ||
      a.delay - b.delay ||
      a.name.localeCompare(b.name)
    );
}

function renderSequence(o, force) {
  const key = JSON.stringify([o.lights.map((l) => [l.id, l.name, l.delay_ms, l.span, l.turn, l.effect, l.outer_effect, l.group, l.hidden, l.off]), o.groups, seq.group, o.sequence_order]);
  if (!force && (seq.dirty || key === seq.key || document.querySelector(".seq-row.dragging, .seq-marker.dragging"))) return;
  seq.key = key;
  seq.items = seqLights(o);
  seq.mode = seq.items.some((i) => i.flow || i.turns) || flowOnly() ? "flow" : "delays";
  // in a chain, a moving device without a place in it was left out; otherwise all join
  if (seq.mode === "delays") for (const i of seq.items) i.chained = true;
  seq.speed = o.chain_speed || chainSpeed();
  seq.dirty = false;
  const pick = $("#seq-group");
  pick.replaceChildren(
    el("option", { value: "all" }, "All devices"),
    ...o.groups.map((g) => el("option", { value: g.id }, g.name))
  );
  pick.value = o.groups.some((g) => g.id === seq.group) ? seq.group : "all";
  drawSequence();
}

function spaceEvenly() {
  if (seq.mode !== "delays") return;
  let n = 0;
  for (const item of seq.items) item.delay = item.animated && !item.fills ? n++ * seq.step : 0;
}

function changed() {
  seq.dirty = true;
  drawSequence();
}

/// The speed most moving devices run at, which a chain starts from.
function chainSpeed() {
  const counts = [0, 0, 0, 0, 0, 0];
  for (const i of seq.items) if (i.animated && i.chained && !i.solo) counts[i.speed]++;
  const top = counts.indexOf(Math.max(...counts));
  return top > 0 ? top : 3;
}

/// Equal slots in list order for the moving devices in a chain: each device's stretch of
/// the strip, and its turn when its effect can't travel.
function slots() {
  const moving = seq.items.filter((i) => i.animated && i.chained && !i.solo);
  const result = new Map();
  if (seq.mode === "delays") return result;
  moving.forEach((item, n) => {
    const start = Math.round((n * 1000) / moving.length);
    const end = Math.round(((n + 1) * 1000) / moving.length);
    result.set(item.id, { start, len: end - start });
  });
  return result;
}

const SNAP_MS = 50;

/// Drag a dot along the timeline to set that device's delay.
function draggableMarker(marker, track, item, range, input) {
  marker.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    e.stopPropagation();
    marker.setPointerCapture(e.pointerId);
    marker.classList.add("dragging");
    const move = (ev) => {
      const box = track.getBoundingClientRect();
      const x = Math.max(0, Math.min(1, (ev.clientX - box.left) / box.width));
      item.delay = Math.round((x * range) / SNAP_MS) * SNAP_MS;
      marker.style.left = `${(item.delay / range) * 100}%`;
      input.value = item.delay;
      seq.dirty = true;
      $("#seq-save").disabled = false;
      $("#seq-discard").hidden = false;
    };
    const up = () => {
      marker.classList.remove("dragging");
      marker.removeEventListener("pointermove", move);
      marker.removeEventListener("pointerup", up);
      changed();
    };
    marker.addEventListener("pointermove", move);
    marker.addEventListener("pointerup", up);
  });
}

function drawSequence() {
  const list = $("#seq-list");
  const range = Math.max(3000, ...seq.items.map((i) => i.delay + 1000));
  const parts = slots();
  $("#page-sequence").dataset.mode = seq.mode;
  document.querySelectorAll("#seq-mode button").forEach((b) => {
    b.classList.toggle("on", b.dataset.mode === seq.mode);
    const locked = b.dataset.mode === "delays" && flowOnly();
    b.disabled = locked;
    b.title = locked ? "Fill, Scanner and Wave only flow through the devices" : "";
  });
  $("#seq-mode-hint").textContent = {
    delays: "Each device loops on its own, starting this long after the top one. All at 0 is every device together; drag a dot or type a delay to start one later. Delays longer than an effect's loop wrap around.",
    flow: "The devices form one chain in this order: a meteor or wave runs through each fan of the first device, then on into the next. Effects that can't travel (breathing, a plain color) take their turn instead. The whole chain runs at one speed so it stays in step. Use a device's chain button to leave it out: it then plays its own effect.",
  }[seq.mode];
  $("#seq-chain-speed").value = String(seq.speed);
  $("#seq-save").disabled = !seq.dirty;
  $("#seq-discard").hidden = !seq.dirty;
  if (!seq.items.length) {
    list.replaceChildren(el("div", { class: "empty" }, "No devices here yet."));
    return;
  }
  let dragged = null;
  list.replaceChildren(...seq.items.map((item, index) => {
    const input = el("input", { type: "number", class: "text num", min: 0, max: 10000, step: 50, value: item.delay });
    input.disabled = !item.animated || item.fills || seq.mode !== "delays";
    if (item.fills) {
      input.value = 0;
      input.title = "This effect plays together or flows through the devices: with start times each device would play it on its own";
    }
    input.addEventListener("change", () => {
      item.delay = Math.max(0, Math.min(10000, Math.round(Number(input.value) || 0)));
      changed();
    });

    const reverse = el("button", { class: "icon-btn switchable" + (item.reversed ? " on" : ""), title: item.reversed ? "Reversed: click for the normal direction" : "Reverse the direction" }, icon("reverse"));
    reverse.disabled = !item.animated;
    reverse.addEventListener("click", async (e) => {
      e.stopPropagation();
      await call("set_reverse", { id: item.id, reverse: !item.reversed }, item.reversed ? `${item.name}: normal direction` : `${item.name}: reversed`);
      item.reversed = !item.reversed;
      drawSequence();
    });

    const speed = el("select", { class: "seq-speed", title: "Effect speed" },
      SPEEDS.map(([value, label]) => el("option", { value: String(value) }, label)));
    speed.value = String(item.speed);
    speed.disabled = !item.animated;
    speed.addEventListener("click", (e) => e.stopPropagation());
    speed.addEventListener("change", async () => {
      const value = Number(speed.value);
      await call("set_speed", { id: item.id, speed: value }, `${item.name}: ${SPEEDS[value - 1][1].toLowerCase()}`);
      item.speed = value;
    });

    const flowing = seq.mode === "flow" && item.chained && item.animated && !item.solo;
    const chain = el("button", {
      class: "icon-btn switchable flow-only" + (item.animated && item.chained ? " on" : ""),
      title: item.chained ? "In the chain: click to leave it out, so it plays its own effect" : "Left out of the chain: click to put it back in",
    }, icon(item.animated && !item.chained ? "unchain" : "chain"));
    chain.disabled = !item.animated || item.solo;
    if (item.solo) {
      chain.classList.remove("on");
      chain.replaceChildren(icon("unchain"));
      chain.title = "Render plays on each device on its own: through a chain it falls apart";
    }
    chain.addEventListener("click", (e) => {
      e.stopPropagation();
      item.chained = !item.chained;
      changed();
    });
    const across = el("button", {
      class: "icon-btn switchable" + (item.across || flowing ? " on" : ""),
      title: flowing ? "Flowing through the devices" : item.across ? "Runs across all its fans: click to run on each fan" : "Run moving effects across all its fans instead of on each one",
    }, icon("across"));
    across.disabled = !item.animated || !item.multi || flowing;
    across.addEventListener("click", (e) => {
      e.stopPropagation();
      item.across = !item.across;
      changed();
    });

    const track = el("div", { class: "seq-track" });
    const part = parts.get(item.id);
    if (part) {
      const what = seq.mode === "flow" ? "Its part of the strip" : "Its turn";
      const segment = el("div", { class: "seq-segment", title: `${what}: ${part.start / 10}–${(part.start + part.len) / 10}%` });
      segment.style.left = `${part.start / 10}%`;
      segment.style.width = `${part.len / 10}%`;
      segment.style.background = item.color;
      track.append(segment);
    } else {
      const movable = item.animated && !item.fills;
      const marker = el("div", { class: "seq-marker" + (movable ? " movable" : ""), title: movable ? "Drag to set the delay" : item.fills ? "This effect starts with the top device" : "" });
      marker.style.left = `${(item.delay / range) * 100}%`;
      marker.style.background = item.color;
      marker.style.boxShadow = `0 0 10px ${item.color}`;
      if (movable) draggableMarker(marker, track, item, range, input);
      track.append(marker);
    }

    const unchained = seq.mode === "flow" && item.animated && (!item.chained || item.solo);
    const row = el("div", { class: "seq-row" + (item.animated ? "" : " still") + (item.off ? " is-off" : "") + (unchained ? " unchained" : ""), draggable: "true" }, [
      el("span", { class: "seq-handle", title: "Drag to change the order" }, "⋮⋮"),
      el("span", { class: "seq-order" }, String(index + 1)),
      el("div", { class: "row-text" }, [
        el("div", { class: "row-name" }, item.name),
        el("div", { class: "row-sub" }, item.off ? "Off" : unchained ? "Left out of the chain: plays its own effect" : item.animated ? item.sub : "Plain color, nothing to move"),
      ]),
      seq.mode === "flow" ? el("div", { class: "seq-spacer" }) : track,
      el("label", { class: "seq-delay", title: "Start delay" }, [input, el("span", { class: "muted small" }, "ms")]),
      speed,
      chain,
      across,
      reverse,
    ]);
    row.addEventListener("dragstart", (e) => {
      if (e.target.closest(".seq-track")) return e.preventDefault();
      dragged = index;
      row.classList.add("dragging");
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", item.id);
    });
    row.addEventListener("dragend", () => row.classList.remove("dragging"));
    row.addEventListener("dragover", (e) => {
      e.preventDefault();
      row.classList.add("drop");
    });
    row.addEventListener("dragleave", () => row.classList.remove("drop"));
    row.addEventListener("drop", (e) => {
      e.preventDefault();
      if (dragged === null || dragged === index) return drawSequence();
      const [moved] = seq.items.splice(dragged, 1);
      seq.items.splice(index, 0, moved);
      if (seq.auto) spaceEvenly();
      changed();
    });
    return row;
  }));
}

/// Flashes each row when its effect would start (or as the effect reaches it), to check
/// the order before saving. Pressing it again starts over rather than piling up.
let previewTimers = [];
function previewSequence() {
  previewTimers.forEach(clearTimeout);
  document.querySelectorAll(".seq-row.flash").forEach((row) => row.classList.remove("flash"));
  const moving = seq.items.filter((i) => i.animated);
  previewTimers = [...document.querySelectorAll(".seq-row")].flatMap((row, i) => {
    const item = seq.items[i];
    if (!item || !item.animated) return [];
    const at = seq.mode === "delays" ? item.delay : moving.indexOf(item) * 400;
    return [setTimeout(() => {
      row.classList.remove("flash");
      void row.offsetWidth;
      row.classList.add("flash");
    }, at)];
  });
}

$("#seq-group").addEventListener("change", (e) => {
  const next = e.target.value;
  const show = () => {
    seq.group = next;
    if (last) renderSequence(last, true);
  };
  if (!seq.dirty) return show();
  e.target.value = seq.group;
  openDialog("Unsaved changes", el("p", { class: "muted small" }, "Save the changes on this page before showing other devices?"), [
    el("button", { class: "btn", onclick: () => { closeDialog(); show(); } }, "Discard"),
    el("button", { class: "btn primary", onclick: async () => { closeDialog(); await saveSequence(); show(); } }, "Save"),
  ]);
});
$("#seq-mode").addEventListener("click", (e) => {
  const mode = e.target.dataset.mode;
  if (!mode || mode === seq.mode || (mode === "delays" && flowOnly())) return;
  seq.mode = mode;
  if (mode === "flow") for (const item of seq.items) item.chained = true;
  changed();
});
$("#seq-step").addEventListener("change", (e) => {
  seq.step = Math.max(0, Math.min(5000, Number(e.target.value) || 0));
  if (seq.auto) {
    spaceEvenly();
    changed();
  }
});
$("#seq-auto").addEventListener("change", (e) => {
  seq.auto = e.target.checked;
  if (seq.auto) {
    spaceEvenly();
    changed();
  }
});
$("#seq-even").addEventListener("click", () => {
  spaceEvenly();
  changed();
});
$("#seq-reverse").addEventListener("click", () => {
  seq.items.reverse();
  if (seq.auto) spaceEvenly();
  changed();
});
$("#seq-reset").addEventListener("click", () => {
  for (const item of seq.items) item.delay = 0;
  changed();
});
$("#seq-preview").addEventListener("click", previewSequence);
$("#seq-defaults").addEventListener("click", () => {
  openDialog("Reset timing", el("p", { class: "muted small" }, "Put every device shown here back to no delay, normal speed, normal direction and effects on each fan, with all of them in the chain? The order stays as it is."), [
    el("button", { class: "btn", onclick: closeDialog }, "Cancel"),
    el("button", { class: "btn primary", onclick: async () => {
      closeDialog();
      for (const item of seq.items) {
        if (item.animated && item.speed !== 3) await call("set_speed", { id: item.id, speed: 3 });
        if (item.animated && item.reversed) await call("set_reverse", { id: item.id, reverse: false });
        item.speed = 3;
        item.reversed = false;
        item.delay = 0;
        item.across = false;
        item.chained = true;
      }
      seq.speed = 3;
      await saveSequence();
      if (last) renderSequence(last, true);
    } }, "Reset"),
  ]);
});
$("#seq-discard").addEventListener("click", () => last && renderSequence(last, true));

async function saveSequence() {
  const parts = slots();
  const entries = seq.items.map((i) => {
    const part = parts.get(i.id) || null;
    return {
      id: i.id,
      // kept in a chain too, for when the device plays on its own again
      delay_ms: i.delay,
      span: seq.mode === "flow" && part ? part : i.across ? { start: 0, len: 1000 } : null,
      turn: seq.mode === "flow" ? part : null,
    };
  });
  // a chain runs at its one speed, or the devices drift apart; each device keeps its own
  // speed for when it's out of the chain
  await call("set_sequence", { entries, chainSpeed: seq.mode === "flow" ? seq.speed : null }, "Saved");
  seq.dirty = false;
  await refresh();
}
$("#seq-save").addEventListener("click", async () => {
  await saveSequence();
  if (last) renderSequence(last, true);
});

document.querySelectorAll("#dev-tabs button").forEach((b) =>
  b.addEventListener("click", () => {
    if (b.dataset.tab === $("#page-devices").dataset.tab) return;
    leaveTiming(() => setDevicesTab(b.dataset.tab));
  }));

/// Runs `go` once unsaved timing is saved or discarded, asking which first.
function leaveTiming(go) {
  const onTiming = $("#page-devices").classList.contains("active") && $("#page-devices").dataset.tab === "timing";
  if (!onTiming || !seq.dirty) return go();
  openDialog(
    "Save the timing?",
    el("p", { class: "muted small" }, "You changed the order or start times, but they aren't saved yet."),
    [
      el("button", { class: "btn", onclick: () => {
        closeDialog();
        if (last) renderSequence(last, true);
        go();
      } }, "Discard"),
      el("button", { class: "btn primary", onclick: async () => {
        closeDialog();
        await saveSequence();
        go();
      } }, "Save"),
    ],
  );
}

// leaving the Devices page from the sidebar with unsaved timing asks first
document.addEventListener(
  "click",
  (e) => {
    const nav = e.target.closest(".nav");
    if (!nav || nav.dataset.page === "devices" || !seq.dirty) return;
    if (!($("#page-devices").classList.contains("active") && $("#page-devices").dataset.tab === "timing")) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    leaveTiming(() => showPage(nav.dataset.page));
  },
  true,
);

$("#seq-chain-speed").replaceChildren(...SPEEDS.map(([value, label]) => el("option", { value: String(value) }, label)));
$("#seq-chain-speed").addEventListener("change", (e) => {
  seq.speed = Number(e.target.value);
  changed();
});
