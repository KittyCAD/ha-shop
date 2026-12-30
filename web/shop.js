import {
  createAppNavigation,
  createStatusBadge,
  createStatusFilterGroup,
  dismissOnBackdrop,
  isPlainNavigationClick,
  mountAppShell,
  setButtonBusy,
  setButtonIcon,
  setNotice,
} from "./kit.js";

const kinds = {
  machine: "Machine",
  drill: "Drill",
  spot_drill: "Spot drill",
  end_mill: "End mill",
  face_mill: "Face mill",
  chamfer_mill: "Chamfer mill",
  tap: "Tap",
  reamer: "Reamer",
  insert: "Insert",
  holder: "Holder",
  collet: "Collet",
  extension: "Extension",
  vise: "Vise",
  jaw: "Jaw",
  plate: "Plate",
  fixture: "Fixture",
  consumable: "Consumable",
  assembly: "Assembly",
  other: "Other",
};

const glyphs = {
  drill: "M9 2h6v7l-6 4V2Zm6 7v5l-6 4v-5m6 1v5l-3 3-3-2v-2",
  end_mill: "M8 2h8v8H8zM8 10v12h8V10m-8 5 8-5m-8 11 8-5m-3 6 3-2",
  machine:
    "M3 4h18v16H3zM3 16h18M16 4v12M6 7h7v6H6zM8 20v2m8-2v2m2-14h1m-1 3h1",
  holder: "M8 2h8l2 8H6zM4 10h16v4H4zM8 14v4l2 4h4l2-4v-4m-8 4h8",
  vise: "M2 5h6v7h8V5h6v12H2zM2 9h6m8 0h6M5 17v3h14v-3M11 15h2",
  plate: "M3 3h18v18H3zM7 7h1m8 0h1M7 12h1m8 0h1M7 17h1m8 0h1",
  other: "m3 7 9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5m-9 5v10M7.5 4.5l9 5",
};
function glyph(kind) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const path = document.createElementNS(svg.namespaceURI, "path");
  const family =
    {
      spot_drill: "drill",
      reamer: "drill",
      tap: "drill",
      face_mill: "end_mill",
      chamfer_mill: "end_mill",
      collet: "holder",
      extension: "holder",
      jaw: "vise",
      fixture: "plate",
      insert: "plate",
    }[kind] ?? kind;
  path.setAttribute("d", glyphs[family] ?? glyphs.other);
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("glyph");
  svg.append(path);
  return svg;
}

const low = ({ stock: s }) =>
  s.details.minimum != null && s.available < s.details.minimum;
const filters = [
  ["all", "All", "neutral", () => true],
  ["mounted", "In use", "info", (i) => i.mounts.length > 0],
  ["broken", "Broken", "danger", (i) => i.stock.broken > 0],
  ["count", "Needs count", "warning", (i) => i.stock.needs_count],
  ["low", "Low stock", "warning", low],
  ["reorder", "Reorder", "info", (i) => i.stock.reorder_requested],
  ["retired", "Retired", "neutral", (i) => i.stock.retired],
];
const measurements = {
  diameter_mm: "Diameter",
  length_mm: "Overall length",
  cutting_length_mm: "Cutting length",
  shank_mm: "Shank",
  flutes: "Flutes",
  tip_angle_deg: "Tip angle",
  jaw_width_mm: "Jaw width",
  clamping_range_mm: "Clamping range",
  interface: "Interface",
  material: "Material",
};
const links = {
  manual_url: "Manual",
  step_url: "STEP model",
  image_url: "Photo",
  reorder_url: "Supplier",
};
const historyLabels = {
  created: "Added to inventory",
  purchased: "Ramp purchase to count",
  broken: "Reported broken",
  repaired: "Repaired",
  received: "Received",
  counted: "Count confirmed",
  installed: "Installed",
  removed: "Removed",
  discarded: "Discarded",
  moved: "Moved",
  reorder_requested: "Reorder requested",
  reorder_resolved: "Reorder resolved",
  updated: "Details updated",
  retired: "Retired",
  restored: "Restored",
  revised: "Product revised",
  undo: "Change reversed",
};
const join = (...parts) => parts.filter(Boolean).join(" · ");
function label(item) {
  const { product: p } = item;
  return join(kinds[p.kind], p.manufacturer, p.part_number);
}
function matches(item, search) {
  const p = item.product;
  const values = [
    item.id,
    p.id,
    p.name,
    label(item),
    p.description,
    item.stock.details.location,
    item.stock.details.serial,
    ...item.mounts.flatMap((m) => [m.machine_id, m.slot]),
  ];
  const haystack = values.join(" ").toLocaleLowerCase();
  return search.split(/\s+/).every((word) => haystack.includes(word));
}
function place(m) {
  return m.machine_id + " / " + m.slot;
}
function uid() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) =>
    n.toString(16).padStart(2, "0"),
  ).join("");
}
function el(tag, className, text) {
  const result = document.createElement(tag);
  if (className) result.className = className;
  if (text != null) result.textContent = text;
  return result;
}
function button(text, fn, className = "quiet") {
  const control = el("button", className, text);
  control.type = "button";
  control.addEventListener("click", fn);
  return control;
}
function input(form, name, title, value, options = {}) {
  const { choices, type = "text", required, full, hint } = options;
  const wrapper = el("label", full ? "wide" : "");
  wrapper.append(el("span", null, title));
  const control = el(choices ? "select" : "input");
  control.name = name;
  control.required = Boolean(required);
  if (choices) {
    for (const [id, display] of Object.entries(choices))
      control.add(new Option(display, id));
  } else {
    control.type = type;
    if (type === "number") {
      control.min = String(options.min ?? 0);
      control.max = "1000000";
      control.step = options.step ?? "1";
      control.inputMode = control.step === "any" ? "decimal" : "numeric";
    } else {
      control.maxLength = options.max ?? 120;
      if (options.pattern) control.pattern = options.pattern;
    }
    control.placeholder = hint ?? "";
  }
  if (value != null) control.value = String(value);
  wrapper.append(control);
  form.append(wrapper);
  return control;
}
function facts(lines) {
  const details = el("dl", "facts");
  for (const [title, value] of lines) {
    if (value == null || value === "") continue;
    const pair = el("div");
    pair.append(el("dt", null, title), el("dd", null, String(value)));
    details.append(pair);
  }
  return details;
}

