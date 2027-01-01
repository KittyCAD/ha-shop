// Fusion files are private saved snapshots, never a second machine directory.
// Use the same ledger rows, equipment previews, navigation and picker as stock.
import {
  createSearchPicker,
  createStatusBadge,
  createStatusFilterGroup,
  setButtonBusy,
} from "./kit.js";
import { assembly, partPreview, role } from "./assembly.js";
import { equipmentCard, link, previewFrame } from "./machines.js";
import { indexParts, searchCatalog } from "./search.js";
import { sameProduct, sha256 } from "./catalog.js";

const source = "fusion/documents";
const join = (...values) => values.filter(Boolean).join(" · ");
const count = (n, noun) => n + " " + noun + (n === 1 ? "" : "s");
const mm = (n) => (n == null ? "" : Number(n.toFixed(4)) + " mm");
const kitMatch = (m) => m?.state === "kit";
const identified = (m) => m?.product || kitMatch(m);
const pending = (m) => m && !identified(m) && m.state !== "unmatched";
const status = {
  exact: ["Part match", "success"],
  confirmed: ["Confirmed", "success"],
  catalog: ["Catalog match", "success"],
  kit: ["Kit match", "info"],
  conflict: ["Check specs", "danger"],
  stale: ["Product changed", "warning"],
  ambiguous: ["Multiple products", "warning"],
  review: ["Needs match", "warning"],
  unmatched: ["No match", "neutral"],
};
function badge(m) {
  return createStatusBadge(...(status[m.state] ?? status.review));
}

function title(s) {
  // Recovered files often carry a UUID suffix. Keep the source name intact
  // for search, provenance and disambiguation.
  return (
    s.name
      .replace(/\.[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12}$/i, "")
      .replace(/^_+/, "")
      .trim() || s.name
  );
}
function label(c) {
  return (
    c.name ||
    join(c.kind, mm(c.diameter_mm)) ||
    c.part_number ||
    (c.role === "holder" ? "Unnamed holder" : "Unnamed cutter")
  );
}
function size(c) {
  return join(
    c.diameter_mm && "Ø " + mm(c.diameter_mm),
    c.shank_mm && mm(c.shank_mm) + " shank",
    c.length_mm &&
      mm(c.length_mm) + (c.role === "holder" ? " gauge" : " overall"),
    c.flutes && count(c.flutes, "flute"),
  );
}
function description(c) {
  return join(c.vendor, c.part_number, size(c));
}
// Fusion descriptions are editable and can name a different gauge. Lead
// with the identity and gauge we actually matched, not the free-text label.
function modelName(m) {
  const c = m.component;
  return kitMatch(m) ? [c.vendor, c.part_number].join(" ") : label(c);
}
function modelDetails(m) {
  return kitMatch(m) ? size(m.component) : description(m.component);
}
function matchText(m) {
  return (
    m &&
    join(
      label(m.component),
      description(m.component),
      m.product?.name,
      m.product?.part_number,
      ...(kitMatch(m)
        ? m.kit_references.map((k) => join(k.name, k.part_number))
        : []),
    )
  );
}
function words(s) {
  return s
    .toLocaleLowerCase()
    .replace(/[-_‐‑]/g, "")
    .replace(/(\d)\s+mm\b/g, "$1mm");
}
function includes(text, q) {
  return words(q.trim())
    .split(/\s+/)
    .every((w) => text.includes(w));
}
function element(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text != null) node.textContent = text;
  return node;
}
function action(text, fn, cls = "quiet") {
  const b = element("button", cls, text);
  b.type = "button";
  b.onclick = fn;
  return b;
}
function heading(text) {
  const h = element("h2", "kit-group-heading", text);
  h.tabIndex = -1;
  return h;
}
function field(name, hint) {
  const control = element("label", "", name);
  const search = element("input");
  search.type = "search";
  search.autocomplete = "off";
  search.placeholder = hint;
  control.append(search);
  return [control, search];
}
function details(rows) {
  const dl = element("dl", "kit-detail-list");
  for (const [term, value] of rows) {
    if (value == null || value === "") continue;
    dl.append(element("dt", "", term), element("dd", "", value));
  }
  return dl;
}
function pathStatus(op) {
  if (op.suppressed) return ["Suppressed", "neutral"];
  if (op.error) return ["Error", "danger"];
  if (op.generating) return ["Generating", "info"];
  if (!op.has_toolpath) return ["No toolpath", "neutral"];
  if (op.valid === false) return ["Invalid path", "danger"];
  if (op.warning) return ["Warning", "warning"];
  if (op.valid === true) return ["Generated", "success"];
  return ["Not checked", "neutral"];
}

