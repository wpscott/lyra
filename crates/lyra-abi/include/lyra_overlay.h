/*
 * lyra_overlay.h - C ABI for the lyric overlay renderer.
 *
 * Build: the DLL is produced by `cargo build -p lyra-abi` as
 * `target/<profile>/lyra_overlay.dll` with an import library next to it.
 *
 * Usage:
 *
 *   LyraOptions options = { .struct_size = sizeof(LyraOptions), ... };
 *   LyraEngine *engine = lyra_create(&options);
 *   lyra_set_event_callback(engine, my_state, on_event);
 *   lyra_start(engine);
 *   ...
 *   lyra_destroy(engine);
 *
 * All functions are noexcept: failures come back as negative codes and a message
 * from lyra_last_error(). Strings are UTF-8 and borrowed for the call only.
 */

#ifndef LYRIC_OVERLAY_H
#define LYRIC_OVERLAY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LYRA_ABI_VERSION 1u

/* Return codes. */
#define LYRA_OK 0
#define LYRA_E_INVALID (-1)  /* null pointer, bad UTF-8, bad input */
#define LYRA_E_STATE (-2)    /* start while running, stop while stopped */
#define LYRA_E_INTERNAL (-3) /* a Rust panic was caught at the boundary */

/* Event kinds. */
#define LYRA_EVENT_READY 1   /* {"width":..,"height":..,"window":bool} */
#define LYRA_EVENT_TRACK 2   /* {"title","artist","album","duration_ms","app"} */
#define LYRA_EVENT_LYRICS 3  /* {"source","lines","detail"} or {"source":null,"lines":0} */
#define LYRA_EVENT_LINE 4    /* {"index","start_ms","end_ms","text","translation","romanization","role","words":[{"text","start_ms","end_ms"}],"ruby":[{"start","len","reading"}]} */
#define LYRA_EVENT_CLOSED 5  /* session went away */
#define LYRA_EVENT_ERROR 6   /* {"message": "..."} */
#define LYRA_EVENT_STOPPED 7 /* runtime thread finished */

/* Option flags. */
#define LYRA_FLAG_FOLLOW 1u  /* read the system media session */
#define LYRA_FLAG_RESOLVE 2u /* look lyrics up (files, caches, then the services) */
#define LYRA_FLAG_WINDOW 4u  /* present a layered window */
#define LYRA_FLAG_KEEP_TRANSLATION_LINES 8u /* bilingual pairs stay two lines */
#define LYRA_FLAG_OFFSCREEN 16u /* no window; frames come from lyra_render_frame */
#define LYRA_FLAG_VERTICAL 32u /* vertical CJK columns for eligible lyrics */

/*
 * Event payloads are UTF-8 JSON, valid only for the duration of the callback.
 *
 * LYRA_EVENT_LINE carries the whole line: `words` is the per-fragment timing
 * (empty for a line-synced source), `ruby` indexes `text` by character
 * (`start`/`len`), and `role` is one of "lead", "background", "duet-left",
 * "duet-right". A style or a host can draw per-character effects from this
 * event alone.
 */

typedef struct LyraEngine LyraEngine;

/*
 * Event callback, invoked on the runtime thread. The warnings of a style package
 * are the exception: they arrive on the thread that loads it, before
 * lyra_set_style or lyra_reload_style returns.
 * `json` is UTF-8 and valid only for the duration of the call.
 * Do not call back into this library from the callback.
 */
typedef void (*LyraEventFn)(void *user, int32_t kind, const char *json);

