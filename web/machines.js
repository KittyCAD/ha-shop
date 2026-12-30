import { createStatusBadge, isPlainNavigationClick } from "./kit.js";
import { assembly, slotsFor } from "./assembly.js";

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

// The same Equipment card for individual stock and complete assemblies.
export function equipmentCard(nav, route, id, title, meta, preview) {
  const card = link(nav, route, "equipment-card", id);
  if (preview) card.append(preview);
  else card.classList.add("without-photo");
  const copy = element("span", "equipment-card-copy");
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

export function renderMachines(section, fleet, items, route, nav, canPair) {
  const [, , id] = route.split("/");
  const current = fleet.status === "current";
  const root = section.getRootNode();
  const focused = section.contains(root.activeElement)
    ? root.activeElement?.id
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
      const paired =
        slots.filter((s) => s.holder || s.cutter).length + fixture.length;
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
      const gallery = element("div", "kit-gallery equipment-grid");
      const sorted = slots.toSorted(
        (a, b) => Number(!!b.report?.active) - Number(!!a.report?.active),
      );
      for (const slot of sorted) {
        const detail = "/machines/" + machine.id + "/" + slot.slot;
        const parts = [
          slot.cutter?.product.name,
          slot.holder?.product.name,
        ].filter(Boolean);
        const name = slot.slot + " · " + locationText(machine, slot.report);
        const card = equipmentCard(
          nav,
          detail,
          "slot-" + slot.slot,
          name,
          parts.join(" + ") || slot.report?.tool_type || "Not paired",
          previewFrame(assembly(slot, true)),
        );
        card.dataset.slot = slot.slot;
        if (slot.report?.active)
          card.append(createStatusBadge("Active", "success"));
        if (slot.review)
          card.append(createStatusBadge("Check pairing", "warning"));
        gallery.append(card);
      }
      section.append(
        element(
          "h2",
          "kit-group-heading",
          machine.table_kind === "lathe" ? "Turret" : "Tool table",
        ),
        gallery,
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
  if (focused) root.getElementById(focused)?.focus({ preventScroll: true });
}
