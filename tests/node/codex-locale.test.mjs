// Run with node --experimental-vm-modules --test tests/node/codex-locale.test.mjs
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const resources = new URL("../../src-tauri/resources/codex_zh/", import.meta.url);
test("Windows activation and localization assets match codex_zncn f693bb4 ignoring checkout line endings", () => {
  const hashes = {
    "../../codex-launcher/windows/AppActivation.cs": "61187584aecfcc30543c8b9b6239d19b0a6c38acfbf0ba57448a4a7b2ec4b607",
    "upstream-locale-script.js": "c738ae36d72a36e06d352c7e084336fab856fc44ddf783af2ce525dfc1540220",
    "i18n-bootstrap.js": "aec420212eeb4938e66ae399c8c7afef2765f0fc7b77b4c357b9f248974839b7",
    "menu-script.js": "160bcb4f46ed2a8451dfe5ede7b58e10d70b61de2b74edc1d40ffe24e3ced9c3",
    "menu-translations.json": "65e65be6db09b39d1bf09df5f0eb2455d69009ab27620d6260aade0813ff01b7",
  };
  for (const [file, hash] of Object.entries(hashes)) {
    const source = readFileSync(new URL(file, resources), "utf8").replaceAll("\r\n", "\n");
    assert.equal(createHash("sha256").update(source).digest("hex"), hash, file);
  }
});

const upstreamLocaleScript = readFileSync(new URL("upstream-locale-script.js", resources), "utf8")
  .replace("__LOCALE_JSON__", '"zh-CN"');
const checkedLocale = readFileSync(new URL("checked-locale.js", resources), "utf8")
  .replace("__UPSTREAM__", upstreamLocaleScript);

test("accepts an initialized settings module without waiting for the legacy bridge", () => {
  const source = readFileSync(new URL("renderer-ready.js", resources), "utf8");
  const ready = (root, shared, bridge) => JSON.parse(vm.runInNewContext(source, {
    document: { querySelector: selector => selector === "#root" ? root : shared },
    window: { electronBridge: bridge },
  })).ready;
  const link = { href: "app://-/assets/app-shared-test.js" };
  assert.equal(ready({}, link), true);
  assert.equal(ready(null, link), false);
  assert.equal(ready({}, null), false);
  assert.equal(ready({}, null, { sendMessageFromView() {} }), true);
});

test("does not run the upstream preload import against a foreign asset", async () => {
  for (const href of ["https://example.org/assets/app-shared-demo.js", "app://codex/assets/app-shared-test.js"]) {
    const actual = await runLocale({ urls: [href] });
    assert.equal(actual.result.status, "partial");
    assert.deepEqual(actual.imported, []);
    assert.equal(actual.bridgeCalls, 0);
  }
});