typedef struct LyraOptions {
    uint32_t struct_size;  /* sizeof(LyraOptions); checked on create */
    uint32_t width;
    uint32_t height;
    float top_fraction;    /* 0..1 of the screen height, 0.55 when out of range */
    uint32_t flags;        /* LYRA_FLAG_* bit set */
    const char *font_path;    /* nullable, UTF-8 */
    const char *cache_dir;    /* nullable, UTF-8 */
    const char *library_dir;  /* nullable, UTF-8 */

    /*
     * Appended after 0.1.0. A caller built against the shorter struct sets
     * struct_size to the size it knows and these stay at their defaults.
     */
    const char *font_family;  /* nullable, UTF-8 family name, e.g. "Segoe UI" */
    float font_px;            /* 0 picks a size from the height */
    uint32_t sung;            /* 0xRRGGBB, 0 keeps the default */
    uint32_t unsung;          /* 0xRRGGBB, 0 keeps the default */
    uint32_t idle;            /* 0xRRGGBB, 0 keeps the default */
    uint32_t font_style;      /* 1 bold, 2 italic, 0 keeps the default */
    const char *art_path;     /* nullable, UTF-8 image file for the backdrop,
                                 in place of the session's thumbnail */
    uint32_t monitor;         /* monitor index for the window, 0 is the primary */
} LyraOptions;

uint32_t lyra_abi_version(void);

/*
 * lyra_destroy stops the engine first, and the DLL may be unloaded afterwards. It
 * stays in the process when a lookup is still waiting for a server then.
 */
LyraEngine *lyra_create(const LyraOptions *options);
void lyra_destroy(LyraEngine *engine);

/*
 * An engine that ended by itself, which LYRA_EVENT_STOPPED reports, can be started
 * again like one that was stopped. The style, its sprites, the lyrics and the
 * offset last over a stop.
 */
int32_t lyra_start(LyraEngine *engine);
int32_t lyra_stop(LyraEngine *engine);
int32_t lyra_is_running(LyraEngine *engine);

int32_t lyra_set_event_callback(LyraEngine *engine, void *user, LyraEventFn callback);

/*
 * Replace the lyric document.
 * format: 0 auto, 1 LRC, 2 Lyricify Syllable, 3 Lyricify Lines.
 */
int32_t lyra_set_lyrics_text(LyraEngine *engine, const char *text, int32_t format);

/* Manual offset, the equivalent of [offset:] in LRC. */
int32_t lyra_set_offset_ms(LyraEngine *engine, int64_t offset_ms);

/*
 * Style packages.
 *
 * A package is a directory holding a style.json and its images, and `path` is
 * either of the two; see docs/style-authoring.md. The document is data, never code.
 * Loading parses on the calling thread and returns LYRA_E_INVALID with the reason
 * in lyra_last_error() for a bad package. Fields this build cannot draw are
 * reported as LYRA_EVENT_ERROR events carrying {"message"} rather than failing
 * the load, so a newer package still renders its supported subset.
 *
 * The package's font is used unless the options name one. What the options set
 * explicitly (font, font_px, colours) wins over the package.
 *
 * lyra_style_json writes {"name":"..","loaded":true} and a terminating NUL.
 */
int32_t lyra_set_style(LyraEngine *engine, const char *path);
int32_t lyra_reload_style(LyraEngine *engine);
int32_t lyra_style_json(LyraEngine *engine, char *buffer, uint32_t capacity);

/*
 * Copy the most recent rendered frame.
 *
 * Premultiplied BGRA, top-down, `width * 4` bytes per row before `stride`.
 * `width` and `height` must be the engine's, and the engine must have been
 * created with LYRA_FLAG_OFFSCREEN, or without LYRA_FLAG_WINDOW. The engine renders
 * on its own tick, so the frame is at most one tick old. `time_ms` is reserved: pass
 * -1, it has no effect.
 */
int32_t lyra_render_frame(LyraEngine *engine, uint32_t width, uint32_t height,
                         int64_t time_ms, uint8_t *bgra, uint32_t stride);

/*
 * Upload a sprite for a style package decoration; `index` is its position in the
 * package's `decorations` array, not counting the ones loading dropped with a
 * warning, such as a picture named by a path outside the package folder. Bytes
 * are PNG or JPEG and are decoded on the runtime thread. Uploading works before
 * lyra_start as well. Loading a style clears the table, so upload again after
 * lyra_reload_style.
 */
int32_t lyra_set_sprite(LyraEngine *engine, uint32_t index, const uint8_t *bytes,
                       uint32_t len);

/* Last error on the calling thread, or NULL. Valid until the next call. */
const char *lyra_last_error(void);

#ifdef __cplusplus
}
#endif

#endif /* LYRIC_OVERLAY_H */
