# Third-party notices

Lyra is licensed under MIT OR Apache-2.0. Lyra ports parts of its source from other projects or follows them closely, and
those parts keep the notices below.

The DLLs link crates that live outside this repository. A release
archive carries their licences, and that of the Rust standard library, in its
`licenses` folder; `scripts/release.ps1` collects them.

## WXRIW/QQMusicDecoder

<https://github.com/WXRIW/QQMusicDecoder>, MIT.

`crates/lyra-parse/src/qdec/` is a Rust port of `DESHelper.cs`. That file adapts
`des.c` from Brad Conte's
[crypto-algorithms](https://github.com/B-Con/crypto-algorithms), which is in the
public domain.

> Copyright (c) 2023 WXRIW

The MIT licence text is at the end of this file.

## af-desktop/AF-Media-Bar

<https://github.com/af-desktop/AF-Media-Bar>, MIT.

`crates/lyra-players/` is a Rust port of `Sources/KuGou/KuGou.cs`,
`KuGouBuildProfile.cs` and `Sources/NetEase/NetEase.cs`. The last of them names
Kxnrl's NetEase DiscordRPC as its own source.

> Copyright (c) 2026 AmorFate

The MIT licence text is at the end of this file.

## WXRIW/Lyricify-Lyrics-Helper

<https://github.com/WXRIW/Lyricify-Lyrics-Helper>, Apache-2.0.

> Copyright 2023 XY Wang, WXRIW

These files follow its decoders and request code in Rust:

- `crates/lyra-parse/src/krc.rs` and `qrc.rs`: the keys, the layers of the payloads
  and the grammars, as well as the grammar in `yrc.rs`;
- `crates/lyra-resolve/src/qq.rs` and `apple.rs`: the endpoints and the order of the
  requests.

The licence text is in [LICENSE-APACHE](LICENSE-APACHE).

## Binaryify/NeteaseCloudMusicApi

<https://github.com/Binaryify/NeteaseCloudMusicApi>, published on npm as MIT. The
repository is archived and empty, its licence file included.

`crates/lyra-resolve/src/netease.rs` uses the key and the request scheme it
documents.

## The MIT licence

Permission is hereby granted, free of charge, to any person obtaining a copy of this
software and associated documentation files (the "Software"), to deal in the Software
without restriction, including without limitation the rights to use, copy, modify,
merge, publish, distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice shall be included in all copies
or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE
OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
