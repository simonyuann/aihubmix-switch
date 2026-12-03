function installPublicPluginCards(catalog) {
  if (window !== window.top || location.protocol !== "app:" ||
      !["-", "codex"].includes(location.hostname) ||
      typeof catalog?.marketplacePath !== "string" || !Array.isArray(catalog.plugins)) {
    return JSON.stringify({ status: "partial" });
  }
  if (typeof window.electronBridge?.sendMessageFromView !== "function") {
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", () => installPublicPluginCards(catalog), { once: true });
    }
    return JSON.stringify({ status: "partial" });
  }

  const installed = Symbol.for("aihubmix.publicPluginCards");
  if (window[installed]) return JSON.stringify({ status: "ok" });
  window[installed] = true;

  const directoryNames = new Set(["plugin directory", "插件目录", "插件目錄", "外掛目錄", "外掛程式目錄"]);
  const publicNames = new Set(["public", "openai", "公开", "公開"]);
  const columnSelector = ".flex.min-h-0.flex-1.flex-col.gap-8";
  const searchSelector = "#plugins-store-page-search";
  const batchSize = 12;
  const normalize = (text) => (text ?? "").normalize("NFKC").trim().toLowerCase();
  const tabName = (tab) => normalize(tab.getAttribute("aria-label") || tab.textContent);
  const isVisible = (element) => !element.closest("[hidden], [aria-hidden='true'], [inert]");
  const computerUse = typeof catalog.computerUseLink === "string"
    ? { name: "computer-use", displayName: "Computer Use", description: "OpenAI" }
    : null;
  const plugins = computerUse
    ? [computerUse, ...catalog.plugins.filter((plugin) => plugin.name !== computerUse.name)]
    : catalog.plugins;

  let cards;
  let lastPublic = false;
  let lastPublicSearch;
  let lastQuery;
  let shown = batchSize;
  let rendered;
  let scheduled = false;

  function pluginDirectory() {
    const search = document.querySelector(searchSelector);
    if (!search) {
      lastPublic = false;
      lastPublicSearch = undefined;
      return null;
    }
    const tabLists = Array.from(document.querySelectorAll('[role="tablist"]')).filter(isVisible);
    const namedDirectory = tabLists.find((tabs) => {
      if (directoryNames.has(normalize(tabs.getAttribute("aria-label")))) return true;
      return Array.from(tabs.querySelectorAll('[role="tab"]'))
        .some((tab) => publicNames.has(tabName(tab)));
    });
    // In other locales, the native browse tab strip still puts Public first.
    const browseTabs = namedDirectory ? [] : tabLists.filter((tabs) =>
      tabs.matches(".gap-1.hide-scrollbar.overflow-x-auto.overflow-y-hidden") &&
      tabs.querySelectorAll('[role="tab"].h-9.rounded-full.border.px-4.ring-inset').length >= 2,
    );
    const directory = namedDirectory ?? (browseTabs.length === 1 ? browseTabs[0] : undefined);
    const active = directory?.querySelector('[role="tab"][aria-selected="true"]');
    const query = normalize(search.value);
    if (active) {
      lastPublic = publicNames.has(tabName(active)) ||
        (!namedDirectory && active === directory.querySelector('[role="tab"]'));
      lastPublicSearch = lastPublic ? search : undefined;
    } else if (directory || !query || search !== lastPublicSearch) {
      // Some versions hide the tab strip while searching from a public tab.
      lastPublic = false;
      lastPublicSearch = undefined;
    }

    if (!lastPublic) return null;
    const body = directory?.closest(columnSelector);
    if (body) {
      let header = directory;
      while (header.parentElement !== body) header = header.parentElement;
      return { container: body, after: header, query };
    }
    // Compact layouts place tabs in the sticky header, above the result column.
    for (let layout = directory || search; layout && layout !== document.body; layout = layout.parentElement) {
      const columns = Array.from(layout.querySelectorAll(columnSelector)).filter(isVisible);
      if (columns.length === 1) return { container: columns[0], after: null, query };
    }
    return null;
  }

  function pluginUrl(plugin) {
    if (plugin === computerUse) return catalog.computerUseLink;
    const url = new URL("codex://plugins/" + plugin.name);
    url.searchParams.set("marketplacePath", catalog.marketplacePath);
    return url.href;
  }

  function textNode(tag, style, text) {
    const node = document.createElement(tag);
    node.className = style;
    node.textContent = text;
    return node;
  }

  function render({ plugin, title, sameName }, chinese) {
    const action = document.createElement("button");
    action.type = "button";
    action.className = "flex min-w-0 w-full flex-col gap-1 rounded-xl border border-default p-3 text-left text-default hover:bg-secondary-ghost-hover focus-visible:outline";
    action.append(textNode("span", "truncate font-medium", title));
    if (sameName) {
      action.append(textNode("span", "text-xs text-secondary", chinese ? "本机" : "Local"));
    }
    if (plugin.description) {
      action.append(textNode("span", "line-clamp-2 text-sm text-secondary", plugin.description));
    }
    action.addEventListener("click", () => {
      window.electronBridge.sendMessageFromView({ type: "open-in-browser", url: pluginUrl(plugin) });
    });
    return action;
  }

  function update() {
    scheduled = false;
    const area = pluginDirectory();
    // Keep the native directory sections and their layout intact while browsing.
    if (!area?.query) {
      cards?.remove();
      rendered = undefined;
      shown = batchSize;
      return;
    }

    const { container, after, query } = area;
    if (query !== lastQuery) {
      shown = batchSize;
      lastQuery = query;
    }
    const nativeLabels = new Set(
      Array.from(container.querySelectorAll("button, a"))
        .filter((item) => !cards?.contains(item) && isVisible(item))
        .flatMap((item) => [
          normalize(item.getAttribute("aria-label")),
          normalize(item.textContent),
          normalize(item.querySelector("h3, h4, .truncate, .line-clamp-1")?.textContent),
        ]),
    );
    const terms = query.split(/\s+/).filter(Boolean);
    const matches = plugins.filter((plugin) => {
      if (!/^[a-z0-9][a-z0-9-]{0,127}$/.test(plugin.name)) return false;
      if (plugin === computerUse && nativeLabels.has(normalize(plugin.displayName))) return false;
      const label = normalize([plugin.name, plugin.displayName, plugin.description].join(" "));
      return terms.every((term) => label.includes(term));
    });
    if (!matches.length) {
      cards?.remove();
      rendered = undefined;
      return;
    }

    if (!cards) {
      cards = document.createElement("div");
      cards.dataset.aihubPublicPlugins = "";
      cards.className = "grid grid-cols-1 gap-2";
      cards.style.gridTemplateColumns = "repeat(auto-fit, minmax(min(100%, 16rem), 1fr))";
    }
    if (cards.parentNode !== container) {
      container.insertBefore(cards, after?.nextSibling ?? (after ? null : container.firstChild));
    }
    const page = matches.slice(0, shown).map((plugin) => {
      const title = plugin.displayName || plugin.name;
      return { plugin, title, sameName: nativeLabels.has(normalize(title)) };
    });
    const chinese = /^(zh|yue)(?:-|$)/i.test(document.documentElement.lang || navigator.language);
    const key = page.map(({ plugin, sameName }) => plugin.name + (sameName ? "+" : "")).join(",")
      + ":" + matches.length + ":" + chinese;
    if (key === rendered) return;
    rendered = key;
    cards.replaceChildren(...page.map((item) => render(item, chinese)));
    if (page.length < matches.length) {
      const more = textNode("button", "col-span-full rounded-lg border border-default p-2 text-sm",
        chinese ? "加载更多插件" : "Show more plugins");
      more.type = "button";
      more.addEventListener("click", () => { shown += batchSize; schedule(); });
      cards.append(more);
    }
  }

  function schedule() {
    if (!scheduled) {
      scheduled = true;
      window.requestAnimationFrame(update);
    }
  }

  document.addEventListener("input", (event) => {
    if (event.target?.matches?.(searchSelector)) schedule();
  }, true);
  const observer = new MutationObserver(schedule);
  observer.observe(document, {
    childList: true, subtree: true, characterData: true,
    attributes: true, attributeFilter: ["aria-selected", "aria-hidden", "hidden"],
  });
  window.addEventListener("pagehide", (event) => {
    if (!event.persisted) observer.disconnect();
  });
  schedule();
  return JSON.stringify({ status: "ok" });
}
