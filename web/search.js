// Inventory, pairing and tool tables use the same part and diameter syntax.
// Normalize once per snapshot, not during each keypress.
const partKey = (value) => value.replace(/[-_‐‑]/g, "");
const toolKey = (value) => value.replace(/^t0+(?=\d)/, "t");
const clean = (value) =>
  value
    .trim()
    .toLocaleLowerCase()
    .replace(/(\d)\s+mm\b/g, "$1mm");
function sizeKey(value) {
  const mm = Number(value.slice(0, -2));
  return Number.isFinite(mm) ? mm + "mm" : value;
}

export function indexParts(items, context) {
  const values = [...context];
  const parts = [];
  const serials = [];
  const sizes = [];
  for (const {
    id,
    product: p,
    stock: { details },
  } of items) {
    values.push(
      id,
      p.id,
      p.name,
      p.description,
      p.manufacturer,
      p.part_number,
      details.location,
      details.serial,
    );
    if (p.part_number) parts.push(partKey(clean(p.part_number)));
    if (details.serial) serials.push(clean(details.serial));
    if (p.geometry?.diameter_mm != null)
      sizes.push(p.geometry.diameter_mm + "mm");
  }
  const text = clean(values.join(" "));
  // 3 mm is not 13 mm, 0.3 mm or 1/3 mm.
  sizes.push(...(text.match(/[\d./]+mm\b/g) ?? []).map(sizeKey));
  return {
    text,
    parts,
    serials,
    sizes,
    tools: (text.match(/\bt\d+\b/g) ?? []).map(toolKey),
  };
}

function testWord(word) {
  if (/^[\d./]+mm$/.test(word)) {
    const size = sizeKey(word);
    return (entry) => entry.sizes.includes(size);
  }
  if (/^t\d+$/.test(word)) {
    const number = toolKey(word);
    return (entry) =>
      entry.tools.includes(number) || entry.parts.includes(word);
  }
  const part = partKey(word);
  return (entry) =>
    entry.text.includes(word) ||
    (part && entry.parts.some((p) => p.includes(part)));
}

export function searchCatalog(items, input, index) {
  const query = clean(input);
  if (!query) return items;
  const words = query.split(/\s+/).map(testWord);
  const exact = [],
    matches = [];
  const part = partKey(query);
  for (const item of items) {
    const entry = index.get(item.id);
    if (!entry) continue;
    if (part && entry.parts.includes(part)) exact.push(item);
    else if (words.every((test) => test(entry))) matches.push(item);
  }
  return exact.concat(matches);
}

export function searchSlots(rows, input) {
  const query = clean(input).replace(
    /\b(pocket|station|[pt])\s+(?=\d+\b)/g,
    "$1",
  );
  if (!query) return rows;
  const words = query.split(/\s+/).map((word) => {
    const number = word.match(/^(t|p|pocket|station)?(\d+)$/);
    if (!number) {
      const test = testWord(word);
      return ({ entry }) => test(entry);
    }
    const [, prefix, value] = number;
    // The controller's tool number and the pocket it occupies are different.
    // A plain numeric part or serial number can also identify an assembly.
    return ({ slot, entry }) => {
      if (!prefix || prefix === "p") {
        if (entry.parts.includes(word) || entry.serials.includes(word))
          return true;
      }
      if (!prefix || prefix === "t") return slot.slot === "T" + Number(value);
      return !slot.report?.active && slot.report?.pocket === Number(value);
    };
  });
  return rows.filter((row) => words.every((test) => test(row)));
}
