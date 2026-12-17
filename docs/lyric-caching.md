# Caching and parallel lookup

Lyra resolves a track again whenever playback pauses, seeks, scrubs back, or the
same song plays a second time. Without caching, every one of those events would
repeat network requests to as many as five sources. Lyrics are therefore cached
in memory and on disk.

## Two levels, one bound

| Level | Holds | Bound | Survives |
| --- | --- | --- | --- |
| `MemoryCache` (`memory.rs`) | parsed lyrics | 1000 tracks | the run |
| `DiskCache` (`cache.rs`) | the raw document and its provenance | 1000 tracks | a restart |

Both use **LRU** eviction: the track used longest ago goes first. The bound applies
to stored tracks, not to the number of lookups or requests.

The run cache is a doubly linked list threaded through a `Vec`, with the map
holding slot indices. Promotion and eviction are O(1), slots are reused, and the
implementation needs no `unsafe`.

The disk cache keeps one file per track plus an `index.json` carrying the
identity, the source, the detail line, and a monotonic `used` counter:

```json
{"version":1,"clock":42,"entries":[
  {"hash":"1234…","title":"稻香","artist":"周杰伦","album":"","duration_ms":223000,
   "source":"kugou","detail":"周杰伦 - 稻香","used":42}
]}
```

A counter rather than a timestamp means a timezone change or a wrong system clock
cannot reorder the cache. Every hit bumps `used`, and every insert evicts the
lowest entries until the bound holds, deleting the file as well as the entry.

A translation from a different service than the lyric has its own file,
`{hash}.translation.lrc`. The lyric stays exactly as its source served it, so a
refusal of that lyric still matches it.

## What is cached

Only the **winner** of a lookup is cached. Five sources finish independently,
and writing each result as it arrived would leave whichever happened to finish
last. Caching only the winner means a track resolved with word-level timing stays
word-level when read back, and a refused document is not written again.

Song identity comes first: an answer whose title and artist both agree with the
track beats one that shares only the title, regardless of timing. Among equally
good matches, source quality decides:

| Source | Quality |
| --- | --- |
| cache | 100 |
| local file | 95 |
| QQ QRC | 90 |
| KuGou KRC | 85 |
| NetEase YRC | 80 |
| Apple TTML | 75 |
| LRCLIB exact | 60 |
| LRCLIB search | 50 |
| NetEase LRC | 40 |
| QQ LRC | 30 |

## Lookup order

```text
run cache  ->  local files  ->  disk cache  ->  every network source at once
```

The three local steps run in order and take milliseconds. The network step
spawns one thread per source and takes the best result by the ranking above, so a
slow service costs the slowest source rather than the sum of all five. A source
that errors is ignored as long as another answers; the caller receives an error
only when every source fails.

## Failure behaviour

- A corrupt `index.json` is treated as an empty cache, which causes a refetch
  rather than a failure.
- An entry whose file was deleted is pruned on open.
- A failed disk write drops the entry rather than failing the lookup.
- Two tracks with the same 64-bit hash share an entry. Nothing checks for this,
  because with a thousand tracks the odds are about one in 10^13.
- If `index.json` cannot be written or is temporarily unreadable, changes remain
  in memory for the current run and are written with the next update.

## Performance

```text
first run:  source=kugou lines=47
second run: source=cache lines=47 disk_len=1 detail=kugou: 周杰伦 - 稻香
```

The second run uses a separate resolver with no network client at all, so its 47
lines come from disk. They are the word-level document, not the line-synced one
NetEase also offered.

Typical cost of the local steps at their limits in a release build:

```text
1000 tracks stored, index.json of 253 KB
  known to this run, and not refused since    0.6 ms
  found on disk                               3.4 ms
  opening the folder, once per run             51 ms
5000 lyric files, none of them this song       16 ms
```

## When the match is wrong

A cache can make a wrong match permanent, so there must be a way out. Deleting
an entry alone is not enough: the next lookup runs the same search and picks the
same wrong document again. Forgetting therefore does two things: it removes the
lyric and records the served document as refused.

```text
lyra-cache                    what the cache holds
lyra-cache --list             one line per cached track
lyra-cache --forget "稻香"    forget it, and refuse the document it served
lyra-cache --rejected         what has been refused
lyra-cache --dir <path>       another profile's cache
```

