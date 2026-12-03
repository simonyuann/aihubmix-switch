import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { JSDOM } from "jsdom";

const script = readFileSync(
  new URL("../../src-tauri/resources/codex_zh/public-plugins.js", import.meta.url),
  "utf8",
);
const marketplacePath = String.raw`D:\自选位置\Local Plugins\.agents\plugins\marketplace.json`;
const catalog = {
  marketplacePath,
  plugins: [
    { name: "hello", displayName: "本机工具", description: "Draft and translate <strong>documents</strong>" },
    { name: "duplicate", displayName: "Existing Plugin", description: "Already in Public" },
    { name: "other", displayName: "Second Plugin", description: "Organize photos" },
    { name: "-invalid", displayName: "Invalid" },
  ],
};
const results = "[data-aihub-public-plugins]";

function renderer(t, { compact = false, publicSelected = true, url = "app://-/index.html" } = {}) {
  const tabs = `<div role="tablist" aria-label="插件目录"><div>
    <button role="tab" aria-selected="${publicSelected}">公开</button>
    <button role="tab" aria-selected="${!publicSelected}">个人</button>
  </div></div>`;
  const search = '<input id="plugins-store-page-search">';
  const { window } = new JSDOM(`<!doctype html><html lang="zh-CN"><body>
    <main>
      <header>${search}${compact ? tabs : ""}</header>
      <div class="flex min-h-0 flex-1 flex-col gap-8">
        ${compact ? "" : `<div id="directory-header">${tabs}</div>`}
        <section id="native-list"><button><span class="truncate">Existing Plugin</span><span>Native description</span></button></section>
      </div>
    </main></body></html>`, { url, runScripts: "outside-only", pretendToBeVisual: true });
  t.after(() => {
    window.dispatchEvent(new window.PageTransitionEvent("pagehide"));
    window.close();
  });
  const messages = [];
  window.electronBridge = { sendMessageFromView: (message) => messages.push(message) };
  const doc = window.document;
  const bar = doc.querySelector('[role="tablist"]');
  const [publicTab, personalTab] = bar.querySelectorAll('[role="tab"]');
  const field = doc.querySelector("input");
  return {
    doc,
    bar,
    messages,
    install: (data = catalog) => JSON.parse(window.eval(`(${script})(${JSON.stringify(data)})`)),
    settle: () => new Promise((done) => window.requestAnimationFrame(() => window.requestAnimationFrame(done))),
    cards: () => Array.from(doc.querySelectorAll(`${results} button span:first-child`), (node) => node.textContent),
    selectPublic(isPublic) {
      publicTab.setAttribute("aria-selected", isPublic);
      personalTab.setAttribute("aria-selected", !isPublic);
    },
    searchFor(query) {
      field.value = query;
      field.dispatchEvent(new window.Event("input", { bubbles: true }));
    },
  };
}

test("preserves Public browsing and opens native details from a local search match", async (t) => {
  const view = renderer(t);
  assert.equal(view.install().status, "ok");
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
  assert.match(view.doc.querySelector("#native-list").textContent, /Native description/);
  view.searchFor("draft");
  await view.settle();
  const container = view.doc.querySelector(results);
  assert.equal(container.previousElementSibling.id, "directory-header");
  assert.deepEqual(view.cards(), ["本机工具"]);
  assert.equal(container.querySelector("strong"), null);
  assert.doesNotMatch(container.textContent, /AIHubMix|社区/);

  container.querySelector("button").click();
  assert.equal(view.messages.length, 1);
  assert.equal(view.messages[0].type, "open-in-browser");
  const url = new URL(view.messages[0].url);
  assert.equal(url.protocol, "codex:");
  assert.equal(url.hostname, "plugins");
  assert.equal(url.pathname, "/hello");
  assert.equal(url.searchParams.get("marketplacePath"), marketplacePath);

  view.searchFor("existing");
  await view.settle();
  assert.match(container.querySelector("button").textContent, /Existing Plugin本机/);
  view.searchFor("");
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
});

