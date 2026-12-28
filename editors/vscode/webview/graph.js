// @ts-check
/* global acquireVsCodeApi */
(() => {
  const vscode = acquireVsCodeApi();
  const PAD = 8, MIN = 0.1, MAX = 4;

  // Zoom and scroll per package, kept across redraws and reloads.
  const state = vscode.getState() || {};
  const views = state.views || {};

  const port = document.getElementById("port");
  const view = document.getElementById("view");
  const searchInput = /** @type {HTMLInputElement} */ (document.getElementById("search"));
  const searchCount = document.getElementById("search-count");
  const findingsBtn = document.getElementById("findings");
  const onlyFindingsBtn = document.getElementById("only-findings");
  const findingsDrawer = document.getElementById("findings-drawer");
  const findingsList = document.getElementById("findings-list");
  const findingsTitle = document.getElementById("findings-title");
  const backBtn = /** @type {HTMLButtonElement} */ (document.getElementById("back"));
  const pinBtn = document.getElementById("pin");
  const popenBtn = document.getElementById("popen");
  const modes = [...document.querySelectorAll("#modes button")];
  const subject = /** @type {HTMLSelectElement} */ (document.getElementById("subject"));

  /** @type {any} */
  let map = null;
  /** @type {string | null} */
  let pkg = null;
  /** @type {{ w: number, h: number } | null} */
  let size = null;
  let k = 1;
  const UNSET = Symbol("unset");
  /** @type {any} */
  let lastCursor = null;
  /** @type {string | null | symbol} */
  let lastHit = UNSET;
  /** @type {string | null} */
  let renderedFlowKey = null;
  /** @type {string | null} */
  let shown = null;
  /** @type {{ label: string, uri?: string, range?: any, enter?: boolean } | null} */
  let selectedTarget = null;
  let findingsOnly = false;
  let searchMatchIdx = -1;
  /** @type {SVGGraphicsElement[]} */
  let searchMatches = [];
  /** @type {number | null} */
  let saveTimer = null;

  function svg() {
    return view.querySelector("svg");
  }

  function save() {
    if (saveTimer !== null) {
      clearTimeout(saveTimer);
      saveTimer = null;
    }
    if (pkg === null) return;
    views[pkg] = { k, x: port.scrollLeft, y: port.scrollTop };
    vscode.setState({ views });
  }

  function saveSoon() {
    if (saveTimer !== null) clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      saveTimer = null;
      save();
    }, 150);
  }

  /** Zoom to k2, keeping the point at (px, py) in the viewport where it is. */
  function zoomTo(k2, px, py) {
    const s = svg();
    if (!s || !size) return;
    k2 = Math.min(MAX, Math.max(MIN, k2));
    if (px === undefined) {
      px = port.clientWidth / 2;
      py = port.clientHeight / 2;
    }
    const cx = (port.scrollLeft + px - PAD) / k;
    const cy = (port.scrollTop + py - PAD) / k;
    k = k2;
    s.setAttribute("width", String(size.w * k));
    s.setAttribute("height", String(size.h * k));
    port.scrollLeft = cx * k + PAD - px;
    port.scrollTop = cy * k + PAD - py;
    document.getElementById("zoom").textContent = Math.round(k * 100) + "%";
    save();
  }

  function fit() {
    if (!size) return;
    const kw = (port.clientWidth - 2 * PAD) / size.w;
    const kh = (port.clientHeight - 2 * PAD) / size.h;
    zoomTo(Math.min(kw, kh, 1));
    port.scrollLeft = 0;
    port.scrollTop = 0;
    save();
  }

  document.getElementById("in").addEventListener("click", () => zoomTo(k * 1.25));
  document.getElementById("out").addEventListener("click", () => zoomTo(k / 1.25));
  document.getElementById("fit").addEventListener("click", fit);
  document.getElementById("zoom").addEventListener("click", () => zoomTo(1));
  backBtn.addEventListener("click", () => vscode.postMessage({ type: "back" }));
  pinBtn.addEventListener("click", () => vscode.postMessage({ type: "pin" }));

  // Pinch, or Ctrl/Cmd + wheel, zooms at the pointer; a plain wheel scrolls.
  port.addEventListener(
    "wheel",
    (ev) => {
      if (!ev.ctrlKey && !ev.metaKey) return;
      ev.preventDefault();
      const r = port.getBoundingClientRect();
      const d = Math.max(-50, Math.min(50, ev.deltaY));
      zoomTo(k * Math.exp(-d * 0.01), ev.clientX - r.left, ev.clientY - r.top);
    },
    { passive: false }
  );
  port.addEventListener("scroll", saveSoon, { passive: true });

  // Drag anywhere to move around; a drag that moves isn't a click.
  let drag = null, dragged = false;
  port.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0) return;
    // On a scrollbar: let it scroll.
    if (ev.target === port && (ev.offsetX >= port.clientWidth || ev.offsetY >= port.clientHeight)) return;
    drag = { x: ev.clientX, y: ev.clientY, sl: port.scrollLeft, st: port.scrollTop };
    dragged = false;
  });
  window.addEventListener("pointermove", (ev) => {
    if (!drag) return;
    const dx = ev.clientX - drag.x, dy = ev.clientY - drag.y;
    if (!dragged && Math.abs(dx) + Math.abs(dy) < 4) return;
    if (!dragged) {
      dragged = true;
      port.classList.add("drag");
    }
    port.scrollLeft = drag.sl - dx;
    port.scrollTop = drag.st - dy;
  });
  window.addEventListener("pointerup", () => {
    drag = null;
    port.classList.remove("drag");
  });

  window.addEventListener("keydown", (ev) => {
    if (ev.key === "/" && document.activeElement !== searchInput && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      ev.preventDefault();
      searchInput.focus();
      searchInput.select();
      return;
    }
    if (ev.key === "Escape" && (document.activeElement === searchInput || searchInput.value)) {
      ev.preventDefault();
      searchInput.value = "";
      searchInput.blur();
      applyFilter();
      port.focus();
    }
  });

  port.addEventListener("keydown", (ev) => {
    const step = 60;
    const keys = {
      "+": () => zoomTo(k * 1.25),
      "=": () => zoomTo(k * 1.25),
      "-": () => zoomTo(k / 1.25),
      "0": fit,
      "1": () => zoomTo(1),
      ArrowLeft: () => port.scrollBy(-step, 0),
      ArrowRight: () => port.scrollBy(step, 0),
      ArrowUp: () => port.scrollBy(0, -step),
      ArrowDown: () => port.scrollBy(0, step),
    };
    const f = keys[ev.key];
    if (f && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      ev.preventDefault();
      f();
    }
  });

  searchInput.addEventListener("input", () => {
    searchMatchIdx = -1;
    applyFilter();
  });

  searchInput.addEventListener("keydown", (ev) => {
    if (ev.key === "Enter") {
      ev.preventDefault();
      if (!searchMatches.length) return;
      searchMatchIdx = (searchMatchIdx + 1) % searchMatches.length;
      reveal(searchMatches[searchMatchIdx]);
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      searchInput.value = "";
      searchInput.blur();
      applyFilter();
      port.focus();
    }
  });

  findingsBtn.addEventListener("click", () => {
    const open = findingsDrawer.classList.toggle("on");
    findingsBtn.classList.toggle("on", open);
  });

  document.getElementById("findings-close").addEventListener("click", () => {
    findingsDrawer.classList.remove("on");
    findingsBtn.classList.remove("on");
  });

  onlyFindingsBtn.addEventListener("click", () => {
    findingsOnly = !findingsOnly;
    onlyFindingsBtn.classList.toggle("on", findingsOnly);
    applyFilter();
  });

  const before = (a, b) => a.line < b.line || (a.line === b.line && a.character <= b.character);
  const inside = (r, p) => r && r.start && r.end && before(r.start, p) && before(p, r.end);

  /** Brings an SVG element into view when it's off screen. */
  function reveal(g) {
    if (!g || typeof g.getBBox !== "function") return;
    const b = g.getBBox();
    const x = PAD + b.x * k, y = PAD + b.y * k, w = b.width * k, h = b.height * k;
    const vx = port.scrollLeft, vy = port.scrollTop, vw = port.clientWidth, vh = port.clientHeight;
    if (x >= vx && y >= vy && x + w <= vx + vw && y + h <= vy + vh) return;
    port.scrollTo({ left: x + w / 2 - vw / 2, top: y + h / 2 - vh / 2, behavior: "smooth" });
  }

  /** How much a range covers, to find the innermost one the cursor is in. */
  const extent = (r) => (r.end.line - r.start.line) * 10000 + r.end.character - r.start.character;

  /** What the cursor is in: a promise, a row or a box, whichever is innermost. */
  function find(p) {
    let best = null;
    const offer = (uri, range, what) => {
      if (!uri || uri !== p.uri || !inside(range, p)) return;
      const e = extent(range);
      if (!best || e <= best.e) best = { e, ...what };
    };
    for (const n of map.nodes) {
      offer(n.uri, n.range, { node: n });
      for (const r of n.rows) {
        offer(r.uri, r.range, { node: n, row: r });
        for (const a of r.also) offer(a.uri, a.range, { node: n, row: r });
      }
      // Anywhere else in a package is its box.
      if (map.system && n.files.includes(p.uri) && !best) best = { e: Infinity, node: n };
    }
    map.promises.forEach((q, i) => offer(q.uri, q.range, { promise: i }));
    map.notes.forEach((q, i) => offer(q.uri, q.range, { note: i }));
    return best;
  }

  const nodeOf = (id) => (map ? map.nodes.find((n) => n.id === id) : null);
  /** The contract a box is in, or the box itself. */
  const outer = (id) => {
    const n = nodeOf(id);
    return n && n.inside ? n.inside : id;
  };

  function targetFromHit(hit) {
    if (!hit || !map) return null;
    if (hit.promise !== undefined) {
      const q = map.promises[hit.promise];
      return q ? { label: q.name, uri: q.uri, range: q.range, enter: false } : null;
    }
    if (hit.note !== undefined) {
      const q = map.notes[hit.note];
      return q ? { label: "Note", uri: q.uri, range: q.range, enter: false } : null;
    }
    if (hit.row) {
      const shortName = hit.row.id.split("/").pop() || hit.row.id;
      return {
        label: hit.node ? `${hit.node.label || hit.node.id}.${shortName}` : shortName,
        uri: hit.row.uri,
        range: hit.row.range,
        enter: !!(map.system && hit.node && hit.node.package),
      };
    }
    if (hit.node) {
      return {
        label: hit.node.label || hit.node.id,
        uri: hit.node.uri,
        range: hit.node.range,
        enter: !!(map.system && hit.node.package),
      };
    }
    return null;
  }

  function updateOpenButton() {
    if (selectedTarget && selectedTarget.uri) {
      popenBtn.hidden = false;
      popenBtn.textContent = selectedTarget.enter ? "Enter ↗" : "Open ↗";
      popenBtn.title = selectedTarget.enter
        ? `Open ${selectedTarget.label} map`
        : `Open ${selectedTarget.label} in editor`;
    } else {
      popenBtn.hidden = true;
    }
  }

  function applyHit(hit, shouldReveal) {
    const s = svg();
    if (!s || !map) return;
    // An action that plays no part in this flow: its screen.
    if (
      hit &&
      hit.row &&
      map.flow &&
      ![...s.querySelectorAll("[data-row],[data-from-row]")].some(
        (e) => e.getAttribute("data-row") === hit.row.id || e.getAttribute("data-from-row") === hit.row.id
      )
    ) {
      hit = { node: hit.node };
    }
    const key = !hit
      ? null
      : hit.row
      ? hit.row.id
      : hit.node
      ? hit.node.id
      : hit.note !== undefined
      ? "note " + hit.note
      : "promise " + hit.promise;
    const moved = key !== lastHit;
    lastHit = key;
    selectedTarget = targetFromHit(hit);
    updateOpenButton();

    s.querySelectorAll(".hl,.cur").forEach((e) => e.classList.remove("hl", "cur"));
    s.classList.toggle("focus", !!hit && hit.note === undefined);
    if (!hit) {
      if (moved) renderBottomPane(null, null, [], []);
      return;
    }
    if (hit.note !== undefined) {
      const g = s.querySelector('.fg-note[data-note="' + hit.note + '"]');
      if (g) {
        g.classList.add("cur");
        if (moved && shouldReveal) reveal(g);
      }
      if (moved) renderBottomPane(null, null, [], []);
      return;
    }

    const near = new Set(), chips = new Set();
    let cur = null;
    if (hit.promise !== undefined) {
      // A promise: its chip or line, what it's about, and every provider it binds.
      const q = map.promises[hit.promise];
      chips.add(String(hit.promise));
      q.anchors.forEach((a) => near.add(a.node));
      q.binds.forEach((b) => near.add(b));
    } else {
      const n = hit.node;
      near.add(n.id);
      // A contract is also its providers.
      if (!hit.row) {
        map.nodes.forEach((m) => {
          if (m.inside === n.id) near.add(m.id);
        });
      }
    }
    const self = new Set(near), rows = new Set();
    s.querySelectorAll(".fg-e").forEach((e) => {
      const f = e.getAttribute("data-from"), t = e.getAttribute("data-to");
      const on =
        hit.promise !== undefined
          ? e.getAttribute("data-p") === String(hit.promise)
          : hit.row
          ? e.getAttribute("data-from-row") === hit.row.id || e.getAttribute("data-to-row") === hit.row.id
          : self.has(f) || self.has(t);
      if (on) {
        e.classList.add("hl");
        near.add(f);
        near.add(t);
        rows.add(e.getAttribute("data-to-row"));
      }
    });
    // Of a package's box, the contracts it's about.
    s.querySelectorAll(".fg-r").forEach((r) => {
      const id = r.getAttribute("data-row");
      if (rows.has(id) && map.nodes.some((n) => n.package && n.rows.some((x) => x.id === id))) {
        r.classList.add("hl");
      }
    });
    if (hit.promise === undefined) {
      map.promises.forEach((q, i) => {
        const on = hit.row
          ? q.anchors.some((a) => a.row === hit.row.id)
          : (q.anchors.some((a) => self.has(a.node)) && (!hit.node.inside || q.binds.includes(hit.node.id))) ||
            q.binds.includes(hit.node.id);
        if (on) chips.add(String(i));
      });
    }
    // A provider is seen in its contract.
    [...near].forEach((id) => near.add(outer(id)));
    s.querySelectorAll(".fg-n").forEach((g) => {
      const id = g.getAttribute("data-id");
      if (near.has(id)) g.classList.add("hl");
      if (hit.node && id === hit.node.id) {
        g.classList.add("cur");
        cur = g;
      }
    });
    s.querySelectorAll(".fg-p").forEach((g) => {
      if (!chips.has(g.getAttribute("data-p"))) return;
      g.classList.add("hl");
      if (hit.promise !== undefined) {
        g.classList.add("cur");
        cur = cur || g;
      }
    });
    if (hit.row) {
      s.querySelectorAll(".fg-r").forEach((r) => {
        if (r.getAttribute("data-row") === hit.row.id) {
          r.classList.add("cur");
          cur = r;
        }
      });
    }
    if (hit.promise !== undefined) {
      const q = map.promises[hit.promise];
      cur = cur || [...s.querySelectorAll(".fg-n")].find((g) => g.getAttribute("data-id") === q.anchors[0].node);
      if (moved) renderBottomPane(outer(q.anchors[0].node), hit.promise, [], []);
    } else if (moved) {
      const forms = hit.node && Array.isArray(hit.node.forms) ? hit.node.forms : [];
      const machines = hit.row && Array.isArray(hit.row.machines) ? hit.row.machines : [];
      renderBottomPane(outer(hit.node.id), null, machines, forms);
    }
    // Only when the cursor reaches something new, so it never fights you moving around.
    if (moved && shouldReveal && cur) reveal(cur);
  }

  function highlight(p) {
    lastCursor = p;
    if (!svg() || !map) return;
    applyHit(p ? find(p) : null, true);
  }

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };

  function buildGridTable(headCols, rowsData, centerFromCol) {
    const table = el("table");
    const head = el("tr");
    headCols.forEach((h, idx) => head.append(el("th", idx >= centerFromCol ? "c" : "", h)));
    const thead = el("thead");
    thead.append(head);
    const body = el("tbody");
    for (const row of rowsData) {
      const tr = el("tr");
      row.forEach((cell, idx) => {
        const classes = [];
        if (idx >= centerFromCol) classes.push("c");
        if (idx < centerFromCol) classes.push("mono");
        if (cell.mark === "good") classes.push("good");
        else if (cell.mark === "bad") classes.push("bad");
        else if (cell.text === "○") classes.push("muted");
        const td = el("td", classes.join(" "), cell.text);
        if (cell.note) td.append(el("span", "more", cell.note));
        tr.append(td);
      });
      body.append(tr);
    }
    table.append(thead, body);
    return table;
  }

  /**
   * Bottom pane:
   * - In Flow mode: clickable `?` gaps list and state × action grid.
   * - In Package/System mode: state machines, view form coverage tables, promise table,
   *   or a compact bar with the selected item + "Open ↗".
   */
  function renderBottomPane(id, current, machines = [], forms = []) {
    const box = document.getElementById("promises");
    const pane = document.getElementById("ptable");
    const pname = document.getElementById("pname");
    const top = pane.scrollTop;

    if (!map) {
      box.classList.remove("on", "empty");
      pane.replaceChildren();
      pname.textContent = "";
      return;
    }

    // Flow mode bottom pane: gaps + state x action grid.
    if (map.flow) {
      const gaps = Array.isArray(map.flowGaps) ? map.flowGaps : [];
      const grid = map.flowGrid || null;
      const hasBody = gaps.length > 0 || !!grid;
      const hasAny = hasBody || !!(selectedTarget && selectedTarget.uri);
      box.classList.toggle("on", hasAny);
      box.classList.toggle("empty", !hasBody);
      const parts = [];
      if (gaps.length > 0) parts.push(`${gaps.length} gap${gaps.length === 1 ? "" : "s"}`);
      if (grid) parts.push(grid.title || "State × action");
      pname.textContent = parts.length ? parts.join(" · ") : selectedTarget ? selectedTarget.label : "";

      if (!hasBody) {
        renderedFlowKey = null;
        pane.replaceChildren();
        return;
      }

      if (renderedFlowKey === pkg && pane.childElementCount > 0) {
        return;
      }
      renderedFlowKey = pkg;

      const nodes = [];
      if (gaps.length > 0) {
        const sec = el("div", "pane-section");
        if (grid) sec.append(el("div", "pane-subtitle", `Gaps (${gaps.length})`));
        const list = el("div", "gap-list");
        for (const g of gaps) {
          const btn = el("button", "gap-item");
          btn.append(el("span", "gap-q", "?"), el("span", "gap-label", g.label), el("span", "gap-detail", g.detail));
          if (g.uri) {
            btn.addEventListener("click", () => {
              openAt(g);
              if (g.range && g.range.start) {
                highlight({ uri: g.uri, line: g.range.start.line, character: g.range.start.character });
              }
            });
          }
          list.append(btn);
        }
        sec.append(list);
        nodes.push(sec);
      }

      if (grid) {
        const sec = el("div", "pane-section");
        if (gaps.length > 0) sec.append(el("div", "pane-subtitle", grid.title || "State × action"));
        sec.append(buildGridTable(grid.head || [], grid.rows || [], 2));
        if (grid.key) sec.append(el("div", "pane-key", grid.key));
        nodes.push(sec);
      }

      pane.replaceChildren(...nodes);
      pane.scrollTop = 0;
      return;
    }

    // Package / System mode bottom pane: machines, forms, promise table.
    const tables = map.tables || {};
    const ids = Object.keys(tables);
    const hasExtras = machines.length > 0 || forms.length > 0;
    if (!id || !tables[id]) {
      id = hasExtras ? null : tables[shown] ? shown : ids.length === 1 ? ids[0] : null;
    }
    if (id) shown = id;
    const t = id && tables[id];
    const hasBody = !!t || hasExtras;
    const hasAny = hasBody || !!(selectedTarget && selectedTarget.uri);
    box.classList.toggle("on", hasAny);
    box.classList.toggle("empty", !hasBody);

    const titleParts = [];
    if (machines.length) titleParts.push(machines.map((m) => m.title).join(", "));
    if (forms.length) {
      const label = selectedTarget ? selectedTarget.label : "Forms";
      titleParts.push(`${label} — ${forms.length} form${forms.length === 1 ? "" : "s"}`);
    }
    if (t) titleParts.push(t.title);
    pname.textContent = titleParts.length ? titleParts.join(" · ") : selectedTarget ? selectedTarget.label : "";

    if (!hasBody) {
      pane.replaceChildren();
      return;
    }

    const drawn = [];
    for (const m of machines) {
      const d = el("div", "machine");
      d.innerHTML = m.svg;
      drawn.push(d);
    }

    for (const f of forms) {
      const sec = el("div", "pane-section");
      sec.append(el("div", "pane-subtitle", f.title));
      sec.append(buildGridTable(f.head || [], f.rows || [], 2));
      drawn.push(sec);
    }

    let activeRow = null;
    if (t) {
      const table = el("table"), head = el("tr");
      head.append(el("th", "", "Promise"), el("th", "", "Says"));
      t.providers.forEach((p) => head.append(el("th", "c", p.label)));
      const thead = el("thead");
      thead.append(head);
      const body = el("tbody");
      let group = null;
      for (const i of t.rows) {
        const q = map.promises[i];
        if (q.group !== group) {
          group = q.group;
          const g = el("tr", "g"), td = el("td", "", group);
          td.colSpan = 2 + t.providers.length;
          g.append(td);
          body.append(g);
        }
        const tr = el("tr", "p" + (i === current ? " cur" : ""));
        tr.dataset.p = String(i);
        const says = el("td", "", q.says);
        const more = [q.under && "under " + q.under, q.tol && "tol " + q.tol].filter(Boolean).join(" · ");
        if (more) says.append(el("span", "more", more));
        tr.append(el("td", "n" + (q.bad ? " bad" : ""), q.name), says);
        t.providers.forEach((p) => {
          const yes = q.binds.includes(p.id);
          tr.append(el("td", yes ? "c" : "c none", yes ? "●" : "–"));
        });
        if (i === current) activeRow = tr;
        body.append(tr);
      }
      table.append(thead, body);
      drawn.push(table);
    }

    pane.replaceChildren(...drawn);
    pane.scrollTop = hasExtras ? 0 : top;
    if (activeRow) activeRow.scrollIntoView({ block: "nearest" });
  }

  document.getElementById("ptitle").addEventListener("click", () => {
    const box = document.getElementById("promises");
    if (box.classList.contains("empty")) return;
    const shut = box.classList.toggle("shut");
    document.getElementById("pmark").textContent = shut ? "▸" : "▾";
  });

  popenBtn.addEventListener("click", (ev) => {
    ev.stopPropagation();
    if (selectedTarget && selectedTarget.uri) {
      openAt(selectedTarget, selectedTarget.enter);
    }
  });

  const openAt = (x, enter) => {
    if (!x || !x.uri) return;
    vscode.postMessage({ type: "open", uri: x.uri, range: x.range, enter: !!enter });
  };

  const modeOf = (g) => (g.flow ? "flow" : g.system ? "system" : "package");
  modes.forEach((b) =>
    b.addEventListener("click", () => map && modeOf(map) !== b.dataset.view && vscode.postMessage({ type: "view", view: b.dataset.view }))
  );
  subject.addEventListener("change", () => vscode.postMessage({ type: "view", view: "flow", flow: subject.value }));

  /** The buttons for what there is to show, and the things with a flow. */
  function toolbar(g) {
    const has = { package: true, system: g.hasSystem, flow: g.flows.length > 0 };
    modes.forEach((b) => {
      b.hidden = !has[b.dataset.view];
      b.classList.toggle("on", modeOf(g) === b.dataset.view);
    });
    document.getElementById("modes").classList.toggle("has", has.system || has.flow);
    const choose = !!g.flow && g.flows.length > 1;
    subject.classList.toggle("has", choose);
    subject.replaceChildren(...g.flows.map((f) => new Option(f.title, f.id, false, f.id === g.flow)));
    document.getElementById("path").textContent = choose ? "" : g.package;
    view.classList.toggle("flow", !!g.flow);
  }

  function renderFindings(g) {
    const items =
      Array.isArray(g.findingItems) && g.findingItems.length > 0
        ? g.findingItems
        : (g.findings || []).map((text) => ({ text }));
    const c = items.length;
    findingsBtn.hidden = c === 0;
    onlyFindingsBtn.hidden = c === 0;
    findingsBtn.textContent = c ? c + (c === 1 ? " finding" : " findings") : "";
    findingsBtn.title = c ? "Toggle findings list" : "";
    findingsTitle.textContent = c ? `${c} ${c === 1 ? "finding" : "findings"}` : "Findings";

    if (c === 0) {
      findingsDrawer.classList.remove("on");
      findingsBtn.classList.remove("on");
      findingsOnly = false;
      onlyFindingsBtn.classList.remove("on");
      findingsList.replaceChildren();
      return;
    }

    const rows = items.map((item) => {
      const btn = el("button", "finding-item" + (item.uri ? "" : " static"), item.text);
      if (item.uri) {
        btn.addEventListener("click", () => {
          openAt(item);
          if (item.range && item.range.start) {
            highlight({ uri: item.uri, line: item.range.start.line, character: item.range.start.character });
          }
        });
      }
      return btn;
    });
    findingsList.replaceChildren(...rows);
  }

  function updateNav(pinned, canBack) {
    if (typeof pinned === "boolean") {
      pinBtn.classList.toggle("on", pinned);
      pinBtn.textContent = pinned ? "Pinned" : "Pin";
    }
    if (typeof canBack === "boolean") {
      backBtn.disabled = !canBack;
    }
  }

  function applyFilter() {
    const s = svg();
    searchMatches = [];
    if (!s || !map) {
      searchCount.textContent = "";
      return;
    }
    const q = searchInput.value.trim().toLowerCase();
    const active = q.length > 0 || findingsOnly;
    s.classList.toggle("filtered", active);
    s.querySelectorAll(".match").forEach((e) => e.classList.remove("match"));
    if (!active) {
      searchCount.textContent = "";
      return;
    }

    const badNodeIds = new Set();
    const badRowIds = new Set();
    const badPromiseIdx = new Set();
    if (findingsOnly) {
      for (const n of map.nodes || []) {
        if (n.bad) badNodeIds.add(n.id);
        for (const r of n.rows || []) {
          if (r.bad) {
            badRowIds.add(r.id);
            badNodeIds.add(n.id);
          }
        }
      }
      (map.promises || []).forEach((pr, i) => {
        if (pr.bad) {
          badPromiseIdx.add(String(i));
          (pr.anchors || []).forEach((a) => badNodeIds.add(a.node));
        }
      });
      s.querySelectorAll(".fg-n").forEach((g) => {
        if (g.querySelector(".bad,.a-bad")) badNodeIds.add(g.getAttribute("data-id"));
      });
      s.querySelectorAll(".fg-r").forEach((r) => {
        if (r.querySelector(".bad,.a-bad")) badRowIds.add(r.getAttribute("data-row"));
      });
    }

    const matchedNodes = new Set();
    const matchedRows = new Set();
    let count = 0;

    s.querySelectorAll(".fg-n").forEach((g) => {
      const id = g.getAttribute("data-id");
      const n = nodeOf(id);
      const hasFinding = !findingsOnly || badNodeIds.has(id);
      if (!hasFinding) return;
      const hay = ((n && n.label) || "") + " " + (id || "") + " " + (g.textContent || "");
      if (!q || hay.toLowerCase().includes(q)) {
        g.classList.add("match");
        matchedNodes.add(id);
        matchedNodes.add(outer(id));
        searchMatches.push(/** @type {SVGGraphicsElement} */ (g));
        count++;
      }
    });

    s.querySelectorAll(".fg-r").forEach((r) => {
      const rid = r.getAttribute("data-row");
      const parentG = r.closest(".fg-n");
      const pid = parentG ? parentG.getAttribute("data-id") : null;
      const hasFinding = !findingsOnly || badRowIds.has(rid) || (pid && badNodeIds.has(pid));
      if (!hasFinding) return;
      const hay = (rid || "") + " " + (r.textContent || "");
      if (!q || hay.toLowerCase().includes(q)) {
        r.classList.add("match");
        matchedRows.add(rid);
        if (pid) {
          matchedNodes.add(pid);
          matchedNodes.add(outer(pid));
        }
        if (q) {
          searchMatches.push(/** @type {SVGGraphicsElement} */ (r));
        }
      }
    });

    s.querySelectorAll(".fg-p").forEach((g) => {
      const idx = g.getAttribute("data-p");
      const pr = map.promises && map.promises[Number(idx)];
      if (!pr) return;
      const hasFinding = !findingsOnly || badPromiseIdx.has(idx);
      if (!hasFinding) return;
      const hay = `${pr.name} ${pr.says} ${pr.group}`.toLowerCase();
      if (!q || hay.includes(q)) {
        g.classList.add("match");
        (pr.anchors || []).forEach((a) => {
          matchedNodes.add(a.node);
          matchedNodes.add(outer(a.node));
        });
        searchMatches.push(/** @type {SVGGraphicsElement} */ (g));
        count++;
      }
    });

    s.querySelectorAll(".fg-note").forEach((g) => {
      if (findingsOnly && !g.querySelector(".bad,.a-bad")) return;
      if (!q || (g.textContent || "").toLowerCase().includes(q)) {
        g.classList.add("match");
        searchMatches.push(/** @type {SVGGraphicsElement} */ (g));
        count++;
      }
    });

    // Ensure enclosing containers of matched rows/providers stay un-dimmed.
    s.querySelectorAll(".fg-n").forEach((g) => {
      if (matchedNodes.has(g.getAttribute("data-id"))) g.classList.add("match");
    });
    s.querySelectorAll(".fg-e").forEach((e) => {
      const f = e.getAttribute("data-from"), t = e.getAttribute("data-to");
      const fr = e.getAttribute("data-from-row"), tr = e.getAttribute("data-to-row");
      const pIdx = e.getAttribute("data-p");
      const badEdge = e.classList.contains("bad") || e.querySelector(".bad,.a-bad");
      if (
        (pIdx !== null && (!findingsOnly || badPromiseIdx.has(pIdx)) && (!q || (map.promises[Number(pIdx)] && `${map.promises[Number(pIdx)].name} ${map.promises[Number(pIdx)].says}`.toLowerCase().includes(q)))) ||
        (matchedNodes.has(f) && matchedNodes.has(t)) ||
        (fr && matchedRows.has(fr)) ||
        (tr && matchedRows.has(tr)) ||
        (findingsOnly && !q && badEdge)
      ) {
        e.classList.add("match");
      }
    });

    searchCount.textContent = q ? `${count} match${count === 1 ? "" : "es"}` : findingsOnly ? `${count} item${count === 1 ? "" : "s"}` : "";
  }

  /** Resolves a click/dblclick event inside the SVG to a hit + open target. */
  function hitFromEvent(ev) {
    if (!map || !ev.target || !ev.target.closest) return null;
    const at = (c) => ev.target.closest(c);
    const p = at(".fg-p") || at(".fg-e[data-p]");
    if (p) {
      const idx = Number(p.getAttribute("data-p"));
      if (map.promises[idx]) return { promise: idx };
    }
    const q = at(".fg-note");
    if (q) {
      const idx = Number(q.getAttribute("data-note"));
      if (map.notes[idx]) return { note: idx };
    }
    const e = map.flow && at(".fg-e[data-from-row]");
    if (e) {
      const rid = e.getAttribute("data-from-row");
      for (const n of map.nodes) {
        const row = n.rows.find((x) => x.id === rid);
        if (row) return { node: n, row };
      }
    }
    const g = at(".fg-n");
    const n = g && nodeOf(g.getAttribute("data-id"));
    if (!n) return null;
    const r = at(".fg-r");
    const row = r && n.rows.find((x) => x.id === r.getAttribute("data-row"));
    return row ? { node: n, row } : { node: n };
  }

  document.getElementById("ptable").addEventListener("click", (ev) => {
    const tr = ev.target && ev.target.closest ? ev.target.closest("tr.p") : null;
    if (tr && map) openAt(map.promises[Number(tr.dataset.p)]);
  });

  // Single-click inspects & highlights in the graph (Cmd/Ctrl+click opens immediately).
  view.addEventListener("click", (ev) => {
    if (dragged || !map) return;
    const hit = hitFromEvent(ev);
    if (!hit) {
      applyHit(null, false);
      return;
    }
    applyHit(hit, false);
    if (ev.metaKey || ev.ctrlKey) {
      const target = targetFromHit(hit);
      if (target) openAt(target, target.enter);
    }
  });

  // Double-click opens declaration in editor (and enters package in System mode).
  view.addEventListener("dblclick", (ev) => {
    if (!map) return;
    const hit = hitFromEvent(ev);
    if (!hit) return;
    applyHit(hit, false);
    const target = targetFromHit(hit);
    if (target) openAt(target, target.enter);
  });

  window.addEventListener("message", (ev) => {
    const m = ev.data;
    if (!m) return;
    if (m.type === "nav") {
      updateNav(m.pinned, m.canBack);
      return;
    }
    if (m.type === "graph") {
      const g = m.graph;
      const same = pkg === g.key;
      if (!same) {
        save();
        shown = null;
        selectedTarget = null;
      }
      pkg = g.key;
      map = g;
      document.getElementById("graph-style").textContent = g.style || "";
      toolbar(g);
      updateNav(m.pinned, m.canBack);
      renderFindings(g);
      document.getElementById("stale").classList.toggle("on", !!m.stale);
      document.getElementById("msg").style.display = "none";
      const sl = port.scrollLeft, st = port.scrollTop;
      view.innerHTML = g.svg || "";
      const s = svg();
      const vb = s && s.viewBox && s.viewBox.baseVal;
      if (vb && vb.width > 0 && vb.height > 0) {
        size = { w: vb.width, h: vb.height };
        if (same) {
          // A redraw of the same package: keep the zoom and the place.
          zoomTo(k, 0, 0);
          port.scrollLeft = sl;
          port.scrollTop = st;
        } else if (views[pkg]) {
          const v = views[pkg];
          zoomTo(v.k, 0, 0);
          port.scrollLeft = v.x;
          port.scrollTop = v.y;
        } else {
          // A package seen for the first time: as wide as the panel, but never bigger than life.
          zoomTo(Math.min(1, (port.clientWidth - 2 * PAD) / size.w), 0, 0);
          port.scrollLeft = 0;
          port.scrollTop = 0;
        }
      } else {
        size = null;
      }
      renderedFlowKey = null;
      lastHit = UNSET;
      applyFilter();
      if (lastCursor) {
        highlight(lastCursor);
      } else {
        applyHit(null, false);
      }
      save();
    } else if (m.type === "stale") {
      document.getElementById("stale").classList.toggle("on", !!m.stale);
    } else if (m.type === "cursor") {
      highlight({ uri: m.uri, line: m.line, character: m.character });
    } else if (m.type === "message") {
      const msgEl = document.getElementById("msg");
      msgEl.textContent = m.text;
      msgEl.style.display = "block";
      view.innerHTML = "";
      map = null;
      size = null;
      selectedTarget = null;
      updateOpenButton();
      renderBottomPane(null, null, [], []);
    }
  });
})();
