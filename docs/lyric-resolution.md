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
gap of more than ten seconds as a different recording, and every answer from a
service is held to it. The name of a local file says nothing about the length, so
there it counts neither way. A far-off duration rejects the candidate; a lowered
score would let a strong title match carry it over the threshold.

**Artists are compared one at a time.** Players join artists as `A / B`, `A & B`,
`A、B` or `A feat. B`, while files often name only one. `matcher::components`
splits on those separators before normalisation (which would otherwise delete
the separators), and `artist_score` takes the best component pair, so
"Daryl Hall & John Oates" against "Daryl Hall" now scores 1.0 instead of 0.8. A space
splits only before "feat.", "ft." and "featuring". Splitting before every F would
make "The" and "Fray" out of The Fray, and "The" also fits The Weeknd.

**A namesake cannot win on timing.** Covers and unrelated songs share a title and
often a length, so timing cannot choose between them. `matcher::agrees` asks whether
title and artist both match. Names that
cannot be compared by spelling ("Jay Chou" and 周杰伦, or none at all) pass on the
same title within two seconds of the same length. Answers are ranked by that
first and by quality second, so a namesake only wins when no source has the song.

**KuGou has the threshold too.** Its singer field is unreliable, so the length
still decides between namesakes, but a candidate that scores under 0.55 is
rejected as everywhere else. Of equal candidates the first one wins, because KuGou
puts the best first and what its users uploaded last.

**KuGou is asked in its own words.** Its search compares the words as they are,
down to upper and lower case, and knows best what its own programs ask for:
"artist - title", with `、` between two artists. On 2026-12-03 that found all
thirteen songs that were tried. "Title artist" found six of them, and the title alone
two of ten. The title alone finds 稻香 and "title artist" does not, so the other
spellings are still tried when the first leads to nothing. They are also tried when it leads to a recording of another length: "Simon &
Garfunkel" is one name to KuGou, and only there is the song that is as long.

**A file that names somebody else is another song.** The title alone would serve
"Adele - Hello.lrc" for Lionel Richie's "Hello", because it is enough for the
threshold. `matcher::score_file` reads a name both ways round, and a reading
whose artist is somebody else counts for nothing. A track number is no artist,
and neither is the album ("Frozen - Let It Go") or a dash inside the title.

**Names are compared letter by letter.** Two names are one artist when at most a
quarter of the letters differ. Spaces, accents and traditional characters do not
count. "宇多田ヒカル" and "宇多田光" are one as well: they share a character after the
first, which is the family name and says little on its own. Names that share no
script cannot be compared, such as "Jay Chou" and 周杰伦, あいみょん and 爱缪, or 아이유
and 李知恩. Those are left to the title, and online to the length too. This decides
for local files and in `matcher::agrees`.

**Local files are read the way they were saved.** `text::read` knows UTF-8 and
UTF-16, the encrypted files of the KuGou player, and GBK. Most text in other East
Asian encodings is valid GBK too, so `looks_like_gbk` checks that the characters
are everyday Chinese. What nothing can read is skipped, and the next file or the
network answers. Big5, Shift JIS, Korean and Western code pages are not read.

**A translation belongs to the words, not to the source.** Only NetEase
translates, and it rarely has the best timing. `translation::add` puts its
translation under the winner's lines: by their words, or by the time when a line
was heard a little differently. Both answers have to agree with the track, so a
namesake lends nothing.

**An error is about one route.** NetEase and QQ have one request for the
word-level lyric and another for the plain one, and LRCLIB has an exact lookup and
a search. One that fails leaves the next. The exception is an LRCLIB that does not
answer at all, because the search would wait for the same timeout again.

**An empty list from QQ has two meanings.** Either there is nothing to find, or
somebody has asked too often, and only then is it worth waiting 1.5 seconds to ask
again. QQ sends a code along: 0 everywhere means nothing to find, and anything else
waits 1.5 seconds, such as
2001, which the QQMusicApi project calls rate limiting. On 2026-12-03 QQ sent it for
four searches in a row within 25 seconds. One of them had worked half a minute before,
and the next one was answered again. QQ is therefore missing from a lookup now and
then, because a longer wait would hold up every other source. An empty list with 0 did
not come up: QQ finds songs for nonsense, too.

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
