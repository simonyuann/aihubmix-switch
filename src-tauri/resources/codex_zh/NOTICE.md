# Codex Zh Launcher resources

The locale and menu scripts and the menu translations in this directory are from
[Codex Zh Launcher](https://github.com/simonyuann/codex_zncn), commit
`f693bb4`, itself based on `shibaweidu/codex-desktop-zh` v0.7.7.
Copyright (c) 2026 Codex Zh Launcher contributors. They are distributed under
the MIT License reproduced in `LICENSE` in this directory.

`upstream-locale-script.js` is the unmodified `shared/locale-script.js`
from that commit. `launcher-runtime.js` ports the standalone launcher's
localization sequence to AIHubMix Switch's existing verified DevTools transport.
The switcher supplies its existing compatibility script for renderer versions
with different settings exports and verifies visible shell controls after reload.

AIHubMix Switch provides `balance-error.js` to localize balance errors.

These assets are loaded into the user's running Codex process only when the
user explicitly selects a language and starts Codex from AIHubMix Switch.
