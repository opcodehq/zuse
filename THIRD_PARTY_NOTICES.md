# Third-party notices

Native modules are adapted from https://github.com/zeronsh/zeron at revision 3b2f78027a2c31622c39c35716da4d6e1af8de15 under the MIT license. The original license is retained in internal-docs/third-party-native-license.txt.

## Syntax and editor foundations

Zuse bundles the following syntax-highlighting components. Unless noted otherwise, their parsers and queries are consumed from the pinned Rust crates listed in `Cargo.lock`. The Kotlin highlight query is maintained as application source code and is not attributed to the grammar crate.

| Component | Version | License | Source |
| --- | --- | --- | --- |
| Tree-sitter | 0.26.11 | MIT | https://github.com/tree-sitter/tree-sitter |
| Tree-sitter highlight | 0.26.11 | MIT | https://github.com/tree-sitter/tree-sitter |
| Tree-sitter Rust grammar and queries | 0.24.2 | MIT | https://github.com/tree-sitter/tree-sitter-rust |
| Tree-sitter JavaScript grammar and queries | 0.25.0 | MIT | https://github.com/tree-sitter/tree-sitter-javascript |
| Tree-sitter TypeScript grammar and queries | 0.23.2 | MIT | https://github.com/tree-sitter/tree-sitter-typescript |
| Tree-sitter Python, Go, JSON, Bash, HTML, CSS, C, C++, C#, Java, Ruby and PHP grammars and queries | pinned in `Cargo.lock` | MIT | https://github.com/tree-sitter |
| Tree-sitter TOML, Markdown, YAML, Swift, SQL, Lua, Nix, Make and Containerfile grammars and queries | pinned in `Cargo.lock` | MIT-compatible; see each crate | Crate repositories recorded in `Cargo.lock` |
| Tree-sitter Kotlin grammar | 1.1.0 | MIT | https://github.com/tree-sitter-grammars/tree-sitter-kotlin |

Zuse uses the following editor foundations. The component base is maintained in Zkit; its source lineage and original Apache-2.0 notices are retained in that repository.

| Component | Version | License | Source |
| --- | --- | --- | --- |
| gpui-base | 0.5.2 (Zkit snapshot) | Apache-2.0 | https://github.com/opcodehq/zkit |
| mermaid-rs-renderer | 0.3.1 | MIT | https://github.com/1jehuang/mermaid-rs-renderer |
| Ropey | 2.0.0-beta.1 | MIT | https://github.com/cessen/ropey |

Zuse source code is licensed under the terms in `LICENSE`. Bundled third-party components retain their respective licenses and notices.

## Speech recognition

On-device dictation is built on these components, compiled from the source in the pinned `transcribe-cpp-sys` crate. Their complete licenses are in `crates/speech/THIRD_PARTY_LICENSES.md`.

| Component | Version | License | Source |
| --- | --- | --- | --- |
| transcribe.cpp | 0.6.0 | MIT | https://github.com/handy-computer/transcribe.cpp |
| ggml | bundled with transcribe.cpp | MIT | https://github.com/ggml-org/ggml |
| miniz | bundled with transcribe.cpp | MIT | https://github.com/richgel999/miniz |
| Silero VAD | bundled with transcribe.cpp | MIT | https://github.com/snakers4/silero-vad |

Speech models are not part of Zuse. They are downloaded when a person asks for them:

| Model | License | Source |
| --- | --- | --- |
| Cohere Transcribe 2.0 Nano | Apache-2.0 | https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano |
| Whisper large v3 turbo | MIT | https://huggingface.co/openai/whisper-large-v3-turbo |

## Spelling

