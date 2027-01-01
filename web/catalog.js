// The stock gallery never requests the catalog or any binary. Each open
// disclosure owns its requests and stops using the result when the item changes.
import { setButtonBusy } from "./kit.js";
import { equipmentCard } from "./machines.js";

const pictures = { jpeg: "image/jpeg", png: "image/png", webp: "image/webp" };
const formats = {
  step: "STEP",
  parasolid: "Parasolid",
  dxf: "DXF",
  pdf: "PDF",
  fusion: "Fusion JSON",
  jpeg: "JPEG",
  png: "PNG",
  webp: "WebP",
};
const origins = {
  manufacturer: "Manufacturer",
  distributor: "Distributor",
  cam_library: "CAM library",
  inventory: "Inventory label",
};

export function sameProduct(expected, actual) {
  return Boolean(
    expected &&
    ["id", "name", "kind", "manufacturer", "part_number"].every(
      (k) => (actual[k] ?? null) === expected[k],
    ),
  );
}

export function fitReason(candidate) {
  if (!candidate) return "";
  const value = (key) =>
    candidate.measurements.find((m) => m.dimension === key)?.value;
  return candidate.product.kind === "vise"
    ? "Opening " +
        value("clamping_min_mm") +
        "–" +
        value("clamping_max_mm") +
        " mm"
    : "Cutting Ø" + value("cutting_diameter_mm") + " mm";
}

function measurement(m) {
  const units = { mm: "mm", kg: "kg", n: "N", nm: "N·m", deg: "°", rpm: "rpm" };
  const words = m.dimension.split("_");
  const suffix = units[words.at(-1)];
  if (suffix && words.at(-1) !== "rpm") words.pop();
  const name = words.join(" ").replace("rpm", "speed");
  return [
    name[0].toUpperCase() + name.slice(1),
    m.value + (suffix ? " " + suffix : ""),
  ];
}

function connection(port) {
  const i = port.interface;
  switch (i.system) {
    case "quick_point":
      return "Quick•Point " + i.grid_mm + " · Ø" + i.stud_mm + " mm";
    case "stud_seat":
      return "Ø" + i.stud_mm + " mm stud · " + i.grid_mm + " mm grid";
    case "round_shank":
      return "Ø" + i.diameter_mm + " mm shank";
    default:
      return i.taper || i.series;
  }
}

function keyFacts(sheet) {
  const value = (key) =>
    sheet.profile.measurements.find((m) => m.dimension === key)?.value;
  const min = value("clamping_min_mm");
  const max = value("clamping_max_mm");
  const force = value("force_at_max_torque_n");
  const torque = value("max_torque_nm");
  const details = [];
  if (min != null && max != null)
    details.push(["Opening", min + "–" + max + " mm"]);
  for (const [label, key] of [
    ["Jaw width", "jaw_width_mm"],
    ["Cutting Ø", "cutting_diameter_mm"],
    ["Max depth", "max_drilling_depth_mm"],
    ["Cut length", "cutting_length_mm"],
    ["Shank Ø", "shank_diameter_mm"],
    ["Length", "length_mm"],
  ]) {
    const n = value(key);
    if (n != null) details.push([label, n + " mm"]);
  }
  if (torque != null) details.push(["Max torque", torque + " N·m"]);
  if (force != null)
    details.push([
      "Rated force",
      force.toLocaleString() + " N at " + torque + " N·m",
    ]);
  // A collet set lists discrete sizes, not a continuous clamping range.
  const shanks = new Set();
  for (const port of sheet.profile.connections) {
    if (port.side === "accepts" && port.interface.system === "round_shank") {
      shanks.add(port.interface.diameter_mm);
      continue;
    }
    if (
      port.side === "presents" &&
      port.interface.system === "round_shank" &&
      value("shank_diameter_mm") != null
    )
      continue;
    details.push([
      port.side === "presents" ? "Fitting" : "Accepts",
      connection(port),
    ]);
  }
  if (shanks.size) {
    const sizes = [...shanks].sort((a, b) => a - b);
    details.push([
      "Accepts",
      "Ø" +
        sizes.join(", ") +
        (sizes.length === 1 ? " mm shank" : " mm shanks"),
    ]);
  }
  return details;
}

