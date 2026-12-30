// Side elevation of an assembly. Geometry influences proportions, not fit.
// Neither Haas tool numbers nor a receipt identify a part or its stickout.
const ns = "http://www.w3.org/2000/svg";
let serial = 0;

function node(parent, tag, attributes = {}) {
  const element = document.createElementNS(ns, tag);
  for (const [name, value] of Object.entries(attributes))
    element.setAttribute(name, String(value));
  parent.append(element);
  return element;
}

export function role(kind) {
  if (["vise", "jaw", "plate", "fixture"].includes(kind)) return "fixture";
  if (["holder", "collet", "extension"].includes(kind)) return "holder";
  if (
    [
      "drill",
      "spot_drill",
      "end_mill",
      "face_mill",
      "chamfer_mill",
      "thread_mill",
      "tap",
      "reamer",
      "insert",
      "assembly",
    ].includes(kind)
  )
    return "cutter";
  return null;
}

// A piece can be accounted for before its tool number is known. Keep
// numbered positions first so a slot's index still identifies the same piece.
export function positions(item) {
  return [
    ...item.mounts,
    ...(item.unslotted ?? []).map((machine_id) => ({ machine_id, slot: null })),
  ];
}

export function canObserve(item) {
  const s = item.stock;
  return (
    !s.details.serial || (!s.available && !s.broken && !positions(item).length)
  );
}

// Telemetry has no authority over physical inventory. Union the two sources
// by tool number, keeping manual placements visible through outages.
export function slotsFor(machine, items) {
  const slots = new Map();
  const fixture = [];
  const pending = [];
  for (const tool of machine.tools ?? [])
    slots.set(tool.slot, { slot: tool.slot, report: tool });
  for (const item of items) {
    if (item.unslotted?.includes(machine.id)) pending.push(item);
    for (const placement of item.mounts) {
      if (placement.machine_id !== machine.id) continue;
      const key = role(item.product.kind);
      if (key === "fixture") {
        fixture.push({ item, slot: placement.slot });
        continue;
      }
      const slot = slots.get(placement.slot) ?? { slot: placement.slot };
      slot[key] = item;
      const before = placement.paired_type;
      const now = slot.report?.tool_type;
      if (
        (!slot.report && machine.table_complete) ||
        (key === "cutter" && before && now && before !== now)
      ) {
        slot.review = true;
        if (before && now) slot.was = before;
      }
      slots.set(slot.slot, slot);
    }
  }
  return {
    slots: [...slots.values()].sort((a, b) =>
      a.slot.localeCompare(b.slot, undefined, { numeric: true }),
    ),
    fixture,
    pending,
  };
}

function materials(root, id) {
  const defs = node(root, "defs");
  const colors = {
    steel: [
      "#354452",
      "#859399",
      "#f2f6f9",
      "#c4cfd6",
      "#8c9ba6",
      "#546575",
      "#334351",
      "#95a6b3",
    ],
    rim: [
      "#667884",
      "#c9d5e2",
      "#fff",
      "#e3e9ea",
      "#b4bfcb",
      "#96a7b2",
      "#71808e",
      "#c2ced8",
    ],
    carbon: [
      "#101d2b",
      "#374452",
      "#556471",
      "#313f50",
      "#233343",
      "#132030",
      "#0a1525",
      "#3e4a58",
    ],
    edge: [
      "#7d4610",
      "#c2872b",
      "#fff3b7",
      "#f2c25e",
      "#db9b31",
      "#b57018",
      "#704106",
      "#e5a039",
    ],
    flute: [
      "#5b370c",
      "#995e0f",
      "#c48624",
      "#f5c659",
      "#e9a435",
      "#9a621a",
      "#5c380d",
      "#c07d12",
    ],
  };
  const result = {};
  for (const [name, palette] of Object.entries(colors)) {
    const key = id + name;
    const gradient = node(defs, "linearGradient", { id: key });
    for (const [i, stop] of palette.entries())
      node(gradient, "stop", {
        offset: [0, 0.08, 0.24, 0.44, 0.65, 0.82, 0.94, 1][i],
        "stop-color": stop,
      });
    result[name] = "url(#" + key + ")";
  }
  return result;
}

