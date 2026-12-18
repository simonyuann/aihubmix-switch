# Third-party notices

AIHubMix Switch 2.0.0 incorporates the complete CC Switch application foundation from [simonyuann/my-cc](https://github.com/simonyuann/my-cc), commit `42ef63471f0ed879913f8de0d0c7e3e580293193` (upstream version 4.0.20), imported on 2026-10-26. The original project is [farion1231/cc-switch](https://github.com/farion1231/cc-switch).

The desktop application sources and tests incorporate changes from CC Switch [v4.0.57](https://github.com/farion1231/cc-switch/releases/tag/v4.0.57) (`3580f33c0860df60035ef643aeb44f96ca0c805b`) through upstream [4b71323](https://github.com/farion1231/cc-switch/commit/4b713236095d02b0fa9c9183bb52c5a0f4b931e1). AIHubMix Switch maintains its own packaging, release workflows and documentation.

CC Switch is Copyright (c) 2025 Jason Young and licensed under the MIT License. The complete original license is retained in [LICENSE](LICENSE). Internal crate names, database schema, services and original research references are retained.

AIHubMix Switch adaptations include product branding, independent data directories, signed product update configuration, platform account/payment integration, legacy import and release infrastructure. AIHubMix Switch retains the original project's attribution; it is independently distributed by simonyuann.

## npm CLI

AIHub includes the unmodified npm CLI 11.20.0 distribution for its desktop plugin launcher. The package retains npm's Artistic License 2.0 and the licenses of its bundled dependencies. The launcher runs npm with the Node.js executable provided by the selected desktop application. [npm CLI source](https://github.com/npm/cli/tree/v11.20.0)