function schematic(m) {
  if (!m) return null;
  const c = m.component;
  const kind =
    c.role === "holder"
      ? "holder"
      : ({
          "flat end mill": "end_mill",
          "bull nose end mill": "end_mill",
          "ball end mill": "end_mill",
          "face mill": "face_mill",
          "chamfer mill": "chamfer_mill",
          drill: "drill",
          "spot drill": "spot_drill",
          "tap right hand": "tap",
          "tap left hand": "tap",
          reamer: "reamer",
        }[c.kind] ?? "assembly");
  return {
    product: {
      name: modelName(m),
      kind: m.product?.kind ?? kind,
      geometry: { verified: false },
    },
  };
}

function usages(library) {
  const used = new Map();
  for (const { summary: s } of library.documents)
    for (const setup of s.setups)
      for (const key of setup.components) {
        if (!used.has(key)) used.set(key, []);
        used.get(key).push({ s, setup });
      }
  return used;
}

const compare = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

export class FusionPanel {
  constructor(root, controls) {
    this.root = root;
    this.controls = controls;
    this.nav = controls.nav;
    this.filters = {
      designs: { q: "", filter: "all" },
      review: { q: "", filter: "pending" },
    };
    this.controller = new AbortController();
    this.ticket = 0;
  }

  dispose() {
    this.forget();
    this.controller.abort();
    this.ticket++;
    this.root.replaceChildren();
    this.root.hidden = true;
  }

  leave() {
    this.forget();
    this.ticket++;
    this.page = null;
    this.path = null;
    this.loading = false;
    this.sheetPath = null;
    this.rendered = null;
    this.root.replaceChildren();
    this.root.hidden = true;
  }

  request(path, options = {}) {
    return this.controls.request(path, {
      ...options,
      signal: this.controller.signal,
    });
  }

  open(path, items, operator) {
    this.items = items;
    this.operator = operator;
    this.root.hidden = false;
    const base = path.replace(/\/match\/[a-f0-9]+$|\/import$/, "");
    const changed = base !== this.page;
    if (this.path !== path) this.sheetPath = null;
    this.path = path;
    this.page = base;
    if (changed) {
      this.ticket++;
      this.loading = false;
      this.detail = undefined;
      if (!this.designId) this.job = undefined;
      this.forget();
      this.root.replaceChildren();
      if (this.library && !this.designId) this.draw();
    }
    if (!this.library || changed) this.refresh();
    else this.sheet();
  }

  get designId() {
    const id = this.page?.split("/")[2];
    return id === "review" ? null : id;
  }

  async refresh(force = false) {
    if (!this.path || this.busy || (this.loading && !force)) return;
    const ticket = ++this.ticket;
    this.loading = true;
    if (!this.root.childElementCount) {
      const p = element("p", "muted", "Loading setups…");
      p.role = "status";
      this.root.append(p);
    }
    try {
      const [library, detail] = await Promise.all([
        this.request(source),
        this.designId ? this.request(source + "/" + this.designId) : null,
      ]);
      if (ticket !== this.ticket || !this.path) return;
      const changed =
        JSON.stringify([library, detail]) !==
        JSON.stringify([this.library, this.detail]);
      this.library = library;
      this.detail = detail;
      this.matches = new Map(library.components.map((m) => [m.id, m]));
      this.used = usages(library);
      if (changed || force || !this.rendered || this.rendered !== this.page)
        this.draw();
      this.sheet();
    } catch (error) {
      if (ticket !== this.ticket || !this.path) return;
      this.rendered = null;
      this.root.replaceChildren(
        element(
          "p",
          "error",
          error.status === 404
            ? "This saved design is not available."
            : "Could not load saved setups.",
        ),
        action("Retry", () => this.refresh(true)),
      );
      if (this.page !== "/setups") this.root.append(this.back());
    } finally {
      if (ticket === this.ticket) this.loading = false;
    }
  }

  back() {
    const a = link(this.nav, "/setups", "part", "all-setups");
    a.textContent = "All setups";
    return a;
  }

  draw() {
    this.forget();
    const focus = this.root.getRootNode().activeElement;
    const owned = this.root.contains(focus);
    const adjacent = focus?.closest("a.equipment-card")?.nextElementSibling?.id;
    this.root.replaceChildren();
    this.rendered = this.page;
    if (this.detail) this.design();
    else this.collection(this.page === "/setups/review");
    if (owned && focus?.id) {
      const scope = this.root.getRootNode();
      const target =
        scope.getElementById(focus.id) ??
        (adjacent && scope.getElementById(adjacent)) ??
        scope.getElementById("setup-search") ??
        scope.getElementById("setup-select");
      target?.focus({ preventScroll: true });
    }
  }