// Fetch returns decoded bytes even when Content-Length is the compressed
// size. Bound the stream by the verified catalog size before hashing it.
export async function readAttachment(response, { file, onProgress }) {
  const length = Number(
    response.headers.get("X-Shop-File-Size") ??
      response.headers.get("Content-Length"),
  );
  if (
    response.status !== 200 ||
    !response.body ||
    !Number.isSafeInteger(length) ||
    length !== file.bytes ||
    length < 1 ||
    length > 64 * 1024 * 1024
  ) {
    await response.body?.cancel();
    throw new Error("Unexpected file size.");
  }
  const data = new Uint8Array(length);
  let offset = 0;
  let percent = 0;
  const reader = response.body.getReader();
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value.byteLength > length - offset) {
        await reader.cancel();
        throw new Error("Unexpected file size.");
      }
      data.set(value, offset);
      offset += value.byteLength;
      const next = Math.floor((offset * 100) / length);
      if (next !== percent) onProgress?.(next);
      percent = next;
    }
  } finally {
    reader.releaseLock();
  }
  if (offset !== length) throw new Error("Incomplete file.");
  return data;
}

export async function sha256(data) {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  return Array.from(hash, (b) => b.toString(16).padStart(2, "0")).join("");
}

async function bytes(ui, attachment, onProgress) {
  const { file } = attachment;
  if (!/^[0-9a-f]{64}$/.test(file.sha256)) throw new Error("Invalid file ID");
  const data = await ui.request("assets/" + file.sha256, {
    file,
    onProgress,
    signal: ui.signal,
  });
  const actual = await sha256(data);
  if (actual !== file.sha256 || data.byteLength !== file.bytes)
    throw new Error("File verification failed");
  ui.signal.throwIfAborted();
  return data;
}

function size(n) {
  return n >= 1048576
    ? (n / 1048576).toFixed(1) + " MB"
    : Math.ceil(n / 1024) + " KB";
}

function downloads(parent, files, ui) {
  const { el, button } = ui;
  const ledger = el("div", "kit-ledger");
  for (const a of files) {
    const row = el("div", "kit-ledger-row");
    const copy = el("span");
    const details = [formats[a.file.format], size(a.file.bytes)];
    if (a.scope === "family") details.push("Product family");
    const duplicate = ui.files.some(
      (b) => b !== a && b.label === a.label && b.file.format === a.file.format,
    );
    if (duplicate) details.push(a.name);
    const meta = el("span", "equipment-card-meta", details.join(" · "));
    copy.append(el("span", "equipment-card-name", a.label), meta);
    const save = button(
      "Save",
      async () => {
        if (!crypto.subtle) {
          meta.textContent =
            "Open Shop over HTTPS or use the CLI to verify this file.";
          return;
        }
        setButtonBusy(save, true);
        meta.textContent = "Downloading…";
        try {
          const data = await bytes(ui, a, (percent) => {
            meta.textContent =
              percent === 100 ? "Verifying…" : "Downloading · " + percent + "%";
          });
          if (ui.signal.aborted || !row.isConnected) return;
          const url = URL.createObjectURL(
            new Blob([data], { type: "application/octet-stream" }),
          );
          const link = el("a");
          link.href = url;
          link.download = a.name;
          link.click();
          setTimeout(() => URL.revokeObjectURL(url), 1000);
          meta.textContent = details.join(" · ");
        } catch {
          meta.textContent = "Download failed. Try again.";
        } finally {
          setButtonBusy(save, false);
        }
      },
      "quiet kit-ledger-value",
    );
    save.setAttribute(
      "aria-label",
      "Save " +
        a.label +
        " · " +
        details[0] +
        (duplicate ? " · " + a.name : ""),
    );
    row.append(copy, save);
    ledger.append(row);
  }
  parent.append(ledger);
}

