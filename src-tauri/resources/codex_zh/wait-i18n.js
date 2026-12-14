(async function () {
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    const state = window.__codexZhI18nState || {};
    if (state.patchedClients > 0 && state.patchedConfigs > 0) return;
    await new Promise(resolve => window.setTimeout(resolve, 100));
  }
})()