  collection(review) {
    const { documents, components } = this.library;
    const filter = this.filters[review ? "review" : "designs"];
    const bar = element("div", "kit-filter-toolbar");
    const fieldset = element("div", "kit-filter-search");
    const [control, search] = field(
      review ? "Find a tool or holder" : "Search setups",
      review ? "Name, vendor, part number" : "Design, setup, machine or part",
    );
    search.id = "setup-search";
    search.value = filter.q;
    fieldset.append(control);
    bar.append(fieldset);
    const pendingCount = components.filter(pending).length;
    const tools = link(this.nav, "/setups/review", "part", "review-setups");
    tools.textContent = "Review matches (" + pendingCount + ")";
    const links = element("div", "actions");
    if (review) links.append(this.back());
    else if (documents.length) links.append(tools);
    if (!review && this.operator) {
      const open = action(
        "Import scan",
        () => this.nav.go("/setups/import", { opener: open }),
        documents.length ? "quiet" : "",
      );
      open.id = "import-setups";
      links.append(open);
    }
    if (!documents.length && !review) {
      const empty = element("section", "empty");
      empty.append(
        element("h2", "kit-lead-title", "No saved setups"),
        element(
          "p",
          "muted",
          this.operator
            ? "In Fusion, run Shop Sync → Scan setups for Shop. Import the scan here to match cutters and holders."
            : "Imported Fusion setups will appear here.",
        ),
        links,
      );
      this.root.append(empty);
      return;
    }
    const choices = element("div");
    const status = element("p", "muted");
    status.role = "status";
    const results = element("div", "kit-ledger");
    const rows = review
      ? this.reviewRows(components)
      : this.designRows(documents);
    const options = review
      ? [
          ["pending", "To match"],
          ["holder", "Holders"],
          ["cutter", "Cutters"],
          ...(filter.filter === "kit" || components.some(kitMatch)
            ? [["kit", "Kit matches"]]
            : []),
          ["all", "All"],
        ]
      : [
          ["all", "All"],
          ["pending", "To match"],
          ["attention", "Check paths"],
        ];
    const group = createStatusFilterGroup(choices, {
      label: review ? "Filter tools" : "Filter designs",
      onSelect: (key) => {
        filter.filter = key;
        update();
      },
    });
    const update = () => {
      const shown = rows.filter((row) => includes(row.text, filter.q));
      const counts = options.map(([id, label]) => ({
        id,
        label,
        count: shown.filter((row) => id === "all" || row[id]).length,
      }));
      group.update(counts, filter.filter);
      const selected = shown.filter(
        (row) => filter.filter === "all" || row[filter.filter],
      );
      results.replaceChildren(...selected.map((row) => row.card));
      if (review && filter.filter === "kit") {
        // Several Fusion definitions may refer to one holder code. Neither
        // definitions nor the number of parent kits is an inventory count.
        const codes = new Set(selected.map((row) => row.kitCode));
        status.textContent = join(
          count(codes.size, "part number"),
          count(selected.length, "Fusion definition"),
          "Not stock counts",
        );
      } else if (review) {
        status.textContent =
          count(selected.length, "component") +
          " · One match applies across setups.";
      } else {
        status.textContent = join(
          count(
            selected.reduce((n, r) => n + r.total, 0),
            "setup",
          ),
          count(selected.length, "design"),
          "Fusion",
        );
      }
      if (!selected.length) {
        const text =
          review && !filter.q && filter.filter === "pending"
            ? "Nothing left to match."
            : "No results. Try another search or filter.";
        results.append(element("p", "muted", text));
      }
    };
    search.oninput = () => {
      filter.q = search.value;
      update();
    };
    this.root.append(links, bar, choices, status, results);
    update();
  }

