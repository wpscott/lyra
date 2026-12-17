# Reading a playhead from a player's memory

NetEase and KuGou publish metadata to SMTC but never a position: the session
says it is playing, while the position stays at zero and the length is missing.
`lyra-players` reads the playhead from the player's own process instead, and the
watcher falls back to it before the wall clock.

The approach and every address come from
[AF Media Bar](https://github.com/af-desktop/AF-Media-Bar) (MIT):
`Sources/KuGou/KuGou.cs`, `KuGouBuildProfile.cs`, and
`Sources/NetEase/NetEase.cs`. The last of these is itself derived from Kxnrl's
NetEase DiscordRPC. Lyra injects, hooks, and writes nothing: it opens the process
with `PROCESS_VM_READ` and only reads.

## What each player exposes

| | KuGou | NetEase |
| --- | --- | --- |
| Position | `double` seconds at `kgplayer.dll + offset` | `double` behind a schedule pointer |
| Duration | `int32` at the end of a pointer chain in `kugou.dll` | `double` at `AudioPlayer + 0xa8` |
| Transport | DirectShow filter state | status `int32` at `AudioPlayer + 0x60` |
| How the address is found | signature in `kgplayer.dll`, offset as fallback | signature scan of `cloudmusic.dll` |
| Build identity | PE fingerprint of both modules | PE fingerprint, loaded vs on disk |

### KuGou

The position is found by a signature, not an offset. Disassembly of
`kgplayer.dll` shows four references to the position global: two reads and two
writes. The reads are preceded by the same three instructions, which make a
stable pattern:

```
0f 28 ca            movaps %xmm2, %xmm1
f2 0f 5c 0d ?? ?? ?? ??   subsd  [position], %xmm1
66 0f 2f 0d ?? ?? ?? ??  comisd [threshold], %xmm1
```

The pattern matches twice in the module, once per update path, and both matches
resolve to the same address. The reader enforces that rule: if the pattern
resolves to two different globals, the matched code has changed, so the reader
refuses the pattern rather than guessing between them.

The signature is preferred, and the recorded offset survives only as a fallback
for a build whose code has moved but whose data has not. Duration is still an
offset and pointer chain, so a new build loses the length before it loses the
position. A missing duration is acceptable because the lyric only needs the
playhead.

The build is identified first by the PE fingerprint of `kgplayer.dll` and
`kugou.dll`: linker timestamp and image size. Lyra carries the profile AF Media
Bar calls `Latest28014`, which matches `kgplayer.dll 1.2.0.523` and
`kugou.dll 20.1.61.28014`. An unrecognised build produces an error, never a
guess.

Transport state comes from the filter graph the player hosts: two pointer hops
to the filter object, whose vtable must fall inside `quartz.dll`'s module range
before the state word is believed. That range test separates a live filter from a
stale pointer.

### NetEase

No offsets at all. Two instruction patterns are scanned for, each of which must
match **exactly once** in the 39 MB module, and the RIP-relative displacement
each carries is resolved the way the CPU does:

```
lea rcx, [rip+disp]        -> disp at match + 3, target = disp_at + 4 + disp
movsd xmm1, [rip+disp]     -> disp at match + 4
```

The first finds the player singleton, and the second finds the schedule global. A
DLL replaced on disk while the old image still runs is refused, because the code
being scanned would not be the code the patterns describe.

## What the reader refuses to publish

- A position below zero, past the end of the track, or beyond a day.
- A duration of zero, or over a day.
- Two readings 30 ms apart that disagree on state, duration, or direction of
  travel, which is what a read straddling a seek or a track change looks like.
- Anything from a build, pattern, or module it does not recognise.

## Where it sits in the watcher

```
session reports a timeline   ->  use it
session reports none         ->  memory reader, twice, validated
still nothing                ->  wall clock from the last anchor
```

When the reader cannot attach, the wall-clock fallback continues from the last
anchor, so a machine without these players still works.

## Verifying

```text
cargo run -p lyra-players --bin players_probe               # both, once
cargo run -p lyra-players --bin players_probe -- kugou      # one
cargo run -p lyra-players --bin players_probe -- --watch 5
```

The probe reports the position, duration, and playback state for each player it
can read. Example output with a track paused in each player:

```
kugou    position=174.578s duration=222.000s playing=false
netease  position=77.260s  duration=195.744s playing=false
```

While playing, the reported positions advance with the track.

## How permanent an address can be

Inspection with `llvm-objdump` of `kgplayer.dll` and `kugou.dll` from KuGou
`20.1.61.28014`, and of NetEase's `cloudmusic.dll`, shows why fixed addresses do
not last:

- **No playhead export.** The modules do have export tables. `kgplayer.dll`
  exports audio stretching, player and encoder functions; `kugou.dll` exports
  `KugouMain`, `CreateDatabaseQueryObject`, and `RegistControlFactory`;
  `cloudmusic.dll` exports `CloudMuiscMain` and file utilities. None exposes the
  playback position.
- **ASLR is on.** The modules set `DYNAMIC_BASE`. `kgplayer.dll` declares
  `ImageBase 0x180000000`, but Windows relocates it at load, so the absolute
  address changes on every launch.
- **A PDB exists but is not shipped.** The debug directory names
  `D:\buildbot\build1\mmcore\build\Release\x64\kgplayer.pdb` and
  `D:\jenkins\workspace\...\cloudmusicdll.pdb`. Those files live on the vendors'
  build machines, and the GUID in the directory is useful only if a symbol
  server publishes the matching file.
- **The same variable moved between builds.** AF Media Bar carries `0x3949F8`
  for the current build and `0x3929D8` for an older one: the same `double` at a
  different address, because the linker re-laid the data section.

So the candidate anchors rank like this:

| Anchor | Survives a launch | Survives a rebuild | Used by Lyra |
| --- | --- | --- | --- |
| Absolute address | no | no | no |
| Module-relative data slot | yes | no | KuGou |
| Pointer chain from a data slot | yes | no | KuGou's duration |
| Signature on code that references it | yes | usually | NetEase |
| Exported function | no | no | no playhead export |
| COM object in the Running Object Table | yes | yes | not tried |
| SMTC | yes | yes | yes, but no position |

No permanent address exists. The durable anchors are not addresses: a signature
that recomputes the address, or an interface that hands it over.

## Finding a signature with a disassembler

The shape of the work for a module like `kgplayer.dll`:

1. Load the DLL in IDA at its declared `ImageBase`, then go to the known data
   slot (`0x3949F8`) and list the cross-references.
2. One cross-reference is the getter that copies the `double` out; another is
   the writer where the audio clock updates it. The writer is the valuable one:
   it sits next to a call into the timer the player uses, imported from
   `WINMM.dll` in this build, so the surrounding instructions change far less
   than the data address does.
3. Build a masked pattern from that instruction sequence, with fixed opcodes and
   `?` on every displacement and register field, and resolve the RIP-relative
   operand at run time the way the NetEase reader does.
4. Require the pattern to match exactly once, then validate the value against the
   duration, the bounds, and a second read, as the readers already do.

That replaces a new table row for every release with one only when the
surrounding code changes.

## The interface route

KuGou's transport state comes from a DirectShow filter. The reader hops to the
filter object and checks its vtable against `quartz.dll`. If the player also
registered that graph in the Running Object Table, any process could bind to it
and call `IMediaSeeking::GetCurrentPosition`, with no memory access and no
per-build work.

With a track playing, `quartz.dll` mapped, and the graph live, KuGou's graph is
absent from the Running Object Table. With no track playing there is no graph at
all. The memory reader is therefore the available route.

NetEase offers no such path either: its audio path is its own, and its UI is a
Chromium view whose state is reachable only by injecting into it, which Lyra does
not do.

## Playback is not required

The reader needs a track to be **loaded**, not playing. With KuGou paused
mid-track, SMTC reported `play=false pos=0ms len=None`, while the reader returned
`220.155s / 222.000s playing=false`. With no track loaded at all there is nothing
to read: position zero, no duration, no graph. The reader reports that instead of
publishing a number.

Because the reader reports an absolute position rather than an estimate, opening
the overlay mid-track is exact and a pause does not rewind or drift.

## Several processes, one player

Both clients run as a group of processes, and only one of them is the player, so
attachment cannot take the first process that answers:

- KuGou: five processes map `kugou.dll` alone. Only the UI process maps
  `kgplayer.dll` as well, and only it loads `quartz.dll` once playback starts.
- NetEase: four processes map `cloudmusic.dll`, and only some resolve the
  schedule.

`attach` therefore walks every process of the player's name and accepts the first
one that returns a plausible reading with a duration, dropping those that merely
map the modules and answer with zeroes.
