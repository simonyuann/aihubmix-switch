(() => {
  const link = document.querySelector('link[rel="modulepreload"][href*="app-shared-"]');
  if (link && link.href) {
    const asset = new URL(link.href);
    if (asset.protocol !== 'app:' || asset.host !== window.location.host ||
        !asset.pathname.startsWith('/assets/') || asset.search || asset.hash) {
      return JSON.stringify({status: 'partial'});
    }
  }
  return (__UPSTREAM__);
})()