  designRows(documents) {
    const names = new Map();
    for (const { summary: s } of documents)
      names.set(title(s), (names.get(title(s)) ?? 0) + 1);
    return documents.map(({ summary: s }) => {
      const parts = [...new Set(s.setups.flatMap((t) => t.components))].map(
        (id) => this.matches.get(id),
      );
      const missing = parts.filter(pending).length;
      const check = s.setups.reduce((n, t) => n + t.attention, 0);
      const total = s.setups.length;
      const date = s.modified
        ? new Date(s.modified * 1000).toLocaleDateString()
        : null;
      const titleText =
        title(s) + (names.get(title(s)) > 1 ? " · " + s.id.slice(0, 6) : "");
      const meta = join(
        count(total, "setup"),
        count(
          s.setups.reduce((n, t) => n + t.operations, 0),
          "operation",
        ),
        s.folders.at(-1) || s.project,
        date,
      );
      const row = equipmentCard(
        this.nav,
        "/setups/" + s.id,
        "design-" + s.id,
        titleText,
        meta,
      );
      const badges = element("span", "badges kit-row-status");
      if (missing)
        badges.append(createStatusBadge(missing + " to match", "warning"));
      if (check)
        badges.append(createStatusBadge(check + " to check", "danger"));
      if (s.outdated_references)
        badges.append(createStatusBadge("Old references", "warning"));
      if (!badges.childElementCount && parts.length) {
        const kit = parts.find(kitMatch);
        badges.append(
          kit && parts.every(identified)
            ? badge(kit)
            : createStatusBadge(
                parts.every(identified) ? "Matched" : "Reviewed",
              ),
        );
      }
      row.append(badges);
      return {
        card: row,
        total,
        pending: !!missing,
        attention: !!check || s.outdated_references,
        text: words(
          join(
            s.name,
            meta,
            s.project,
            ...s.folders,
            ...s.setups.flatMap((t) => [t.name, t.machine]),
            ...parts.map(matchText),
          ),
        ),
      };
    });
  }

  reviewRows(components) {
    return components
      .map((m) => {
        const c = m.component;
        const uses = this.used.get(m.id) ?? [];
        const n = uses.length;
        // Two definitions can have the same order code and gauge. Show
        // where each one is used so the rows don't look like duplicates.
        const context = kitMatch(m)
          ? uses.map(({ s, setup }) => join(title(s), setup.name))
          : [];
        const preview = previewFrame();
        const card = equipmentCard(
          this.nav,
          this.page + "/match/" + m.id,
          "match-" + m.id,
          modelName(m),
          kitMatch(m)
            ? join(size(c), context[0], n > 1 && "+ " + count(n - 1, "setup"))
            : join(
                c.vendor,
                c.part_number,
                c.role === "holder" ? "Holder" : "Cutter",
                count(n, "setup"),
              ),
          preview,
        );
        const state = element("span", "kit-row-status");
        state.append(badge(m));
        card.append(state);
        this.illustrate(card, () => preview.append(partPreview(schematic(m))));
        return {
          card,
          n,
          pending: pending(m),
          kit: kitMatch(m),
          kitCode: kitMatch(m) ? c.part_number.trim().toLowerCase() : null,
          [c.role]: true,
          text: words(join(matchText(m), context.join(" "))),
        };
      })
      .sort(
        (a, b) =>
          Number(b.pending) - Number(a.pending) ||
          b.n - a.n ||
          compare.compare(a.text, b.text),
      );
  }