const styleSheets = Promise.all(
  ["kit.css", "shop.css"].map(async (name) => {
    const response = await fetch(new URL("./" + name, import.meta.url));
    if (!response.ok) throw new Error("Unable to load the Shop styles.");
    const sheet = new CSSStyleSheet();
    sheet.replaceSync((await response.text()).replaceAll(":root", ":host"));
    return sheet;
  }),
);

class ShopPanel extends HTMLElement {
  #root = this.attachShadow({ mode: "open" });
  #hass;
  #token;
  #started = false;
  #auth = false;
  #generation = 0;
  #items = [];
  #active = "all";
  #role = "reader";
  #busy = false;
  #timer;
  #route = "/";
  #opener;
  #nav;
  #shell;
  #statuses;
  #pending;
  #standalone;

  set hass(hass) {
    this.#hass = hass;
    const dark = hass.themes?.darkMode;
    if (typeof dark === "boolean") this.dataset.theme = dark ? "dark" : "light";
    if (this.#started && !this.#auth) this.#connect();
  }

  connectedCallback() {
    this.#standalone = this.hasAttribute("standalone");
    this.#start().catch(() => {
      this.#root.replaceChildren(
        el("p", "error", "Shop could not load. Refresh this page."),
      );
    });
  }

  disconnectedCallback() {
    this.#started = false;
    this.#auth = false;
    this.#token = null;
    this.#generation++;
    this.#nav?.stop();
    clearInterval(this.#timer);
  }

  #get = (id) => this.#root.getElementById(id);

  async #start() {
    this.#root.adoptedStyleSheets = await styleSheets;
    if (!this.isConnected) return;
    // Only constant application markup goes through the HTML parser.
    this.#root.innerHTML = `
      <header></header>
      <main>
        <form id="login" hidden>
          <h1>Connect to Shop</h1>
          <p>Use a Shop API credential. It stays in this tab until you sign out or reload.</p>
          <label>API credential<input name="credential" type="password" autocomplete="off" required></label>
          <button>Connect</button>
        </form>
        <p id="notice"></p>
        <p id="problem" role="alert" hidden></p>
        <section id="inventory" aria-label="Inventory" hidden>
          <div class="tools">
            <input id="search" type="search" placeholder="Search inventory" aria-label="Search inventory">
            <select id="kind" aria-label="Category"><option value="">All types</option></select>
          </div>
          <div id="filters"></div>
          <h1 class="sr" id="result-count" aria-live="polite">Inventory</h1>
          <ul id="rows" aria-labelledby="result-count"></ul>
          <section id="empty" hidden></section>
        </section>
      </main>
      <footer></footer>
      <dialog id="dialog" class="dialog-panel" aria-labelledby="heading">
        <div class="dialog-heading">
          <h2 id="heading" tabindex="-1"></h2>
          <button type="button" id="close" class="quiet" aria-label="Close">Close</button>
        </div>
        <div id="body" class="dialog-body"></div>
        <div class="dialog-footer" id="bottom" hidden></div>
      </dialog>`;
    const refresh = button("Refresh", () => this.#refresh(true));
    setButtonIcon(refresh, "refresh", "Refresh inventory");
    refresh.id = "refresh";
    const add = button(
      "Add item",
      () => this.#nav.go("/new", { opener: add }),
      "",
    );
    add.id = "add";
    add.hidden = true;
    const actions = [refresh, add];
    if (this.#standalone) {
      const exit = button("Sign out", () => this.#signOut());
      exit.id = "sign-out";
      exit.hidden = true;
      actions.push(exit);
    }
    this.#shell = mountAppShell({
      header: this.#root.querySelector("header"),
      footer: this.#root.querySelector("footer"),
      name: "Shop",
      actions,
      brand: [glyph("vise")],
      sourceUrl: "https://github.com/KittyCAD/ha-shop",
      homeUrl: location.pathname,
    });
    if (!this.#standalone) {
      const menu = button("Menu", () =>
        this.dispatchEvent(
          new CustomEvent("hass-toggle-menu", {
            bubbles: true,
            composed: true,
          }),
        ),
      );
      menu.id = "menu";
      menu.setAttribute("aria-label", "Toggle sidebar");
      menu.textContent = "☰";
      this.#root.querySelector("header").prepend(menu);
    }
    this.#root.querySelector(".wordmark").addEventListener("click", (event) => {
      if (isPlainNavigationClick(event)) {
        event.preventDefault();
        this.#reset();
        this.#nav.go("/");
      }
    });
    for (const [id, title] of Object.entries(kinds))
      this.#get("kind").add(new Option(title, id));
    this.#get("kind").onchange = this.#get("search").oninput = () =>
      this.#render();
    this.#statuses = createStatusFilterGroup(this.#get("filters"), {
      label: "Inventory status",
      onSelect: (id) => {
        this.#active = id;
        this.#render();
        this.#get("filters")
          .querySelector('[aria-pressed="true"]')
          ?.scrollIntoView({ block: "nearest", inline: "nearest" });
      },
    });
    setNotice(this.#get("notice"), "");
    const dialog = this.#get("dialog");
    this.#get("close").onclick = () => this.#dismiss();
    dialog.oncancel = (event) => {
      event.preventDefault();
      this.#dismiss();
    };
    dismissOnBackdrop(dialog, () => this.#dismiss());
    this.#nav = createAppNavigation({
      scope: "haShop",
      base: new URL(location.pathname, location.origin),
      parse: (path) =>
        /^\/(?:new|item\/[a-zA-Z0-9_-]{1,96})?$/.test(path) ? path : null,
      format: (route) => route,
      fallback: () => "/",
      render: (route, opener) => {
        this.#route = route;
        if (opener) this.#opener = opener;
        this.#showRoute();
      },
    });
    this.#nav.start();
    this.#get("login").onsubmit = (event) => {
      event.preventDefault();
      const control = this.#get("login").elements.credential;
      this.#token = control.value.trim();
      control.value = "";
      this.#connect();
    };
    this.#started = true;
    if (this.#standalone) this.#get("login").hidden = false;
    else if (this.#hass) this.#connect();
    this.#timer = setInterval(() => {
      if (this.#auth && !dialog.open && !document.hidden && !this.#busy)
        this.#refresh(false);
    }, 45000);
  }

  #signOut() {
    this.#generation++;
    this.#token = null;
    this.#auth = false;
    this.#pending = null;
    this.#items = [];
    this.#role = "reader";
    this.#get("inventory").hidden = true;
    this.#get("add").hidden = true;
    this.#get("sign-out").hidden = true;
    this.#get("login").hidden = false;
    this.#root.querySelector("#rows").replaceChildren();
    this.#get("dialog").close();
    this.#get("body").replaceChildren();
    this.#get("heading").textContent = "";
    this.#shell.setStatus("Signed out");
    setNotice(this.#get("notice"), "");
    this.#reset();
    this.#nav.go("/", { replace: true });
    this.#get("login").elements.credential.focus();
  }

  async #request(path, options = {}) {
    const init = {
      method: options.method ?? "GET",
      headers: { ...options.headers },
      redirect: "error",
      cache: "no-store",
      signal: AbortSignal.timeout(28000),
    };
    if (options.body) {
      init.headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(options.body);
    }
    let response;
    if (this.#standalone) {
      init.headers.Authorization = "Bearer " + this.#token;
      response = await fetch("/v1/" + path, init);
    } else {
      response = await this.#hass.fetchWithAuth(
        "/api/ha_shop/v1/" + path,
        init,
      );
    }
    if (!response.ok) {
      const reasons = {
        400: "Check the details, quantities and links.",
        401: "The credential was rejected. Sign in again.",
        403: "You do not have permission for this action.",
        404: "This record was not found.",
        409: "Check for a duplicate ID, part or occupied position.",
        412: "This item changed. Close it, refresh inventory and try again.",
      };
      const error = new Error(
        reasons[response.status] ??
          "Shop is unavailable. Check the connection and retry.",
      );
      error.status = response.status;
      throw error;
    }
    return response.json();
  }

  async #connect() {
    if (this.#pending || this.#auth) return;
    this.#pending = true;
    try {
      await this.#refresh(true);
    } finally {
      this.#pending = false;
    }
  }

  async #refresh(announce) {
    if ((this.#standalone && !this.#token) || this.#busy || !this.#started)
      return;
    const generation = ++this.#generation;
    const refresh = this.#get("refresh");
    setButtonBusy(refresh, true);
    this.#get("problem").hidden = true;
    try {
      const [info, snapshot] = await Promise.all([
        this.#request("system"),
        this.#request("inventory?include_retired=true"),
      ]);
      if (generation !== this.#generation || !this.isConnected) return;
      const first = !this.#auth;
      const changed =
        snapshot.cursor !== this.cursor || first || info.access !== this.#role;
      this.cursor = snapshot.cursor;
      this.#items = snapshot.items.sort(
        (a, b) =>
          a.product.name.localeCompare(b.product.name, undefined, {
            numeric: true,
          }) || a.id.localeCompare(b.id),
      );
      this.#role = info.access;
      this.#auth = true;
      this.#get("login").hidden = true;
      this.#get("inventory").hidden = false;
      this.#get("add").hidden = this.#role !== "operator";
      if (this.#standalone) this.#get("sign-out").hidden = false;
      this.#shell.setVersion("v" + info.version);
      this.#shell.setStatus(
        this.#role === "reader" ? "Read only" : "Connected",
        "ok",
      );
      if (changed) this.#render();
      if (first) this.#showRoute();
      if (announce && !first)
        setNotice(this.#get("notice"), "Inventory refreshed.");
      else if (first) setNotice(this.#get("notice"), "");
    } catch (error) {
      if (generation !== this.#generation) return;
      if (error.status === 401 && this.#standalone) this.#signOut();
      this.#shell.setStatus("Unavailable", "error");
      const problem = this.#get("problem");
      problem.textContent =
        (error.status ? error.message : "Could not refresh inventory.") +
        (this.#auth ? " Showing the last saved results." : "");
      problem.hidden = false;
    } finally {
      setButtonBusy(refresh, false);
    }
  }

  #reset() {
    this.#active = "all";
    this.#get("kind").value = "";
    this.#get("search").value = "";
    this.#render();
  }

  #render() {
    const kind = this.#get("kind").value;
    const search = this.#get("search").value.trim().toLocaleLowerCase();
    const matched = this.#items.filter(
      (i) => (!kind || i.product.kind === kind) && matches(i, search),
    );
    const active = matched.filter((i) => !i.stock.retired);
    const subset = (id) => (id === "retired" ? matched : active);
    const groups = filters.map(([id, label, tone, test]) => ({
      id,
      label,
      tone,
      count: subset(id).filter(test).length,
    }));
    this.#statuses.update(groups, this.#active);
    const selected = filters.find(([id]) => id === this.#active);
    const items = subset(this.#active).filter(selected[3]);
    this.#get("result-count").textContent =
      items.length + (items.length === 1 ? " item" : " items");
    const focused = this.#root.activeElement?.dataset.item;
    const rows = this.#get("rows");
    rows.replaceChildren(...items.map((i) => this.#row(i)));
    if (focused)
      (this.#link(focused) ?? this.#get("search")).focus({
        preventScroll: true,
      });
    const empty = this.#get("empty");
    empty.hidden = items.length > 0;
    if (!items.length) {
      const added = this.#items.length > 0;
      empty.replaceChildren(
        glyph("other"),
        el("h2", null, added ? "No matching items" : "No inventory yet"),
      );
      if (added) empty.append(button("Clear filters", () => this.#reset()));
      else
        empty.append(
          el(
            "p",
            null,
            this.#role === "reader"
              ? "No items have been registered."
              : "Add a machine, tool or fixture. Ramp purchases appear here after review.",
          ),
        );
    }
  }

  #link(id) {
    return this.#root.querySelector('[data-item="' + CSS.escape(id) + '"]');
  }

  #row(item) {
    const row = el("li");
    const route = "/item/" + item.id;
    const link = el("a", "record");
    link.href = this.#nav.url(route).href;
    link.dataset.item = item.id;
    link.onclick = (event) => {
      if (isPlainNavigationClick(event)) {
        event.preventDefault();
        this.#nav.go(route, { opener: link });
      }
    };
    const { stock: s, product: p } = item;
    const icon = el("span", "icon");
    icon.append(glyph(p.kind));
    const identity = el("span", "identity");
    identity.append(
      el("strong", null, p.name),
      el("span", "secondary", label(item)),
    );
    const location = el("span", "location");
    location.append(
      el(
        "span",
        null,
        s.details.location || (item.mounts.length ? "" : "No location"),
      ),
    );
    if (item.mounts.length)
      location.append(
        el(
          "span",
          "mount",
          join(
            ...item.mounts.slice(0, 2).map(place),
            item.mounts.length > 2 ? "+" + (item.mounts.length - 2) : "",
          ),
        ),
      );
    const badges = el("span", "badges");
    if (s.retired) badges.append(createStatusBadge("Retired"));
    else {
      if (s.broken)
        badges.append(createStatusBadge(s.broken + " broken", "danger"));
      if (s.needs_count)
        badges.append(createStatusBadge("Needs count", "warning"));
      else if (low(item))
        badges.append(createStatusBadge("Low stock", "warning"));
      if (s.reorder_requested)
        badges.append(createStatusBadge("Reorder", "info"));
    }
    const free = el("span", "free");
    const unknown = s.needs_count && s.available === 0;
    free.append(
      el("strong", null, s.retired || unknown ? "?" : String(s.available)),
      el("span", null, "available"),
    );
    link.append(
      icon,
      identity,
      location,
      badges,
      free,
      el("span", "chevron", "›"),
    );
    row.append(link);
    return row;
  }
  #dismiss() {
    if (!this.#busy) this.#nav.backTo("/");
  }

  #showRoute() {
    const dialog = this.#get("dialog");
    if (!this.#auth || this.#route === "/") {
      if (dialog.open) {
        dialog.close();
        const id = this.#opener?.dataset.item;
        const destination = id ? this.#link(id) : this.#opener;
        (destination?.isConnected ? destination : this.#get("search")).focus({
          preventScroll: true,
        });
        this.#opener = null;
      }
      return;
    }
    if (this.#route === "/new") {
      if (this.#role === "operator") this.#create();
      else this.#nav.go("/", { replace: true });
      return;
    }
    const item = this.#items.find((i) => i.id === this.#route.slice(6));
    if (item) this.#details(item);
    else {
      const body = this.#show("Item not found");
      body.append(el("p", null, "Check the label or refresh inventory."));
    }
  }

  #show(title) {
    const dialog = this.#get("dialog");
    const body = this.#get("body");
    const heading = this.#get("heading");
    this.#get("bottom").hidden = true;
    this.#get("bottom").replaceChildren();
    body.replaceChildren();
    body.scrollTop = 0;
    heading.textContent = title;
    if (!dialog.open) dialog.showModal();
    heading.focus({ preventScroll: true });
    return body;
  }

  #details(item) {
    const { product: p, stock: s, mounts } = item;
    const body = this.#show(p.name);
    const writable = this.#role === "operator";
    body.append(el("p", "secondary", label(item)));
    const counts = el("div", "counts");
    for (const [name, amount] of [
      ["Available", s.available],
      ["Mounted", mounts.length],
      ["Broken", s.broken],
    ]) {
      const stat = el("div", name === "Broken" && amount ? "alarm" : "");
      stat.append(el("strong", null, String(amount)), el("span", null, name));
      counts.append(stat);
    }
    body.append(counts);
    if (s.retired) body.append(createStatusBadge("Retired"));
    if (s.needs_count) {
      const note = el("p", "warning");
      note.textContent =
        (s.pending
          ? "Ramp: " + s.pending + " purchased."
          : "Ramp: quantity unknown.") +
        " Count the usable spares in this bin. Purchases are not added to stock automatically.";
      body.append(note);
    }
    if (s.reorder_requested)
      body.append(
        el("p", "warning", "Reorder requested. No order has been placed."),
      );
    const controls = el("div", "actions primary");
    const action = (name, code, style = "quiet") =>
      button(name, () => this.#action(item, code), style);
    if (writable) {
      if (s.retired) controls.append(action("Restore item", "restore", ""));
      else {
        if (s.needs_count)
          controls.append(action("Confirm count", "count", ""));
        if (s.available || mounts.length)
          controls.append(action("Report broken", "break", "report"));
        if (s.broken) controls.append(action("Repair", "repair"));
        if (!s.needs_count) controls.append(action("Count", "count"));
      }
      body.append(controls);
    }
    const details = facts([
      ["Location", s.details.location || "Not set"],
      ["Serial number", s.details.serial],
      ["Minimum spares", s.details.minimum],
      ["In use", join(...mounts.map(place))],
      ["Inventory ID", item.id],
    ]);
    body.append(details);
    if (p.kind === "machine") {
      const placed = this.#items
        .flatMap((tool) =>
          tool.mounts
            .filter((m) => m.machine_id === item.id)
            .map((m) => ({ tool, slot: m.slot })),
        )
        .sort((a, b) =>
          a.slot.localeCompare(b.slot, undefined, { numeric: true }),
        );
      body.append(el("h3", null, "Installed tools"));
      if (!placed.length)
        body.append(el("p", "secondary", "No confirmed placements."));
      for (const { tool, slot } of placed) {
        const link = el("a", "placement", slot + " · " + tool.product.name);
        link.href = this.#nav.url("/item/" + tool.id).href;
        link.onclick = (event) => {
          if (isPlainNavigationClick(event)) {
            event.preventDefault();
            this.#nav.go("/item/" + tool.id, { replace: true });
          }
        };
        body.append(link);
      }
    }
    if (writable && !s.retired) {
      const actions = el("div", "actions more");
      if (s.available && !["other", "machine", "consumable"].includes(p.kind))
        actions.append(action("Install", "install"));
      if (mounts.length) actions.append(action("Remove", "remove"));
      actions.append(
        action("Edit stock", "update"),
        action("Receive", "receive"),
      );
      if (s.broken) actions.append(action("Discard broken", "discard"));
      actions.append(
        s.reorder_requested
          ? action("Resolve request", "resolve")
          : action("Request reorder", "reorder"),
      );
      if (!mounts.length) actions.append(action("Retire", "retire"));
      body.append(actions);
    }
    const spec = el("details", "section");
    spec.append(el("summary", null, "Specifications"));
    if (p.description) spec.append(el("p", null, p.description));
    const dimensions = Object.entries(measurements)
      .filter(([key]) => p.geometry[key] != null)
      .map(([key, name]) => [
        name,
        String(p.geometry[key]) +
          (key.endsWith("_mm") ? " mm" : key === "tip_angle_deg" ? "°" : ""),
      ]);
    spec.append(
      facts([
        ["Product ID", p.id],
        ...dimensions,
        ["Geometry", p.geometry.verified ? "Verified" : "Not verified"],
      ]),
    );
    for (const [key, name] of Object.entries(links)) {
      if (!p[key]?.startsWith("https://")) continue;
      const link = el("a", "external", name + " ↗");
      link.href = p[key];
      link.rel = "noopener noreferrer";
      link.target = "_blank";
      spec.append(link);
    }
    if (writable && !s.retired)
      spec.append(button("Edit product", () => this.#editProduct(item)));
    body.append(spec);
    const tag = el("details", "section");
    tag.append(el("summary", null, "Link and label"));
    const url = this.#nav.url("/item/" + item.id).href;
    const permalink = el("a", "external", "Open item link");
    permalink.href = url;
    tag.append(
      permalink,
      button("Copy link", async (event) => {
        const control = event.currentTarget;
        try {
          await navigator.clipboard.writeText(url);
          control.textContent = "Link copied";
        } catch {
          control.textContent = "Use the item link";
        }
      }),
    );
    if (!this.#standalone) {
      tag.ontoggle = () => {
        if (!tag.open || tag.querySelector("ha-markdown")) return;
        const markdown = el("ha-markdown", "qr");
        markdown.hass = this.#hass;
        const qr = el("ha-qr-code");
        qr.setAttribute("data", url);
        qr.setAttribute("margin", "4");
        qr.setAttribute(
          "width",
          String(Math.max(148, Math.min(tag.clientWidth, 220))),
        );
        markdown.content = qr.outerHTML;
        tag.append(markdown);
      };
    }
    body.append(tag);
    const history = el("section", "section history");
    history.append(
      el("h3", null, "History"),
      el("p", "secondary", "Loading history…"),
    );
    body.append(history);
    this.#history(history, item);
  }

  async #history(section, item) {
    const events = [];
    try {
      let after = 0;
      while (section.isConnected) {
        const result = await this.#request(
          "inventory/" + item.id + "/events?limit=200&after=" + after,
        );
        events.push(...result.events);
        if (!result.has_more) break;
        if (result.next_cursor <= after)
          throw new Error("Invalid event cursor");
        after = result.next_cursor;
      }
      if (!section.isConnected) return;
      section.lastElementChild.remove();
      const recent = events.reverse();
      const latest = recent[0];
      if (
        this.#role === "operator" &&
        latest?.item.revision === item.revision &&
        !["created", "purchased", "revised", "undo"].includes(latest.action)
      ) {
        section.append(
          button("Undo last change", () => this.#action(item, "undo", latest)),
        );
      }
      const ledger = el("ol");
      function show(n) {
        ledger.replaceChildren();
        for (const event of recent.slice(0, n)) {
          const row = el("li");
          const when = new Date(event.occurred_at);
          const time = el(
            "time",
            "secondary",
            when.toLocaleString(undefined, {
              dateStyle: "medium",
              timeStyle: "short",
            }),
          );
          time.dateTime = event.occurred_at;
          row.append(
            el("strong", null, historyLabels[event.action] ?? event.action),
            time,
          );
          if (event.note) row.append(el("p", null, event.note));
          const s = event.item.stock;
          row.append(
            el(
              "p",
              "secondary",
              join(
                s.available + " available",
                s.broken ? s.broken + " broken" : "",
                s.needs_count
                  ? s.pending
                    ? s.pending + " to count"
                    : "Needs count"
                  : "",
                ...event.item.mounts.map(place),
              ),
            ),
          );
          ledger.append(row);
        }
      }
      section.append(ledger);
      show(5);
      if (recent.length > 5)
        section.append(
          button("Show full history", (event) => {
            event.currentTarget.remove();
            show(recent.length);
          }),
        );
    } catch {
      if (section.isConnected)
        section.lastElementChild.textContent = "History is unavailable.";
    }
  }

  #sheet(title, submitText, back, onSave, destructive = false) {
    const body = this.#show(title);
    const form = el("form", "fields");
    form.id = "edit";
    const error = el("p", "error wide");
    error.role = "alert";
    error.hidden = true;
    const footer = this.#get("bottom");
    const actions = el("div", "actions");
    const cancel = button("Cancel", back);
    const submit = el("button", destructive ? "danger" : "", submitText);
    submit.type = "submit";
    submit.setAttribute("form", "edit");
    actions.append(cancel, submit);
    footer.append(error, actions);
    footer.hidden = false;
    body.append(form);
    let intent = null;
    form.onsubmit = async (event) => {
      event.preventDefault();
      if (this.#busy) return;
      const values = Object.fromEntries(new FormData(form));
      const fields = Object.fromEntries(
        Object.entries(values).map(([key, value]) => [
          key,
          value.trim() || null,
        ]),
      );
      const request = onSave(fields);
      const fingerprint = JSON.stringify(request);
      if (!intent || intent.fingerprint !== fingerprint)
        intent = { fingerprint, key: uid() };
      const headers = { "Idempotency-Key": intent.key };
      if (request.revision) headers["If-Match"] = '"' + request.revision + '"';
      this.#busy = true;
      ++this.#generation;
      error.hidden = true;
      cancel.disabled = this.#get("close").disabled = true;
      setButtonBusy(submit, true);
      let saved;
      try {
        saved = await this.#request(request.path, {
          method: request.method ?? "POST",
          body: request.body,
          headers,
        });
      } catch (reason) {
        error.textContent = reason.status
          ? reason.message
          : "No confirmation received. Retry without changing the form.";
        error.hidden = false;
      } finally {
        this.#busy = false;
        setButtonBusy(submit, false);
        cancel.disabled = this.#get("close").disabled = false;
      }
      if (!saved || !this.isConnected) return;
      // The committed response is authoritative even if the next refresh fails.
      this.#items = this.#items.filter((i) => i.id !== saved.id).concat(saved);
      this.#render();
      if (this.#route !== "/") this.#dismiss();
      setNotice(
        this.#get("notice"),
        saved.product.name + " · " + request.notice,
      );
      await this.#refresh(false);
    };
    return form;
  }

  #stockFields(form, details = {}) {
    input(form, "location", "Location", details.location, {
      hint: "Cabinet or bin",
    });
    input(form, "minimum", "Minimum spares", details.minimum, {
      type: "number",
    });
    input(form, "serial", "Serial number", details.serial, {
      full: true,
      hint: "Only for a single unit",
    });
  }
  #productFields(form, p = {}) {
    input(form, "name", "Name", p.name, {
      full: true,
      required: true,
      max: 220,
      hint: "e.g. 6 mm stub drill",
    });
    input(form, "kind", "Type", p.kind ?? "", {
      required: true,
      choices: { "": "Choose type", ...kinds },
    });
    input(form, "manufacturer", "Manufacturer", p.manufacturer, { max: 128 });
    input(form, "part_number", "Part number", p.part_number, { max: 128 });
  }

  #create() {
    const generated = "item-" + uid().slice(0, 12);
    const form = this.#sheet(
      "Add item",
      "Add item",
      () => this.#dismiss(),
      (values) => {
        const {
          name,
          manufacturer,
          part_number,
          kind,
          location,
          serial,
          minimum,
          quantity,
        } = values;
        const id = values.id ?? generated;
        return {
          path: "inventory",
          notice: "Added to inventory.",
          body: {
            id,
            product: { id, name, manufacturer, part_number, kind },
            details: {
              location,
              serial,
              minimum: minimum === null ? null : Number(minimum),
            },
            quantity: Number(quantity),
          },
        };
      },
    );
    this.#productFields(form);
    input(form, "quantity", "Available", 1, { type: "number", required: true });
    this.#stockFields(form);
    input(form, "id", "Inventory ID", null, {
      full: true,
      hint: "Optional, generated if blank",
      max: 96,
      pattern: "[a-zA-Z0-9_\\-]{1,96}",
    });
    form.append(
      el(
        "p",
        "secondary wide",
        "Use a matching machine ID from Haas Stats to keep placements easy to find. One record per machine or serialized unit.",
      ),
    );
    form.elements.namedItem("name").focus();
  }

  #editProduct(item) {
    const p = item.product;
    const form = this.#sheet(
      "Edit product",
      "Save product",
      () => this.#details(item),
      (values) => {
        const geometry = { ...p.geometry, verified: values.verified === "yes" };
        for (const key of Object.keys(measurements))
          geometry[key] =
            values[key] === null
              ? null
              : ["material", "interface"].includes(key)
                ? values[key]
                : Number(values[key]);
        const spec = { ...p, geometry };
        for (const key of [
          "name",
          "manufacturer",
          "kind",
          "part_number",
          "description",
          ...Object.keys(links),
        ])
          spec[key] = values[key];
        return {
          method: "PUT",
          path: "inventory/" + item.id + "/product",
          revision: item.revision,
          body: spec,
          notice: "Product updated.",
        };
      },
    );
    form.append(
      el(
        "p",
        "secondary wide",
        "Changes apply to every bin of this product. Dimensions are in millimeters.",
      ),
    );
    this.#productFields(form, p);
    input(form, "description", "Description", p.description, {
      full: true,
      max: 2000,
    });
    for (const [key, title] of Object.entries(measurements)) {
      const textual = ["material", "interface"].includes(key);
      const unit = key.endsWith("_mm")
        ? " (mm)"
        : key === "tip_angle_deg"
          ? " (°)"
          : "";
      input(form, key, title + unit, p.geometry[key], {
        type: textual ? "text" : "number",
        step: key === "flutes" ? "1" : "any",
        max: 128,
      });
    }
    input(form, "verified", "Geometry review", "no", {
      choices: { no: "Not verified", yes: "I verified these measurements" },
      full: true,
    });
    form.append(
      el(
        "p",
        "secondary wide",
        "Use public HTTPS links without credentials or tracking parameters.",
      ),
    );
    for (const [key, title] of Object.entries(links))
      input(form, key, title + " URL", p[key], {
        full: true,
        type: "url",
        max: 1024,
      });
  }

  #action(item, action, latest) {
    const { stock: s, mounts } = item;
    const [title, save, detail, notice] = {
      break: [
        "Report broken",
        "Mark broken",
        "One piece moves to broken stock. The holder and other slots are unchanged.",
        "Marked one broken.",
      ],
      count: [
        "Confirm count",
        "Save count",
        "Count usable pieces in this bin only. Exclude mounted and broken pieces. This clears the pending purchase count.",
        "Count saved.",
      ],
      receive: [
        "Receive stock",
        "Receive",
        "Add pieces to the current available count. Use Count instead for pending purchases.",
        "Stock received.",
      ],
      repair: [
        "Repair one",
        "Mark repaired",
        "Move one broken piece back to available stock.",
        "Marked repaired.",
      ],
      discard: [
        "Discard broken",
        "Discard one",
        "Remove one broken piece from this record. Its history stays available.",
        "Discard recorded.",
      ],
      install: [
        "Install tool",
        "Install",
        "Record a physical placement. No commands are sent to the machine.",
        "Placement saved.",
      ],
      remove: [
        "Remove tool",
        "Return to stock",
        "One mounted piece returns to available stock.",
        "Returned to stock.",
      ],
      update: [
        "Edit stock",
        "Save details",
        "Location and minimum apply to this bin only.",
        "Details saved.",
      ],
      reorder: [
        "Request reorder",
        "Flag for reorder",
        "This flags the item for the team. It does not place an order.",
        "Reorder requested.",
      ],
      resolve: [
        "Resolve request",
        "Resolve",
        "Clear the reorder flag. Stock will not change.",
        "Request resolved.",
      ],
      retire: [
        "Retire item",
        "Retire",
        "Hide this item from active stock. Its history remains available under Retired.",
        "Item retired.",
      ],
      restore: [
        "Restore item",
        "Restore",
        "Return this record to active inventory.",
        "Item restored.",
      ],
      undo: [
        "Undo last change",
        "Undo",
        "Reverse the most recent change to this item: " +
          historyLabels[latest?.action] +
          ".",
        "Change reversed.",
      ],
    }[action];
    const form = this.#sheet(
      title,
      save,
      () => this.#details(item),
      (values) => {
        const change = { action };
        if (["break", "remove"].includes(action))
          change.mount =
            values.position === "spare"
              ? null
              : mounts[Number(values.position)];
        if (action === "install")
          change.mount = { machine_id: values.machine, slot: values.slot };
        if (["receive", "count"].includes(action))
          change.quantity = Number(values.quantity);
        if (action === "update")
          change.details = {
            location: values.location,
            serial: values.serial,
            minimum: values.minimum == null ? null : Number(values.minimum),
          };
        if (action === "undo") change.sequence = latest.sequence;
        return {
          path: "inventory/" + item.id + "/events",
          revision: item.revision,
          body: { change, note: values.note },
          notice,
        };
      },
      ["discard", "retire", "break"].includes(action),
    );
    form.append(
      el("strong", "wide", item.product.name),
      el("p", "wide secondary", detail),
    );
    if (action === "count" || action === "receive") {
      input(
        form,
        "quantity",
        action === "count" ? "Usable spares counted" : "Quantity received",
        action === "count" ? null : 1,
        {
          full: true,
          type: "number",
          required: true,
          min: action === "count" ? 0 : 1,
        },
      );
    }
    if (action === "install") {
      const machines = this.#items.filter(
        (i) =>
          i.product.kind === "machine" &&
          !i.stock.retired &&
          i.stock.available === 1,
      );
      const choices = Object.fromEntries(
        machines.map((i) => [i.id, join(i.product.name, i.id)]),
      );
      input(form, "machine", "Machine", "", {
        choices: {
          "": machines.length ? "Select a machine" : "Add a machine first",
          ...choices,
        },
        required: true,
        full: true,
      });
      input(form, "slot", "Slot", null, {
        hint: "e.g. T04",
        full: true,
        required: true,
        max: 96,
        pattern: "[a-zA-Z0-9_\\-]{1,96}",
      });
    }
    if (action === "remove" || action === "break") {
      const positions = Object.fromEntries(
        mounts.map((m, i) => [String(i), place(m)]),
      );
      if (s.available && action === "break")
        positions.spare = join(
          "Spare",
          s.details.location,
          s.available + " available",
        );
      const selected =
        Object.keys(positions).length === 1 ? Object.keys(positions)[0] : "";
      input(form, "position", "Which piece?", selected, {
        choices: { "": "Select a piece", ...positions },
        required: true,
        full: true,
      });
    }
    if (action === "update") this.#stockFields(form, s.details);
    input(form, "note", "Note (optional)", null, { full: true, max: 500 });
  }
}

if (!customElements.get("ha-shop-panel"))
  customElements.define("ha-shop-panel", ShopPanel);
