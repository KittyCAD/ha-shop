import {
  createAppNavigation,
  createStatusBadge,
  createMetricGroup,
  createFilterToolbar,
  createSearchPicker,
  mountNavigation,
  dismissOnBackdrop,
  isPlainNavigationClick,
  mountAppShell,
  setButtonBusy,
  setButtonIcon,
  setNotice,
} from "./kit.js";
import {
  assembly,
  canObserve,
  partPreview,
  positions,
  role,
  slotsFor,
} from "./assembly.js";
import { indexParts, searchCatalog } from "./search.js";
import { FusionPanel } from "./fusion.js";
import {
  mountCatalog,
  sameProduct,
  fitReason,
  readAttachment,
} from "./catalog.js";
import {
  displayFleet,
  equipmentCard,
  link,
  locationText,
  previewFrame,
  renderMachines,
} from "./machines.js";

const kinds = {
  drill: "Drill",
  spot_drill: "Spot drill",
  end_mill: "End mill",
  face_mill: "Face mill",
  chamfer_mill: "Chamfer mill",
  thread_mill: "Thread mill",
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
  hand_tool: "Hand tool",
  power_tool: "Power tool",
  measuring_tool: "Measuring tool",
  tool_set: "Tool set",
  accessory: "Accessory",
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
      thread_mill: "end_mill",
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
  ["available", "Available", "success", (i) => i.stock.available > 0],
  [
    "out",
    "Out of stock",
    "warning",
    (i) => !i.stock.available && !i.stock.needs_count,
  ],
  [
    "mounted",
    "In machine",
    "info",
    (i) => i.mounts.length || i.unslotted?.length,
  ],
  ["unslotted", "Position pending", "info", (i) => i.unslotted?.length],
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
  purchased: "Ramp purchase",
  replaced_broken: "Replaced broken piece with a spare",
  broken: "Reported broken",
  repaired: "Repaired",
  received: "Received",
  counted: "Count confirmed",
  installed: "Installed from spares",
  already_installed: "Recorded as already installed",
  slot_assigned: "Position confirmed",
  slot_confirmed: "Cutter checked against Haas",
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
const byName = new Intl.Collator(undefined, { numeric: true });
function searchEntry(item, machines, mounted = positions(item)) {
  return indexParts(
    [item],
    [
      kinds[item.product.kind],
      ...mounted.flatMap((m) => [m.machine_id, place(m, machines)]),
    ],
  );
}

function reportedKind(report) {
  const normalize = (text) => text?.toLowerCase().replace(/[^a-z0-9]/g, "");
  const type = normalize(report?.tool_type);
  return Object.keys(kinds).find(
    (kind) => role(kind) === "cutter" && normalize(kinds[kind]) === type,
  );
}

function partDetails(item) {
  const { product: p, stock: s } = item;
  return join(
    p.manufacturer,
    p.part_number,
    s.details.serial,
    s.details.location,
  );
}

function place(position, machines = []) {
  const machine = machines.find((m) => m.id === position.machine_id);
  return join(
    machine?.name || position.machine_id,
    position.slot ?? "Position pending",
  );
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
    // Numeric keys sort before the blank prompt. A native required select
    // only treats its first empty option as a placeholder.
    if (Object.hasOwn(choices, "")) control.add(new Option(choices[""], ""));
    for (const [id, display] of Object.entries(choices))
      if (id) control.add(new Option(display, id));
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
  const details = el("dl", "kit-detail-list");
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
  #userId;
  #token;
  #started = false;
  #auth = false;
  #generation = 0;
  #items = [];
  #cards = new Map();
  #searchIndex = new Map();
  #galleryDirty = false;
  // All names stay in the accessible list. Draw detailed SVGs only as they
  // approach the viewport, once per card, without changing its dimensions.
  #previews =
    typeof IntersectionObserver === "function"
      ? new IntersectionObserver(
          (entries, observer) => {
            for (const { target, isIntersecting } of entries) {
              if (!isIntersecting || !target.isConnected) continue;
              observer.unobserve(target);
              this.#draw.get(target)?.();
              this.#draw.delete(target);
            }
          },
          { rootMargin: "480px 0px" },
        )
      : null;
  #machineView;
  #fusion;
  #breakResult;
  #draw = new WeakMap();
  #role = "reader";
  #busy = false;
  #timer;
  #route = "/";
  #opener;
  #nav;
  #shell;
  #views;
  #toolbar;
  #returnTo = "/";
  #fleet = { status: "not_connected", machines: [] };
  #standalone;
  #fit;
  #catalog;
  #checkCatalog;

  set hass(hass) {
    const previous = this.#userId;
    this.#userId = hass?.user?.id;
    this.#hass = hass;
    const dark = hass?.themes?.darkMode;
    if (typeof dark === "boolean") this.dataset.theme = dark ? "dark" : "light";
    if (!this.#started || this.#standalone || previous === this.#userId) return;
    if (previous) this.#signOut();
    if (this.#userId) this.#refresh(true);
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
    this.#nav?.stop();
    clearInterval(this.#timer);
    this.#clearSession();
    this.#root.replaceChildren();
  }

  #get = (id) => this.#root.getElementById(id);

  async #start() {
    const generation = this.#generation;
    this.#root.adoptedStyleSheets = await styleSheets;
    if (!this.isConnected || generation !== this.#generation) return;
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
        <nav id="views" hidden></nav>
        <section id="inventory" aria-label="Inventory" hidden>
          <div id="equipment-tools" class="kit-filter-toolbar">
            <div class="kit-filter-search"><label>Search inventory<input id="search" type="search" placeholder="Name, part, bin" autocomplete="off"></label></div>
            <details id="equipment-filters" class="kit-disclosure">
              <summary>Filters</summary>
              <div class="kit-filter-fields">
                <label>Category<select id="kind"><option value="">All</option></select></label>
                <label>Status<select id="condition"></select></label>
                <label>Installed on<select id="machine-filter"><option value="">All</option></select></label>
                <label>Manufacturer<select id="maker"><option value="">All</option></select></label>
                <label>Location<select id="location"><option value="">All</option></select></label>
                <label>Find a fit<select id="fit"><option value="">All</option><option value="stock_mm">Vise</option><option value="drill_mm">Drill</option></select></label>
                <label hidden><span id="fit-label"></span><input id="fit-size" type="number" min="0" max="1000000" step="any" inputmode="decimal" enterkeyhint="done" placeholder="mm"></label>
                <button id="fit-results" type="button" hidden>Results</button>
              </div>
            </details>
            <button id="clear" class="quiet" type="button" hidden>Clear filters</button>
          </div>
          <p class="muted" id="result-count" role="status"></p>
          <p class="muted" id="fit-status" role="status" hidden></p>
          <div id="rows" class="kit-ledger"></div>
          <section class="empty" id="empty" hidden></section>
        </section>
        <section id="machines" aria-label="Machines" hidden></section>
        <section id="setups" aria-label="Setups" hidden></section>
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
    setButtonIcon(add, "add", "Add item");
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
      viewBar: this.#get("views"),
      refresh,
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
    for (const id of [
      "kind",
      "location",
      "maker",
      "machine-filter",
      "condition",
    ])
      this.#get(id).onchange = () => this.#render();
    this.#get("search").oninput = () => this.#render();
    this.#get("fit").onchange = () => {
      this.#get("fit-size").value = "";
      this.#runFit();
      if (this.#fit) this.#get("fit-size").focus();
    };
    this.#get("fit-size").oninput = () => this.#runFit();
    const done = this.#get("fit-results");
    done.onclick = () => {
      const filters = this.#get("equipment-filters");
      filters.open = false;
      const summary = filters.querySelector("summary");
      summary.focus({ preventScroll: true });
      summary.scrollIntoView({ block: "nearest" });
    };
    this.#get("fit-size").onkeydown = (event) => {
      if (event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        done.click();
      }
    };
    this.#toolbar = createFilterToolbar(this.#get("equipment-filters"), {
      clear: this.#get("clear"),
      onClear: () => {
        this.#reset(false);
        this.#get("equipment-filters")
          .querySelector("summary")
          .focus({ preventScroll: true });
      },
      onRemove: (id) => {
        this.#get(id).selectedIndex = 0;
        if (id === "fit") this.#runFit();
        else this.#render();
        // The document's active element is the shadow host, not the chip.
        const toolbar = this.#get("equipment-tools");
        (
          toolbar.querySelector(".kit-active-filters button") ??
          toolbar.querySelector("summary")
        ).focus({ preventScroll: true });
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
      // The HA panel can be /ha-shop without a trailing slash. Resolving
      // "./" on sign-out would leave that panel and target HA's root.
      writeLocal: (path, base) => new URL(path === "/" ? "" : "#" + path, base),
      parse: (path) =>
        /^\/setups(?:\/import|\/(?:review|[a-f0-9]{64})(?:\/match\/[a-f0-9]{64})?)?$/.test(
          path,
        ) ||
        /^\/(?:new|item\/[a-zA-Z0-9_-]{1,96}|machines(?:\/[a-zA-Z0-9_-]{1,96}(?:\/(?:T\d{1,10}|pair|assign\/[a-zA-Z0-9_-]{1,96}))?)?)?$/.test(
          path,
        )
          ? path
          : null,
      format: (route) => route,
      fallback: () => "/",
      render: (route, opener) => {
        // A scan/match notice belongs to its destination, not to later views.
        if (
          this.#route !== route &&
          (route.startsWith("/setups") || this.#route.startsWith("/setups")) &&
          !this.#route.includes("/match/") &&
          this.#route !== "/setups/import"
        ) {
          setNotice(this.#get("notice"), "");
        }
        if (route.startsWith("/item/") && this.#route.startsWith("/machines"))
          this.#returnTo = this.#route;
        else if (
          route.startsWith("/item/") &&
          this.#route.startsWith("/setups")
        )
          this.#returnTo = this.#route.split("/match/")[0];
        else if (route === "/" || route === "/new") this.#returnTo = "/";
        this.#route = route;
        if (opener) this.#opener = opener;
        this.#showRoute();
      },
    });
    this.#views = mountNavigation(this.#get("views"), {
      label: "Shop views",
      active: "/",
      items: [
        { id: "/", label: "Inventory", href: this.#nav.url("/").href },
        {
          id: "/machines",
          label: "Machines",
          href: this.#nav.url("/machines").href,
        },
        { id: "/setups", label: "Setups", href: this.#nav.url("/setups").href },
      ],
      onNavigate: (route, event) => {
        event.preventDefault();
        this.#nav.go(route);
      },
    });
    this.#nav.start();
    this.#get("login").onsubmit = (event) => {
      event.preventDefault();
      if (!this.#standalone || this.#auth || this.#get("refresh").disabled)
        return;
      const control = this.#get("login").elements.credential;
      this.#token = control.value.trim();
      control.value = "";
      this.#refresh(true);
    };
    this.#started = true;
    if (this.#standalone) this.#get("login").hidden = false;
    else if (this.#userId) this.#refresh(true);
    this.#timer = setInterval(() => {
      if (!this.#auth || document.hidden || this.#busy) return;
      if (dialog.open) this.#checkCatalog?.();
      else this.#refresh(false);
    }, 15000);
  }

  #illustrate(row, draw) {
    if (!this.#previews) return draw();
    this.#draw.set(row, draw);
    this.#previews.observe(row);
  }

  #clearSession() {
    this.#generation++;
    this.#catalog?.abort();
    this.#checkCatalog = undefined;
    this.#fit?.controller.abort();
    this.#fit = undefined;
    this.#token = null;
    this.#auth = false;
    this.#busy = false;
    this.#opener = null;
    this.#returnTo = "/";
    this.#role = "reader";
    this.cursor = undefined;
    this.#items = [];
    this.#previews?.disconnect();
    this.#machineView = null;
    this.#fusion?.dispose();
    this.#fusion = undefined;
    this.#breakResult = null;
    this.#draw = new WeakMap();
    this.#cards.clear();
    this.#searchIndex.clear();
    this.#galleryDirty = false;
    this.#fleet = { status: "not_connected", machines: [] };
  }

  #signOut() {
    this.#clearSession();
    this.#get("views").hidden = this.#get("machines").hidden = true;
    this.#get("machines").replaceChildren();
    this.#get("inventory").hidden = true;
    this.#get("add").hidden = true;
    if (this.#standalone) this.#get("sign-out").hidden = true;
    this.#get("login").hidden = !this.#standalone;
    this.#get("rows").replaceChildren();
    this.#get("close").disabled = false;
    this.#setRefreshing(false);
    this.#get("dialog").close();
    this.#get("body").replaceChildren();
    this.#get("bottom").replaceChildren();
    this.#get("heading").textContent = "";
    this.#get("problem").hidden = true;
    this.#shell.setStatus("Signed out");
    setNotice(this.#get("notice"), "");
    this.#filterChoices();
    this.#reset();
    this.#nav.go("/", { replace: true });
    if (this.#standalone) this.#get("login").elements.credential.focus();
  }

  async #accessDenied(error, writing) {
    this.#signOut();
    if (!this.#standalone) this.#shell.setStatus("Access denied", "error");
    if (!this.#standalone && writing && error.status === 403) {
      // Control can be revoked independently of read access. Never retry a write.
      const reload = this.#refresh(false);
      const generation = this.#generation;
      await reload;
      if (generation !== this.#generation || !this.#auth) return;
    }
    const problem = this.#get("problem");
    problem.textContent = error.message;
    problem.hidden = false;
  }

  async #request(path, options = {}) {
    const generation = this.#generation;
    const init = {
      method: options.method ?? "GET",
      headers: { ...options.headers },
      redirect: "error",
      cache: "no-store",
      signal: AbortSignal.any([
        AbortSignal.timeout(options.file ? 150000 : 28000),
        ...(options.signal ? [options.signal] : []),
      ]),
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
      // A denied history request is just as authoritative as a denied refresh.
      if (generation === this.#generation && [401, 403].includes(error.status))
        await this.#accessDenied(error, init.method !== "GET");
      throw error;
    }
    if (options.file) return readAttachment(response, options);
    return response.json();
  }

  #setRefreshing(busy) {
    setButtonBusy(this.#get("refresh"), busy);
    if (this.#standalone) {
      const login = this.#get("login");
      login.elements.credential.disabled = busy;
      setButtonBusy(login.querySelector("button"), busy);
    }
  }

  // A refresh can finish just after the operator opens a dialog. Invalidate
  // stale machine choices, not another machine's pairing or an unrelated edit.
  #refreshRoute(previous, { force = false, items = this.#items } = {}) {
    if (force || !this.#get("dialog").open) return this.#showRoute();
    if (this.#route.startsWith("/setups")) return;
    const edit = this.#get("edit");
    if (edit && !edit.hasAttribute("data-pairing")) return;
    const id = edit?.dataset.pairing;
    // The holder can change without any change to the controller's T number.
    const relevant = (fleet, inventory) => [
      id ? fleet.machines.find((m) => m.id === id) : fleet.machines,
      inventory
        .filter(
          (item) =>
            item.id === edit?.dataset.part ||
            positions(item).some((p) => !id || p.machine_id === id),
        )
        .map((item) => [item.id, item.revision]),
    ];
    if (
      previous.status !== this.#fleet.status ||
      JSON.stringify(relevant(previous, items)) !==
        JSON.stringify(relevant(this.#fleet, this.#items))
    )
      this.#showRoute();
  }

  async #refresh(announce) {
    // A timer tick must not supersede a slower request or its access denial.
    if (
      !(this.#standalone ? this.#token : this.#userId) ||
      this.#busy ||
      this.#fusion?.busy ||
      !this.#started ||
      this.#get("refresh").disabled
    )
      return;
    const generation = ++this.#generation;
    this.#setRefreshing(true);
    this.#get("problem").hidden = true;
    try {
      const [info, snapshot, rawFleet] = await Promise.all([
        this.#request("system"),
        this.#request("inventory?include_retired=true"),
        this.#request("machines"),
      ]);
      if (generation !== this.#generation || !this.isConnected) return;
      const fleet = displayFleet(rawFleet);
      const first = !this.#auth;
      const accessChanged = info.access !== this.#role;
      if (accessChanged) {
        this.#fusion?.dispose();
        this.#fusion = undefined;
      }
      const previous = this.#fleet;
      const items = this.#items;
      const changed =
        snapshot.cursor !== this.cursor ||
        first ||
        accessChanged ||
        JSON.stringify(fleet) !== JSON.stringify(previous);
      this.#fleet = fleet;
      this.cursor = snapshot.cursor;
      this.#role = info.access;
      this.#auth = true;
      this.#get("login").hidden = true;
      this.#get("views").hidden = false;
      if (this.#standalone) this.#get("sign-out").hidden = false;
      this.#shell.setVersion("v" + info.version);
      this.#shell.setStatus(
        this.#role === "reader" ? "Read only" : "Connected",
        "ok",
      );
      if (changed) {
        this.#updateCatalog(snapshot.items);
        this.#refreshRoute(previous, { force: first || accessChanged, items });
      }
      // A catalog publication has its own revision, not an inventory event.
      if (this.#fit && !this.#fit.loading) this.#runFit(true);
      this.#checkCatalog?.();
      if (this.#route.startsWith("/setups") && !this.#get("dialog").open) {
        if (!first) await this.#fusion?.refresh();
      } else if (announce && !first)
        setNotice(this.#get("notice"), "Inventory refreshed.");
      else if (first) setNotice(this.#get("notice"), "");
    } catch (error) {
      if (generation !== this.#generation) return;
      if (this.#fleet.status === "current") {
        const previous = this.#fleet;
        this.#fleet = {
          status: "unavailable",
          machines: previous.machines.map((m) => ({
            ...m,
            available: false,
            tools: null,
            table_complete: false,
          })),
        };
        this.#refreshRoute(previous);
      }
      this.#shell.setStatus("Unavailable", "error");
      const problem = this.#get("problem");
      problem.textContent =
        (error.status ? error.message : "Could not refresh inventory.") +
        (this.#auth ? " Showing the last saved results." : "");
      problem.hidden = false;
    } finally {
      if (generation === this.#generation) this.#setRefreshing(false);
    }
  }

  #reset(clearSearch = true) {
    for (const id of ["kind", "maker", "location", "machine-filter"])
      this.#get(id).value = "";
    this.#get("condition").value = "all";
    if (clearSearch) this.#get("search").value = "";
    this.#get("fit").value = "";
    this.#runFit();
  }

  #runFit(refresh = false) {
    const previous = refresh ? this.#fit : null;
    this.#fit?.controller.abort();
    this.#fit = undefined;
    const field = this.#get("fit").value;
    const input = this.#get("fit-size");
    const status = this.#get("fit-status");
    const done = this.#get("fit-results");
    done.hidden = input.parentElement.hidden = status.hidden = !field;
    status.textContent = "";
    if (!field) {
      input.value = "";
      return this.#render();
    }
    const vise = field === "stock_mm";
    this.#get("fit-label").textContent = vise
      ? "Stock width (mm)"
      : "Diameter (mm)";
    const size = input.valueAsNumber;
    const valid = size > 0 && input.validity.valid;
    done.disabled = !valid;
    const fit = {
      controller: new AbortController(),
      label: valid
        ? (vise ? "Stock " : "Drill Ø") + size + " mm"
        : vise
          ? "Vise for stock"
          : "Drill by diameter",
      matches: previous?.matches ?? new Map(),
      pending: !previous || previous.pending,
      loading: valid,
    };
    this.#fit = fit;
    this.#render();
    if (!valid) {
      status.textContent = "Enter a positive size in millimeters.";
      return;
    }
    status.textContent = "Checking specifications…";
    const timer = setTimeout(async () => {
      try {
        const result = await this.#request(
          "catalog/fit?" + field + "=" + encodeURIComponent(size),
          { signal: fit.controller.signal },
        );
        if (this.#fit !== fit) return;
        fit.matches = new Map(result.candidates.map((c) => [c.product.id, c]));
        fit.pending = false;
        status.textContent =
          "Nominal matches only. Verify the setup before use." +
          (result.unchecked
            ? " " + result.unchecked + " without size data."
            : "");
        this.#render();
      } catch {
        if (this.#fit === fit) {
          fit.pending = true;
          fit.matches.clear();
          this.#render();
          status.textContent =
            "Could not check specifications. Refresh to retry.";
        }
      } finally {
        fit.loading = false;
      }
    }, 220);
    fit.controller.signal.addEventListener("abort", () => clearTimeout(timer), {
      once: true,
    });
  }

  #updateCatalog(items) {
    if (
      this.#breakResult &&
      (this.#role !== "operator" ||
        !items.some(
          (item) =>
            item.id === this.#breakResult.id &&
            item.revision === this.#breakResult.revision,
        ))
    ) {
      this.#breakResult = null;
      setNotice(this.#get("notice"), "");
    }
    this.#items = items.sort(
      (a, b) =>
        byName.compare(a.product.name, b.product.name) ||
        a.id.localeCompare(b.id),
    );
    this.#searchIndex = new Map(
      items.map((item) => [item.id, searchEntry(item, this.#fleet.machines)]),
    );
    for (const id of this.#cards.keys())
      if (!this.#searchIndex.has(id)) this.#forgetCard(id);
    this.#filterChoices();
    this.#render();
  }

  #filterChoices() {
    const choices = (id, entries) => {
      const select = this.#get(id);
      const prior = select.value;
      const values = [...new Set(entries.filter(Boolean))].sort((a, b) =>
        a.localeCompare(b),
      );
      select.replaceChildren(
        new Option("All", ""),
        ...values.map((value) => new Option(value, value)),
      );
      select.value = values.includes(prior) ? prior : "";
      select.parentElement.hidden = !values.length;
    };
    const machines = this.#get("machine-filter");
    const selected = machines.value;
    const fleet = this.#fleet.machines;
    machines.replaceChildren(
      new Option("All", ""),
      ...fleet.map((m) => new Option(m.name, m.id)),
    );
    machines.value = fleet.some((m) => m.id === selected) ? selected : "";
    machines.parentElement.hidden = !fleet.length;
    choices(
      "maker",
      this.#items.map((i) => i.product.manufacturer),
    );
    choices(
      "location",
      this.#items.map((i) => i.stock.details.location),
    );
  }

  #render() {
    this.#galleryDirty = this.#auth && this.#get("inventory").hidden;
    if (this.#galleryDirty) return;
    const kind = this.#get("kind").value;
    const maker = this.#get("maker").value;
    const location = this.#get("location").value;
    const machine = this.#get("machine-filter").value;
    const scoped = (item) =>
      positions(item).filter((m) => !machine || m.machine_id === machine);
    const filtered = this.#items.filter(
      (i) =>
        (!this.#fit ||
          sameProduct(
            this.#fit.matches.get(i.product.id)?.product,
            i.product,
          )) &&
        (!kind || i.product.kind === kind) &&
        (!maker || i.product.manufacturer === maker) &&
        (!location || i.stock.details.location === location) &&
        (!machine ||
          i.unslotted?.includes(machine) ||
          i.mounts.some((m) => m.machine_id === machine)),
    );
    // Keep text-only records together, but never demote an exact part number.
    filtered.sort(
      (a, b) => Number(!!role(b.product.kind)) - Number(!!role(a.product.kind)),
    );
    const query = this.#get("search").value;
    // A second copy on another machine must not satisfy a T-number match.
    const index =
      machine && query
        ? new Map(
            filtered.map((i) => [
              i.id,
              searchEntry(i, this.#fleet.machines, scoped(i)),
            ]),
          )
        : this.#searchIndex;
    const matched = searchCatalog(filtered, query, index);
    const active = matched.filter((i) => !i.stock.retired);
    const subset = (id) => {
      if (id === "retired") return matched;
      if (id === "unslotted" && machine)
        return active.filter((i) => i.unslotted?.includes(machine));
      return active;
    };
    const condition = this.#get("condition");
    const status = condition.value || "all";
    condition.replaceChildren(
      ...filters.map(
        ([id, label, , test]) =>
          new Option(label + " (" + subset(id).filter(test).length + ")", id),
      ),
    );
    condition.value = status;
    const selected = filters.find(([id]) => id === status);
    this.#toolbar.update(
      [
        { id: "kind", label: kinds[kind] },
        { id: "condition", label: status === "all" ? "" : selected[1] },
        {
          id: "machine-filter",
          label:
            machine &&
            "Installed on " +
              this.#fleet.machines.find((m) => m.id === machine)?.name,
        },
        { id: "maker", label: maker },
        { id: "location", label: location },
        { id: "fit", label: this.#fit?.label },
      ].filter((f) => f.label),
    );
    const items = subset(status).filter(selected[3]);
    if (this.#fit)
      this.#get("fit-results").textContent = this.#fit.pending
        ? "Results"
        : "Results (" + items.length + ")";
    const total = this.#items.filter((i) =>
      status === "retired" ? i.stock.retired : !i.stock.retired,
    ).length;
    this.#get("result-count").textContent =
      (items.length === total ? "" : items.length + " of ") +
      total +
      (total === 1 ? " item" : " items");
    const focused = this.#root.activeElement?.dataset.item;
    const rows = this.#get("rows");
    // Retain the link and illustration
    // when a filter or a telemetry refresh leaves a card unchanged.
    const wanted = new Set(items.map((i) => i.id));
    for (const link of [...rows.children])
      if (!wanted.has(link.dataset.item)) link.remove();
    items.forEach((item, index) => {
      const mounted = scoped(item);
      const card = this.#row(
        item,
        status === "unslotted" ? mounted.filter((m) => !m.slot) : mounted,
      );
      const current = rows.children[index];
      if (current !== card) rows.insertBefore(card, current ?? null);
    });
    if (focused)
      (this.#link(focused) ?? this.#get("search")).focus({
        preventScroll: true,
      });
    const empty = this.#get("empty");
    empty.hidden = items.length > 0 || Boolean(this.#fit?.pending);
    if (this.#fit?.pending) {
      this.#get("result-count").textContent = "";
      return;
    }
    if (!items.length) {
      const added = this.#items.length > 0;
      empty.replaceChildren(
        glyph("other"),
        el("h2", null, added ? "No matching items" : "No inventory yet"),
      );
      if (added)
        empty.append(button("Show all inventory", () => this.#reset()));
      else
        empty.append(
          el(
            "p",
            null,
            this.#role === "reader"
              ? "No items have been registered."
              : "Add a tool or fixture. Ramp purchases appear here after review.",
          ),
        );
    }
  }

  #link(id) {
    return this.#root.querySelector('[data-item="' + CSS.escape(id) + '"]');
  }

  #forgetCard(id) {
    const cached = this.#cards.get(id);
    if (!cached) return;
    this.#previews?.unobserve(cached.card);
    cached.card.remove();
    this.#cards.delete(id);
  }

  #row(item, mounted) {
    const { stock: s, product: p } = item;
    const reason = fitReason(this.#fit?.matches.get(p.id));
    const placement = mounted.length
      ? join(
          place(mounted[0], this.#fleet.machines),
          mounted.length > 1 ? "+" + (mounted.length - 1) : "",
        )
      : "";
    const cached = this.#cards.get(item.id);
    if (
      cached?.item.revision === item.revision &&
      cached.reason === reason &&
      cached.placement === placement
    )
      return cached.card;
    this.#forgetCard(item.id);
    const preview = role(p.kind) ? previewFrame() : null;
    const card = equipmentCard(
      this.#nav,
      "/item/" + item.id,
      "item-" + item.id,
      p.name,
      partDetails(item),
      preview,
    );
    card.dataset.item = item.id;
    const copy = card.querySelector(".kit-row-copy");
    if (reason) copy.append(el("span", "equipment-card-meta", reason));
    const stock = el("span", "equipment-card-meta free");
    if (!s.retired && (!s.needs_count || s.available)) {
      stock.append(
        el("strong", null, String(s.available)),
        document.createTextNode(" available"),
      );
    }
    if (placement) copy.append(el("span", "equipment-card-meta", placement));
    const badges = el("span", "badges kit-row-status");
    if (stock.textContent) badges.append(stock);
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
    if (badges.childElementCount) card.append(badges);
    this.#cards.set(item.id, { item, placement, reason, card });
    if (preview)
      this.#illustrate(card, () => preview.append(partPreview(item)));
    return card;
  }

  #dismiss() {
    if (this.#busy) return;
    if (this.#route.startsWith("/setups/"))
      return this.#nav.backTo(
        this.#route.replace(/\/match\/[a-f0-9]+$|\/import$/, ""),
      );
    this.#nav.backTo(
      this.#route.startsWith("/machines/")
        ? this.#route.split("/").slice(0, 3).join("/")
        : this.#returnTo,
    );
  }

  #showRoute() {
    this.#catalog?.abort();
    this.#checkCatalog = undefined;
    const dialog = this.#get("dialog");
    const machines = this.#route.startsWith("/machines");
    const setups = this.#route.startsWith("/setups");
    const showSetups =
      setups ||
      (this.#route.startsWith("/item/") &&
        this.#returnTo.startsWith("/setups"));
    const behind =
      machines ||
      (this.#route.startsWith("/item/") &&
        this.#returnTo.startsWith("/machines"));
    const route = machines ? this.#route : this.#returnTo;
    this.#get("inventory").hidden = !this.#auth || behind || showSetups;
    if (this.#galleryDirty && !this.#get("inventory").hidden) this.#render();
    this.#get("machines").hidden = !this.#auth || !behind;
    this.#get("add").hidden =
      !this.#auth || behind || showSetups || this.#role !== "operator";
    this.#views.setActive(showSetups ? "/setups" : behind ? "/machines" : "/");
    if (!this.#auth || !showSetups) this.#fusion?.leave();
    if (this.#auth && showSetups) {
      this.#fusion ??= new FusionPanel(this.#get("setups"), {
        nav: this.#nav,
        request: (path, options) => this.#request(path, options),
        show: (title) => this.#show(title),
        dismiss: () => this.#dismiss(),
        notice: (message) => setNotice(this.#get("notice"), message),
        illustrate: (node, draw) => this.#illustrate(node, draw),
        unobserve: (node) => this.#previews?.unobserve(node),
        uid,
      });
      const path = setups ? this.#route : this.#returnTo;
      const sheet = path.includes("/match/") || path.endsWith("/import");
      const closing = setups && !sheet && dialog.open;
      if (closing) dialog.close();
      this.#fusion.open(path, this.#items, this.#role === "operator");
      if (setups) {
        if (closing) {
          const target = this.#opener?.id && this.#get(this.#opener.id);
          (
            target ||
            this.#get("setup-search") ||
            this.#get("all-setups")
          )?.focus({ preventScroll: true });
          this.#opener = null;
        }
        return;
      }
    }
    const [, , machineId, slotId] = route.split("/");
    // Opening a slot, closing it or moving between tabs shouldn't rebuild
    // the tool table or discard its search and filters.
    const page = machineId || "";
    const last = this.#machineView;
    if (
      this.#auth &&
      behind &&
      (last?.page !== page ||
        last.fleet !== this.#fleet ||
        last.items !== this.#items ||
        last.role !== this.#role)
    ) {
      const section = this.#get("machines");
      for (const row of section.querySelectorAll("[data-slot]"))
        this.#previews?.unobserve(row);
      renderMachines(
        section,
        this.#fleet,
        this.#items,
        route,
        this.#nav,
        this.#role === "operator",
        (row, draw) => this.#illustrate(row, draw),
      );
      this.#machineView = {
        page,
        fleet: this.#fleet,
        items: this.#items,
        role: this.#role,
      };
    }
    if (!this.#auth || this.#route === "/" || (machines && !slotId)) {
      const wasOpen = dialog.open;
      if (wasOpen) dialog.close();
      if (wasOpen || machines) {
        const target = this.#opener?.id
          ? this.#get(this.#opener.id)
          : this.#opener;
        if (target?.isConnected && !target.closest("[hidden]"))
          target.focus({ preventScroll: true });
        else if (wasOpen)
          (behind ? this.#get("all-machines") : this.#get("search"))?.focus({
            preventScroll: true,
          });
      }
      this.#opener = null;
      return;
    }
    if (machines) {
      const machine = this.#fleet.machines.find((m) => m.id === machineId);
      const canPair =
        machine &&
        this.#role === "operator" &&
        this.#fleet.status === "current";
      if (canPair && slotId === "pair") return this.#pair({ machine });
      if (canPair && slotId === "assign") {
        const item = this.#items.find(
          (i) =>
            i.id === route.split("/")[4] && i.unslotted?.includes(machine.id),
        );
        if (item) return this.#pair({ machine, item });
      }
      const slot =
        machine &&
        slotsFor(machine, this.#items).slots.find((s) => s.slot === slotId);
      if (!slot)
        this.#show("Slot unavailable").append(
          el("p", "muted", "Refresh the machine to see the latest tool table."),
        );
      else if (canPair && slot.report && !slot.holder && !slot.cutter)
        this.#pair({ machine, slot });
      else this.#slot(machine, slot);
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
    this.#catalog?.abort();
    this.#checkCatalog = undefined;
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

  #slot(machine, slot) {
    const body = this.#show(join(machine.name, slot.slot));
    body.append(
      el(
        "p",
        "secondary",
        join(
          locationText(machine, slot.report),
          slot.report?.tool_type ? "Haas type: " + slot.report.tool_type : "",
        ),
      ),
    );
    if (slot.review)
      body.append(
        el(
          "p",
          "warning",
          slot.was
            ? "Haas previously reported " +
                slot.was +
                ". Check the physical pairing."
            : slot.report
              ? "This cutter was paired without a live type. Check it against the Haas report."
              : "Haas no longer reports this tool number. Check the physical pairing.",
        ),
      );
    const preview = el("div", "kit-preview illustration");
    preview.append(assembly(slot));
    body.append(preview, el("p", "eyebrow", "Schematic · Not to scale"));
    const parts = el("dl", "kit-detail-list");
    for (const [key, name] of [
      ["holder", "01  Holder"],
      ["cutter", "02  Cutter"],
    ]) {
      const item = slot[key];
      const line = el("div");
      const detail = el("dd");
      if (item) {
        const a = link(this.#nav, "/item/" + item.id, "part", "part-" + key);
        a.textContent = item.product.name;
        detail.append(a);
        const g = item.product.geometry;
        const spec = join(
          item.product.part_number,
          g.verified && g.diameter_mm ? "Ø " + g.diameter_mm + " mm" : "",
          g.verified && g.flutes ? g.flutes + " flutes" : "",
          g.verified ? g.interface : "",
        );
        if (spec) detail.append(el("span", "equipment-card-meta", spec));
      } else detail.append(el("span", "muted", "Not paired"));
      line.append(el("dt", null, name), detail);
      parts.append(line);
    }
    body.append(parts);
    if (this.#role !== "operator") return;
    const actions = el("div", "actions");
    if (
      this.#fleet.status === "current" &&
      !slot.review &&
      (!slot.holder || !slot.cutter) &&
      (slot.report || !machine.tools)
    )
      actions.append(
        button("Pair inventory", () => this.#pair({ machine, slot }), ""),
      );
    if (slot.cutter) {
      if (
        this.#fleet.status === "current" &&
        slot.review &&
        slot.report?.tool_type
      )
        actions.append(
          button("Check cutter", () => this.#checkCutter(machine, slot), ""),
        );
      const index = slot.cutter.mounts.findIndex(
        (p) => p.machine_id === machine.id && p.slot === slot.slot,
      );
      actions.append(
        button("Return to stock", () =>
          this.#action(slot.cutter, "remove", null, String(index)),
        ),
        button(
          "Report broken",
          () => this.#action(slot.cutter, "break", null, String(index)),
          "report",
        ),
      );
    }
    if (actions.childElementCount) body.append(actions);
  }

  #checkCutter(machine, slot) {
    const mount = { machine_id: machine.id, slot: slot.slot };
    const form = this.#sheet(
      join(machine.name, slot.slot),
      "Confirm cutter",
      () => this.#slot(machine, slot),
      () => ({
        path: "inventory/" + slot.cutter.id + "/events",
        revision: slot.cutter.revision,
        pairing: true,
        body: {
          change: { action: "confirm_slot", mount },
          expected_tool: { tool_type: slot.report.tool_type },
        },
        notice: join(machine.name, slot.slot, "Cutter confirmed") + ".",
      }),
    );
    form.dataset.pairing = machine.id;
    form.append(
      el("strong", "wide", "Is this cutter still installed?"),
      el("p", "wide", join(slot.cutter.product.name, partDetails(slot.cutter))),
      el(
        "p",
        "wide secondary",
        "Haas type: " + slot.report.tool_type + ". Spares won’t change.",
      ),
    );
  }

  #partPicker(parent, machine, slot, onChoose, initialQuery = "") {
    let lastQuery = initialQuery;
    // Keep labels and search terms on the same snapshot across a slow refresh.
    const index = this.#searchIndex;
    const wanted = reportedKind(slot?.report);
    const pending = (item) => item.unslotted?.includes(machine.id);
    const rank = (item) =>
      Number(pending(item) || false) * 2 + Number(item.product.kind === wanted);
    const candidates = this.#items
      .filter((item) => {
        const key = role(item.product.kind);
        return (
          !item.stock.retired &&
          (item.stock.available || canObserve(item) || pending(item)) &&
          ["cutter", "holder"].includes(key) &&
          !slot?.[key]
        );
      })
      .sort((a, b) => rank(b) - rank(a));
    if (!candidates.length) {
      parent.append(
        el(
          "p",
          "muted",
          "No matching inventory. Add the tool in Inventory first.",
        ),
      );
      return;
    }
    const field = input(
      parent,
      "query",
      slot?.holder
        ? "Find a cutter"
        : slot?.cutter
          ? "Find a holder"
          : "Find inventory",
      initialQuery,
      {
        type: "search",
        hint: "Name or part number",
      },
    );
    field.autocomplete = "off";
    const results = el("div");
    results.id = "parts";
    results.dataset.pickerResults = "";
    const note = el("p", "muted");
    note.dataset.pickerStatus = "";
    parent.append(results, note);
    // Only show internal IDs when two otherwise identical choices need them.
    const names = new Set();
    const ambiguous = new Set();
    const identity = (i) => join(i.product.name, partDetails(i));
    for (const item of candidates) {
      if (names.has(identity(item))) ambiguous.add(identity(item));
      names.add(identity(item));
    }
    const picker = createSearchPicker(parent, {
      label: "Matching inventory",
      search: (query) => {
        lastQuery = query;
        return searchCatalog(candidates, query, index).map((item) => ({
          id: item.id,
          label: item.product.name,
          description: join(
            item.product.kind === wanted ? "Matches Haas type" : "",
            partDetails(item),
            ambiguous.has(identity(item)) ? item.id : "",
            pending(item)
              ? "Position pending"
              : item.stock.needs_count && !item.stock.available
                ? "Needs count"
                : item.stock.available + " available",
          ),
        }));
      },
      onSelect: (option) => {
        const chosen = candidates.find((i) => i.id === option.id);
        if (!chosen) return;
        // A response can land after this list opens. Never turn an old row
        // into a different quantity or retired selection under a finger.
        if (
          !this.#items.some(
            (i) => i.id === chosen.id && i.revision === chosen.revision,
          )
        ) {
          const focused = this.#root.activeElement === field;
          const warning = el(
            "p",
            "warning",
            "Stock changed. Check the updated results.",
          );
          warning.role = "status";
          parent.replaceChildren(warning);
          this.#partPicker(parent, machine, slot, onChoose, lastQuery);
          if (focused) parent.querySelector("input")?.focus();
          return;
        }
        field.blur();
        parent.hidden = true;
        onChoose(
          chosen,
          (keyboard) => {
            parent.hidden = false;
            if (keyboard) field.focus();
            else picker.refresh();
          },
          ambiguous.has(identity(chosen)),
        );
      },
    });
    // Put likely matches on screen without raising a phone keyboard.
    picker.refresh();
  }

  #positionField(parent, machine, item, required, onChange) {
    const key = role(item.product.kind);
    const fixture = key === "fixture";
    const title =
      (fixture ? "Table position" : "Tool number") +
      (required ? "" : " (optional)");
    const { slots } = slotsFor(machine, this.#items);
    if (!fixture && machine.tools) {
      const valid = slots.filter((s) => s.report && !s.review && !s[key]);
      const field = input(parent, "slot", title, "", {
        choices: {
          "": !valid.length
            ? "No open numbers"
            : required
              ? "Select a tool number"
              : "Add later",
          ...Object.fromEntries(
            valid.map((s) => [
              s.slot,
              join(s.slot, locationText(machine, s.report), s.report.tool_type),
            ]),
          ),
        },
        required,
      });
      field.onchange = () =>
        onChange(valid.find((s) => s.slot === field.value));
      return;
    }
    const field = input(parent, "slot", title, null, {
      hint: fixture ? "e.g. TABLE-A" : "e.g. T7",
      required,
      pattern: fixture ? "[a-zA-Z0-9_\\-]{1,96}" : "[Tt]?0*[1-9][0-9]*",
      max: fixture ? 96 : 11,
    });
    if (!fixture)
      parent.append(
        el(
          "p",
          "muted",
          "No live tool table. Use the T number, not the pocket.",
        ),
      );
    field.onkeydown = (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        field.blur();
      }
    };
    field.oninput = () => {
      const raw = field.value.trim();
      if (!raw || !field.validity.valid) return onChange(null);
      const number = fixture
        ? raw.toUpperCase()
        : "T" + Number(raw.replace(/^[Tt]/, ""));
      onChange(
        (!fixture && slots.find((s) => s.slot === number)) || { slot: number },
      );
    };
  }

  // Both entry points move stock by default. Only an explicit extra piece
  // bypasses a positive balance. Resolving a pending position never debits twice.
  #pair({ machine, slot, item }) {
    let part = item;
    let target = machine;
    let position = slot;
    let primary;
    const form = this.#sheet(
      machine && item
        ? "Add position"
        : item
          ? "Pair to machine"
          : "Pair inventory",
      "Already installed",
      null,
      (_, choice) => {
        if (!target || !part || submit.disabled || !primary) return null;
        if (choice === "extra" && extra.disabled) return null;
        const action = choice === "extra" ? "already_installed" : primary;
        const mount = { machine_id: target.id, slot: position?.slot ?? null };
        const body = { change: { action, mount } };
        if (position?.report)
          body.expected_tool = { tool_type: position.report.tool_type ?? null };
        return {
          path: "inventory/" + part.id + "/events",
          revision: part.revision,
          pairing: true,
          body,
          notice:
            join(
              target.name,
              mount.slot ?? "Position pending",
              action === "install" ? "Used 1 spare" : "Spares unchanged",
            ) + ".",
        };
      },
    );
    form.dataset.pairing = machine?.id ?? "";
    const actions = this.#get("bottom").querySelector(".actions");
    const submit = actions.querySelector('button[type="submit"]');
    // Close is always in the heading. Never swap a Cancel touch target
    // for a stock-decrementing one when a user picks a different item.
    actions.classList.add("pairing-actions");
    const extra = el("button", "quiet", "Pair extra");
    extra.type = "submit";
    extra.value = "extra";
    extra.setAttribute("form", form.id);
    actions.insertBefore(extra, submit);
    // Never let an implicit Enter choose between two different stock changes.
    form.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && event.target.matches("input"))
        event.preventDefault();
    });
    const controls = el("div", "wide");
    const selection = el("div", "wide");
    const location = el("div", "wide kit-action-with-hint");
    const preview = el("div", "wide");
    const effect = el("p", "wide secondary");
    effect.id = "pair-effect";
    effect.role = "status";
    submit.setAttribute("aria-describedby", effect.id);
    extra.setAttribute("aria-describedby", effect.id);
    const show = () => {
      form.dataset.part = part?.id ?? "";
      preview.replaceChildren();
      preview.hidden = true;
      effect.hidden = true;
      submit.disabled = true;
      extra.disabled = extra.hidden = true;
      primary = null;
      this.#get("bottom").hidden = !part || !target;
      if (!part || !target) return;
      const assigning = part.unslotted?.includes(target.id);
      const existing = canObserve(part);
      const key = role(part.product.kind);
      const numbered = !!position?.slot;
      const available = part.stock.available;
      primary = assigning
        ? "assign_slot"
        : available
          ? "install"
          : "already_installed";
      submit.textContent = assigning
        ? "Save position"
        : available
          ? "Use 1 spare"
          : "Already installed";
      effect.hidden = false;
      if (position?.[key] || position?.review) {
        effect.textContent = "Check this position. It already has a pairing.";
        return;
      }
      if (numbered && key !== "fixture") {
        preview.hidden = false;
        const view = el("div", "kit-preview illustration");
        view.append(assembly({ ...position, [key]: part }));
        const other = key === "cutter" ? position.holder : position.cutter;
        preview.append(
          view,
          el(
            "p",
            "eyebrow",
            other ? "With " + other.product.name : "Schematic · Not to scale",
          ),
        );
        const wanted = reportedKind(position.report);
        if (key === "cutter" && wanted && wanted !== part.product.kind)
          preview.prepend(
            el(
              "p",
              "warning",
              "Haas reports " +
                position.report.tool_type +
                ". Check the cutter before saving.",
            ),
          );
      }
      const current = part.mounts
        .filter((m) => m.machine_id === target.id)
        .map((m) => m.slot);
      const canAddExtra = !assigning && existing && available > 0;
      if (assigning) {
        effect.textContent =
          "Already on " + target.name + ". Only the position changes.";
      } else {
        const context = numbered
          ? ""
          : current.length
            ? "Already here: " +
              current.join(", ") +
              ". Pair only a different piece. "
            : "Add the position later. ";
        effect.textContent =
          context +
          (available
            ? available +
              " → " +
              (available - 1) +
              " available." +
              (canAddExtra
                ? " Pair extra only if this piece wasn’t counted."
                : "")
            : "Spares won’t change.");
        if (!numbered && current.length && !available)
          submit.textContent = "Record another piece";
      }
      submit.disabled = assigning && !numbered;
      extra.hidden = extra.disabled = !canAddExtra;
    };
    const choosePosition = () => {
      location.replaceChildren();
      position = slot;
      location.hidden = !part || !target || !!slot;
      if (!location.hidden)
        this.#positionField(
          location,
          target,
          part,
          !!part.unslotted?.includes(target.id),
          (value) => {
            position = value;
            show();
          },
        );
      show();
    };
    const choosePart = (picked, reset, showId = false) => {
      part = picked;
      selection.hidden = false;
      selection.replaceChildren(el("strong", "", part.product.name));
      const meta = join(partDetails(part), showId ? part.id : "");
      if (meta) selection.append(el("span", "equipment-card-meta", meta));
      if (reset) {
        const change = button("Change", (event) => {
          part = null;
          selection.hidden = true;
          selection.replaceChildren();
          choosePosition();
          reset(event.detail === 0);
        });
        change.setAttribute("aria-label", "Change tool");
        selection.append(change);
      }
      choosePosition();
      this.#get("body").scrollTop = 0;
      this.#get("heading").focus({ preventScroll: true });
    };
    if (machine) {
      const context = el("div", "wide");
      context.append(el("strong", "", join(machine.name, slot?.slot)));
      if (slot?.report)
        context.append(
          el(
            "span",
            "equipment-card-meta",
            join(locationText(machine, slot.report), slot.report.tool_type),
          ),
        );
      form.append(context);
    }
    selection.hidden = true;
    form.append(selection, controls, location, effect, preview);
    if (!machine) {
      const machines = this.#fleet.machines;
      const selector = input(controls, "machine", "Machine", "", {
        choices: {
          "": "Select a machine",
          ...Object.fromEntries(
            machines.map((m) => [
              m.id,
              m.model && !m.name.toLowerCase().includes(m.model.toLowerCase())
                ? join(m.name, m.model)
                : m.name,
            ]),
          ),
        },
        required: true,
      });
      selector.onchange = () => {
        target = machines.find((m) => m.id === selector.value);
        form.dataset.pairing = target?.id ?? "";
        choosePosition();
      };
    } else if (item) controls.hidden = true;
    if (item) choosePart(item);
    else {
      choosePosition();
      this.#partPicker(controls, machine, slot, choosePart);
    }
  }

  #details(item) {
    const { product: p, stock: s } = item;
    const mounts = positions(item);
    const body = this.#show(p.name);
    const writable = this.#role === "operator";
    body.append(el("p", "secondary", label(item)));
    const counts = el("div", "kit-inline-metrics");
    const metrics = [];
    for (const [name, amount] of [
      ["Available", s.available],
      ["Mounted", mounts.length],
      ["Broken", s.broken],
    ]) {
      metrics.push({
        id: name,
        label: name.toLowerCase(),
        value: name === "Available" && s.needs_count && !amount ? "?" : amount,
        tone: name === "Broken" && amount ? "danger" : "neutral",
      });
    }
    createMetricGroup(counts).update(metrics);
    body.append(counts);
    if (s.retired) body.append(createStatusBadge("Retired"));
    if (s.needs_count) {
      const note = el("p", "secondary");
      note.textContent =
        (s.pending
          ? "Ramp: " + s.pending + " purchased."
          : "Ramp: quantity unknown.") +
        " Count only usable spares, not mounted pieces.";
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
        const pairable =
          (s.available || canObserve(item)) &&
          role(p.kind) &&
          this.#fleet.status === "current" &&
          this.#fleet.machines.length;
        if (pairable)
          controls.append(
            button(
              "Pair to machine",
              () => this.#pair({ item }),
              s.needs_count ? "" : "quiet",
            ),
          );
        controls.append(
          action(
            s.needs_count ? "Confirm count" : "Adjust count",
            "count",
            s.needs_count && !pairable ? "" : "quiet",
          ),
        );
        if (s.available || mounts.length)
          controls.append(action("Report broken", "break", "report"));
        if (s.broken) controls.append(action("Repair", "repair"));
      }
      body.append(controls);
    }
    const details = facts([
      ["Location", s.details.location || "Not set"],
      ["Serial number", s.details.serial],
      ["Minimum spares", s.details.minimum],
    ]);
    body.append(details);
    for (const mount of mounts) {
      const machine = this.#fleet.machines.find(
        (m) => m.id === mount.machine_id,
      );
      if (!machine) {
        body.append(
          el("p", "muted", place(mount) + " · Not listed in Haas Stats"),
        );
        continue;
      }
      if (!mount.slot) {
        const status = el("div", "actions");
        status.append(
          el("span", "secondary", join(machine.name, "Position pending")),
        );
        if (writable && this.#fleet.status === "current")
          status.append(
            button("Add position", () => this.#pair({ machine, item })),
          );
        body.append(status);
        continue;
      }
      const route =
        "/machines/" +
        machine.id +
        (role(p.kind) === "fixture" ? "" : "/" + mount.slot);
      const a = link(
        this.#nav,
        route,
        "placement",
        "mounted-" + machine.id + "-" + mount.slot,
      );
      a.textContent = "View " + machine.name + " · " + mount.slot;
      body.append(a);
    }
    if (writable && !s.retired) {
      const more = el("details", "kit-disclosure");
      more.append(el("summary", null, "More actions"));
      const actions = el("div", "actions");
      if (mounts.length) actions.append(action("Return to stock", "remove"));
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
      more.append(actions);
      body.append(more);
    }
    const spec = el("details", "kit-disclosure");
    spec.append(el("summary", null, "Specifications & files"));
    this.#catalog = new AbortController();
    this.#checkCatalog = mountCatalog(spec, p, {
      el,
      facts,
      button,
      nav: this.#nav,
      items: () => this.#items,
      machines: () => this.#fleet.machines,
      signal: this.#catalog.signal,
      request: (path, options) => this.#request(path, options),
    });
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
    const tag = el("details", "kit-disclosure");
    tag.append(
      el("summary", null, "Link and label"),
      facts([["Inventory ID", item.id]]),
    );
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
      const ledger = el("ol", "kit-activity-feed");
      const show = (n) => {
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
          if (event.target)
            row.append(
              el("p", null, place(event.target, this.#fleet.machines)),
            );
          if (event.note) row.append(el("p", null, event.note));
          const s = event.item.stock;
          const others = positions(event.item)
            .filter(
              (m) =>
                !event.target ||
                m.machine_id !== event.target.machine_id ||
                (m.slot ?? null) !== (event.target.slot ?? null),
            )
            .map((m) => place(m, this.#fleet.machines));
          row.append(
            el(
              "p",
              "secondary",
              join(
                s.needs_count && !s.available ? "" : s.available + " available",
                s.broken ? s.broken + " broken" : "",
                s.needs_count ? "Needs count" : "",
                s.needs_count && s.pending ? s.pending + " purchased" : "",
                others.length ? "Mounted: " + others.join(", ") : "",
              ),
            ),
          );
          ledger.append(row);
        }
      };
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
    if (back) actions.append(cancel);
    actions.append(submit);
    footer.append(error, actions);
    footer.hidden = false;
    body.append(form);
    const stillEditing = () =>
      this.#get("edit") === form && this.#get("dialog").open;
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
      const request = onSave(fields, event.submitter?.value);
      if (!request) return;
      const fingerprint = JSON.stringify(request);
      if (!intent || intent.fingerprint !== fingerprint)
        intent = { fingerprint, key: uid() };
      const headers = { "Idempotency-Key": intent.key };
      if (request.revision) headers["If-Match"] = '"' + request.revision + '"';
      this.#busy = true;
      const generation = ++this.#generation;
      const before = this.cursor;
      this.#setRefreshing(false);
      error.hidden = true;
      cancel.disabled = this.#get("close").disabled = true;
      form.inert = actions.inert = true;
      setButtonBusy(submit, true);
      let saved;
      try {
        saved = await this.#request(request.path, {
          method: request.method ?? "POST",
          body: request.body,
          headers,
        });
      } catch (reason) {
        if (generation !== this.#generation) return;
        error.textContent = reason.status
          ? reason.message
          : "No confirmation received. Retry without changing the form.";
        if (request.pairing && [409, 412].includes(reason.status)) {
          error.textContent =
            "Tool table or inventory changed. Check the current pairing. ";
          error.append(
            button("Refresh", async () => {
              await this.#refresh(false);
              if (stillEditing()) this.#showRoute();
            }),
          );
        }
        error.hidden = false;
      } finally {
        if (generation === this.#generation) {
          this.#busy = false;
          form.inert = actions.inert = false;
          setButtonBusy(submit, false);
          cancel.disabled = this.#get("close").disabled = false;
        }
      }
      if (!saved || !this.isConnected || generation !== this.#generation)
        return;
      // The committed response is authoritative even if the next refresh fails.
      const items = this.#items;
      this.#updateCatalog(items.filter((i) => i.id !== saved.id).concat(saved));
      // Phone Back can navigate away from a disabled sheet during the save.
      const here = stillEditing();
      if (here) {
        if (
          this.#route.startsWith("/item/") &&
          this.#returnTo.startsWith("/machines/")
        ) {
          // A break can empty a slot. Return to the machine, not a new picker.
          this.#returnTo = this.#returnTo.split("/").slice(0, 3).join("/");
        }
        this.#dismiss();
      } else {
        this.#refreshRoute(this.#fleet, { items });
      }
      this.#breakResult = null;
      const notice = this.#get("notice");
      setNotice(
        notice,
        join(request.subject ?? saved.product.name, request.notice),
      );
      const broke =
        here &&
        ["break", "replace_broken"].includes(request.body?.change?.action);
      if (broke) {
        this.#breakResult = saved;
        notice.scrollIntoView({ block: "nearest" });
      }
      await this.#refresh(false);
      if (broke && this.#breakResult === saved)
        await this.#afterBreak(saved, before);
    };
    return form;
  }

  async #afterBreak(item, before) {
    const notice = this.#get("notice");
    const actions = el("span", "actions");
    const follow = (text, code, event) =>
      button(text, (click) => {
        if (this.#breakResult !== item || this.#role !== "operator") return;
        this.#nav.go("/item/" + item.id, { opener: click.currentTarget });
        this.#action(item, code, event);
      });
    const s = item.stock;
    if (!s.reorder_requested && (!s.available || low(item)))
      actions.append(follow("Request reorder", "reorder"));
    notice.append(actions);
    // A retry may return an earlier response. Only offer undo for the exact
    // event that produced this revision, never the latest edit by someone else.
    try {
      const { events } = await this.#request(
        "inventory/" + item.id + "/events?after=" + before + "&limit=20",
      );
      const event = events.at(-1);
      if (
        this.#breakResult === item &&
        event?.item.revision === item.revision &&
        ["broken", "replaced_broken"].includes(event.action)
      )
        // Don't move a visible reorder button under a finger during this fetch.
        actions.append(follow("Undo break", "undo", event));
    } catch {
      // History is optional here. The committed report was already displayed.
    }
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
        "Use a separate record for each serialized unit.",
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

  #action(item, action, latest, selectedPosition = null) {
    const s = item.stock;
    const mounts = positions(item);
    const [title, save, detail, notice] = {
      break: [
        "Report broken",
        "Mark broken",
        selectedPosition != null
          ? "Only this cutter moves to broken stock. The holder stays in place."
          : "Only the selected piece moves to broken stock.",
        "Marked one broken.",
      ],
      count: [
        s.needs_count ? "Confirm count" : "Adjust count",
        "Save count",
        "Enter the total usable spares in the bin. Exclude mounted and broken pieces.",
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
    // A slot already identifies one physical piece. Only ask which one
    // from an inventory record that has more than one possible answer.
    const pieces = Object.fromEntries(
      mounts.map((m, i) => [String(i), place(m, this.#fleet.machines)]),
    );
    if (s.available && action === "break")
      pieces.spare = join(
        "Spare",
        s.details.location,
        s.available + " available",
      );
    const keys = Object.keys(pieces);
    const fixed = selectedPosition ?? (keys.length === 1 ? keys[0] : null);
    let replacement;
    const form = this.#sheet(
      title,
      save,
      () => (selectedPosition ? this.#showRoute() : this.#details(item)),
      (values) => {
        const change = { action };
        if (["break", "remove"].includes(action)) {
          const position = fixed ?? values.position;
          if (!position || !Object.hasOwn(pieces, position)) return null;
          if (position === "spare") change.mount = null;
          else {
            const { machine_id, slot } = mounts[Number(position)];
            change.mount = { machine_id, slot };
          }
        }
        if (["receive", "count"].includes(action))
          change.quantity = Number(values.quantity);
        if (action === "update")
          change.details = {
            location: values.location,
            serial: values.serial,
            minimum: values.minimum == null ? null : Number(values.minimum),
          };
        if (action === "undo") change.sequence = latest.sequence;
        const body = { change, note: values.note };
        if (
          action === "break" &&
          values.replace &&
          change.mount &&
          replacement
        ) {
          change.action = "replace_broken";
          if (replacement.report)
            body.expected_tool = {
              tool_type: replacement.report.tool_type ?? null,
            };
        }
        const subject = ["break", "remove"].includes(action)
          ? join(
              change.mount
                ? place(change.mount, this.#fleet.machines)
                : join("Spare", s.details.location),
              item.product.part_number || item.product.name,
            )
          : undefined;
        return {
          path: "inventory/" + item.id + "/events",
          revision: item.revision,
          body,
          subject,
          pairing: change.action === "replace_broken",
          notice:
            change.action === "replace_broken"
              ? "Broken piece replaced. " + (s.available - 1) + " available."
              : notice,
        };
      },
      ["discard", "retire", "break"].includes(action),
    );
    form.append(el("strong", "wide", item.product.name));
    const meta = partDetails(item);
    if (meta) form.append(el("span", "wide equipment-card-meta", meta));
    form.append(el("p", "wide secondary", detail));
    if (action === "count" || action === "receive") {
      input(
        form,
        "quantity",
        action === "count" ? "Usable spares counted" : "Quantity received",
        action === "count" ? (s.needs_count ? null : s.available) : 1,
        {
          full: true,
          type: "number",
          required: true,
          min: action === "count" ? 0 : 1,
        },
      );
    }
    if (action === "remove" || action === "break") {
      if (fixed != null) form.append(el("strong", "wide", pieces[fixed]));
      else {
        const which = input(form, "position", "Which piece?", "", {
          choices: { "": "Select a piece", ...pieces },
          required: true,
          full: true,
        });
        const submit = this.#get("bottom").querySelector(
          'button[type="submit"]',
        );
        submit.disabled = true;
        which.onchange = () => {
          submit.disabled = !which.value;
        };
      }
    }
    if (
      action === "break" &&
      s.available &&
      mounts.length &&
      this.#fleet.status === "current"
    ) {
      const target = form.elements.namedItem("position");
      const option = el("label", "wide");
      const swap = el("input");
      swap.type = "checkbox";
      swap.name = "replace";
      option.append(swap, el("span", null, "Replaced with an identical spare"));
      const submit = this.#get("bottom").querySelector('button[type="submit"]');
      const description = form.querySelector("p");
      const explain = () => {
        description.textContent = swap.checked
          ? "Same position. " +
            s.available +
            " → " +
            (s.available - 1) +
            " available."
          : detail;
        submit.textContent = swap.checked ? "Log swap" : save;
      };
      const select = () => {
        const selected = fixed ?? target?.value;
        const mount = selected && mounts[selected];
        const machine =
          mount &&
          this.#fleet.status === "current" &&
          this.#fleet.machines.find((m) => m.id === mount.machine_id);
        replacement = null;
        if (machine) {
          if (!mount.slot || role(item.product.kind) === "fixture")
            replacement = {};
          else {
            const slot = slotsFor(machine, this.#items).slots.find(
              (s) => s.slot === mount.slot,
            );
            if (slot && !slot.review && (slot.report || !machine.tools))
              replacement = slot;
          }
        }
        if (mount) form.dataset.pairing = mount.machine_id;
        else delete form.dataset.pairing;
        form.dataset.part = item.id;
        option.hidden = swap.disabled = !replacement;
        swap.checked = false;
        explain();
      };
      swap.onchange = explain;
      target?.addEventListener("change", select);
      form.append(option);
      select();
    }
    if (action === "update") this.#stockFields(form, s.details);
    input(form, "note", "Note (optional)", null, { full: true, max: 500 });
  }
}

if (!customElements.get("ha-shop-panel"))
  customElements.define("ha-shop-panel", ShopPanel);
