# Lyric resolution

How five existing lyric tools find lyrics for a track that is already playing,
and how `lyra-resolve` differs.

Sources:

- MBKugouLyrics, a MusicBee plugin: <https://github.com/SamLangTen/MBKugouLyrics>
- ll-kugou-lyric-api: <https://pypi.org/project/ll-kugou-lyric-api/>
- InfLink-rs, an SMTC bridge for NetEase Cloud Music:
  <https://github.com/apoint123/inflink-rs/>
- NetEase Cloud Music DiscordRPC:
  <https://github.com/Kxnrl/NetEase-Cloud-Music-DiscordRPC>
- BetterNCM Installer:
  <https://github.com/std-microblock/BetterNCM-Installer>

## How the existing tools work

**MBKugouLyrics** searches KuGou by `title artist`, takes `lists[0]`, then asks
`play/getdata` for the lyric by file hash and strips the tags KuGou adds
(`[id]`, `[hash]`, `[sign]`, `[qq]`, `[total]`). The match is whatever the search
engine returns first, with no duration check and no candidate comparison.

**ll-kugou-lyric-api** does the same against `krcs.kugou.com` with the keyword
`title+artist`, then takes `candidates[0]` and decodes the base64 payload. Its
documentation says passing the track length "有效提升准确度", but the published
0.1.4 code sends `duration=` empty, so the parameter never reaches the server.

**InfLink-rs** is notable for how it carries identity. It pushes NetEase playback
into SMTC and puts the song ID into the **genres** field as `NCM-{ID}`, so
downstream tools can match exactly instead of guessing from text. It also joins
multiple artists with ` / ` and updates progress once a second.

**NetEase Cloud Music DiscordRPC** does the same job for Discord presence. It
needs the current track and position, and clears presence when a fullscreen
application takes over.

**BetterNCM Installer** addresses players with no API at all. It drops a renamed
`msimg32.dll` next to the player so the code loads into the process. That hooks a
player without SMTC, a path Lyra does not take.

## Two failure modes

1. **Taking the first candidate.** Both KuGou tools do this and depend on the
   search engine's ordering. A cover, a live version, or a same-titled song by a
   different artist wins by default.
2. **Ignoring duration.** Both accept track length as an input: one does not send
   it, and the other does not have it. Duration is the cheapest discriminator
   when the title is ambiguous, and Lyra's resolver uses it as a rejection rule.

## How lyra-resolve matches

**Duration rejects a candidate outright.** `matcher::duration_rejects` treats a
gap of more than ten seconds as a different recording, and every answer from a
service is held to it. The name of a local file says nothing about the length, so
there duration counts neither way. A far-off duration rejects the candidate; a
lowered score would let a strong title match carry it over the threshold.

**Artists are compared one at a time.** Players join artists as `A / B`, `A & B`,
`A、B`, or `A feat. B`, while files often name only one. `matcher::components`
splits on those separators before normalisation, which would otherwise delete
them, and `artist_score` takes the best component pair. "Daryl Hall & John
Oates" against "Daryl Hall" therefore scores 1.0 instead of 0.8. A space splits
only before "feat.", "ft.", and "featuring"; splitting before every F would make
"The" and "Fray" out of The Fray, and "The" also fits The Weeknd.

**A namesake cannot win on timing.** Covers and unrelated songs share a title and
often a length, so timing cannot choose between them. `matcher::agrees` asks
whether title and artist both match. Names that cannot be compared by spelling,
such as "Jay Chou" and 周杰伦, or names missing altogether, pass on the same title
within two seconds of the same length. Answers are ranked by that first and
quality second, so a namesake wins only when no source has the song.

**KuGou uses the same threshold.** Its singer field is unreliable, so the length
still decides between namesakes, but a candidate scoring under 0.55 is rejected
as everywhere else. Among equally good candidates the first wins, since KuGou
ranks the best first.

**KuGou is queried in its own format.** Its search compares words literally,
including case, so Lyra asks for forms KuGou's own clients use: `artist - title`,
with `、` between two artists. Other spellings are still tried when the first
leads to nothing. They are also tried when the first returns a recording of
another length: "Simon & Garfunkel" is one name to KuGou, and only there is the
song as long as the track.

**A file that names somebody else is another song.** The title alone would serve
"Adele - Hello.lrc" for Lionel Richie's "Hello", because it is enough for the
threshold. `matcher::score_file` reads a name both ways round, and a reading whose
artist is somebody else counts for nothing. A track number is not an artist, and
neither is the album ("Frozen - Let It Go") or a dash inside the title.

**Names are compared letter by letter.** Two names are one artist when at most a
quarter of the letters differ. Spaces, accents, and traditional characters do not
count. "宇多田ヒカル" and "宇多田光" are also treated as one: they share a
character after the first, which is the family name and says little on its own.
Names that share no script cannot be compared, such as "Jay Chou" and 周杰伦,
あいみょん and 爱缪, or 아이유 and 李知恩. Those are left to the title and, online,
to the length as well. The same rule applies to local files and in
`matcher::agrees`.

**Local files use their stored encoding.** `text::read` knows UTF-8 and UTF-16,
the encrypted files of the KuGou player, and GBK. Most text in other East Asian
encodings is valid GBK too, so `looks_like_gbk` checks that the characters are
everyday Chinese. An unreadable file is skipped, and the next file or the network
answers. Big5, Shift JIS, Korean, and Western code pages are not read.

**A translation belongs to the words, not the source.** Only NetEase translates,
and it rarely has the best timing. `translation::add` puts its translation under
the winner's lines, by their words or by the time when a line was heard a little
differently. Both answers must agree with the track, so a namesake lends nothing.

**An error is about one route.** NetEase and QQ have one request for the
word-level lyric and another for the plain one, and LRCLIB has an exact lookup and
a search. When one fails, the next still runs. The exception is an LRCLIB that
does not answer at all, because the search would wait for the same timeout again.

**An empty list from QQ has two meanings.** Either there is nothing to find or
the caller has been rate-limited, and only the second is worth a wait of 1.5
seconds before asking again. QQ sends a code with the empty list: 0 means nothing
was found, and any other code waits 1.5 seconds before a retry. Code 2001 is the
rate limit the QQMusicApi project documents. A longer wait would hold up every
other source, so a lookup can miss QQ while it is rate-limited. QQ returns
candidates for nonsense queries too.

**A search that finds nothing is retried without brackets.** `matcher::simplify`
turns "Cruel Summer (Live)" into "Cruel Summer" without changing casing, and the
resolver retries the search once with it when the first pass finds nothing above
the threshold.

## Possible future improvements

**Carry an identity, not just text.** InfLink's `NCM-{ID}` in genres is the only
exact key any of these projects have. SMTC has no ID field, but it does have
genres. A player that publishes a provider ID there could be matched exactly if
Lyra read it, cached by it, and let a source resolve from it. That is the largest
remaining accuracy improvement, and it needs a source that accepts provider IDs.

**Per-provider matching rules.** KuGou and NetEase both return a candidate list
with durations. A provider that exposes IDs plus durations would let the resolver
skip the fuzzy path entirely for its own catalogue.

**Clean the payload before matching.** MBKugouLyrics strips KuGou's private tags
before parsing. Lyra's parser ignores unknown tags, but new sources should still
strip provider-specific tags before parsing.
