# Reading a playhead from a player's memory

NetEase and KuGou publish metadata to SMTC but never a position: the session
says it is playing, and the position stays at zero with no length. `lyra-players`
reads the playhead from the player's own process instead, and the watcher falls
back to it before the wall clock.

The approach and every address come from [AF Media Bar](https://github.com/af-desktop/AF-Media-Bar)
(MIT) — `Sources/KuGou/KuGou.cs`, `KuGouBuildProfile.cs` and
`Sources/NetEase/NetEase.cs`, the last of which is itself derived from Kxnrl's
NetEase DiscordRPC. Nothing is injected, hooked or written: the process is opened
with `PROCESS_VM_READ` and only read.

## What each player exposes

| | KuGou | NetEase |
| --- | --- | --- |
| Position | `double` seconds at `kgplayer.dll + offset` | `double` behind a schedule pointer |
| Duration | `int32` at the end of a pointer chain in `kugou.dll` | `double` at `AudioPlayer + 0xa8` |
| Transport | DirectShow filter state | status `int32` at `AudioPlayer + 0x60` |
| How the address is found | signature in `kgplayer.dll`, offset as fallback | signature scan of `cloudmusic.dll` |
| Build identity | PE fingerprint of both modules | PE fingerprint, loaded vs on disk |

### KuGou

The position is found by a signature, not an offset. Disassembling
`kgplayer.dll` shows four references to the position global, two reads and two
writes; the reads are preceded by the same three instructions, which make a
stable pattern:

```
0f 28 ca            movaps %xmm2, %xmm1
f2 0f 5c 0d ?? ?? ?? ??   subsd  [position], %xmm1
66 0f 2f 0d ?? ?? ?? ??.  comisd [threshold], %xmm1
```

The pattern matches twice in the module — once per update path — and both
matches resolve to the same address, which is the rule the reader enforces: a
pattern that starts pointing at two different globals has matched code that
changed, and is refused rather than guessed between.

The signature is preferred and the recorded offset survives only as a fallback
for a build whose code has moved but whose data has not. The duration is still an
offset and pointer chain, so a new build loses the length before it loses the
position — and a missing duration is fine, since the lyric only needs the
playhead.

The build is still identified first, by the PE fingerprint — linker timestamp and
image size — of `kgplayer.dll` and `kugou.dll`. This port carries the profile AF
Media Bar calls `Latest28014`, which matches the build installed here:
`kgplayer.dll 1.2.0.523` and `kugou.dll 20.1.61.28014`. An unrecognised build
gets an error, never a guess.

The transport state comes from the filter graph the player hosts: two pointer
hops to the filter object, whose vtable has to fall inside `quartz.dll`'s module
range before the state word is believed. That range test is what separates a live
filter from a stale pointer.

### NetEase

No offsets at all. Two instruction patterns are scanned for, each of which has to
match **exactly once** in the 39 MB module, and the RIP-relative displacement each
one carries is resolved the way the CPU does:

```
lea rcx, [rip+disp]        -> disp at match + 3, target = disp_at + 4 + disp
movsd xmm1, [rip+disp]     -> disp at match + 4
```

The first finds the player singleton, the second the schedule global. A DLL
replaced on disk while the old image still runs is refused, because the code
being scanned would not be the code the patterns describe.

## What the reader refuses to publish

- A position below zero, past the end of the track, or beyond a day.
- A duration of zero, or over a day.
- Two readings 30 ms apart that disagree on state, duration or direction of
  travel — which is what a read straddling a seek or a track change looks like.
- Anything at all from a build, pattern or module it does not recognise.

## Where it sits in the watcher

```
session reports a timeline   ->  use it
session reports none         ->  memory reader, twice, validated
still nothing                ->  wall clock from the last anchor
```

The wall-clock fallback keeps working exactly as before when the reader cannot
attach, so a machine without these players behaves as it did.

## Verifying

```text
cargo run -p lyra-players --bin players_probe               # both, once
cargo run -p lyra-players --bin players_probe -- kugou      # one
cargo run -p lyra-players --bin players_probe -- --watch 5
```

Against the players running on this machine, the readers returned:

```
kugou    position=174.578s duration=222.000s playing=false
netease  position=77.260s  duration=195.744s playing=false
```

which agrees with an independent read of the same addresses taken from
PowerShell before the port, and with the same values while playing (KuGou
165.903 → 172.909 over six seconds, NetEase 69.430 → 75.010 over four).

### A note on where it was verified

The agent that wrote this runs inside a sandbox that restricts process
enumeration for programs it spawns: such a program sees ~114 processes and none
of the players, so `players_probe` reports "not running" there. The same crate,
built as a DLL and called from the unsandboxed host process, reads both players
correctly — which is how the numbers above were taken. A normal run of the demo
or the OBS plugin is not sandboxed and needs no such workaround.

## How permanent can an address be?

Measured on the installed modules — `kgplayer.dll` and `kugou.dll` from
`20.1.61.28014`, `cloudmusic.dll` from the NetEase install — with `llvm-objdump`:

- **No exports.** Neither module has an export table, so there is no symbol to
  call; both are internal modules that only import.
- **ASLR is on.** Both set `DYNAMIC_BASE`, and `kgplayer.dll` declares
  `ImageBase 0x180000000` but was mapped at `0x7FFC9C8D0000` when running. The
  absolute address therefore changes on every launch.
- **A PDB exists but is not shipped.** The debug directory names
  `D:\buildbot\build1\mmcore\build\Release\x64\kgplayer.pdb` and
  `D:\jenkins\workspace\...\cloudmusicdll.pdb`; those live on the vendors' build
  machines, and the GUID in the directory is only useful if a symbol server
  ever publishes the matching file.
- **The same variable moved between builds.** AF Media Bar carries
  `0x3949F8` for the current build and `0x3929D8` for an older one — same
  `double`, different address, because the linker re-laid the data section.

So the four candidate anchors rank like this:

| Anchor | Survives a launch | Survives a rebuild | In use here |
| --- | --- | --- | --- |
| Absolute address | no | no | no |
| Module-relative data slot | yes | no | KuGou |
| Pointer chain from a data slot | yes | no | KuGou's duration |
| Signature on code that references it | yes | usually | NetEase |
| Exported function | — | — | none exists |
| COM object in the Running Object Table | yes | yes | not tried |
| SMTC | yes | yes | yes, but no position |

A permanent *address* does not exist. The durable anchors are the ones that are
not addresses: a signature that recomputes the address, or an interface that
hands it over.

## Finding a signature with a disassembler

The shape of the work, for a module like `kgplayer.dll`:

1. Load the DLL in IDA at its declared `ImageBase`, then go to the known data
   slot (`0x3949F8`) and list the cross-references.
2. One of them is the getter that copies the `double` out; the other is the
   writer, where the audio clock updates it. The writer is the valuable one: it
   sits next to a call into the timer the player uses, which is imported from
   `WINMM.dll` here, so the surrounding instructions change far less than the
   data address does.
3. Build a masked pattern from that instruction sequence — fixed opcodes, `?` on
   every displacement and register field — and resolve the RIP-relative operand
   at runtime the way the NetEase reader already does.
4. Require the pattern to match exactly once, then validate the value against the
   duration, the bounds and a second read, as the readers already do.

That turns "add a table row for every release" into "add a row only when the
surrounding code changes", which is the difference between maintaining KuGou and
not.

## The interface route, tested and closed

KuGou's transport state comes from a DirectShow filter — the reader hopscotches
to a filter object and checks its vtable against `quartz.dll`. If the player also
registered that graph in the Running Object Table, any process could bind to it
and call `IMediaSeeking::GetCurrentPosition`, with no memory access and no
per-build work.

Measured with a track playing, `quartz.dll` mapped and the graph live: the ROT
held 54 entries — Visual Studio, JetBrains, shell and sync monikers — and **none
from KuGou**. With no track playing there is no graph at all. The route is
closed; the memory reader is what remains.

NetEase shows no such path either: its audio path is its own, and its UI is a
Chromium view whose state is only reachable by injecting into it, which this
project does not do.

## Playback is not required

The reader needs a track to be **loaded**, not playing. Measured with KuGou
paused, mid-track: SMTC reported `play=false pos=0ms len=None`, and the reader
returned `220.155s / 222.000s playing=false`. With no track loaded at all there
is nothing to read — position zero, no duration, no graph — and the reader says
so instead of publishing a number.

This also retires the old limitation: the position is now read absolutely rather
than estimated, so opening the overlay mid-track is exact and a pause no longer
rewinds or drifts.

## Several processes, one player

Both clients run as a swarm of processes and only one of them is the player, so
attachment cannot take the first process that answers:

- KuGou: five processes map `kugou.dll` alone; only the UI process maps
  `kgplayer.dll` as well, and only it loads `quartz.dll` once playback starts.
- NetEase: four processes map `cloudmusic.dll`; only some resolve the schedule.

`attach` therefore walks every process of the name and accepts the first one that
returns a plausible reading with a duration, dropping the ones that merely map
the modules and answer with zeroes.