  design() {
    const { document: d, matches } = this.detail;
    const top = element("div", "actions");
    top.append(this.back());
    if (d.web_url) {
      const a = element("a", "part", "Open in Fusion");
      a.href = d.web_url;
      a.target = "_blank";
      a.rel = "noreferrer noopener";
      top.append(a);
    }
    const titleNode = element("h2", "kit-lead-title", title(d));
    titleNode.title = d.name;
    this.root.append(
      top,
      titleNode,
      element(
        "p",
        "muted",
        join(
          d.project,
          ...d.folders,
          "v" + d.version,
          d.modified && new Date(d.modified * 1000).toLocaleDateString(),
        ),
      ),
    );
    if (d.outdated_references)
      this.root.append(
        element(
          "p",
          "warning",
          "Fusion reports outdated references. Check the source design.",
        ),
      );
    if (!d.setups.length) {
      this.root.append(element("p", "muted", "This version has no setups."));
      return;
    }
    const bySetup = new Map(
      this.detail.saved.summary.setups.map((s) => [
        s.id,
        {
          pending: s.components.filter((id) => pending(this.matches.get(id)))
            .length,
          attention: s.attention,
        },
      ]),
    );
    if (this.job?.id !== this.designId || this.job?.version !== d.version) {
      const { q, filter } = this.filters.designs;
      const matching = d.setups.filter((s) =>
        includes(
          words(
            join(
              s.name,
              s.machine,
              ...s.operations.flatMap((op) => [
                matchText(matches[op.cutter]),
                matchText(matches[op.holder]),
              ]),
            ),
          ),
          q,
        ),
      );
      const selected = (s) => bySetup.get(s.id)[filter] > 0;
      const first =
        matching.find(selected) ??
        d.setups.find(selected) ??
        matching[0] ??
        d.setups[0];
      this.job = {
        id: this.designId,
        version: d.version,
        setup: first.id,
        filter: selected(first) ? filter : "all",
        expanded: new Set(),
      };
    }
    const choice = element("label", "", "Setup");
    const selector = element("select");
    selector.id = "setup-select";
    for (const [i, s] of d.setups.entries()) {
      const counts = bySetup.get(s.id);
      const text = join(
        i + 1 + ". " + s.name,
        counts.pending && counts.pending + " to match",
        counts.attention && counts.attention + " to check",
      );
      selector.add(new Option(text, s.id));
    }
    choice.append(selector);
    const body = element("section");
    body.ariaLabel = "Setup operations";
    const display = () => {
      const setup =
        d.setups.find((s) => s.id === this.job.setup) ?? d.setups[0];
      selector.value = String(setup.id);
      body.replaceChildren();
      const attrs = join(
        setup.machine,
        setup.material,
        setup.stock_mode?.replaceAll("_", " "),
        ...setup.fixtures,
      );
      if (attrs) body.append(element("p", "muted", attrs));
      const filters = element("div");
      const list = element("div", "kit-ledger");
      const rows = setup.operations.map((op) => {
        const cutter = matches[op.cutter],
          holder = matches[op.holder];
        const [state, tone] = pathStatus(op);
        const details = element("details", "kit-disclosure");
        const head = element("summary", "kit-record-row equipment-card");
        head.id = "operation-" + op.id;
        const copy = element("span", "kit-row-copy");
        const tool = op.number ? "T" + op.number : "";
        const cutterName =
          cutter?.product?.name ||
          cutter?.component.name ||
          cutter?.component.kind;
        const holderName = kitMatch(holder)
          ? join(modelName(holder), modelDetails(holder))
          : holder?.product?.name ||
            holder?.component.name ||
            holder?.component.part_number;
        copy.append(
          element("span", "equipment-card-name", join(tool, op.name)),
          element(
            "span",
            "equipment-card-meta",
            join(
              cutterName,
              holderName || (cutter ? "No holder in Fusion" : op.strategy),
            ),
          ),
        );
        const badges = element("span", "badges kit-row-status");
        const needs = [cutter, holder].some(pending);
        badges.append(createStatusBadge(state, tone));
        if (needs) {
          const part = pending(cutter)
            ? pending(holder)
              ? "both"
              : "cutter"
            : "holder";
          badges.append(
            createStatusBadge(
              this.operator ? "Match " + part : "Needs match",
              "warning",
            ),
          );
        } else if (kitMatch(holder)) badges.append(badge(holder));
        if (cutter) {
          const preview = previewFrame();
          preview.classList.add("kit-row-media");
          head.append(preview);
          this.illustrate(details, () =>
            preview.append(
              assembly(
                { cutter: schematic(cutter), holder: schematic(holder) },
                true,
              ),
            ),
          );
        }
        head.append(copy, badges);
        details.append(head);
        const expand = () => {
          if (details.childElementCount > 1) return;
          details.append(this.operation(op, cutter, holder));
        };
        if (this.job.expanded.has(op.id)) {
          details.open = true;
          expand();
        }
        details.ontoggle = () => {
          if (!details.isConnected) return;
          if (details.open) {
            this.job.expanded.add(op.id);
            expand();
          } else this.job.expanded.delete(op.id);
        };
        return {
          details,
          pending: needs,
          attention:
            !op.suppressed &&
            (!op.has_toolpath ||
              op.warning ||
              op.error ||
              op.generating ||
              op.valid !== true),
        };
      });
      const group = createStatusFilterGroup(filters, {
        label: "Filter operations",
        onSelect: (key) => {
          this.job.filter = key;
          update();
        },
      });
      const update = () => {
        const options = [
          ["all", "All"],
          ["pending", "To match"],
          ["attention", "Check paths"],
        ];
        group.update(
          options.map(([id, label]) => ({
            id,
            label,
            count: rows.filter((row) => id === "all" || row[id]).length,
          })),
          this.job.filter,
        );
        const visible = rows.filter(
          (row) => this.job.filter === "all" || row[this.job.filter],
        );
        list.replaceChildren(...visible.map((row) => row.details));
        if (!visible.length)
          list.append(element("p", "muted", "No operations in this view."));
      };
      body.append(filters, list);
      update();
    };
    selector.onchange = () => {
      this.job.setup = Number(selector.value);
      this.job.filter = "all";
      this.forget();
      display();
    };
    this.root.append(choice, body);
    display();
    if (d.programs.length) {
      const programs = element("details", "kit-disclosure");
      programs.append(element("summary", "", "NC program order"));
      const operations = new Map(
        d.setups.flatMap((s) => s.operations.map((op) => [op.id, op])),
      );
      for (const nc of d.programs) {
        const order = element("ol");
        for (const id of nc.operations) {
          const op = operations.get(id);
          if (op)
            order.append(
              element(
                "li",
                "",
                join(op.number ? "T" + op.number : "", op.name),
              ),
            );
        }
        programs.append(heading(join(nc.name, nc.post)), order);
      }
      this.root.append(programs);
    }
    this.root.append(
      element(
        "p",
        "muted",
        "Saved Fusion data and schematics only. Check the setup in Fusion and verify what’s loaded at the machine.",
      ),
    );
  }

