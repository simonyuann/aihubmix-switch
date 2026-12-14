(() => {
  const root = !!document.querySelector('#root');
  const bridge = typeof window.electronBridge?.sendMessageFromView === 'function';
  const shared = document.querySelector('link[rel="modulepreload"][href*="app-shared-"]');
  const ready = (bridge && (root || (document.body?.innerText || '').length >= 40)) ||
    (root && !!shared?.href);
  return JSON.stringify({ready});
})()