test("filters a compact Public page and removes its cards in Personal", async (t) => {
  const view = renderer(t, { compact: true, publicSelected: false });
  view.install();
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
  view.selectPublic(true);
  view.searchFor("draft");
  await view.settle();
  assert.equal(view.doc.querySelector(results).nextElementSibling.id, "native-list");
  assert.deepEqual(view.cards(), ["本机工具"]);

  const header = view.bar.parentElement;
  view.searchFor("DRAFT documents");
  view.bar.remove();
  await view.settle();
  assert.deepEqual(view.cards(), ["本机工具"]);
  view.searchFor("no matching plugin");
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);

  header.append(view.bar);
  view.searchFor("");
  view.selectPublic(false);
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
  view.selectPublic(true);
  view.install();
  view.searchFor("plugin");
  await view.settle();
  assert.equal(view.doc.querySelectorAll(results).length, 1);
  assert.deepEqual(view.cards(), ["Existing Plugin", "Second Plugin"]);
});

test("skips lookalike pages outside the Codex app", async (t) => {
  const view = renderer(t, { url: "https://example.com/plugins" });
  assert.equal(view.install().status, "partial");
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
  assert.equal(view.messages.length, 0);
});

test("recognizes the native directory tabs when the system uses another language", async (t) => {
  const view = renderer(t);
  view.doc.documentElement.lang = "de";
  view.bar.setAttribute("aria-label", "Plugin-Verzeichnis");
  view.bar.className = "flex min-w-0 items-center gap-1 hide-scrollbar overflow-x-auto overflow-y-hidden";
  const labels = ["Öffentlich", "Persönlich"];
  view.bar.querySelectorAll("button").forEach((tab, index) => {
    tab.className = "flex h-9 min-w-0 rounded-full border border-transparent px-4 py-0 font-medium ring-inset";
    tab.textContent = labels[index];
  });
  view.install();
  view.searchFor("draft");
  await view.settle();
  assert.deepEqual(view.cards(), ["本机工具"]);
  view.selectPublic(false);
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
});

test("can find plugins beyond the initially visible cards", async (t) => {
  const view = renderer(t);
  const plugins = Array.from({ length: 13 }, (_, index) => ({
    name: `local-${index + 1}`,
    displayName: `Plugin ${index + 1}`,
  }));
  view.install({ marketplacePath, plugins });
  view.searchFor("plugin");
  await view.settle();
  assert.equal(view.cards().length, 12);
  view.searchFor("local-13");
  await view.settle();
  assert.deepEqual(view.cards(), ["Plugin 13"]);
  view.searchFor("plugin");
  await view.settle();
  view.doc.querySelector(`${results} button:last-child`).click();
  await view.settle();
  assert.equal(view.cards().length, 13);
});

test("finds Computer Use in Public and opens its bundled setup", async (t) => {
  const view = renderer(t);
  const computerUseLink = "codex://plugins/computer-use@openai-bundled";
  view.install({
    ...catalog,
    computerUseLink,
    plugins: [
      ...catalog.plugins,
      { name: "computer-use", displayName: "Community mirror of Computer Use" },
    ],
  });
  view.searchFor("compute use");
  await view.settle();
  assert.deepEqual(view.cards(), ["Computer Use"]);
  view.doc.querySelector(`${results} button`).click();
  assert.equal(view.messages.length, 1);
  assert.equal(view.messages[0].type, "open-in-browser");
  assert.equal(view.messages[0].url, computerUseLink);

  view.doc.querySelector("#native-list").insertAdjacentHTML(
    "beforeend", '<button><span class="truncate">Computer Use</span></button>',
  );
  await view.settle();
  assert.deepEqual(view.cards(), []);

  view.selectPublic(false);
  await view.settle();
  assert.equal(view.doc.querySelector(results), null);
});
