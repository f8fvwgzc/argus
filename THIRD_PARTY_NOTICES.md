# Third-party notices

Argus includes code ported or copied from the projects below. Each such file names its source
in a header comment. Libraries that are linked, not copied, are listed at the end.

## ADAR

- Source: https://github.com/mikelgarciaurbina/adar
- Licence: MIT
- Ported into:
  - `crates/argus-projects/src/agents.rs`: the agent attribution chain (Co-authored-by trailer
    patterns, branch-name prefixes, agent folder paths), from `src/shared/agents.ts`.
  - `crates/argus-projects/src/review.rs`: the work review (merge-base with the default branch, a
    snapshot tree of uncommitted work through a temporary `GIT_INDEX_FILE`, generated-file folding,
    numstat), from `src/main/git/read/workReview.ts`.
  - `crates/argus-projects/src/git.rs`: the `git worktree list --porcelain` parsing and the
    read-only git calls with `GIT_OPTIONAL_LOCKS=0`, from `src/main/git/read/worktrees.ts` and
    `src/main/git/read/activity.ts`.
  - `desktop/src/ui/projects/lanes.rs`: the lane layout of the commit graph (`computeGraph`)
    and its geometry constants, from `src/renderer/src/components/graph/layout.ts` and
    `graph/geometry.ts`.
- The ADAR name and logo are not used.

```
MIT License

Copyright (c) 2026 Mikel García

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
```

## Wake

- Source: https://github.com/iAmCorey/Wake
- Licence: MIT
- Ported into Argus.app, which follows Wake's user interface:
  - `desktop/src/theme.rs`: the type sizes, spacing and radii, from `crates/wake/src/theme.rs`.
  - `desktop/src/ui/parts.rs`: the measures and structure of the sidebar, its toolbar, list rows, headers,
    badges, cards and empty states, from `crates/wake/src/ui.rs` and `workbench.rs`.
  - `desktop/src/ui/charts.rs`: the map of a year and the weekly bars, from `crates/wake/src/workbench.rs`.
  - `desktop/src/ui/settings.rs` and `desktop/src/ui/search.rs`: the layout of the settings window and of the
    search panel, from `crates/wake/src/settings.rs` and `workbench.rs`.
- Wake's name, logo and pictures are not used.

```
MIT License

Copyright (c) 2026 Corey Chiu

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
```

## tree-sitter-ruby

- Source: https://github.com/tree-sitter/tree-sitter-ruby (the `tree-sitter-ruby` crate 0.23)
- Licence: MIT
- Copied with small changes, each described in the file's first comment:
  - `crates/argus-index/queries/ruby.scm`: the crate's tags query (`queries/tags.scm`).
  - `crates/argus-index/queries/ruby_locals.scm`: the crate's locals query (`queries/locals.scm`).

```
The MIT License (MIT)

Copyright (c) 2016 Rob Rix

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
```

## tiny_http

- Source: https://github.com/tiny-http/tiny-http, version 0.12.0
- Licence: MIT or Apache-2.0; both texts are in `vendor/tiny_http`
- Copied into `vendor/tiny_http`, without its examples, tests, benches and TLS, and with one change in
  `src/util/task_pool.rs`: of several connections at the same moment none is left waiting.

```
Copyright (c) 2014-2019 The tiny-http contributors

Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```

## Lucide icons (in Argus.app)

- Source: https://lucide.dev, through the `gpui-kit-assets` crate 1.0.0 (Apache-2.0), which
  embeds the icon files in the app.
- Licence: ISC; the icons derived from Feather are also under MIT (Copyright (c) 2013-present
  Cole Bemis). The full list of those icons is in the crate's `LICENSE-LUCIDE`.

```
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```

## Linked libraries

The `argus` binary and Argus.app are built from crates.io crates under permissive licences
(MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0 and similar). The main ones:

| Library | Licence | Used by |
|---|---|---|
| LadybugDB (`lbug` crate and its prebuilt library) | MIT | `argus` (through `argus-store` only) |
| Tree-sitter and the grammar crates | MIT | `argus` (indexing) |
| GPUI and `gpui_platform` (Zed Industries) | Apache-2.0 | Argus.app |
| gpui-component and gpui-kit-assets | Apache-2.0 | Argus.app |
| objc2, objc2-app-kit, objc2-foundation | MIT | Argus.app (the menu-bar item) |
| anthropic (Anthropic's Rust SDK), tokio, reqwest | MIT or Apache-2.0 | `argus` (the Anthropic API) |
| ureq, serde, serde_json, futures, anyhow, libc | MIT or Apache-2.0 | both |
| quinn, rcgen, yasna (the team link: QUIC and the device certificate) | MIT or Apache-2.0 | `argus` (`argus-team`) |
| rustls, ring, rustls-webpki, subtle (TLS, also for the team link) | Apache-2.0, ISC, MIT or BSD-3-Clause | `argus` |

Each crate's own licence file ships in its source package; `cargo tree` (in the root and in
`desktop/`) lists every one with its version.

Ideas taken from other projects without copying their code (graphify, Graphiti, Headroom,
RTK and others) are credited in `docs/PRIOR_ART.md`; the phase-3 and phase-4 plans in
`docs/ROADMAP.md` say which licences allow what.