  operation(op, cutter, holder) {
    const body = element("div");
    const rows = [
      ["Strategy", op.strategy],
      ["Preset", op.preset],
      ["Spindle", op.spindle_rpm && Math.round(op.spindle_rpm) + " rpm"],
      ["Feed", op.feed_mm_min && Number(op.feed_mm_min.toFixed(2)) + " mm/min"],
      ["Gauge length", mm(op.assembly_gauge_mm)],
      [
        "Offsets",
        join(
          op.length_offset && "H" + op.length_offset,
          op.diameter_offset && "D" + op.diameter_offset,
        ),
      ],
    ];
    const parts = [
      ["Cutter", cutter],
      ["Holder", holder],
    ];
    if (pending(holder) && !pending(cutter)) parts.reverse();
    for (const [name, m] of parts) {
      if (!m) continue;
      const c = m.component;
      const linkTo = link(
        this.nav,
        this.page + "/match/" + m.id,
        "part",
        "operation-" + op.id + "-" + c.role,
      );
      if (kitMatch(m))
        linkTo.textContent =
          m.kit_references.length === 1 ? "View kit" : "View kits";
      else if (!this.operator) linkTo.textContent = "View details";
      else
        linkTo.textContent = m.product
          ? "Change match"
          : "Match " + name.toLowerCase();
      const row = element(
        "section",
        "kit-ledger-row kit-record-row equipment-card",
      );
      const copy = element("div", "kit-row-copy");
      copy.append(
        element(
          "span",
          "equipment-card-name",
          join(name, m.product?.name ?? modelName(m)),
        ),
        element("span", "equipment-card-meta", modelDetails(m)),
      );
      const actions = element("div", "actions kit-row-status");
      if (m.state !== "review") actions.append(badge(m));
      actions.append(linkTo);
      row.append(copy, actions);
      body.append(row);
    }
    if (rows.some(([, value]) => value)) body.append(details(rows));
    return body;
  }

  sheet() {
    if (this.path === this.page || this.path === this.sheetPath) return;
    this.sheetPath = this.path;
    if (this.path === "/setups/import") return this.importSheet();
    const id = this.path.split("/match/")[1];
    const m = this.matches?.get(id);
    if (!m) {
      this.controls
        .show("Component unavailable")
        .append(element("p", "muted", "Refresh to see the latest setups."));
      return;
    }
    const c = m.component;
    const name = c.role === "holder" ? "holder" : "cutter";
    const body = this.controls.show(
      kitMatch(m)
        ? "Kit holder"
        : this.operator
          ? "Match " + name
          : "Fusion " + name,
    );
    const used = this.used.get(m.id) ?? [];
    const line = element("div", "badges");
    line.append(
      badge(m),
      element("span", "muted", count(used.length, "setup")),
    );
    body.append(line);
    if (kitMatch(m)) {
      body.append(element("h3", "", join(modelName(m), modelDetails(m))));
      if (c.name) body.append(element("p", "muted", "Fusion label: " + c.name));
      body.append(
        element(
          "p",
          "muted",
          "No loose spare is counted. Check the kit before use.",
        ),
      );
    } else {
      body.append(
        element("h3", "", modelName(m)),
        element("p", "muted", modelDetails(m)),
      );
    }
    const productLink = (product) => {
      const item = this.items.find(
        (i) => !i.stock.retired && sameProduct(product, i.product),
      );
      const meta = join(product.manufacturer, product.part_number);
      if (!item) return element("p", "", join(product.name, meta));
      return equipmentCard(
        this.nav,
        "/item/" + item.id,
        "part-" + product.id,
        product.name,
        join(meta, item.stock.details.location),
      );
    };
    if (m.product) body.append(heading("Shop product"), productLink(m.product));
    if (m.state === "conflict")
      body.append(
        element(
          "p",
          "warning",
          "The part number matches but the type or dimensions disagree. Check the source and Shop specs.",
        ),
      );
    if (m.state === "stale")
      body.append(
        element(
          "p",
          "warning",
          "The previously confirmed product changed or retired. Choose again.",
        ),
      );
    if (m.kit_references.length) {
      body.append(heading(kitMatch(m) ? "Listed in" : "Related kits"));
      if (!kitMatch(m))
        body.append(
          element(
            "p",
            "muted",
            "A kit reference is not a separate tool in inventory.",
          ),
        );
      const kits = element("div", "kit-ledger");
      for (const kit of m.kit_references) kits.append(productLink(kit));
      body.append(kits);
    }
    if (this.operator && kitMatch(m)) {
      const change = element("details", "kit-disclosure");
      change.append(element("summary", "", "Change match"));
      this.picker(change, m, name);
      body.append(change);
    } else if (this.operator) this.picker(body, m, name);
    if (used.length) {
      const uses = element("details", "kit-disclosure");
      uses.append(element("summary", "", "Where it’s used"));
      const ul = element("ul", "kit-ledger");
      for (const { s, setup } of used) {
        const li = element("li", "kit-ledger-row");
        const go = action(join(title(s), setup.name), () => {
          this.job = {
            id: s.id,
            version: s.version,
            setup: setup.id,
            filter: "all",
            expanded: new Set(),
          };
          this.nav.go("/setups/" + s.id);
          if (this.detail && this.designId === s.id) this.draw();
        });
        li.append(go);
        ul.append(li);
      }
      uses.append(ul);
      body.append(uses);
    }
  }

