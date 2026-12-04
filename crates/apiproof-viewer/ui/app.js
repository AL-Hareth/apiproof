// apiproof viewer (docs/SPEC.md §15). Renders site.json; all the logic that
// shapes the data lives in Rust (apiproof_core::site). Plain DOM, no build
// step, no dependencies. Strings go in with textContent; only HTML that the
// core rendered and escaped (description_html, checks_html, captures_html)
// is set with innerHTML.
"use strict";

(function () {
  const POLL_MS = 1500;
  const STORAGE_THEME = "apiproof-theme";
  const STORAGE_ENV = "apiproof-env";

  const state = {
    data: null,
    env: "",
    query: "",
    live: false,
    revision: null,
  };

  const $ = (id) => document.getElementById(id);

  // ---------------------------------------------------------------------
  // small helpers
  // ---------------------------------------------------------------------

  /** Creates an element. Strings and nodes in `children` are appended. */
  function el(tag, attributes, ...children) {
    const node = document.createElement(tag);
    for (const [name, value] of Object.entries(attributes || {})) {
      if (value === null || value === undefined || value === false) continue;
      if (name === "class") node.className = value;
      else if (name === "html") node.innerHTML = value;
      else if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
      else node.setAttribute(name, value === true ? "" : value);
    }
    for (const child of children.flat()) {
      if (child === null || child === undefined || child === false) continue;
      node.append(child instanceof Node ? child : String(child));
    }
    return node;
  }

  /** Replaces a node's children, skipping null and false. */
  function fill(node, ...children) {
    node.replaceChildren(...children.flat().filter((child) => child !== null && child !== undefined && child !== false));
  }

  function storageGet(key) {
    try {
      return window.localStorage.getItem(key);
    } catch (error) {
      return null; // storage can be blocked, e.g. on file://
    }
  }

  function storageSet(key, value) {
    try {
      window.localStorage.setItem(key, value);
    } catch (error) {
      // ignore: preferences just won't persist
    }
  }

  function methodBadge(method) {
    return el("span", { class: "method method-" + method.toLowerCase() }, method);
  }

  /** "3 days ago" for an RFC 3339 time. */
  function timeAgo(iso) {
    const then = Date.parse(iso);
    if (Number.isNaN(then)) return iso;
    const seconds = Math.max(0, Math.round((Date.now() - then) / 1000));
    const steps = [
      [60, "second"],
      [60, "minute"],
      [24, "hour"],
      [30, "day"],
      [12, "month"],
      [Infinity, "year"],
    ];
    let amount = seconds;
    for (const [size, unit] of steps) {
      if (amount < size) {
        if (unit === "second") return "just now";
        return amount + " " + unit + (amount === 1 ? "" : "s") + " ago";
      }
      amount = Math.floor(amount / size);
    }
    return iso;
  }

  // ---------------------------------------------------------------------
  // loading and live reload
  // ---------------------------------------------------------------------

  async function load() {
    const inline = $("site-data");
    if (inline) {
      show(JSON.parse(inline.textContent));
      return;
    }
    state.live = true;
    await refresh();
    window.setInterval(poll, POLL_MS);
  }

  /** Fetches site.json and shows it, or the errors it reports. */
  async function refresh() {
    try {
      const response = await fetch("site.json", { cache: "no-store" });
      const body = await response.json();
      if (body.errors) {
        showErrors(body.errors);
        return;
      }
      show(body);
    } catch (error) {
      showBanner(el("span", {}, "Can't reach apiproof serve. Is it still running?"));
    }
  }

  /** Reloads when the project's files change. */
  async function poll() {
    let revision;
    try {
      const response = await fetch("revision", { cache: "no-store" });
      revision = await response.text();
    } catch (error) {
      showBanner(el("span", {}, "Can't reach apiproof serve. Is it still running?"));
      return;
    }
    if (state.revision === null) {
      state.revision = revision;
      return;
    }
    if (revision !== state.revision) {
      state.revision = revision;
      await refresh();
    }
  }

  function show(data) {
    hideBanner();
    state.data = data;
    pickEnvironment();
    renderHeader();
    renderTree();
    route({ keepScroll: true });
  }

  function showErrors(errors) {
    const list = el(
      "ul",
      {},
      errors.map((diagnostic) => {
        let where = diagnostic.file || "";
        if (diagnostic.line) where += ":" + diagnostic.line + ":" + diagnostic.column;
        return el(
          "li",
          {},
          el("code", {}, diagnostic.code),
          " ",
          diagnostic.item_path ? diagnostic.item_path + ": " : "",
          diagnostic.message,
          where ? " (" + where + ")" : ""
        );
      })
    );
    showBanner(
      el("div", {}, "The project has problems, so the docs below may be out of date. Run apiproof lint for details.", list)
    );
  }

  function showBanner(content) {
    const banner = $("banner");
    banner.replaceChildren(content);
    banner.hidden = false;
  }

  function hideBanner() {
    $("banner").hidden = true;
  }

  // ---------------------------------------------------------------------
  // header: project name, summary, environment
  // ---------------------------------------------------------------------

  function pickEnvironment() {
    const names = state.data.environments;
    const saved = storageGet(STORAGE_ENV);
    if (saved !== null && (saved === "" || names.includes(saved))) state.env = saved;
    else if (names.includes(state.data.default_env)) state.env = state.data.default_env;
    else state.env = "";
  }

  function renderHeader() {
    const data = state.data;
    $("project-name").textContent = data.project;
    document.title = data.project + " · API docs";
    const summary = data.summary;
    let text = "";
    if (summary && summary.passed !== null && summary.failed !== null) {
      text = summary.passed + " passing";
      if (summary.failed > 0) text += ", " + summary.failed + " failing";
      if (summary.env) text += " on " + summary.env;
    }
    $("summary").textContent = text;

    const select = $("env");
    const options = [el("option", { value: "" }, "none (as written)")];
    for (const name of data.environments) options.push(el("option", { value: name }, name));
    select.replaceChildren(...options);
    select.value = state.env;
  }

  // ---------------------------------------------------------------------
  // sidebar tree and search
  // ---------------------------------------------------------------------

  function itemByIndex(index) {
    return state.data.items.find((item) => item.index === index);
  }

  function matchesQuery(item) {
    if (!state.query) return true;
    const words = state.query.toLowerCase().split(/\s+/).filter(Boolean);
    return words.every((word) => item.search.includes(word));
  }

  function renderTree() {
    const nodes = treeNodes(state.data.tree);
    $("tree").replaceChildren(...nodes);
    $("no-results").hidden = nodes.length > 0 || state.data.items.length === 0;
    markCurrent();
  }

  /** The list items for `nodes`, skipping those that don't match search. */
  function treeNodes(nodes) {
    const built = [];
    for (const node of nodes) {
      if (node.kind === "folder") {
        const children = treeNodes(node.children || []);
        if (children.length === 0) continue;
        built.push(el("li", {}, el("div", { class: "folder-name" }, node.name), el("ul", {}, children)));
        continue;
      }
      const item = itemByIndex(node.index);
      if (!item || !matchesQuery(item)) continue;
      const result = item.meta && item.meta.result;
      built.push(
        el(
          "li",
          {},
          el(
            "a",
            { href: "#/item/" + item.index, "data-index": item.index },
            methodBadge(item.method),
            el("span", { class: "name" }, item.name),
            result ? el("span", { class: "dot dot-" + result, title: result === "pass" ? "passing" : "failing" }) : null
          )
        )
      );
    }
    return built;
  }

  function markCurrent() {
    const current = currentIndex();
    for (const link of $("tree").querySelectorAll("a")) {
      if (link.dataset.index === current) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
  }

  // ---------------------------------------------------------------------
  // routing
  // ---------------------------------------------------------------------

  function currentIndex() {
    const match = window.location.hash.match(/^#\/item\/([0-9.]+)$/);
    return match ? match[1] : null;
  }

  function route(options) {
    if (!state.data) return;
    const main = $("main");
    const scroll = window.scrollY;
    const index = currentIndex();
    const item = index === null ? null : itemByIndex(index);
    if (item) renderItem(main, item);
    else renderOverview(main);
    markCurrent();
    document.body.classList.remove("sidebar-open");
    $("menu").setAttribute("aria-expanded", "false");
    if (options && options.keepScroll) window.scrollTo(0, scroll);
    else window.scrollTo(0, 0);
  }

  // ---------------------------------------------------------------------
  // overview page
  // ---------------------------------------------------------------------

  function renderOverview(main) {
    const data = state.data;
    const list = el(
      "ul",
      { class: "overview-list" },
      data.items.map((item) =>
        el(
          "li",
          {},
          el(
            "a",
            { href: "#/item/" + item.index },
            methodBadge(item.method),
            el("span", { class: "name" }, item.path),
            el("span", { class: "path" }, item.url)
          )
        )
      )
    );
    fill(
      main,
      el("h1", {}, data.collection.name),
      data.collection.description_html ? el("div", { class: "description", html: data.collection.description_html }) : null,
      el("h2", {}, data.items.length + (data.items.length === 1 ? " endpoint" : " endpoints")),
      data.items.length ? list : el("p", { class: "empty" }, "No requests yet. Add some to collection.json."),
      el(
        "p",
        { class: "keys" },
        "Keys: ",
        el("kbd", {}, "/"), " search · ",
        el("kbd", {}, "j"), " ", el("kbd", {}, "k"), " next and previous · ",
        el("kbd", {}, "t"), " theme"
      ),
      footer()
    );
  }

  function footer() {
    let text = "Generated by " + state.data.generator;
    if (state.data.durations_from) text += " · durations from runs/" + state.data.durations_from;
    return el("p", { class: "footer" }, text);
  }

  // ---------------------------------------------------------------------
  // endpoint page
  // ---------------------------------------------------------------------

  function renderItem(main, item) {
    const folders = item.path.split("/").slice(0, -1);
    fill(
      main,
      folders.length ? el("p", { class: "breadcrumb" }, folders.join(" / ")) : null,
      el("h1", {}, item.name),
      trustLine(item),
      el("div", { class: "endpoint-line" }, methodBadge(item.method), el("code", {}, item.url)),
      item.description_html ? el("div", { class: "description", html: item.description_html }) : null,
      requestSection(item),
      checksSection(item),
      examplesSection(item),
      curlSection(item),
      footer()
    );
  }

  /** Pass/fail, when it was verified, how long it took, and its source. */
  function trustLine(item) {
    const parts = [];
    const meta = item.meta || {};
    if (meta.result === "pass") parts.push(el("span", { class: "badge badge-pass" }, "✓ passing"));
    else if (meta.result === "fail") parts.push(el("span", { class: "badge badge-fail" }, "✗ failing"));
    else parts.push(el("span", { class: "badge" }, "not verified yet"));
    if (meta.last_verified) {
      parts.push(el("span", { title: meta.last_verified }, "verified " + timeAgo(meta.last_verified)));
    }
    if (item.duration_ms !== undefined) parts.push(el("span", { title: "from the latest run log" }, item.duration_ms + " ms"));
    if (item.source) parts.push(el("code", { title: "where the route is defined" }, item.source.file + ":" + item.source.line));
    return el("div", { class: "trust" }, parts);
  }

  function pairsTable(pairs) {
    return el(
      "table",
      { class: "pairs" },
      el("tbody", {}, pairs.map((pair) => el("tr", {}, el("th", { scope: "row" }, pair.key), el("td", {}, pair.value))))
    );
  }

  function requestSection(item) {
    const request = item.request;
    const parts = [el("h2", {}, "Request")];
    if (request.headers.length) parts.push(el("p", { class: "label" }, "Headers"), pairsTable(request.headers));
    if (request.body) {
      parts.push(el("p", { class: "label" }, "Body · " + request.body.language));
      if (request.body.text) parts.push(el("pre", { class: "code" }, el("code", {}, request.body.text)));
      else parts.push(el("p", { class: "empty" }, "A " + request.body.language + " body, which apiproof can't show or send yet."));
    }
    if (parts.length === 1) parts.push(el("p", { class: "empty" }, "No headers or body."));
    return el("section", {}, parts);
  }

  function checksSection(item) {
    const parts = [el("h2", {}, "What's checked")];
    if (item.checks_html.length) {
      parts.push(el("ul", { class: "checks" }, item.checks_html.map((html) => el("li", { html }))));
    } else {
      parts.push(el("p", { class: "empty" }, "No x-assert checks on this request."));
    }
    if (item.captures_html.length) {
      parts.push(el("p", { class: "label" }, "Saves for later requests"));
      parts.push(el("ul", { class: "checks captures" }, item.captures_html.map((html) => el("li", { html }))));
    }
    return el("section", {}, parts);
  }

  function examplesSection(item) {
    const parts = [el("h2", {}, "Responses")];
    if (!item.examples.length) {
      parts.push(el("p", { class: "empty" }, "No recorded responses yet. Run apiproof run --record to save them."));
      return el("section", {}, parts);
    }
    const panel = el("div", { role: "tabpanel" });
    const tabs = item.examples.map((example, position) =>
      el(
        "button",
        {
          class: "tab status-" + String(example.code || 0).charAt(0),
          type: "button",
          role: "tab",
          title: example.name,
          onclick: () => selectExample(tabs, panel, item.examples, position),
          onkeydown: (event) => moveBetweenTabs(event, tabs, position),
        },
        example.code ? String(example.code) : example.name
      )
    );
    parts.push(el("div", { class: "tabs", role: "tablist", "aria-label": "Responses by status code" }, tabs), panel);
    selectExample(tabs, panel, item.examples, 0);
    return el("section", {}, parts);
  }

  function selectExample(tabs, panel, examples, position) {
    tabs.forEach((tab, index) => {
      tab.setAttribute("aria-selected", index === position ? "true" : "false");
      tab.tabIndex = index === position ? 0 : -1;
    });
    const example = examples[position];
    const parts = [el("p", { class: "label" }, example.name)];
    if (example.headers.length) {
      parts.push(el("details", {}, el("summary", {}, example.headers.length + (example.headers.length === 1 ? " header" : " headers")), pairsTable(example.headers)));
    }
    if (example.body) parts.push(el("pre", { class: "code" }, el("code", {}, example.body)));
    else parts.push(el("p", { class: "empty" }, "No body."));
    panel.replaceChildren(...parts);
  }

  function moveBetweenTabs(event, tabs, position) {
    let next = null;
    if (event.key === "ArrowRight") next = (position + 1) % tabs.length;
    if (event.key === "ArrowLeft") next = (position - 1 + tabs.length) % tabs.length;
    if (next === null) return;
    event.preventDefault();
    tabs[next].click();
    tabs[next].focus();
  }

  function curlSection(item) {
    const command = item.curl[state.env] !== undefined ? item.curl[state.env] : item.curl[""];
    const holder = el("div", { class: "curl" });
    const button = el("button", { class: "copy", type: "button", onclick: () => copy(command, button, holder) }, "Copy");
    holder.append(el("pre", { class: "code" }, el("code", {}, command)), button);
    const note = state.env
      ? "Variables are filled in from the " + state.env + " environment; secrets and captured values stay as {{name}}."
      : "Variables are shown as written.";
    return el("section", {}, el("h2", {}, "curl"), holder, el("p", { class: "note" }, note));
  }

  async function copy(text, button, holder) {
    try {
      await navigator.clipboard.writeText(text);
      button.textContent = "Copied";
    } catch (error) {
      // No clipboard API (e.g. file:// in some browsers): select the text.
      let area = holder.querySelector("textarea");
      if (!area) {
        area = el("textarea", { class: "copy-fallback", readonly: true, "aria-label": "curl command" });
        holder.append(area);
      }
      area.value = text;
      area.select();
      button.textContent = "Press Ctrl+C";
    }
    window.setTimeout(() => (button.textContent = "Copy"), 1600);
  }

  // ---------------------------------------------------------------------
  // theme
  // ---------------------------------------------------------------------

  function applyTheme(theme) {
    if (theme === "light" || theme === "dark") document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;
  }

  function toggleTheme() {
    const current =
      document.documentElement.dataset.theme ||
      (window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
    const next = current === "dark" ? "light" : "dark";
    applyTheme(next);
    storageSet(STORAGE_THEME, next);
  }

  // ---------------------------------------------------------------------
  // keyboard
  // ---------------------------------------------------------------------

  function visibleLinks() {
    return Array.from($("tree").querySelectorAll("a"));
  }

  /** Moves to the next (+1) or previous (-1) endpoint in the sidebar. */
  function step(direction, open) {
    const links = visibleLinks();
    if (!links.length) return;
    let position = links.indexOf(document.activeElement);
    if (position === -1) position = links.findIndex((link) => link.dataset.index === currentIndex());
    const next = Math.min(links.length - 1, Math.max(0, position === -1 ? 0 : position + direction));
    links[next].focus();
    if (open) window.location.hash = "#/item/" + links[next].dataset.index;
  }

  function onKeydown(event) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const target = event.target;
    const typing = target.matches("input, select, textarea");
    if (typing) {
      if (event.key === "Escape" && target.id === "search") {
        target.value = "";
        state.query = "";
        renderTree();
        target.blur();
      }
      if (event.key === "ArrowDown" && target.id === "search") {
        event.preventDefault();
        step(1, false);
      }
      return;
    }
    const inSidebar = $("sidebar").contains(target);
    if (event.key === "/") {
      event.preventDefault();
      $("search").focus();
    } else if (event.key === "j") {
      step(1, true);
    } else if (event.key === "k") {
      step(-1, true);
    } else if (event.key === "ArrowDown" && inSidebar) {
      event.preventDefault();
      step(1, false);
    } else if (event.key === "ArrowUp" && inSidebar) {
      event.preventDefault();
      step(-1, false);
    } else if (event.key === "t") {
      toggleTheme();
    }
  }

  // ---------------------------------------------------------------------
  // start
  // ---------------------------------------------------------------------

  applyTheme(storageGet(STORAGE_THEME));
  document.addEventListener("keydown", onKeydown);
  window.addEventListener("hashchange", () => route({ keepScroll: false }));
  $("theme").addEventListener("click", toggleTheme);
  $("search").addEventListener("input", (event) => {
    state.query = event.target.value;
    if (state.data) renderTree();
  });
  $("env").addEventListener("change", (event) => {
    state.env = event.target.value;
    storageSet(STORAGE_ENV, state.env);
    route({ keepScroll: true });
  });
  $("menu").addEventListener("click", () => {
    const open = document.body.classList.toggle("sidebar-open");
    $("menu").setAttribute("aria-expanded", open ? "true" : "false");
  });
  load();
})();