function references(parent, sheet, ui) {
  const { el, facts } = ui;
  const details = el("details", "kit-disclosure");
  details.append(el("summary", null, "All specifications & sources"));
  for (const [index, source] of sheet.sources.entries()) {
    details.append(
      el(
        "p",
        "eyebrow",
        origins[source.authority] + " · " + source.retrieved_at.slice(0, 10),
      ),
    );
    if (source.url?.startsWith("https://")) {
      const a = el("a", "external", source.title + " ↗");
      a.href = source.url;
      a.rel = "noopener noreferrer";
      a.target = "_blank";
      details.append(a);
    } else details.append(el("p", null, source.title));
    const fromHere = (p) => p.source === index;
    const lines = [
      ["Part number", source.part_number],
      ["Cross-reference", source.cross_reference?.basis],
      ...sheet.profile.measurements.filter(fromHere).map(measurement),
      ...sheet.profile.connections
        .filter(fromHere)
        .map((port) => [
          port.side === "accepts" ? "Accepts" : "Fitting",
          connection(port),
        ]),
      ...sheet.profile.supported_models
        .filter(fromHere)
        .map((m) => ["Model", m.model]),
      ...(sheet.profile.kit_holders ?? [])
        .filter(fromHere)
        .map((h) => ["Included holder", h.gauge_length_mm + " mm gauge"]),
      ...sheet.properties.filter(fromHere).map((p) => [p.name, p.value]),
      ...sheet.files
        .filter(fromHere)
        .map((f) => [formats[f.file.format], f.name]),
    ];
    if (lines.length) details.append(facts(lines));
  }
  parent.append(details);
}

// Keep the disclosure and its results together. Scroll only the dialog, and
// don't pull the operator back if they scrolled away during the request.
function reveal(section, content) {
  const body = section.closest(".dialog-body");
  if (!body) return;
  const viewport = body.getBoundingClientRect();
  const top = section.getBoundingClientRect().top;
  if (
    top > viewport.top &&
    top < viewport.bottom &&
    content.getBoundingClientRect().bottom > viewport.bottom
  )
    body.scrollTop += top - viewport.top;
}

function matches(parent, sheet, revision, ui) {
  const { el, nav } = ui;
  const details = el("details", "kit-disclosure");
  details.append(el("summary", null, "Matching equipment"));
  const result = el("div", "kit-ledger");
  details.append(result);
  parent.append(details);
  let active;
  details.ontoggle = async () => {
    active?.abort();
    if (!details.open || ui.signal.aborted) return;
    active = new AbortController();
    const signal = AbortSignal.any([ui.signal, active.signal]);
    result.replaceChildren(el("p", "secondary", "Checking interfaces…"));
    try {
      const fit = await ui.request(
        "catalog/fit?with_product=" + encodeURIComponent(sheet.product.id),
        { signal },
      );
      if (signal.aborted) return;
      if (fit.target_revision !== revision) {
        result.replaceChildren(
          el(
            "p",
            "secondary",
            "Specifications changed. Reopen Specifications & files.",
          ),
        );
        return;
      }
      const items = ui.items();
      result.replaceChildren();
      for (const c of fit.candidates) {
        const bins = items.filter(
          (i) => !i.stock.retired && sameProduct(c.product, i.product),
        );
        for (const bin of bins) {
          const parts = [
            c.product.part_number,
            bin.stock.details.location,
            bins.length > 1 ? bin.stock.details.serial || bin.id : null,
            ...c.matched_interfaces.map((i) => connection({ interface: i })),
            bin.stock.needs_count && !bin.stock.available
              ? "Count unknown"
              : bin.stock.available + " available",
          ];
          result.append(
            equipmentCard(
              nav,
              "/item/" + bin.id,
              "mate-" + bin.id,
              c.product.name,
              parts.filter(Boolean).join(" · "),
            ),
          );
        }
      }
      for (const machine of fit.machines) {
        result.append(
          equipmentCard(
            nav,
            "/machines/" + machine.id,
            "model-" + machine.id,
            ui.machines().find((m) => m.id === machine.id)?.name ||
              machine.name + " · " + machine.id,
            machine.model + (machine.available ? "" : " · Offline"),
          ),
        );
      }
      if (!result.childElementCount)
        result.append(
          el("p", "secondary", "No documented matches in inventory."),
        );
      else
        result.prepend(
          el(
            "p",
            "secondary",
            "Shared interface or model only. Verify the setup before use.",
          ),
        );
      if (
        fit.directory_status !== "current" &&
        sheet.profile.supported_models.length
      )
        result.append(el("p", "secondary", "Machine directory unavailable."));
    } catch {
      if (!signal.aborted)
        result.replaceChildren(
          el("p", "secondary", "Could not check matches. Reopen to retry."),
        );
    } finally {
      if (!signal.aborted) reveal(details, result);
    }
  };
}