  picker(body, m, name) {
    const group = element("section");
    const [control, fieldInput] = field(
      "Find a " + name + " in Shop",
      "Name, part number or size",
    );
    const results = element("div");
    results.id = "fusion-options";
    results.dataset.pickerResults = "";
    const note = element("p", "muted");
    note.dataset.pickerStatus = "";
    const chosen = element("p");
    chosen.role = "status";
    const actions = element("div", "actions");
    const msg = element("p", "error");
    msg.role = "alert";
    msg.hidden = true;
    const unique = new Map();
    for (const item of this.items)
      if (!item.stock.retired && role(item.product.kind) === m.component.role)
        unique.set(item.product.id, item);
    const values = [...unique.values()];
    const idx = new Map(values.map((i) => [i.id, indexParts([i], [])]));
    const commit = async (choice, button) => {
      if (this.busy || this.controller.signal.aborted) return;
      this.busy = true;
      const path = this.path;
      msg.hidden = true;
      group.inert = true;
      setButtonBusy(button, true);
      try {
        await this.request("fusion/components/" + m.id + "/match", {
          method: "PUT",
          body: choice,
          headers: {
            "Idempotency-Key": this.controls.uid(),
            "If-Match": '"' + m.revision + '"',
          },
        });
        if (this.controller.signal.aborted) return;
        this.library = null;
        if (path === this.path && body.contains(group)) {
          this.busy = false;
          this.controls.notice(
            choice.action === "link"
              ? "Match saved for " +
                  count(this.used.get(m.id)?.length ?? 1, "setup") +
                  "."
              : "Match updated.",
          );
          this.controls.dismiss();
        }
      } catch (e) {
        if (this.controller.signal.aborted || this.path !== path) return;
        msg.textContent =
          e.status === 412
            ? "Someone updated this match. Close and refresh before choosing again."
            : e.status === 409
              ? "The product changed or its specifications disagree. Check the type and dimensions."
              : "Could not save the match. Refresh and try again.";
        msg.hidden = false;
      } finally {
        this.busy = false;
        if (this.path && this.path !== path && !this.library) this.refresh();
        group.inert = false;
        setButtonBusy(button, false);
      }
    };
    let selected;
    const choose = action(
      "Save match",
      () => {
        if (selected) commit({ action: "link", product: selected }, choose);
      },
      "",
    );
    choose.hidden = true;
    const select = (product) => {
      const { id, name, manufacturer, part_number, kind } = product;
      selected = { id, name, manufacturer, part_number, kind };
      chosen.textContent = join(name, manufacturer, part_number);
      choose.hidden = false;
      choose.focus();
    };
    const suggestions = element("div", "actions");
    for (const p of m.candidates) {
      const b = action(join(p.name, p.manufacturer, p.part_number), () =>
        select(p),
      );
      suggestions.append(b);
    }
    if (suggestions.childElementCount)
      group.append(heading("Matching order codes"), suggestions);
    group.append(control, results, note, chosen, actions);
    createSearchPicker(group, {
      label: "Shop " + name + "s",
      search: (q) =>
        searchCatalog(values, q, idx)
          .slice(0, 25)
          .map((i) => ({
            id: i.product.id,
            label: i.product.name,
            description: join(
              i.product.manufacturer,
              i.product.part_number,
              i.stock.details.location,
            ),
          })),
      onSelect: ({ id }) => select(unique.get(id).product),
    });
    fieldInput.addEventListener("input", () => {
      selected = null;
      choose.hidden = true;
      chosen.textContent = "";
    });
    actions.append(choose);
    if (m.state !== "unmatched") {
      const reject = action("Leave unmatched", () =>
        commit({ action: "unmatch" }, reject),
      );
      actions.append(reject);
    }
    if (m.revision && m.decision?.choice.action !== "reset") {
      const reset = action("Use automatic match", () =>
        commit({ action: "reset" }, reset),
      );
      actions.append(reset);
    }
    body.append(
      element(
        "p",
        "muted",
        "Applies to this component across saved setups. No stock or machine changes.",
      ),
      group,
      msg,
    );
  }