Run it with `cargo run -p lyra-resolve --bin lyra-cache --` and one of these
options.

`--forget` matches the title or artist in either order, because the hash includes
the duration and a user who knows only the title cannot address the file.

The refusal is stored per track as `(source, detail)`, which is exactly what the
resolver reports when it serves a lyric. The same document therefore cannot come
back under either name. A later lookup drops refused results before choosing the
best one, so the next-best source answers instead of nothing.

The source is the service the document came from, including when the lyric was
read back from disk after a restart. Forgetting again keeps the earlier refusals,
so the lookup moves on to a third document instead of back to the first.

An example with 稻香:

```text
before:  kugou      周杰伦 - 稻香   47 lines
forget:  forgot 稻香 - 周杰伦
rejected: 稻香 - 周杰伦   kugou   周杰伦 - 稻香
after:   qq music qrc 周杰伦 - 稻香   48 lines
```

The refused KuGou document is skipped and QQ's word-level track takes its place.

## When the source fixes the lyric later

A refusal that lasts forever would become its own bug, because a source can
revise its text between lookups. A refusal is therefore stored against the
**document**, not the source:

```text
block = (track, source, detail, digest of the refused text)
```

A lookup is refused only when the source, the detail, and the digest all match.
KuGou can keep answering `周杰伦 - 稻香`, but once those bytes change the digest
changes with them and the track is eligible again without anyone clearing a flag.

Two options remain for the case where the document is unchanged and still wrong:

```text
lyra-cache --forget "稻香"    refuse the document being served
lyra-cache --allow  "稻香"    clear every refusal for that track
```

Use `--allow` when a source has visibly fixed something and the cache disagrees,
or when a refusal was a mistake in the first place.

| Situation | What happens |
| --- | --- |
| source serves the same wrong bytes | still refused |
| source serves revised bytes | allowed, automatically |
| user wants to retry everything | `--allow` |
| the new match is also wrong | `--forget` again, which refuses that one too |

## Repairing a match from OBS

The OBS source has the same two actions in its properties dialog, under the
styling options:

- **Forget the current lyric**: drops it from the cache and refuses that exact
  document, then resolves again immediately so the next-best source can answer.
- **Trust this track again**: clears every refusal recorded for it.

They act on the track that is playing, so the dialog must be open while the wrong
lyric is on screen. `lyra-cache --obs` opens the same cache, so a lyric forgotten
either way is forgotten in both, including while OBS is running.

One limit applies: the buttons repair the *cache*, not the memory of the running
source. If a lyric is already on screen when the dialog opens, the forgotten
track is re-resolved by the button itself, which is why the source blanks its
line and shows the lookup notice until the new answer arrives.

## Several programs, one folder

Every source in OBS shares the plugin's cache folder, and so does
`lyra-cache --obs`. The overlay, any host of the DLL, and `lyra-cache` share the
other one. A program that wrote back the index it read at startup would undo
whatever the others stored or refused since.

Every change takes a lock, reads the index again, and writes it before releasing
the lock. The lock is `index.lock`, an empty file that only one program can have
open. Windows closes it when the program ends, however it ends, so a stale lock is
never left behind. A program that hangs while holding the lock is waited for five
seconds, and only once.

The run cache checks refusals too. A lyric refused in one program is not shown
again by another program that still remembers it.

Lyra 1.1.0 does not use the lock. While it runs on the same folder, it can write
back its own list and overwrite changes from a newer version.

## Two programs, two caches

The plugin and the standalone overlay are separate programs with separate
lifetimes, so each keeps its own cache and neither needs configuration:

```text
standalone   %LOCALAPPDATA%\lyra\lyrics
OBS plugin   %LOCALAPPDATA%\lyra\obs\lyrics
```

Both are created on first use, both hold a thousand tracks, and both fall back to
`%APPDATA%` then `%TEMP%` when the profile is locked down. The plugin writes the
path it chose to the OBS log once at load:

```text
[lyra-obs] lyrics cached under C:\Users\<name>\AppData\Local\lyra\obs\lyrics
```

Repairing a lyric in one does not touch the other. A wrong match fixed while
streaming should not silently change what the desktop overlay shows, or vice
versa. The tool reaches either cache:

```text
lyra-cache --obs --forget "稻香"    the plugin's cache
lyra-cache --forget "稻香"          the standalone one
```