function holderView(parent, paint, holder) {
  const group = node(parent, "g", { "data-component": "holder" });
  if (!holder) {
    node(group, "path", {
      d: "M-15 24h30l10 60h10v22H24l-6 11v13h4v25l-5 5h-34l-5-5v-25h4v-13l-6-11h-11V84h10Z",
      class: "outline-part",
    });
    return;
  }
  const band = (top, width, height, fill = paint.steel, rx = 0.8) =>
    node(group, "rect", { x: -width / 2, y: top, width, height, rx, fill });
  const profile = (d, fill) => node(group, "path", { d, fill });
  if (holder.product.kind === "collet") {
    profile(
      "M-16 94H16L22 140H16V144H21L17 160H-17L-21 144H-16V140H-22Z",
      paint.steel,
    );
    for (const offset of [-16, -9, 0, 9, 16])
      node(group, "path", {
        d: "M" + offset + " 160L" + offset * 0.78 + " 100",
        stroke: "#273648",
        "stroke-width": 1.5,
      });
    return;
  }
  band(13, 16, 8, paint.carbon);
  band(17, 12, 10);
  band(24, 26, 4, paint.carbon);
  profile("M-15 27H15L25 80H-25Z", paint.steel);
  band(27, 30, 1.5, paint.rim);
  band(77, 49, 1, paint.rim);
  band(80, 48, 6, paint.carbon);
  band(83, 68, 5, paint.rim);
  band(87, 72, 6);
  profile("M-36 93H36L31 96V100L36 103H-36L-31 100V96Z", paint.carbon);
  band(97, 62, 1, paint.steel);
  band(102, 72, 2, paint.rim);
  band(104, 72, 7);
  band(111, 65, 1, paint.carbon);
  band(112, 51, 4);
  profile("M-25 116H25L18 124H-18Z", paint.steel);
  band(124, 36, 7);
  band(129, 37, 4, paint.carbon);
  // Shadowed drive-key slot in the V-flange, with two shallow balance holes.
  node(group, "path", {
    d: "M-11 85H11V105L8 108H-8L-11 105Z",
    fill: "#384757",
  });
  node(group, "path", {
    d: "M-9 85H9V104L6 106H-6L-9 104Z",
    fill: paint.carbon,
  });
  for (const cx of [-25, 25])
    node(group, "circle", { cx, cy: 107, r: 1.75, fill: "#192535" });
  if (holder.product.kind === "extension") {
    band(132, 29, 26, paint.steel);
    band(158, 26, 2, paint.carbon);
    return;
  }
  band(132, 45, 2, paint.rim);
  band(134, 46, 20, paint.carbon);
  for (const x of [-20, -10, 6, 17]) {
    node(group, "rect", {
      x,
      y: 138,
      width: Math.abs(x) > 15 ? 3 : 5,
      height: 13,
      rx: 1,
      fill: "#0b1420",
    });
    node(group, "path", {
      d: "M" + x + " 151v-12",
      stroke: "#798995",
      "stroke-width": 0.7,
    });
  }
  profile("M-23 154H23L18 159H-18Z", paint.steel);
  band(159, 32, 2, paint.carbon);
  band(161, 25, 2, paint.steel);
}

