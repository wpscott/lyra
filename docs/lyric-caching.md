# Caching and parallel lookup

A track's lyrics are asked for again and again: paused, seeked, scrubbed back,
the same song played twice in an evening. Every one of those used to be a fresh
network round trip, and once there were five sources, five of them.

## Two levels, one bound

| Level | Holds | Bound | Survives |
| --- | --- | --- | --- |
| `MemoryCache` (`memory.rs`) | parsed lyrics | 1000 tracks | the run |
| `DiskCache` (`cache.rs`) | the raw document and its provenance | 1000 tracks | a restart |

Both evict the **least recently used** track, so the bound is about ten hours of
listening rather than "whatever happened to be fetched last".

The run cache is a doubly linked list threaded through a `Vec`, with the map
holding slot indices. Promotion and eviction are O(1), slots are reused, and
nothing here needs `unsafe`.

The disk cache keeps one file per track plus an `index.json` carrying the
identity, the source, the detail line and a monotonic `used` counter:

```json
{"version":1,"clock":42,"entries":[
  {"hash":"1234…","title":"稻香","artist":"周杰伦","album":"","duration_ms":223000,
   "source":"kugou","detail":"周杰伦 - 稻香","used":42}
]}
```

A clock counter rather than a timestamp, so a timezone change or a wrong system
clock cannot reorder the cache. Every hit bumps `used`; every insert evicts the
lowest until the bound holds, deleting the file as well as the entry.

## What is cached

Only the **winner** of a lookup. The five sources each finish a result, and the
early implementation wrote each one through as it arrived — which left whichever
happened to finish last. The cache now stores the result that won on quality, so
a track that resolved with word-level timing stays word-level when it is read
back.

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

The three local steps are microseconds and run in order. The network step spawns
one thread per source and takes the best result by the table above, so a slow
service costs the slowest source rather than the sum of five. A source that
errors is ignored as long as another answered; only when all fail does the error
reach the caller.

## Failure behaviour

- A corrupt `index.json` is treated as an empty cache: a refetch, not a failure.
- An entry whose file was deleted is pruned on open.
- A failed disk write drops the entry rather than failing the lookup.
- A hash collision costs a miss, because the key is compared on lookup.

## Measured

```text
first run:  source=kugou lines=47
second run: source=cache lines=47 disk_len=1 detail=kugou: 周杰伦 - 稻香
```

The second run is a separate resolver with no network client at all, so the 47
lines came from disk — and they are the word-level document, not the line-synced
one NetEase also offered.

## When the match is wrong

A cache makes a wrong match permanent, so there has to be a way out of it.
Deleting the entry alone is not enough: the next lookup runs the same search and
picks the same wrong document again. Forgetting therefore does two things —
remove the lyric, and record the document that was served as refused.

```text
lyr-cache                    what the cache holds
lyr-cache --list             one line per cached track
lyr-cache --forget "稻香"    forget it, and refuse the document it served
lyr-cache --rejected         what has been refused
lyr-cache --dir <path>       another profile's cache
```

`--forget` matches on title or artist in either order, because the hash includes
the duration and a user who knows only the title cannot address the file.

The refusal is stored per track as `(source, detail)`, which is exactly what the
resolver reports when it serves a lyric, so the same document cannot come back by
either name. A later lookup drops refused results before choosing the best one,
so the next-best source answers instead of nothing.

Measured on 稻香:

```text
before:  kugou      周杰伦 - 稻香   47 lines
forget:  forgot 稻香 - 周杰伦
rejected: 稻香 - 周杰伦   kugou   周杰伦 - 稻香
after:   qq music qrc 周杰伦 - 稻香   48 lines
```

The refused KuGou document was skipped and QQ's word-level track took its place.

## When the source fixes the lyric later

A refusal that lasted forever would be its own bug: the text a source served
today is not the text it will serve next month. So a refusal is stored against
the **document**, not the source:

```text
block = (track, source, detail, digest of the refused text)
```

A lookup is refused only when the source, the detail *and* the digest all match.
KuGou can keep answering `周杰伦 - 稻香`, but the moment those bytes change the
digest changes with them and the track is eligible again — no user action, no
expiry timer, no wall clock.

Two escapes remain for the case where the document is unchanged and still wrong:

```text
lyr-cache --forget "稻香"    refuse the document being served
lyr-cache --allow  "稻香"    clear every refusal for that track
```

`--allow` is what to reach for when a source has visibly fixed something and the
cache disagrees, or when a refusal was a mistake in the first place.

| Situation | What happens |
| --- | --- |
| source serves the same wrong bytes | still refused |
| source serves revised bytes | allowed, automatically |
| user wants to re-try everything | `--allow` |
| the new match is also wrong | `--forget` again, which refuses that one too |

## Repairing a match from OBS

The OBS source has the same two buttons in its properties dialog, under the
styling options:

- **Forget the current lyric** — drops it from the cache and refuses that exact
  document, then resolves again immediately so the next-best source can answer.
- **Trust this track again** — clears every refusal recorded for it.

They act on the track that is playing, so the dialog has to be open while the
wrong lyric is on screen. The plugin shares the on-disk cache with the CLI and
`lyr-cache`, which means a lyric forgotten either way is forgotten in both — and
a refusal recorded in OBS is visible to `lyr-cache --rejected`.

One limit: the buttons repair the *cache*, not the memory of the running source.
If a lyric is already on screen when the dialog opens, the forgotten track is
re-resolved by the button itself, which is why the source blanks its line and
shows the lookup notice until the new answer arrives.

## Two programs, two caches

The plugin and the standalone overlay are separate programs with separate
lifetimes, so each keeps its own cache and nothing needs configuring:

```text
standalone   %LOCALAPPDATA%\lyric-overlay\lyrics
OBS plugin   %LOCALAPPDATA%\lyric-overlay\obs\lyrics
```

Both are created on first use, both hold a thousand tracks, and both fall back to
`%APPDATA%` then `%TEMP%` when the profile is locked down. The plugin writes the
path it chose to the OBS log once at load:

```text
lyrics cached under C:\Users\zysco\AppData\Local\lyric-overlay\obs\lyrics
```

Repairing a lyric in one does not touch the other, which is the point: a wrong
match fixed while streaming should not silently change what the desktop overlay
shows, and vice versa. The tool reaches either:

```text
lyr-cache --obs --forget "稻香"    the plugin's cache
lyr-cache --forget "稻香"          the standalone one
```
