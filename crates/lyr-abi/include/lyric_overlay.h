/*
 * lyric_overlay.h - C ABI for the lyric overlay renderer.
 *
 * Build: the DLL is produced by `cargo build -p lyr-abi` as
 * `target/<profile>/lyric_overlay.dll` with an import library next to it.
 *
 * Usage:
 *
 *   LyrOptions options = { .struct_size = sizeof(LyrOptions), ... };
 *   LyrEngine *engine = lyr_create(&options);
 *   lyr_set_event_callback(engine, my_state, on_event);
 *   lyr_start(engine);
 *   ...
 *   lyr_destroy(engine);
 *
 * All functions are noexcept: failures come back as negative codes and a message
 * from lyr_last_error(). Strings are UTF-8 and borrowed for the call only.
 */

#ifndef LYRIC_OVERLAY_H
#define LYRIC_OVERLAY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LYR_ABI_VERSION 1u

/* Return codes. */
#define LYR_OK 0
#define LYR_E_INVALID (-1)  /* null pointer, bad UTF-8, bad input */
#define LYR_E_STATE (-2)    /* start while running, stop while stopped */
#define LYR_E_INTERNAL (-3) /* a Rust panic was caught at the boundary */

/* Event kinds. */
#define LYR_EVENT_READY 1   /* {"width":..,"height":..,"window":bool} */
#define LYR_EVENT_TRACK 2   /* {"title","artist","album","duration_ms","app"} */
#define LYR_EVENT_LYRICS 3  /* {"source","lines","detail"} or {"source":null,"lines":0} */
#define LYR_EVENT_LINE 4    /* {"index","start_ms","end_ms","text","translation","romanization","role","words":[{"text","start_ms","end_ms"}],"ruby":[{"start","len","reading"}]} */
#define LYR_EVENT_CLOSED 5  /* session went away */
#define LYR_EVENT_ERROR 6   /* {"message": "..."} */
#define LYR_EVENT_STOPPED 7 /* runtime thread finished */

/* Option flags. */
#define LYR_FLAG_FOLLOW 1u  /* read the system media session */
#define LYR_FLAG_RESOLVE 2u /* look lyrics up (local, cache, LRCLIB) */
#define LYR_FLAG_WINDOW 4u  /* present a layered window */
#define LYR_FLAG_OFFSCREEN 16u /* no window; frames come from lyr_render_frame */

/*
 * Event payloads are UTF-8 JSON, valid only for the duration of the callback.
 *
 * LYR_EVENT_LINE carries the whole line: `words` is the per-fragment timing
 * (empty for a line-synced source), `ruby` indexes `text` by character
 * (`start`/`len`), and `role` is one of "lead", "background", "duet-left",
 * "duet-right". A style or a host can draw per-character effects from this
 * event alone.
 */

typedef struct LyrEngine LyrEngine;

/*
 * Event callback, invoked on the runtime thread.
 * `json` is UTF-8 and valid only for the duration of the call.
 * Do not call back into this library from the callback.
 */
typedef void (*LyrEventFn)(void *user, int32_t kind, const char *json);

typedef struct LyrOptions {
    uint32_t struct_size;  /* sizeof(LyrOptions); checked on create */
    uint32_t width;
    uint32_t height;
    float top_fraction;    /* 0..1 of the screen height, 0.55 when out of range */
    uint32_t flags;        /* LYR_FLAG_* bit set */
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
    const char *art_path;     /* nullable, UTF-8 image file for the backdrop */
    uint32_t monitor;         /* monitor index for the window, 0 is the primary */
} LyrOptions;

uint32_t lyr_abi_version(void);

LyrEngine *lyr_create(const LyrOptions *options);
void lyr_destroy(LyrEngine *engine);

int32_t lyr_start(LyrEngine *engine);
int32_t lyr_stop(LyrEngine *engine);
int32_t lyr_is_running(LyrEngine *engine);

int32_t lyr_set_event_callback(LyrEngine *engine, void *user, LyrEventFn callback);

/*
 * Replace the lyric document.
 * format: 0 auto, 1 LRC, 2 Lyricify Syllable, 3 Lyricify Lines.
 */
int32_t lyr_set_lyrics_text(LyrEngine *engine, const char *text, int32_t format);

/* Manual offset, the equivalent of [offset:] in LRC. */
int32_t lyr_set_offset_ms(LyrEngine *engine, int64_t offset_ms);

/*
 * Style packages.
 *
 * A package is a directory (or a style.json path) holding a JSON document and
 * its images; see docs/lyric-style-plan.md. The document is data, never code.
 * Loading parses on the calling thread and returns LYR_E_INVALID with the reason
 * in lyr_last_error() for a bad package. Fields this build cannot draw are
 * reported as LYR_EVENT_ERROR events carrying {"message"} rather than failing
 * the load, so a newer package still renders its supported subset.
 */
int32_t lyr_set_style(LyrEngine *engine, const char *path);
int32_t lyr_reload_style(LyrEngine *engine);
int32_t lyr_style_json(LyrEngine *engine, char *buffer, uint32_t capacity);

/*
 * Copy the most recent rendered frame.
 *
 * Premultiplied BGRA, top-down, `width * 4` bytes per row before `stride`.
 * `width` and `height` must be the engine's, and the engine must have been
 * created with LYR_FLAG_OFFSCREEN. The engine renders on its own tick, so the
 * frame is at most one tick old; `time_ms` is recorded with the frame for callers
 * that pace themselves.
 */
int32_t lyr_render_frame(LyrEngine *engine, uint32_t width, uint32_t height,
                         int64_t time_ms, uint8_t *bgra, uint32_t stride);

/*
 * Upload a sprite for a style package decoration; `index` is its position in the
 * package's `decorations` array. Bytes are PNG or JPEG and are decoded on the
 * runtime thread. Loading a style clears the table, so upload again after
 * lyr_reload_style.
 */
int32_t lyr_set_sprite(LyrEngine *engine, uint32_t index, const uint8_t *bytes,
                       uint32_t len);

/* Last error on the calling thread, or NULL. Valid until the next call. */
const char *lyr_last_error(void);

#ifdef __cplusplus
}
#endif

#endif /* LYRIC_OVERLAY_H */