function cutterView(parent, paint, cutter, id, loose = false) {
  const group = node(parent, "g", { "data-component": "cutter" });
  if (!cutter) {
    node(group, "path", { d: "M-8 163v95l8 6 8-6v-95", class: "outline-part" });
    return;
  }
  const kind = cutter.product.kind;
  const geometry = cutter.product.geometry;
  const g = geometry.verified ? geometry : {};
  const clamp = (v, low, high) => Math.max(low, Math.min(v, high));
  const drill = ["drill", "spot_drill"].includes(kind);
  const mill = ["end_mill", "reamer", "tap"].includes(kind);
  const r = clamp(
    g.diameter_mm ? Math.sqrt(g.diameter_mm) * 3.1 : drill ? 7.7 : 10.5,
    4,
    17,
  );
  const shank = clamp(g.shank_mm ? Math.sqrt(g.shank_mm) * 3.1 : r, 4, 14);
  const end =
    kind === "spot_drill"
      ? 220
      : kind === "face_mill"
        ? 213
        : kind === "chamfer_mill"
          ? 232
          : clamp(
              g.length_mm ? 175 + g.length_mm * 0.95 : drill ? 268 : 251,
              215,
              270,
            );
  const cut = clamp(
    g.cutting_length_mm
      ? g.cutting_length_mm * 0.95
      : kind === "spot_drill"
        ? 12
        : drill
          ? 65
          : 44,
    10,
    end - 177,
  );
  const start = end - cut;
  const tip = drill
    ? clamp(r / Math.tan(((g.tip_angle_deg || 118) * Math.PI) / 360), 1.5, 12)
    : 0;
  const band = (y, width, height, fill) =>
    node(group, "rect", { x: -width / 2, y, width, height, fill });
  band(loose ? 120 : 145, shank * 2, start - (loose ? 118 : 143), paint.steel);
  if (!loose) band(163, shank * 2, 2, paint.carbon);
  if (kind === "face_mill" || kind === "insert") {
    band(177, 40, 12, paint.carbon);
    band(189, 65, 20, paint.steel);
    for (const x of [-29, -8, 14])
      node(group, "rect", {
        x,
        y: 197,
        width: 14,
        height: 15,
        fill: paint.edge,
        rx: 2,
      });
    return;
  }
  if (kind === "chamfer_mill") {
    node(group, "path", {
      d: "M-16 " + start + "h32v19l-14 14h-4l-14-14Z",
      fill: paint.edge,
    });
    return;
  }
  if (!drill && !mill) {
    band(start, r * 2, cut, paint.steel);
    return;
  }
  const clip = node(group, "clipPath", { id });
  const shape =
    "M" +
    -r +
    " " +
    start +
    "h" +
    2 * r +
    "V" +
    (end - tip) +
    "L0 " +
    end +
    "L" +
    -r +
    " " +
    (end - tip) +
    "Z";
  node(clip, "path", { d: shape });
  node(group, "path", { d: shape, fill: paint.edge });
  const edges = node(group, "g", { "clip-path": "url(#" + id + ")" });
  if (kind === "tap") {
    for (let y = start + 3; y < end; y += 4)
      node(edges, "path", {
        d: "M-18 " + y + "l36 -4",
        stroke: "#794916",
        "stroke-width": 2,
      });
  }
  const pitch = clamp(33 - (g.flutes || (drill ? 2 : 4)) * 4, 9, 25);
  for (let y = start - pitch; y < end + pitch; y += pitch) {
    const wave =
      "M" +
      -r +
      " " +
      y +
      "c0 " +
      0.44 * pitch +
      " " +
      2 * r +
      " " +
      0.48 * pitch +
      " " +
      2 * r +
      " " +
      pitch;
    node(edges, "path", {
      d: wave,
      fill: "none",
      stroke: paint.flute,
      "stroke-width": pitch * 0.48,
    });
    node(edges, "path", {
      d: wave,
      transform: "translate(0 " + -pitch * 0.22 + ")",
      fill: "none",
      stroke: "#fff5bd",
      "stroke-width": 1.15,
    });
  }
  if (drill)
    node(edges, "path", {
      d: "M" + -r + " " + (end - tip) + "L0 " + end + "V" + (end - tip) + "Z",
      fill: "#714414",
    });
}