  importSheet() {
    const body = this.controls.show("Import Fusion scan");
    if (!this.operator) {
      body.append(element("p", "muted", "An operator can import a scan."));
      return;
    }
    const intro = element(
      "p",
      "",
      "Run Scan setups for Shop in Fusion, then choose its private .jsonl file. Only saved setups are imported. Inventory and machine placements stay unchanged.",
    );
    const field = element("label", "", "Scan file");
    const file = element("input");
    file.type = "file";
    file.accept = ".jsonl,.ndjson";
    field.append(file);
    const progress = element("p", "muted");
    progress.role = "status";
    const error = element("p", "error");
    error.role = "alert";
    error.hidden = true;
    let batch = [];
    const apply = action(
      "Import scan",
      async () => {
        if (!batch.length || this.busy) return;
        const current = () =>
          body.contains(file) &&
          this.path === "/setups/import" &&
          !this.controller.signal.aborted;
        let accepted = 0;
        this.busy = true;
        error.hidden = true;
        file.disabled = true;
        setButtonBusy(apply, true);
        try {
          for (const record of batch) {
            if (!current()) return;
            progress.textContent =
              "Importing " + (accepted + 1) + " of " + batch.length + "…";
            const key = crypto.subtle
              ? "scan-" +
                (await sha256(new TextEncoder().encode(JSON.stringify(record))))
              : this.controls.uid();
            if (!current()) return;
            await this.request(source, {
              method: "POST",
              body: record,
              headers: { "Idempotency-Key": key },
            });
            accepted++;
            this.library = null;
          }
          if (current()) {
            this.controls.notice("Imported " + count(accepted, "design") + ".");
            this.busy = false;
            this.controls.dismiss();
          }
        } catch (e) {
          if (!current()) return;
          progress.textContent =
            count(accepted, "design") +
            " accepted. Retrying the scan won’t duplicate them.";
          error.textContent =
            "Design " +
            (accepted + 1) +
            (e.status === 409
              ? " conflicts with a saved version. Export a fresh scan."
              : " could not be imported. Check the scan and retry.");
          error.hidden = false;
        } finally {
          this.busy = false;
          file.disabled = false;
          setButtonBusy(apply, false);
          if (!current() && this.path && !this.library) this.refresh();
        }
      },
      "",
    );
    apply.disabled = true;
    file.onchange = async () => {
      const chosen = file.files[0];
      batch = [];
      progress.textContent = "";
      apply.disabled = true;
      error.hidden = true;
      if (!chosen) return;
      try {
        if (chosen.size > 32 * 1024 * 1024) throw new RangeError();
        const contents = await chosen.text();
        if (chosen !== file.files[0] || !body.contains(file)) return;
        const records = contents
          .split(/\r?\n/)
          .filter(Boolean)
          .map((s) => JSON.parse(s));
        if (
          !records.length ||
          records.some(
            (r) =>
              r?.schema !== 1 ||
              !Array.isArray(r.setups) ||
              !r.file_id ||
              !r.version_id ||
              new Blob([JSON.stringify(r)]).size > 1024 * 1024,
          )
        )
          throw new TypeError();
        const setups = records.flatMap((r) => r.setups);
        const operations = setups.reduce((n, s) => n + s.operations.length, 0);
        progress.textContent = join(
          count(records.length, "design"),
          count(setups.length, "setup"),
          count(operations, "operation"),
        );
        batch = records;
        apply.disabled = false;
      } catch (e) {
        if (chosen !== file.files[0] || !body.contains(file)) return;
        error.textContent =
          e instanceof RangeError
            ? "Use the ha-shop CLI for files over 32 MiB."
            : "Choose a .jsonl file from Scan setups for Shop.";
        error.hidden = false;
      }
    };
    body.append(intro, field, progress, error, apply);
  }

  illustrate(node, build) {
    this.observed ??= new Set();
    this.observed.add(node);
    this.controls.illustrate(node, build);
  }

  forget() {
    for (const node of this.observed ?? []) this.controls.unobserve(node);
    this.observed?.clear();
  }
}
