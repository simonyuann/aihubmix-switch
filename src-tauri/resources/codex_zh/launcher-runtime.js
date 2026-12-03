// Adapter of codex_zncn v1.0.7's desktop localization sequence. The host owns
// application activation, loopback validation, and the DevTools connections.
(function localize(language, bootstrap, localeScript, compatibilityScript, desktop) {
  if (language === 'zh-CN') {
    desktop('register', bootstrap);
    // The standalone launcher waits for the language gate before writing
    // localeOverride, including when the initial window is already open.
    const waitForI18n = (async function () {
      const deadline = Date.now() + 10000;
      while (Date.now() < deadline) {
        const state = window.__codexZhI18nState || {};
        if (state.patchedClients > 0 && state.patchedConfigs > 0) return;
        await new Promise(resolve => window.setTimeout(resolve, 100));
      }
    });
    desktop('evaluate', bootstrap + ';\n(' + waitForI18n + ')()');
  }

  // The upstream script imports app-shared from the preload link. Keep its
  // module import within the verified Codex renderer's own assets.
  const hasSafePreload = function () {
    const link = document.querySelector('link[rel="modulepreload"][href*="app-shared-"]');
    if (!link || !link.href) return true;
    try {
      const asset = new URL(link.href);
      return asset.protocol === 'app:' && asset.host === window.location.host &&
        asset.pathname.startsWith('/assets/') && !asset.search && !asset.hash;
    } catch (_) {
      return false;
    }
  };
  const verifiedSource = '((' + hasSafePreload + ')() ? (' + localeScript +
    ') : JSON.stringify({status:"partial"}))';

  // A lost reply can mean the refresh already began. Use the compatibility
  // script only if the current document explicitly rejected the write.
  if (desktop('evaluate', verifiedSource) === 'partial') {
    desktop('evaluate', compatibilityScript);
  }

  // A saved preference does not confirm the refreshed UI changed.
  return desktop('verify', '') === 'ok';
})