export function mountCatalog(spec, product, context) {
  const { el, facts } = context;
  const target = el("section", "catalog");
  spec.append(target);
  let active;
  let revision;
  let checking = false;
  spec.ontoggle = async () => {
    active?.abort();
    revision = undefined;
    target.replaceChildren();
    if (!spec.open || context.signal.aborted) return;
    active = new AbortController();
    const signal = AbortSignal.any([context.signal, active.signal]);
    const ui = { ...context, signal };
    const status = el("p", "secondary", "Loading specifications…");
    status.setAttribute("role", "status");
    target.append(status);
    try {
      const catalog = await ui.request("products/" + product.id + "/catalog", {
        signal,
      });
      if (signal.aborted) return;
      const sheet = catalog.entry?.sheet;
      if (catalog.stale || (sheet && !sameProduct(sheet.product, product))) {
        status.textContent = "Product changed. Specifications need review.";
        return;
      }
      revision = catalog.revision;
      if (!sheet) {
        status.textContent = "No catalog files or specifications yet.";
        return;
      }
      const source = sheet.sources[0];
      status.textContent =
        sheet.sources.length === 1
          ? origins[source.authority] + " · " + source.title
          : "Catalog · " + sheet.sources.length + " sources";
      const main = keyFacts(sheet);
      if (main.length) target.append(facts(main));
      if (
        sheet.profile.connections.length ||
        sheet.profile.supported_models.length
      )
        matches(target, sheet, revision, ui);
      const fileUI = { ...ui, files: sheet.files };
      const docs = sheet.files.filter((a) => !pictures[a.file.format]);
      if (docs.length > 2) {
        const first =
          docs.find((a) => a.scope === "part" && a.file.format === "step") ??
          docs.find((a) => a.scope === "part") ??
          docs[0];
        downloads(target, [first], fileUI);
        const more = el("details", "kit-disclosure");
        more.append(
          el("summary", null, "More files (" + (docs.length - 1) + ")"),
        );
        downloads(
          more,
          docs.filter((a) => a !== first),
          fileUI,
        );
        target.append(more);
      } else if (docs.length) downloads(target, docs, fileUI);
      const images = sheet.files.filter((a) => pictures[a.file.format]);
      if (images.length) {
        const section = el("details", "kit-disclosure");
        section.append(
          el("summary", null, "Photos & drawings (" + images.length + ")"),
        );
        section.ontoggle = async () => {
          if (
            !section.open ||
            !crypto.subtle ||
            signal.aborted ||
            section.querySelector("img")
          )
            return;
          const first = images[0];
          if (first.file.bytes > 4 * 1024 * 1024) return;
          const image = el("img");
          image.alt = first.label;
          section.querySelector("summary").after(image);
          try {
            const data = await bytes(ui, first);
            if (signal.aborted) return;
            const url = URL.createObjectURL(
              new Blob([data], { type: pictures[first.file.format] }),
            );
            image.onload = image.onerror = () => URL.revokeObjectURL(url);
            image.src = url;
          } catch {
            image.remove();
          }
        };
        downloads(section, images, fileUI);
        target.append(section);
      }
      references(target, sheet, ui);
      target.append(el("p", "eyebrow", "Inventory record"));
      reveal(spec, target.querySelector("button") ?? target);
    } catch {
      if (!signal.aborted)
        status.textContent = "Catalog unavailable. Reopen to retry.";
    }
  };
  return async () => {
    if (revision == null || !spec.open || checking || active.signal.aborted)
      return;
    const { signal } = active;
    checking = true;
    try {
      const updated = await context.request(
        "products/" + product.id + "/catalog",
        { signal },
      );
      if (!signal.aborted && (updated.revision !== revision || updated.stale)) {
        active.abort();
        target.replaceChildren(
          el(
            "p",
            "secondary",
            "Specifications changed. Reopen to see the latest version.",
          ),
        );
      }
    } catch {
      if (!signal.aborted) {
        active.abort();
        target.replaceChildren(
          el(
            "p",
            "secondary",
            "Could not verify current specifications. Reopen to retry.",
          ),
        );
      }
    } finally {
      checking = false;
    }
  };
}