// A placeholder is always dashed. Never turn a reported number into a
// fabricated holder model or claim to know the controller's offsets.
export function assembly(slot, compact = false) {
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", compact ? "-52 4 104 274" : "-112 0 224 288");
  const labels = [
    slot.holder?.product.name ?? "Holder not paired",
    slot.cutter?.product.name ?? "Cutter not paired",
  ];
  const id = "assembly-" + ++serial + "-";
  if (compact) svg.setAttribute("aria-hidden", "true");
  else {
    svg.setAttribute("role", "img");
    svg.setAttribute(
      "aria-label",
      slot.slot + " assembly schematic: " + labels.join(", "),
    );
    node(svg, "path", { d: "M0 1V287", class: "axis" });
    for (const [index, y] of [94, 211].entries()) {
      const x = index === 0 ? 36 : 14;
      node(svg, "path", {
        d: "M" + x + " " + y + "h" + (59 - x) + "l15 -15h18",
        class: "leader",
      });
      node(svg, "circle", { cx: x, cy: y, r: 2, class: "leader-dot" });
      const marker = node(svg, "text", {
        x: 87,
        y: y - 21,
        "text-anchor": "middle",
        class: "part-key",
      });
      marker.textContent = index === 0 ? "01" : "02";
    }
  }
  const paint = materials(svg, id);
  const body = node(svg, "g");
  cutterView(body, paint, slot.cutter, id + "edges");
  holderView(body, paint, slot.holder);
  return svg;
}
// Inventory uses the same side elevations as a slot, without the unpaired
// counterpart. Workholding is drawn from above so the jaws stay visible.
function workholding(parent, paint, kind) {
  const g = node(parent, "g", {
    transform: "translate(110 100) matrix(.86 .39 -.86 .39 0 0)",
  });
  const box = (x, y, z, w, d, h, top, front, side) => {
    const topLeft = y - z;
    const points = (values) => values.map((v) => v.join(",")).join(" ");
    const a = [x - z, topLeft],
      b = [x - z + w, topLeft],
      c = [x - z + w, topLeft + d],
      e = [x - z, topLeft + d];
    const drop = ([u, v]) => [u + h, v + h];
    node(g, "polygon", {
      points: points([e, c, drop(c), drop(e)]),
      fill: front,
    });
    node(g, "polygon", {
      points: points([b, c, drop(c), drop(b)]),
      fill: side,
    });
    node(g, "polygon", {
      points: points([a, b, c, e]),
      fill: top,
      stroke: "#c0cbd5",
      "stroke-width": 1,
    });
  };
  box(-58, -37, 0, 116, 74, 12, "#738498", "#3b4857", "#223245");
  box(-56, -36, 3, 112, 72, 4, "#c2ced5", "#8c9cae", "#52637a");
  if (["vise", "jaw"].includes(kind)) {
    for (const y of [-31, 18])
      box(-54, y, 8, 108, 13, 5, "#dee5ec", "#617487", "#738295");
    box(-54, -9, 7, 108, 18, 5, "#546b7e", "#23334a", "#84929b");
    for (const x of [-44, 12]) {
      box(x, -36, 21, 32, 72, 14, "#394c64", "#17283e", "#263951");
      box(x, -36, 25, 32, 72, 5, "#8fa1b0", "#516478", "#3a4e65");
      box(
        x === -44 ? -21 : 12,
        -36,
        31,
        9,
        72,
        7,
        "#dde4ec",
        "#8897a9",
        "#b5c1ca",
      );
      for (const y of [-22, 22])
        node(g, "circle", {
          cx: x - 11,
          cy: y - 25,
          r: 4.8,
          fill: paint.carbon,
        });
    }
    node(g, "circle", { cx: 61, cy: 3, r: 8, fill: paint.carbon });
    node(g, "circle", { cx: 61, cy: 3, r: 4.6, fill: paint.steel });
  } else {
    for (const x of [-46, -23, 0, 23, 46])
      for (const y of [-23, 0, 23])
        node(g, "circle", { cx: x - 3, cy: y - 3, r: 5, fill: paint.carbon });
  }
}
export function partPreview(item) {
  const key = role(item.product.kind);
  if (!key) return null;
  const svg = document.createElementNS(ns, "svg");
  const id = "sample-" + ++serial + "-";
  svg.setAttribute("viewBox", "0 0 220 220");
  svg.setAttribute("aria-hidden", "true");
  const paint = materials(svg, id);
  if (key === "fixture") {
    workholding(svg, paint, item.product.kind);
  } else if (key === "holder") {
    const collet = item.product.kind === "collet";
    const holder = node(svg, "g", {
      transform: collet
        ? "translate(110 110) rotate(34) scale(1.8) translate(0 -127)"
        : "translate(110 110) rotate(34) scale(1.16) translate(0 -88)",
    });
    holderView(holder, paint, item);
  } else {
    const cutter = node(svg, "g", {
      transform: "translate(110 110) rotate(44) scale(1.33) translate(0 -194)",
    });
    cutterView(cutter, paint, item, id + "cut", true);
  }
  return svg;
}
