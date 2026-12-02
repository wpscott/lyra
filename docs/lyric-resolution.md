# Lyric resolution

What five lyric tools do when they have to find the right lyrics for a track
that is already playing, and what changed here because of it.

Sources:

- MBKugouLyrics, a MusicBee plugin: <https://github.com/SamLangTen/MBKugouLyrics>
- ll-kugou-lyric-api: <https://pypi.org/project/ll-kugou-lyric-api/>
- InfLink-rs, an SMTC bridge for NetEase Cloud Music:
  <https://github.com/apoint123/inflink-rs/>
- NetEase Cloud Music DiscordRPC:
  <https://github.com/Kxnrl/NetEase-Cloud-Music-DiscordRPC>
- BetterNCM Installer:
  <https://github.com/std-microblock/BetterNCM-Installer>

## What each one does

**MBKugouLyrics** searches Kugou by `title artist`, takes `lists[0]`, then asks
`play/getdata` for the lyric by file hash and strips the tags Kugou adds
(`[id]`, `[hash]`, `[sign]`, `[qq]`, `[total]`). The match is whatever the
search engine returns first: no duration check, no candidate comparison.

**ll-kugou-lyric-api** does the same against `krcs.kugou.com`, keyword
`title+artist`, then takes `candidates[0]` and decodes the base64 payload. Its
documentation says passing the track length "有效提升准确度", but the published
0.1.4 code sends `duration=` empty, so the parameter never reaches the server.

**InfLink-rs** is the interesting one for identity. It pushes NetEase playback
into SMTC, and puts the song id into the **genres** field as `NCM-{ID}` so that
anything downstream can match exactly instead of guessing from text. It also
joins multiple artists with ` / `, and updates progress once a second.

**DiscordRPC** does the same job for Discord presence: it needs the current
track and its position, and it clears presence when a fullscreen application
takes over.

**BetterNCM Installer** solves the other half of the problem: players with no
API at all. It drops a renamed `msimg32.dll` next to the player so its code
loads into the process. That is the path for hooking a player without SMTC, and
it is not a path this project takes.

## The two failure modes they show

1. **Taking the first candidate.** Both Kugou tools do it, and both then depend
   on the search engine's ordering being right. A cover, a live version or a
   same-titled song with a different artist wins by default.
2. **Ignoring duration.** Both accept it as an input; one does not send it, the
   other does not have it. Duration is the cheapest discriminator available when
   the title is ambiguous, and it was the one signal our search under-used.

## What changed in `lyra-resolve`

**Duration rejects a candidate outright.** `matcher::duration_rejects` treats a
gap of more than ten seconds as a different recording, and both the API score
and the local file score honour it. Previously a far-off duration only lowered
the score, which a strong title match could still carry over the threshold.

**Artists are compared one at a time.** Players join artists as `A / B`, `A & B`,
`A、B` or `A feat. B`, while files often name only one. `matcher::components`
splits on those separators before normalisation (which would otherwise delete
the separators), and `artist_score` takes the best component pair, so
"Daryl Hall & John Oates" against "Daryl Hall" now scores 1.0 instead of 0.8.

**A failed title is retried with the brackets removed.** `matcher::simplify`
turns "Cruel Summer (Live)" into "Cruel Summer" without touching the casing, and
the resolver retries the search once with it when the first pass finds nothing
above the threshold.

## What is worth taking later

**Carry an identity, not just text.** InfLink's `NCM-{ID}` in genres is the only
exact key any of these projects have. SMTC has no id field, but it does have
genres, so a player that publishes one could be matched exactly if we read it,
cache by it, and let a source resolve from it. That is the largest remaining
accuracy gain, and it needs a source that accepts provider ids.

**Per-provider matching rules.** Kugou and NetEase both return a candidate list
with durations; a provider that exposes ids plus durations would let the
resolver skip the fuzzy path entirely for its own catalogue.

**Clean the payload, not just the match.** MBKugouLyrics strips Kugou's private
tags before parsing. Our parser already ignores unknown tags, but the same
instinct is worth keeping when new sources arrive.