Spelling in the desktop composer uses the
[spellbook](https://github.com/helix-editor/spellbook) crate 0.4.2 (MPL-2.0),
consumed unmodified from crates.io. Zuse does not include an English dictionary.
When someone asks for one in Settings, the app downloads the American and
British Hunspell word lists derived from [SCOWL](http://wordlist.aspell.net),
Copyright 2000-2018 by Kevin Atkinson, unmodified from the npm packages
[`dictionary-en`](https://www.npmjs.com/package/dictionary-en/v/4.0.0) 4.0.0 and
[`dictionary-en-gb`](https://www.npmjs.com/package/dictionary-en-gb/v/3.0.0)
3.0.0, which carry their complete license and copyright notices.

## signal-hook-registry

`vendor/signal-hook-registry` is a modified copy of signal-hook-registry 1.4.8
(https://github.com/vorner/signal-hook), licensed MIT OR Apache-2.0. Its licenses
are retained in that directory and the change is described in its `README-ZUSE.md`.

## Symbols

Zuse bundles the SVG icon set and filename/folder associations from
[Symbols](https://github.com/miguelsolorio/vscode-symbols/tree/296ef1b62287fb2315cb5651e552e09e8c8e1de8).
Symbols is MIT licensed. The complete upstream license and copyright notice is
retained at `crates/ui/assets/file-icons/LICENSE.symbols`.

## gemoji

The composer's `:shortcode:` emoji table (`crates/ui/src/composer/emoji.tsv`)
is derived from `db/emoji.json` in
[gemoji](https://github.com/github/gemoji/tree/fadaeaf1f1a9be82b321316a6c5502e43138b2f6),
reduced to each emoji and its aliases. gemoji is MIT licensed, Copyright (c)
2019 GitHub, Inc. The complete upstream license is retained at
`crates/ui/src/composer/LICENSE.gemoji`.

## Bundled theme palette adaptations

Zeron includes manually curated palette adaptations derived from the projects
below. The source repository and exact audited revision are also embedded in
each resolved theme variant. These projects are not affiliated with or endorsed
by Zeron. Their names identify the corresponding palette adaptations.

| Theme project | Audited revision | License and upstream notice |
| --- | --- | --- |
| Catppuccin for VS Code | `befc9e6fc41980f4241408f7049755d47c06ff45` | [MIT](https://github.com/catppuccin/vscode/blob/befc9e6fc41980f4241408f7049755d47c06ff45/LICENSE) |
| Flexoki | `8d723bac4a9ac46adfdf99d42155286977aac72a` | [MIT](https://github.com/kepano/flexoki/blob/8d723bac4a9ac46adfdf99d42155286977aac72a/LICENSE) |
| Everforest | `85a86eb62409e3ec88713bff3d1b9d7374e112e4` | [MIT](https://github.com/sainnhe/everforest/blob/85a86eb62409e3ec88713bff3d1b9d7374e112e4/LICENSE) |
| Tokyo Night VS Code Theme | `7c0f11eaef322f293621ca7befe462214b7ea468` | [MIT](https://github.com/tokyo-night/tokyo-night-vscode-theme/blob/7c0f11eaef322f293621ca7befe462214b7ea468/LICENSE.txt) |
| Dracula for Visual Studio Code | `1b9ecf4d7e0c8cc2e2e890a7a41ad1db5fff1e6c` | [MIT](https://github.com/dracula/visual-studio-code/blob/1b9ecf4d7e0c8cc2e2e890a7a41ad1db5fff1e6c/LICENSE) |
| GitHub VS Code Theme | `cd78e5e4e7bcf132a6f428ae0f32264bb1b729cf` | [MIT](https://github.com/primer/github-vscode-theme/blob/cd78e5e4e7bcf132a6f428ae0f32264bb1b729cf/LICENSE) |
| Ayu for VS Code | `444ef92911cb75c3933c8003e3a7c79b6b6c914f` | [MIT](https://github.com/ayu-theme/vscode-ayu/blob/444ef92911cb75c3933c8003e3a7c79b6b6c914f/LICENSE) |
| Gruvbox Theme | `ca3b8ad203e84a884ca33fb84b5795cf43032709` | [MIT](https://github.com/jdinhify/vscode-theme-gruvbox/blob/ca3b8ad203e84a884ca33fb84b5795cf43032709/LICENSE) |
| Rosé Pine for VS Code | `d8f5ebe8e096fa833e997c07eb7685ee1677a4ba` | [MIT](https://github.com/rose-pine/vscode/blob/d8f5ebe8e096fa833e997c07eb7685ee1677a4ba/LICENSE) |
| Nord Visual Studio Code | `8ead09822c02d0d49d0f764104505e5a34d3689f` | [MIT](https://github.com/nordtheme/visual-studio-code/blob/8ead09822c02d0d49d0f764104505e5a34d3689f/license) |
| One Dark Pro | `e6ccf638d5b69aa38cd1005edb0ee7ba7ef6fedc` | [MIT](https://github.com/Binaryify/OneDark-Pro/blob/e6ccf638d5b69aa38cd1005edb0ee7ba7ef6fedc/LICENSE.txt) |

The palette values are adapted under the corresponding upstream license. The
linked license pages contain each project's copyright and permission notice and
are pinned to the same revision as the adapted source.

Copyright notices retained from those pinned upstream licenses:

- Copyright (c) 2015 - present Microsoft Corporation
- Copyright (c) 2021 Catppuccin
- Copyright (c) 2023 Steph Ango
- Copyright (c) 2019 sainnhe
- Copyright (c) 2018-present Enkia
- Copyright (c) 2016 Dracula Theme
- Copyright (c) 2020 Primer
- Copyright (c) 2016 Ike Kurghinyan
- Copyright © 2017 JD
- Copyright (c) 2021 Rosé Pine
- Copyright (c) 2016-present Sven Greb <development@svengreb.de> (https://www.svengreb.de)
- Copyright (c) 2013-2022 Binaryify
- Copyright (c) 2015 Mahmoud Ali
- Copyright (c) 2018 Sarah Drasner
- Copyright (c) 2015-2017 JohnPapa.net, LLC
- Copyright (c) 2017-present Olaolu Olawuyi
- Copyright (c) 2019 Robb Owen
- Copyright (c) 2018 Wes Bos, Roberto Achar
- Copyright (c) 2017 <eliverlara@gmail.com>

The common MIT permission notice for the adaptations above follows:

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the “Software”), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in
> all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED “AS IS”, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

it should also be MIT licensed. Zeron is distributed under MIT terms.

## mermaid-rs-renderer

MIT License

Copyright (c) 2026 mermaid-rs-renderer contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Native browser host

The macOS browser uses [Wry 0.56.0](https://github.com/tauri-apps/wry/tree/wry-v0.56.0)
(MIT OR Apache-2.0) to host the system WebKit engine, with the `objc2` family
of bindings (MIT) and `block2` (MIT). Exact versions and transitive dependencies
are pinned in `Cargo.lock`. The browser integration is independently written
Zeron code.

The Zui native overlay renderer adapts Apache-2.0 GPUI code from
[`egoist/zed` at `57bd4fe`](https://github.com/egoist/zed/tree/57bd4fe181639797d395978d5de17bc9e10a6219/crates/gpui_macos).
Attribution is retained in the pinned Zui dependency’s `NOTICE`.

## Desktop dictation

Microphone capture uses cpal 0.17.3 (Apache-2.0), and audio resampling uses rubato 0.16.2 (MIT). Exact versions and transitive dependencies are pinned in `Cargo.lock`. Transcription uses the signed-in Codex account; the application does not bundle or download a local speech model or ONNX runtime.

## Bezel thinking orbs

`crates/orb/` and `crates/ui/src/orb/` were extracted from Bezel
(https://github.com/clearloop/bezel), revision
`6141af9c16f7353cdf36003f7404e0a94566a163`, `crates/agent/src/orbs/`.
This code is compiled into the desktop app and, through the mobile core,
the iOS app; Bezel is not a dependency. The upstream module is a port of
gpui-thinking-orbs (https://github.com/FrancoEscob/gpui-thinking-orbs), itself
a port of Jakub Antalik's thinking-orbs
(https://github.com/Jakubantalik/thinking-orbs); the orb algorithms and
per-state tunings originate there. All three are MIT-licensed. Original
attribution comments are retained. The iOS app carries this notice as
`Voice/ThinkingOrbs-LICENSE.txt`.

MIT License

Copyright (c) 2026 clearloop
Copyright (c) 2026 Wing (portions extracted from zeronsh/comet)
Copyright (c) 2026 gpui-thinking-orbs contributors
Copyright (c) 2026 Jakub Antalik

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Codex native voice protocol

The bounded helper control protocol and native runtime environment in
`crates/voice-media/src/lib.rs` are adapted from OpenAI Codex
`rust-v0.159.0` (`377f7f557a6bdea0f3a2d26d4d899c66db4789d0`),
`codex-rs/realtime-webrtc/src/{protocol,client,linux_alsa}.rs`.
Copyright 2025 OpenAI. Licensed under the Apache License, Version 2.0.
Upstream NOTICE: "OpenAI Codex. Copyright 2025 OpenAI."
Zeron runs the helper of the user's separately installed standalone Codex, on
every platform; Zeron packages do not contain or redistribute Codex binaries or
its native audio runtime. This adaptation uses asynchronous bounded pipes and
the Zeron engine's owner leases. The iOS voice endpoint
(`apps/ios/Zeron/Voice/CodexVoicePeer.swift`) implements the transport behavior
described by `codex-rs/voice-host/src/transport.rs` at
`a956835d020762cb2b570053af06f643a11c0ecc` without copying its code.

Voice sessions use OpenAI's service under the user's own ChatGPT-authenticated
Codex account and OpenAI's terms; this license covers the adapted code only.
OpenAI, ChatGPT and Codex are trademarks of OpenAI. Zeron is not affiliated
with or endorsed by OpenAI. The license text follows.

                                 Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

1.  Definitions.

    "License" shall mean the terms and conditions for use, reproduction,
    and distribution as defined by Sections 1 through 9 of this document.

    "Licensor" shall mean the copyright owner or entity authorized by
    the copyright owner that is granting the License.

    "Legal Entity" shall mean the union of the acting entity and all
    other entities that control, are controlled by, or are under common
    control with that entity. For the purposes of this definition,
    "control" means (i) the power, direct or indirect, to cause the
    direction or management of such entity, whether by contract or
    otherwise, or (ii) ownership of fifty percent (50%) or more of the
    outstanding shares, or (iii) beneficial ownership of such entity.

    "You" (or "Your") shall mean an individual or Legal Entity
    exercising permissions granted by this License.

    "Source" form shall mean the preferred form for making modifications,
    including but not limited to software source code, documentation
    source, and configuration files.

    "Object" form shall mean any form resulting from mechanical
    transformation or translation of a Source form, including but
    not limited to compiled object code, generated documentation,
    and conversions to other media types.

    "Work" shall mean the work of authorship, whether in Source or
    Object form, made available under the License, as indicated by a
    copyright notice that is included in or attached to the work
    (an example is provided in the Appendix below).

    "Derivative Works" shall mean any work, whether in Source or Object
    form, that is based on (or derived from) the Work and for which the
    editorial revisions, annotations, elaborations, or other modifications
    represent, as a whole, an original work of authorship. For the purposes
    of this License, Derivative Works shall not include works that remain
    separable from, or merely link (or bind by name) to the interfaces of,
    the Work and Derivative Works thereof.

    "Contribution" shall mean any work of authorship, including
    the original version of the Work and any modifications or additions
    to that Work or Derivative Works thereof, that is intentionally
    submitted to Licensor for inclusion in the Work by the copyright owner
    or by an individual or Legal Entity authorized to submit on behalf of
    the copyright owner. For the purposes of this definition, "submitted"
    means any form of electronic, verbal, or written communication sent
    to the Licensor or its representatives, including but not limited to
    communication on electronic mailing lists, source code control systems,
    and issue tracking systems that are managed by, or on behalf of, the
    Licensor for the purpose of discussing and improving the Work, but
    excluding communication that is conspicuously marked or otherwise
    designated in writing by the copyright owner as "Not a Contribution."

    "Contributor" shall mean Licensor and any individual or Legal Entity
    on behalf of whom a Contribution has been received by Licensor and
    subsequently incorporated within the Work.

2.  Grant of Copyright License. Subject to the terms and conditions of
    this License, each Contributor hereby grants to You a perpetual,
    worldwide, non-exclusive, no-charge, royalty-free, irrevocable
    copyright license to reproduce, prepare Derivative Works of,
    publicly display, publicly perform, sublicense, and distribute the
    Work and such Derivative Works in Source or Object form.

3.  Grant of Patent License. Subject to the terms and conditions of
    this License, each Contributor hereby grants to You a perpetual,
    worldwide, non-exclusive, no-charge, royalty-free, irrevocable
    (except as stated in this section) patent license to make, have made,
    use, offer to sell, sell, import, and otherwise transfer the Work,
    where such license applies only to those patent claims licensable
    by such Contributor that are necessarily infringed by their
    Contribution(s) alone or by combination of their Contribution(s)
    with the Work to which such Contribution(s) was submitted. If You
    institute patent litigation against any entity (including a
    cross-claim or counterclaim in a lawsuit) alleging that the Work
    or a Contribution incorporated within the Work constitutes direct
    or contributory patent infringement, then any patent licenses
    granted to You under this License for that Work shall terminate
    as of the date such litigation is filed.

4.  Redistribution. You may reproduce and distribute copies of the
    Work or Derivative Works thereof in any medium, with or without
    modifications, and in Source or Object form, provided that You
    meet the following conditions:

    (a) You must give any other recipients of the Work or
    Derivative Works a copy of this License; and

    (b) You must cause any modified files to carry prominent notices
    stating that You changed the files; and

    (c) You must retain, in the Source form of any Derivative Works
    that You distribute, all copyright, patent, trademark, and
    attribution notices from the Source form of the Work,
    excluding those notices that do not pertain to any part of
    the Derivative Works; and

    (d) If the Work includes a "NOTICE" text file as part of its
    distribution, then any Derivative Works that You distribute must
    include a readable copy of the attribution notices contained
    within such NOTICE file, excluding those notices that do not
    pertain to any part of the Derivative Works, in at least one
    of the following places: within a NOTICE text file distributed
    as part of the Derivative Works; within the Source form or
    documentation, if provided along with the Derivative Works; or,
    within a display generated by the Derivative Works, if and
    wherever such third-party notices normally appear. The contents
    of the NOTICE file are for informational purposes only and
    do not modify the License. You may add Your own attribution
    notices within Derivative Works that You distribute, alongside
    or as an addendum to the NOTICE text from the Work, provided
    that such additional attribution notices cannot be construed
    as modifying the License.

    You may add Your own copyright statement to Your modifications and
    may provide additional or different license terms and conditions
    for use, reproduction, or distribution of Your modifications, or
    for any such Derivative Works as a whole, provided Your use,
    reproduction, and distribution of the Work otherwise complies with
    the conditions stated in this License.

5.  Submission of Contributions. Unless You explicitly state otherwise,
    any Contribution intentionally submitted for inclusion in the Work
    by You to the Licensor shall be under the terms and conditions of
    this License, without any additional terms or conditions.
    Notwithstanding the above, nothing herein shall supersede or modify
    the terms of any separate license agreement you may have executed
    with Licensor regarding such Contributions.

6.  Trademarks. This License does not grant permission to use the trade
    names, trademarks, service marks, or product names of the Licensor,
    except as required for reasonable and customary use in describing the
    origin of the Work and reproducing the content of the NOTICE file.

7.  Disclaimer of Warranty. Unless required by applicable law or
    agreed to in writing, Licensor provides the Work (and each
    Contributor provides its Contributions) on an "AS IS" BASIS,
    WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
    implied, including, without limitation, any warranties or conditions
    of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
    PARTICULAR PURPOSE. You are solely responsible for determining the
    appropriateness of using or redistributing the Work and assume any
    risks associated with Your exercise of permissions under this License.

8.  Limitation of Liability. In no event and under no legal theory,
    whether in tort (including negligence), contract, or otherwise,
    unless required by applicable law (such as deliberate and grossly
    negligent acts) or agreed to in writing, shall any Contributor be
    liable to You for damages, including any direct, indirect, special,
    incidental, or consequential damages of any character arising as a
    result of this License or out of the use or inability to use the
    Work (including but not limited to damages for loss of goodwill,
    work stoppage, computer failure or malfunction, or any and all
    other commercial damages or losses), even if such Contributor
    has been advised of the possibility of such damages.

9.  Accepting Warranty or Additional Liability. While redistributing
    the Work or Derivative Works thereof, You may choose to offer,
    and charge a fee for, acceptance of support, warranty, indemnity,
    or other liability obligations and/or rights consistent with this
    License. However, in accepting such obligations, You may act only
    on Your own behalf and on Your sole responsibility, not on behalf
    of any other Contributor, and only if You agree to indemnify,
    defend, and hold each Contributor harmless for any liability
    incurred by, or claims asserted against, such Contributor by reason
    of your accepting any such warranty or additional liability.

END OF TERMS AND CONDITIONS

APPENDIX: How to apply the Apache License to your work.

      To apply the Apache License to your work, attach the following
      boilerplate notice, with the fields enclosed by brackets "[]"
      replaced with your own identifying information. (Don't include
      the brackets!)  The text should be enclosed in the appropriate
      comment syntax for the file format. We also recommend that a
      file or class name and description of purpose be included on the
      same "printed page" as the copyright notice for easier
      identification within third-party archives.

Copyright 2025 OpenAI

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

       http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.

## WebRTC for iOS voice

The iOS app links the WebRTC XCFramework from the `stasel/WebRTC` Swift package,
pinned to 150.0.0 (binary SHA-256
`f9890492b0016e4c88ab20f07867b8b420054caedc8a692b2ec6ac041f3cf6b2`), a build of
Google's WebRTC: https://github.com/stasel/WebRTC/tree/150.0.0. WebRTC is
licensed under the BSD 3-Clause License, "Copyright (c) 2011, The WebRTC project
authors. All rights reserved.", with Google's additional patent grant:
https://webrtc.org/support/license. The full license text ships in the iOS app
as `Voice/WebRTC-LICENSE.txt`. The binary also contains WebRTC's own bundled
third-party components (such as BoringSSL, libsrtp, Opus, libyuv and Abseil)
under their respective licenses; see the WebRTC source tree's `third_party/`
for each license.

## Model SDK transport

The Zuse harness implements native model HTTP transports in Rust. Its dependency licenses are covered by the Rust dependency notices above. It no longer distributes a JavaScript model transport bundle.

## Hugeicons controls

Native and browser control glyphs use Hugeicons. The bundled free vectors come from `@hugeicons/core-free-icons` 4.2.1 (MIT), with their export mapping and package provenance in `crates/icons/`. The complete notice is retained in `crates/icons/LICENSE.Hugeicons`. Provider marks and file-identity artwork retain their existing notices. Licensed builds may prepare `@hugeicons-pro/core-solid-rounded` using the build operator's license; those source assets are kept in build output and are not part of this source distribution.

## Managed remote connector

Managed remote access downloads the unmodified cloudflared 2026.7.2 runtime from [Cloudflare's release](https://github.com/cloudflare/cloudflared/releases/tag/2026.7.2), with pinned SHA256 checksums for supported platforms. cloudflared is maintained by Cloudflare and contributors and licensed under [Apache-2.0](https://github.com/cloudflare/cloudflared/blob/2026.7.2/LICENSE). Its [source and notices](https://github.com/cloudflare/cloudflared/tree/2026.7.2) remain available with that release.

## Model maker marks

The DeepSeek, Kimi, GLM, Qwen and MiniMax marks shown in the model picker
(`crates/ui/assets/icons/{deepseek,kimi,glm,qwen,minimax}-mark.svg`) are
adapted from `@lobehub/icons-static-svg` 1.107.0, MIT License, Copyright (c)
LobeHub. The marks remain trademarks of their respective owners.

## File tree icons

The complete file icon set and filename/extension associations are adapted from
`@pierre/trees` 1.0.0-beta.5, copyright Pierre Computer Company, under Apache-2.0.
SVG colors are adapted to the application palette. The package license and notice
are retained in `crates/icons/assets/files/LICENSE` and `NOTICE`.

Plugin brand images are bundled from the same public integrations logo service used by the existing Zuse application (`https://integrations.sh/logo/`). Brand images identify their respective integrations; their trademarks remain with their owners.

## Cloud provider protocol

The selected Boxd protobuf field definitions in `crates/cloud/src/providers/boxd_wire.rs`
are adapted from the MIT-licensed `@boxd-sh/sdk` version 0.2.14, copyright 2026 Azin.
The full notice is retained in `crates/cloud/src/providers/LICENSE.boxd`.
Source: https://registry.npmjs.org/@boxd-sh/sdk/0.2.14.

## Archive icons

Archive, archive and restore action artwork comes from `@hugeicons/core-free-icons` 4.2.1, under the [MIT license](https://hugeicons.com/license-agreement). The copyright and permission notice is retained in [crates/icons/LICENSE-HUGEICONS](crates/icons/LICENSE-HUGEICONS).

## Interface translations and CJK fonts

The Fluent catalogs adapt Zuse desktop translations from `swarajbachu/zuse` at
`a0155d2dd11f07495a99d3737c9bd40a5c8b4508` under AGPL-3.0-only. Simplified and
Traditional Chinese include liuweifeng's native-speaker corrections and follow-up
fixes from [PR #952](https://github.com/swarajbachu/zuse/pull/952), pinned to
`liuweifeng/zuse` at `0526c0854b75501b5d7dc7d917a06fd2c7be4231`. Original Zuse
translation contributors retain their attribution. `crates/i18n/migration.json`
records imported keys, source revisions, and original translation fingerprints.

Regional interface font subsets derive from [Noto Sans CJK 2.004](https://github.com/notofonts/noto-cjk/releases/tag/Sans2.004),
Copyright 2014–2021 Adobe, under the SIL Open Font License 1.1. The modified fonts
are named Zuse CJK SC, TC, JP, KR, and Zuse Korean Fallback.
The latter retains all modern Hangul syllables and Korean Jamo for user text. Their license and source fingerprints are in
`crates/viewport/assets/fonts/LICENSE.NotoCJK` and `sources.json`.

The full Zuse CJK Fallback face combines Droid Sans and Droid Sans Fallback Full
from `google-droid-sans-fonts-20200215-9.amzn2023.0.2`, Copyright 2005–2008 The
Android Open Source Project, under Apache-2.0. CJK outlines are scaled to common
font units and unencoded glyphs and hints are removed. The full license and notice
are retained in `crates/viewport/assets/fonts/NOTICE.Droid`; source and derivative
fingerprints are in `sources.json`.

## Executor v2

The cloud plugin worker embeds the Executor SDK from
https://github.com/UsefulSoftwareCo/executor at revision
`50bea37fe5d146701990901a878ea940c5012564`, through the Zuse adapter originally
vendored at `swarajbachu/zuse` revision `e98e3050e65532f3222d56d8d0a47d45990a6bf4`.
The retained source archive and checksum are in
`packages/executor-v2/vendor/provenance.json`. Generated bundles retain inline
third-party legal comments; build dependencies and their patches are pinned in
`packages/executor-v2/toolchain`.

## Cloud screenshot encoding

Images sent to a cloud computer are scaled with fast_image_resize
(https://github.com/Cykooz/fast_image_resize, MIT OR Apache-2.0) and encoded
with jpeg-encoder (https://github.com/vstroebel/jpeg-encoder, MIT OR
Apache-2.0, with parts under the IJG license). This software is based in part
on the work of the Independent JPEG Group.

## Agent skills

The development skills in `.agents/skills` are copied from these repositories,
some with changes for Zuse. They are used to work on this repository and are not
part of the application. All are under the MIT license.

| Skills | Source | Copyright |
| --- | --- | --- |
| `babysit-pr`, `catch-up`, `council`, `file-pr`, `full-send`, `full-stop`, `leaving-pr-comments`, `modernize`, `sol-loop`, `takeover` | https://github.com/t3dotgg/tstack at `b4260d887cf22bd26617cdf86847138577d46414` | Copyright (c) 2026 Theo Browne |
| `improve-codebase-architecture`, `codebase-design`, `domain-modeling`, `grilling` | https://github.com/mattpocock/skills at `295a2de07ad67c3a37665d2784377a030dcffac4` | Copyright (c) 2026 Matt Pocock |
| `thermo-nuclear-code-quality-review` | https://github.com/cursor/plugins at `f99500fad55ea7f3fd1e54fc392364c0762321bc` | Copyright (c) 2026 Cursor |
| `unslop` | https://github.com/cursor/plugins at `f99500fad55ea7f3fd1e54fc392364c0762321bc` | Copyright (c) 2026 Lauren Tan |
| `i-have-adhd` | https://github.com/ayghri/i-have-adhd at `658a9d0ff51e087300d864d8fa3569426337f997` | Copyright (c) 2026 Ayoub Ghriss |

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Zapper mascots

The morphing bodies and the way faces turn on them follow Bloub
(https://github.com/jeremy-prt/bloub).

MIT License

Copyright (c) 2026 Jérémy Perret

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

---

The block eyes follow the Blocks pack of Winkfold
(https://github.com/AdityaKodez/winkfold).

MIT License

Copyright (c) 2026 Aditya (adityakodez)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