async function runLocale({ exports = {}, bridge = "success", urls, importFails = false } = {}) {
  let clock = 0;
  let bridgeCalls = 0;
  let reloads = 0;
  const imported = [];
  const timers = new Map();
  const listeners = new Set();
  let timerId = 0;
  const window = {
    location: { host: "-", hostname: "-", reload() { reloads++; } },
    setTimeout(callback, delay) {
      const id = ++timerId;
      if (delay === 100) callback();
      else timers.set(id, callback);
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    addEventListener(_, listener) { listeners.add(listener); },
    removeEventListener(_, listener) { listeners.delete(listener); },
    electronBridge: {
      async sendMessageFromView(request) {
        bridgeCalls++;
        assert.equal(request.url, "vscode://codex/set-setting");
        assert.deepEqual(JSON.parse(request.body), { key: "localeOverride", value: "zh-CN" });
        if (bridge === "throw") throw new Error("private diagnostic text");
        for (const listener of [...listeners]) {
          listener({ data: { type: "fetch-response", requestId: request.requestId,
            responseType: bridge, error: "private diagnostic text" } });
        }
      },
    },
  };
  const context = vm.createContext({ window, URL, Set,
    Date: { now() { clock += 1000; return clock; } },
    document: {
      baseURI: "app://-/index.html",
      querySelectorAll() {
        return (urls ?? ["app://-/assets/app-shared-test.js"]).map(href => ({ href }));
      },
      querySelector() {
        return this.querySelectorAll()[0];
      },
    },
  });
  const module = new vm.SyntheticModule(Object.keys(exports), function () {
    for (const [key, value] of Object.entries(exports)) this.setExport(key, value);
  }, { context });
  await module.link(() => {});
  await module.evaluate();
  const script = new vm.Script(checkedLocale, {
    importModuleDynamically(url) {
      imported.push(url);
      if (importFails) throw new Error("private import error");
      return module;
    },
  });
  const result = JSON.parse(await script.runInContext(context));
  for (const callback of timers.values()) callback();
  assert.equal(listeners.size, 0);
  return { result, bridgeCalls, imported, reloads };
}

function settingsService({ reject = false, effective = "zh-CN" } = {}) {
  const writes = [];
  return {
    writes,
    settings: {
      async write(key, value) {
        writes.push([key, value]);
        if (reject) throw new Error("private settings error");
      },
      async read(key) {
        assert.equal(key, "localeOverride");
        return { effective };
      },
    },
  };
}

test("the pinned codex_zncn script writes, reads and refreshes the current renderer", async () => {
  const service = settingsService();
  const actual = await runLocale({ exports: { Bct: service } });
  assert.equal(actual.result.status, "ok");
  assert.equal(actual.bridgeCalls, 0);
  assert.equal(actual.reloads, 1);
  assert.deepEqual(service.writes, [["localeOverride", "zh-CN"]]);
});

test("does not try unrelated settings exports", async () => {
  const service = settingsService();
  const actual = await runLocale({ exports: { appServices: service } });
  assert.equal(actual.result.status, "partial");
  assert.equal(actual.bridgeCalls, 0);
  assert.deepEqual(service.writes, []);
});

for (const [name, options] of [
  ["missing settings export", {}],
  ["module import failure", { importFails: true }],
  ["settings write failure", { exports: { Bct: settingsService({ reject: true }) } }],
  ["unconfirmed setting", { exports: { Bct: settingsService({ effective: "en-US" }) } }],
]) {
  test(`does not retry through the bridge after ${name}`, async () => {
    const actual = await runLocale(options);
    assert.equal(actual.result.status, "partial");
    assert.equal(actual.bridgeCalls, 0);
    assert.equal(actual.reloads, 0);
    if (options.exports) assert.equal(options.exports.Bct.writes.length, 1);
  });
}

test("uses the upstream legacy bridge when there is no shared preload", async () => {
  const actual = await runLocale({ urls: [] });
  assert.equal(actual.result.status, "ok");
  assert.equal(actual.bridgeCalls, 1);
  assert.equal(actual.reloads, 1);
  assert.deepEqual(actual.imported, []);
});

for (const bridge of ["error", "throw"]) {
  test(`does not reload after a legacy bridge ${bridge}`, async () => {
    const actual = await runLocale({ urls: [], bridge });
    assert.equal(actual.result.status, "partial");
    assert.equal(actual.bridgeCalls, 1);
    assert.equal(actual.reloads, 0);
  });
}

test("the upstream bootstrap enables localization without the Linux hook", () => {
  const bootstrap = readFileSync(new URL("i18n-bootstrap.js", resources), "utf8");
  const client = { getLayer() { return { get: (_, fallback) => fallback }; } };
  vm.runInNewContext(bootstrap, {
    Navigator: function () {}, __STATSIG__: { firstInstance: client },
    window: { setInterval() { return 1; } },
  });
  assert.equal(client.getLayer("72216192").get("enable_i18n", false), true);
});

test("Linux patches the language gate before the client's first synchronous read", () => {
  const hook = readFileSync(new URL("linux-statsig-hook.js", resources), "utf8");
  const bootstrap = readFileSync(new URL("i18n-bootstrap.js", resources), "utf8");
  const context = vm.createContext({ Navigator: function () {},
    window: { setInterval() { return 1; }, clearInterval() {} } });
  vm.runInContext(hook + bootstrap, context);
  const enabled = vm.runInContext(`
    globalThis.__STATSIG__ = {};
    __STATSIG__.firstInstance = {
      getLayer() { return { get(key, fallback) { return fallback; } }; }
    };
    __STATSIG__.firstInstance.getLayer("72216192").get("enable_i18n", false);
  `, context);
  assert.equal(enabled, true);
});

test("verifies visible shell controls without using words from the open chat", async () => {
  const source = readFileSync(new URL("verify-locale.js", resources), "utf8").replace("__LOCALE_JSON__", '"zh-CN"');
  const control = (text, chat = false, visible = true) => ({
    innerText: text, getAttribute: () => null, closest: () => chat ? {} : null,
    getClientRects: () => visible ? [{}] : [],
  });
  async function check(items, bodyText) {
    let time = 0;
    return JSON.parse(await vm.runInNewContext(source, {
      document: { body: {innerText: bodyText}, querySelectorAll: () => items },
      window: {setTimeout: resolve => resolve()}, Date: {now: () => time += 2000},
    })).status;
  }
  assert.equal(await check([control("插件"), control("设置"), control("Settings", true)], "插件 设置 Settings"), "ok");
  assert.equal(await check([control("Settings"), control("Plugins"), control("插件",true), control("设置",false,false)], "Settings Plugins 插件 设置"), "partial");
  assert.equal(await check([control("插件"), control("插件")], "插件"), "partial");
});

test("confirms the signed-out Chinese desktop from distinct visible login actions", () => {
  const source = readFileSync(new URL("verify-desktop-login.js", resources), "utf8");
  const action = (innerText, hidden = false, inChat = false, aria = null) => ({
    innerText, getClientRects: () => hidden ? [] : [{}], closest: () => inChat ? {} : null,
    getAttribute: name => name === "aria-label" ? aria : null,
  });
  const screen = (headings, actions) => vm.runInNewContext(source, {
    document: { querySelectorAll: (selector) => selector.startsWith("h1") ? headings : actions },
  });
  const check = (...actions) => screen([action("登录 ChatGPT")], actions);
  assert.equal(screen([action("聊天")], [action("继续登录"), action("注册")]), false);
  assert.equal(screen([action("登录 ChatGPT", true)], [action("继续登录"), action("注册")]), false);
  assert.equal(check(action("继续登录"), action("使用其他方式登录"), action("注册")), true);
  assert.equal(check(action("", false, false, "继续登录"), action("注册")), true);
  assert.equal(check(action("继续登录", false, false, "注册")), false);
  assert.equal(check(action("继续登录"), action("继续登录")), false);
  assert.equal(check(action("继续登录"), action("注册", true), action("使用其他方式登录", false, true)), false);
  assert.equal(check(action("Continue"), action("Sign up")), false);
});
