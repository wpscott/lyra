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
