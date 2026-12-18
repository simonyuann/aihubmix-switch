# Codex Zh Launcher resources

The locale and menu scripts and the menu translations in this directory are from
[Codex Zh Launcher](https://github.com/simonyuann/codex_zncn), commit
`f693bb4`, itself based on `shibaweidu/codex-desktop-zh` v0.7.7.
Copyright (c) 2026 Codex Zh Launcher contributors. They are distributed under
the MIT License reproduced in `LICENSE` in this directory.

`upstream-locale-script.js` is the unmodified `shared/locale-script.js`
from that commit. AIHub calls it directly through its verified DevTools transport,
using `checked-locale.js` to restrict imports to the current app's assets.
Only the upstream script writes the language setting. AIHub verifies visible
shell controls after reload without retrying the write.

AIHubMix Switch provides `balance-error.js` to localize balance errors.

`src-tauri/codex-launcher` also vendors the Windows and macOS launch,
discovery and shutdown sources from the same MIT-licensed revision
`f693bb4b9519f1d5c11cb902eeb76b1a9aa3afb1`. AIHub supplies the headless
entry points, session and identity checks, launch environment and window
confirmation. The host retains its verified DevTools transport for language
and plugin scripts. No upstream GUI or updater is bundled.

Windows uses the original `src/AppActivation.cs` unchanged. Store packages
are activated by application identity, independently of executable visibility,
execution aliases and bundled CLI access. The private npm search path is only
passed to directly launched portable installations. Process ownership checks
exclude the bundled CLI and other installations during a restart.

These assets are loaded into the user's running Codex process only when the
user explicitly selects a language and starts Codex from AIHubMix Switch.
