import { createStatusBadge, isPlainNavigationClick } from "./kit.js";
import { assembly, slotsFor } from "./assembly.js";
import { indexParts, searchSlots } from "./search.js";

// Haas IDs are unique; the names on two identical mills might not be.
// Keep the ID as the only key. Disambiguate labels on our presentation copy.
export function displayFleet(fleet) {
  const key = (m) => m.name.trim().replace(/\s+/g, " ").toLowerCase();
  const counts = new Map();
  for (const m of fleet.machines)
    counts.set(key(m), (counts.get(key(m)) ?? 0) + 1);
  return {
    ...fleet,
    machines: fleet.machines.map((m) =>
      counts.get(key(m)) > 1 ? { ...m, name: m.name + " (" + m.id + ")" } : m,
    ),
  };
}

function element(tag, cls, text) {
  const e = document.createElement(tag);
  e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

export function link(nav, route, cls, id) {
  const a = element("a", cls);
  a.id = id;
  a.href = nav.url(route).href;
  a.addEventListener("click", (event) => {
    if (!isPlainNavigationClick(event)) return;
    event.preventDefault();
    nav.go(route, { opener: a });
  });
  return a;
}

// Reserve the same square whether the illustration is drawn now or on scroll.
export function previewFrame(illustration) {
  const frame = element("span", "kit-preview");
  if (illustration) frame.append(illustration);
  return frame;
}

// One App Kit ledger row for individual stock and complete assemblies.
export function equipmentCard(nav, route, id, title, meta, preview) {
  const card = link(
    nav,
    route,
    "kit-ledger-row kit-record-row equipment-card",
    id,
  );
  if (preview) {
    preview.classList.add("kit-row-media");
    card.append(preview);
  }
  const copy = element("span", "kit-row-copy");
  copy.append(element("span", "equipment-card-name", title));
  if (meta) copy.append(element("span", "equipment-card-meta", meta));
  card.append(copy);
  return card;
}

export function locationText(machine, report) {
  if (!report) return "Paired only";
  if (report.active)
    return machine.table_kind === "lathe" ? "Active" : "In spindle";
  return (
    (machine.table_kind === "lathe" ? "Station " : "Pocket ") + report.pocket
  );
}
function status(machine, current) {
  return current ? (machine.available ? "Online" : "Offline") : "Unavailable";
}

function toolTable(machine, slots, nav, illustrate, previous) {
  const toolbar = element("div", "kit-filter-toolbar");
  toolbar.id = "slot-tools";
  toolbar.dataset.machine = machine.id;
  const search = element("input");
  search.type = "search";
  search.id = "slot-search";
  search.autocomplete = "off";
  search.placeholder =
    machine.table_kind === "lathe" ? "T#, station" : "T#, P#, part";
  const status = element("select");
  status.id = "pair-state";
  const fields = element("div", "kit-filter-search");
  for (const [label, field] of [
    ["Find tool", search],
    ["Pairing", status],
  ]) {
    const control = element("label", "", label);
    control.append(field);
    fields.append(control);
  }
  toolbar.append(fields);
  const result = element("p", "muted");
  result.id = "slot-count";
  result.role = "status";
  const list = element("div", "kit-ledger");
  const rows = [];
  const sorted = slots.toSorted(
    (a, b) => Number(!!b.report?.active) - Number(!!a.report?.active),
  );
  for (const slot of sorted) {
    const parts = [slot.cutter, slot.holder].filter(Boolean);
    const preview = previewFrame();
    const row = equipmentCard(
      nav,
      "/machines/" + machine.id + "/" + slot.slot,
      "slot-" + slot.slot,
      slot.slot + " · " + locationText(machine, slot.report),
      parts.map((i) => i.product.name).join(" + ") ||
        slot.report?.tool_type ||
        "Not paired",
      preview,
    );
    row.dataset.slot = slot.slot;
    const state =
      parts.length === 2 ? "paired" : parts.length ? "partial" : "empty";
    const labels = element("span", "badges kit-row-status");
    if (slot.report?.active)
      labels.append(createStatusBadge("Active", "success"));
    if (slot.review)
      labels.append(createStatusBadge("Check pairing", "warning"));
    else if (state === "partial")
      labels.append(
        element(
          "span",
          "equipment-card-meta",
          slot.cutter
            ? "Holder unpaired"
            : [slot.report?.tool_type, "Cutter unpaired"]
                .filter(Boolean)
                .join(" · "),
        ),
      );
    else if (state === "empty" && slot.report?.tool_type)
      labels.append(element("span", "equipment-card-meta", "Not paired"));
    if (labels.childElementCount) row.append(labels);
    list.append(row);
    illustrate(row, () => preview.append(assembly(slot, true)));
    const entry = indexParts(parts, [
      slot.report?.tool_type,
      locationText(machine, slot.report),
    ]);
    rows.push({ row, slot, state, entry });
  }
  const states = [
    ["all", "All"],
    ["empty", "Unpaired"],
    ["partial", "Partial"],
    ["paired", "Paired"],
    ["review", "Check"],
  ];
  const same = previous?.dataset.machine === machine.id;
  if (same) search.value = previous.querySelector("input").value;
  const update = (selected = status.value || "all") => {
    const match = searchSlots(rows, search.value);
    const subset = (value) =>
      match.filter(
        (r) =>
          value === "all" ||
          (value === "review" ? r.slot.review : r.state === value),
      );
    status.replaceChildren(
      ...states.map(
        ([id, label]) => new Option(label + " (" + subset(id).length + ")", id),
      ),
    );
    status.value = selected;
    const visible = new Set(subset(selected));
    for (const r of rows) r.row.hidden = !visible.has(r);
    const count = visible.size;
    result.textContent = count
      ? (count === rows.length ? "" : count + " of ") +
        rows.length +
        (rows.length === 1 ? " position" : " positions")
      : "No matching positions.";
    if (!count) {
      const clear = element("button", "quiet", "Show all");
      clear.type = "button";
      clear.onclick = (event) => {
        search.value = "";
        update("all");
        if (!event.detail) search.focus();
      };
      result.append(" ", clear);
    }
  };
  search.oninput = status.onchange = () => update();
  update(same ? previous.querySelector("select").value : "all");
  return [toolbar, result, list];
}

export function renderMachines(
  section,
  fleet,
  items,
  route,
  nav,
  canPair,
  illustrate,
) {
  const [, , id] = route.split("/");
  const current = fleet.status === "current";
  const root = section.getRootNode();
  const focused = section.contains(root.activeElement)
    ? root.activeElement?.id
    : null;
  const previous = section.querySelector("#slot-tools");
  const caret =
    focused === "slot-search"
      ? [root.activeElement.selectionStart, root.activeElement.selectionEnd]
      : null;
  section.replaceChildren();
  if (!fleet.machines.length) {
    section.append(
      element("h2", "", "Machines"),
      element(
        "p",
        "muted",
        current
          ? "No machines enrolled. Add machines in Haas Stats."
          : fleet.status === "unavailable"
            ? "Haas Stats is unavailable."
            : "Connect Haas Stats to see machines and tool tables here.",
      ),
    );
    return;
  }
  if (!current)
    section.append(
      element(
        "p",
        "warning",
        "Haas Stats unavailable. Showing last known machines and saved pairings.",
      ),
    );
  if (!id) {
    section.append(
      element("h2", "", "Machines"),
      element("p", "muted", "From Haas Stats"),
    );
    const list = element("div", "kit-ledger");
    for (const machine of fleet.machines) {
      const a = link(
        nav,
        "/machines/" + machine.id,
        "kit-ledger-row kit-record-row",
        "machine-" + machine.id,
      );
      const copy = element("span", "kit-row-copy");
      const { slots, fixture, pending } = slotsFor(machine, items);
      const paired = slots.filter((s) => s.holder && s.cutter).length;
      const partial = slots.filter((s) => !!s.holder !== !!s.cutter).length;
      const reported = machine.tools
        ? machine.tools.length + " reported"
        : "Tool table unavailable";
      copy.append(
        element("strong", "", machine.name),
        element(
          "span",
          "equipment-card-meta",
          [
            machine.model,
            reported,
            paired ? paired + " paired" : "",
            partial ? partial + " partial" : "",
            fixture.length ? fixture.length + " workholding" : "",
            pending.length ? pending.length + " awaiting position" : "",
            slots.some((s) => s.review) ? "Check pairings" : "",
          ]
            .filter(Boolean)
            .join(" · "),
        ),
      );
      const badge = createStatusBadge(
        status(machine, current),
        machine.available ? "success" : "neutral",
      );
      badge.classList.add("kit-row-status");
      a.append(copy, badge);
      list.append(a);
    }
    section.append(list);
  } else {
    const back = link(nav, "/machines", "placement", "all-machines");
    back.textContent = "All machines";
    section.append(back);
    const machine = fleet.machines.find((m) => m.id === id);
    if (!machine) {
      section.append(
        element(
          "p",
          "muted",
          "This machine is no longer listed in Haas Stats. Remove saved pairings from inventory.",
        ),
      );
      return;
    }
    const { slots, fixture, pending } = slotsFor(machine, items);
    const title = element("div", "page-heading");
    title.append(
      element("h1", "", machine.name),
      createStatusBadge(
        status(machine, current),
        machine.available ? "success" : "neutral",
      ),
    );
    section.append(title);
    if (!machine.tools) {
      section.append(
        element(
          "p",
          "muted",
          (current && !machine.available ? "Machine offline. " : "") +
            "Tool table unavailable. " +
            (slots.length || pending.length || fixture.length
              ? "Showing confirmed pairings."
              : "No confirmed pairings."),
        ),
      );
    } else if (!machine.tools.length) {
      section.append(
        element("p", "muted", "Haas reports all tool numbers as unassigned."),
      );
    } else if (!machine.table_complete) {
      section.append(
        element("p", "muted", "Haas is reporting a partial tool table."),
      );
    }
    if (current && canPair) {
      const pair = link(
        nav,
        "/machines/" + machine.id + "/pair",
        "placement",
        "manual-pair",
      );
      pair.textContent = machine.tools?.length
        ? "Tool number unknown?"
        : "Pair inventory";
      section.append(pair);
    }
    if (pending.length) {
      const list = element("div", "kit-ledger");
      for (const item of pending) {
        const assign = current && canPair;
        const row = link(
          nav,
          assign
            ? "/machines/" + machine.id + "/assign/" + item.id
            : "/item/" + item.id,
          "kit-ledger-row kit-record-row",
          "pending-" + item.id,
        );
        const copy = element("span", "kit-row-copy");
        copy.append(element("strong", "", item.product.name));
        const meta = [
          item.product.part_number,
          item.stock.details.serial,
        ].filter(Boolean);
        if (meta.length)
          copy.append(element("span", "equipment-card-meta", meta.join(" · ")));
        row.append(
          copy,
          element("span", "kit-row-status", assign ? "Add position" : "View"),
        );
        list.append(row);
      }
      section.append(
        element("h2", "kit-group-heading", "Position pending"),
        list,
      );
    }
    if (slots.length) {
      section.append(
        element(
          "h2",
          "kit-group-heading",
          machine.table_kind === "lathe" ? "Turret" : "Tool table",
        ),
        ...toolTable(machine, slots, nav, illustrate, previous),
      );
    }
    if (fixture.length) {
      const list = element("div", "kit-ledger");
      for (const { item, slot } of fixture) {
        const a = link(
          nav,
          "/item/" + item.id,
          "kit-ledger-row kit-record-row",
          "fixture-" + slot,
        );
        a.textContent = slot + " · " + item.product.name;
        list.append(a);
      }
      section.append(element("h2", "kit-group-heading", "Workholding"), list);
    }
  }
  if (focused) {
    const field = root.getElementById(focused);
    field?.focus({ preventScroll: true });
    if (caret) field?.setSelectionRange(...caret);
  }
}
