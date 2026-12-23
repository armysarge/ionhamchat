// The manual's text as a web page, ready to print: labels from the app's own English file,
// tables from the sources the app is built from, a contents list, numbered chapters and
// figures. Pure, so node can test it (apps/desktop/scripts/manual.test.mjs). A label,
// value or picture that no longer exists fails the build.

/** The English labels as { "nav.map": "Map", ... }. */
export function flatten(tree, prefix = "") {
  return Object.assign({}, ...Object.entries(tree).map(([k, v]) => (typeof v === "string" ? { [prefix + k]: v } : flatten(v, `${prefix}${k}.`))));
}

const escape = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** The names of the radios in a CAT commands file. */
export const radioNames = (mccat) => [...mccat.replace(/\r/g, "").matchAll(/^\[(.+)\]$/gm)].map((m) => m[1]);

/** The suggested frequencies in presets.rs: one { name, mhz: [region 1, 2, 3] } per entry. */
export function frequencyRows(rust) {
  const rows = new Map();
  for (const [, region, key, name, hz] of rust.matchAll(/p\("r([123])-([^"]+)",\s*"([^"]+)",\s*([\d_]+)\)/g)) {
    if (!rows.has(key)) rows.set(key, { name, mhz: ["", "", ""] });
    rows.get(key).mhz[Number(region) - 1] = (Number(hz.replaceAll("_", "")) / 1e6).toFixed(3);
  }
  return [...rows.values()];
}

function radioList(names) {
  const makers = new Map();
  for (const n of names) {
    const [maker, ...model] = n.split(" ");
    makers.set(maker, [...(makers.get(maker) ?? []), model.join(" ")]);
  }
  const rows = [...makers].map(([maker, models]) => `<tr><th>${escape(maker)}</th><td>${escape(models.join(", "))}</td></tr>`);
  return `<table class="compact">${rows.join("")}</table>`;
}

function frequencyTable(rows) {
  const body = rows.map((r) => `<tr><th>${escape(r.name)}</th>${r.mhz.map((f) => `<td>${f}</td>`).join("")}</tr>`);
  return `<table class="compact freq"><tr><th></th><th>Region 1</th><th>Region 2</th><th>Region 3</th></tr>${body.join("")}</table>`;
}

/**
 * The page each heading is on, from a PDF printed by Edge: { c1: 3, ... }. Edge cannot
 * print page numbers in a contents list itself, so the manual is printed twice.
 */
export function headingPages(pdf) {
  const objects = new Map([...pdf.matchAll(/(?:^|\n)(\d+) 0 obj\n([\s\S]*?)\nendobj/g)].map((m) => [m[1], m[2]]));
  const ref = (text, key) => text?.match(new RegExp(`/${key} (\\d+) 0 R`))?.[1];
  const catalog = [...objects.values()].find((o) => o.includes("/Type /Catalog"));
  const order = [];
  const walk = (id) => {
    const kids = objects.get(id)?.match(/\/Kids \[([^\]]*)\]/);
    if (kids) for (const [, kid] of kids[1].matchAll(/(\d+) 0 R/g)) walk(kid);
    else order.push(id);
  };
  walk(ref(catalog, "Pages"));
  const dests = objects.get(ref(catalog, "Dests")) ?? "";
  return Object.fromEntries([...dests.matchAll(/\/(\S+) \[(\d+) 0 R/g)].map(([, name, page]) => [name, order.indexOf(page) + 1]));
}

/**
 * `source`: manual.html. `labels`: flatten(en.json). `values`: { version, mercury, hamlib, date }.
 * `radios`: names; `frequencies`: frequencyRows(). `shots`: the pictures that exist.
 * `image(name)`: the address of a picture. `css`, `logo`: put into the page as they are.
 * `pages`: headingPages() of an earlier print, for the page numbers in the contents list.
 */
export function render({ source, labels, values, radios, frequencies, shots, image, css, logo, pages = {} }) {
  const made = { ...values, radioCount: String(radios.length), radios: radioList(radios), frequencies: frequencyTable(frequencies) };
  let html = source.replace(/<!--[\s\S]*?-->/g, "");

  html = html.replace(/\{\{=(\w+)\}\}/g, (_, name) => {
    if (made[name] === undefined) throw new Error(`the manual uses {{=${name}}}, which does not exist`);
    return made[name];
  });
  html = html.replace(/\{\{([^{}|]+)(?:\|([^{}]*))?\}\}/g, (_, key, given) => {
    const label = labels[key];
    if (label === undefined) throw new Error(`the manual uses the label ${key}, which the app no longer has`);
    const args = Object.fromEntries((given ?? "").split("|").filter(Boolean).map((a) => a.split("=")));
    const text = label.split(" | ")[0].replace(/\{(\w+)\}/g, (_, p) => {
      if (args[p] === undefined) throw new Error(`the label ${key} needs ${p}`);
      return args[p];
    });
    return `<b class="ui">${escape(text)}</b>`;
  });

  let figure = 0;
  html = html.replace(/<shot name="([^"]+)"(?: class="([^"]+)")? alt="([^"]+)">([\s\S]*?)<\/shot>/g, (_, name, cls, alt, caption) => {
    if (!shots.includes(name)) throw new Error(`the manual uses the picture ${name}, which manual/shots.mjs does not take`);
    figure += 1;
    return `<figure class="${cls ?? ""}"><img src="${image(name)}" alt="${alt}"><figcaption><b>Figure ${figure}.</b> ${caption}</figcaption></figure>`;
  });
  const odd = html.match(/\{\{.*|<shot.*/);
  if (odd) throw new Error(`not understood: ${odd[0].slice(0, 80)}`);

  let chapter = 0, section = 0;
  const contents = [];
  html = html.replace(/<h([12])(?: id="([^"]+)")?>([\s\S]*?)<\/h\1>/g, (_, level, given, title) => {
    if (level === "1") {
      chapter += 1;
      section = 0;
    } else section += 1;
    const id = given ?? (level === "1" ? `c${chapter}` : `c${chapter}-${section}`);
    contents.push(`<li class="l${level}"><a href="#${id}"><span>${level === "1" ? `${chapter}. ` : ""}${title.replace(/<[^>]+>/g, "")}</span><i>${pages[id] ?? ""}</i></a></li>`);
    return `<h${level} id="${id}">${level === "1" ? `<span class="n">${chapter}</span>` : ""}${title}</h${level}>`;
  });
  for (const [, id] of html.matchAll(/href="#([^"]+)"/g)) if (!html.includes(`id="${id}"`)) throw new Error(`a link to #${id}, which does not exist`);

  return `<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><title>IonHamChat User Manual</title><style>${css}</style></head>
<body>
<section class="cover">${logo}<h1 class="title">IonHamChat</h1><p class="sub">User manual</p>
<p class="for">For version ${escape(values.version)}<br>${escape(values.date)}</p>
<p class="what">Keyboard chat and file transfer over HF radio, for Windows and Linux</p></section>
<nav><h2 class="contents">Contents</h2><ul>${contents.join("\n")}</ul></nav>
<main>${html}</main>
</body></html>`;
}
