#ifndef LOOM_HOST_H
#define LOOM_HOST_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __ANDROID__
void loom_android_log(const char *_Nonnull text);
#endif

typedef struct {
    float x, y, w, h;
    bool found;
} LoomHostRect;

#ifdef __ANDROID__
bool loom_android_dark(void);
void loom_android_chrome(uint32_t color);
void loom_android_leave(void);
void loom_host_keyboard(uint32_t session, bool waits, bool asked);
#else
static inline void loom_host_keyboard(uint32_t session, bool waits, bool asked) {}
#endif

typedef struct {
    float x, y, w, h;
    uint32_t role, flags;
    double value, low, high, jump;
} LoomAccessNode;
typedef struct {
    float x, y, w, h;
    uint32_t flags;
} LoomAccessRun;

typedef struct {
    float ascent, descent, cap_height, x_height;
} LoomTextFace;
void loom_paragraphs_open(void);
double loom_paragraphs_shape(const char *_Nonnull text, const char *_Nonnull family, float size, float weight, uint32_t flags, float kern, const char *_Nonnull tags);
typedef struct {
    uint32_t end;
    uint8_t level, paragraph;
} LoomTextLevel;
uint32_t loom_text_levels(const char *_Nonnull text);
LoomTextLevel loom_text_level(uint32_t index);
LoomTextFace loom_text_face(const char *_Nonnull family, float size, float weight, uint32_t flags, const char *_Nonnull tags);
#if defined(_WIN32) || (defined(__linux__) && !defined(__ANDROID__))
typedef struct {
    LoomTextFace metrics;
    float weight;
    bool italic;
} LoomRegisteredFont;
void loom_text_register(const char *_Nonnull path);
LoomRegisteredFont loom_text_registered(const char *_Nonnull name);
#endif
bool loom_ink_begin(void);
void loom_ink_end(void);
typedef struct { bool present; float width; } LoomAttachmentWidth;
void loom_text_begin(const char *_Nullable family, float size, float weight, uint32_t flags, uint32_t color, uint32_t ellipsis);
void loom_text_span(const char *_Nonnull text, const char *_Nonnull family, float size, float weight, uint32_t flags, uint32_t color, float gap, float kern, LoomAttachmentWidth attachment);
typedef struct {
    uint32_t start, end, head, tail;
    float width;
    bool cut;
} LoomTextRow;
typedef struct { LoomTextRow *_Nonnull data; size_t length; } LoomTextRows;
uint32_t loom_text_end(LoomTextRows rows);
static inline uint32_t loom_text_end_rows(LoomTextRow *_Nonnull data, size_t length) {
    return loom_text_end((LoomTextRows){data, length});
}
void loom_text_private_forget(uint64_t page);
bool loom_text_private_end_frame(uint64_t page, double time, bool root, bool leaving);
uint32_t loom_text_private_block(uint64_t page, size_t index);
bool loom_text_private_rolling(uint64_t page, uint64_t instance, double time);
bool loom_text_private_roll_matches(uint64_t page, uint32_t block, const char *_Nonnull expected);
void loom_text_free(uint32_t id);
float loom_text_ascent(uint32_t id);
void loom_text_paint(uint32_t id, uint32_t line, float x, float baseline, float scale, float opacity, bool tinted, uint32_t color);

void loom_smooth_corners(bool on);
bool loom_group_begin(float x, float y, float w, float h, bool clears);
void loom_group_next(void);
bool loom_group_end(uint32_t kind, float opacity);
void loom_quad(float x, float y, float w, float h, float tl, float tr, float br, float bl, uint32_t color, float border, uint32_t border_color);
typedef struct { uint8_t *_Nonnull data; size_t length; } LoomMaskBuffer;
typedef struct { double *_Nonnull data; size_t length; } LoomSeconds;
void loom_cursor(uint32_t kind, bool held);
void loom_cursor_set(uint32_t kind);
void loom_cursor_push(uint32_t kind);
void loom_cursor_pop(void);
void loom_cursor_visible(bool visible);
enum {
    LOOM_CURSOR_ARROW = 0,
    LOOM_CURSOR_POINTING_HAND,
    LOOM_CURSOR_I_BEAM,
    LOOM_CURSOR_RESIZE_LEFT_RIGHT,
    LOOM_CURSOR_RESIZE_UP_DOWN,
    LOOM_CURSOR_OPEN_HAND,
    LOOM_CURSOR_CLOSED_HAND,
    LOOM_CURSOR_CROSSHAIR,
    LOOM_CURSOR_NOT_ALLOWED,
    LOOM_CURSOR_DRAG_COPY,
    LOOM_CURSOR_CONTEXTUAL_MENU,
    LOOM_CURSOR_RESIZE_NWSE,
    LOOM_CURSOR_RESIZE_NESW,
    LOOM_CURSOR_RESIZE_LEFT,
    LOOM_CURSOR_RESIZE_RIGHT,
    LOOM_CURSOR_RESIZE_UP,
    LOOM_CURSOR_RESIZE_DOWN,
    LOOM_CURSOR_I_BEAM_VERTICAL,
    LOOM_CURSOR_DRAG_LINK,
};

typedef struct {
    int32_t x, y;
    uint32_t width, height;
    float advance;
} LoomLabelMask;
bool loom_glass_supported(void);
bool loom_renderer_is_software(void);
LoomLabelMask loom_label_mask(const char *_Nonnull text, const char *_Nonnull family, float size, float weight, uint32_t flags, float scale, float x, float y, bool light, const char *_Nonnull tags);
bool loom_label_mask_read(LoomMaskBuffer pixels);
static inline bool loom_label_mask_copy(uint8_t *_Nonnull data, size_t length) {
    return length > 0 && loom_label_mask_read((LoomMaskBuffer){data, length});
}

uint32_t loom_image_open(const char *_Nonnull path);
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomImageBytes;
typedef struct { uint32_t id; uint64_t ticket; } LoomLottieImage;
typedef struct { uint32_t id; float w, h; } LoomSymbolImage;
LoomSymbolImage loom_image_symbol(const char *_Nonnull name, float points, float weight, float scale, bool fills_pixels);
void loom_image_symbol_close(uint32_t id);
enum { LoomLottieFind, LoomLottieUse, LoomLottieForget, LoomLottieClear };
typedef struct {
    uint64_t owner, revision;
    size_t length;
    uint32_t action;
    bool upload, removed;
} LoomLottieRequest;
LoomLottieImage loom_image_open_lottie(LoomImageBytes json, LoomImageBytes name, LoomLottieRequest *_Nullable request);
static inline LoomLottieImage loom_image_load_lottie(LoomLottieRequest *_Nonnull request, const char *_Nonnull name, size_t size, const uint8_t *_Nullable data, size_t length) {
    LoomImageBytes key = {(const uint8_t *)name, size};
    return loom_image_open_lottie(data ? (LoomImageBytes){data, length} : (LoomImageBytes){(const uint8_t *)name, 0}, key, request);
}
uint32_t loom_image_create(void);
bool loom_image_push(uint32_t id, uint32_t width, uint32_t height, LoomImageBytes rgba);
static inline bool loom_image_show(uint32_t id, uint32_t width, uint32_t height, const uint8_t *_Nonnull rgba, size_t length) {
    return loom_image_push(id, width, height, (LoomImageBytes){rgba, length});
}
bool loom_image_push_rows(uint32_t id, uint32_t width, uint32_t height, uint32_t stride, LoomImageBytes bgra, bool direct, float dx, float dy, float dw, float dh);
static inline bool loom_image_show_rows(uint32_t id, uint32_t width, uint32_t height, uint32_t stride, const uint8_t *_Nonnull bgra, size_t length, bool direct, float dx, float dy, float dw, float dh) {
    return loom_image_push_rows(id, width, height, stride, (LoomImageBytes){bgra, length}, direct, dx, dy, dw, dh);
}
void loom_image_close(uint32_t id);
uint64_t loom_image_session(void);
uint32_t loom_image_state(uint32_t id);
uint32_t loom_image_width(uint32_t id);
uint32_t loom_image_height(uint32_t id);
uint32_t loom_image_frame_count(uint32_t id);
bool loom_image_read(uint32_t id, LoomMaskBuffer bgra);
bool loom_image_visible(uint32_t id);
static inline bool loom_image_copy(uint32_t id, uint8_t *_Nonnull data, size_t length) {
    return length > 0 && loom_image_read(id, (LoomMaskBuffer){data, length});
}
typedef struct { double scale, duration, fade, elapsed; bool spring, dropping; } LoomImagePose;
bool loom_image_paint(uint32_t id, double time, float x, float y, float w, float h, float ix, float iy, float iw, float ih, float tl, float tr, float br, float bl, uint32_t tint, float opacity, float grows, const LoomImagePose *_Nullable pose);
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomPixels;
typedef struct { uint32_t id; uint64_t ticket; } LoomDerivedImage;
typedef struct {
    double width, height, scale, zoom, side, inset;
    uint64_t tint;
    uint32_t current, color;
    uint8_t corner;
    bool flip, mirror;
} LoomVectorRequest;
LoomDerivedImage loom_image_derive(LoomPixels source, uint32_t width, LoomVectorRequest *_Nullable vector);
void loom_image_close_derived(LoomDerivedImage image);
static inline LoomDerivedImage loom_image_derived_made(const uint8_t *_Nonnull data, size_t length, uint32_t width) {
    return length > 0 ? loom_image_derive((LoomPixels){data, length}, width, NULL) : (LoomDerivedImage){0, 0};
}
void loom_snapshot_begin(void);
bool loom_snapshot_end(uint32_t image, float x, float y, float w, float h);
typedef struct { uint32_t state, width, height; } LoomPanel;
void loom_panel_begin(float width, float height);
void loom_panel_crop(int32_t left, int32_t top, uint32_t width, uint32_t height);
LoomPanel loom_panel_end(uint32_t id, float resolution);
bool loom_panel_read(uint32_t id, LoomMaskBuffer rgba);
static inline bool loom_panel_copy(uint32_t id, void *_Nonnull data, size_t length) {
    return length > 0 && loom_panel_read(id, (LoomMaskBuffer){(uint8_t *)data, length});
}
void loom_panel_close(uint32_t id);

bool loom_host_run(const char *_Nonnull title, float width, float height,
                   const char *_Nonnull place_file);
void loom_host_keep_shaders(const char *_Nonnull folder);
void loom_host_title(const char *_Nonnull text);
void loom_host_on_window(void (*_Nonnull shown)(uint32_t id), void (*_Nonnull closed)(uint32_t id));
void loom_host_open_window(uint32_t id, const char *_Nonnull title, float width, float height, bool floats, bool borderless, uint64_t page);
void loom_host_close_window(uint32_t id);
void loom_host_on_close(bool (*_Nonnull ask)(uint32_t id));
typedef struct { uint32_t state; float x, y, width, height; } LoomWindowPlace;
void loom_host_on_place(void (*_Nonnull changed)(LoomWindowPlace place));
void loom_host_on_corner(void (*_Nonnull moved)(float x, float y));
void loom_host_on_work_area(void (*_Nonnull told)(uint32_t id, LoomWindowPlace area));
void loom_host_place_window(uint32_t id, LoomWindowPlace place);
bool loom_host_can_stay_on_top(void);
void loom_host_stay_on_top(uint32_t id, bool on_top);
void loom_host_on_hold(void (*_Nonnull changed)(bool is_held, bool is_pulled));
void loom_host_takes_mouse(bool takes);
void loom_host_reframe_window(uint32_t id, LoomWindowPlace place);
typedef struct { float least_width, least_height, most_width, most_height, ratio_width, ratio_height; } LoomHostLimits;
void loom_host_limit_window(uint32_t id, LoomHostLimits limits);
void loom_host_scale_window(uint32_t id, float scale);
void loom_host_cover_title_bar(uint32_t id, float x, float y);
void loom_host_move_window(uint32_t clicks);
void loom_host_drag_window(void);
float loom_host_frame_inset(const char *_Nonnull title, uint32_t color);
float loom_host_content_inset_bottom(void);
void loom_host_full_screen(uint32_t wanted);
uint32_t loom_host_select_window(uint32_t id);
bool loom_host_capture(const char *_Nonnull path, float width, float height, float scale,
                       void (*_Nonnull frame)(float width, float height, float scale, double time),
                       double (*_Nonnull step)(uint32_t index));
void loom_host_field(uint32_t session, bool offered, const char *_Nonnull text, bool secure, uint32_t anchor, uint32_t caret, uint32_t marked_start, uint32_t marked_end, float x, float y, float w, float h);
void loom_host_send_text(uint32_t kind, const char *_Nonnull text, uint32_t start, uint32_t end);
void loom_host_cut(uint32_t x, uint32_t y, uint32_t width, uint32_t height);
typedef struct {
    uint64_t page;
    double x, y;
    bool in_scroll;
} LoomHostFingerTarget;
bool loom_host_send_finger(uint32_t kind, float x, float y, LoomHostFingerTarget (*_Nonnull hit)(uint32_t, float, float),
                           void (*_Nonnull mouse)(uint32_t, float, float, uint32_t, uint32_t, uint32_t));
void loom_host_send_mouse(uint32_t kind, float x, float y, bool secondary, uint32_t clicks);
void loom_host_send_scroll(float x, float y, float dx, float dy);
void loom_host_send_swipe(float x, float y, float dx);
void loom_host_send_pinch(float x, float y, float scale);
void loom_host_send_files(float x, float y, const char *_Nonnull paths, bool released);
bool loom_host_send_key(const char *_Nonnull text, bool typed, bool held);
bool loom_host_send_key_up(const char *_Nonnull text);
bool loom_access_active(void);
uint32_t loom_access_frame(void);
bool loom_access_screen_reader(void);
void loom_access_node(uint64_t id, uint32_t part, LoomAccessNode node, const char *_Nonnull label, const char *_Nonnull value, const char *_Nonnull help);
void loom_access_selected_word(const char *_Nonnull word);
void loom_access_action(const char *_Nonnull name);
void loom_access_run(LoomAccessRun run);
void loom_access_character(uint8_t bytes, bool starts_word, float x, float width);
void loom_access_selection(uint32_t anchor_run, uint32_t anchor_character, uint32_t run, uint32_t character);
void loom_host_redraw(uint32_t reason);
void loom_host_drawing(void);
void loom_host_page_fallback(const char *_Nonnull page, const char *_Nonnull reason);
typedef enum { LoomPicturePending = 0, LoomPictureAbsent = 1, LoomPictureFailed = 2, LoomPictureReserved = 3 } LoomPictureMiss;
typedef struct { uint32_t id; uint8_t miss; bool registered, borrowed, animated; double width, height; uint64_t ticket; bool is_template; bool has_tint; bool is_hosted; bool is_lent; uint32_t fallback_tint, fallback_end, leaving; double leaving_width, leaving_height, arrival, arrival_rate, scale; uint64_t source; uint32_t waiting; } LoomPageImage;
static inline LoomPageImage loom_page_image_miss(LoomPictureMiss miss) { return (LoomPageImage){.miss = (uint8_t)miss}; }
static inline LoomPageImage loom_page_registered(LoomPageImage image) { image.registered = true; return image; }
static inline LoomPageImage loom_page_vector(const uint8_t *_Nonnull data, size_t length, LoomVectorRequest vector, bool is_template) {
    if (!length) return loom_page_image_miss(LoomPictureFailed);
    LoomDerivedImage made = loom_image_derive((LoomPixels){data, length}, 0, &vector);
    if (!made.id) return loom_page_image_miss(LoomPictureFailed);
    return (LoomPageImage){.id = made.id, .width = vector.width, .height = vector.height, .ticket = made.ticket, .is_template = is_template,
                           .has_tint = vector.side > 0 || vector.tint <= UINT32_MAX,
                           .fallback_tint = vector.side > 0 || vector.tint > UINT32_MAX ? 0 : (uint32_t)vector.tint};
}
typedef LoomPageImage (*LoomPageImageSource)(const char *_Nonnull name, const char *_Nonnull mode, double width, double height, double scale, uint32_t current, uint64_t request);
typedef struct { double x, y, width, height, scale, r, g, b, a; } LoomPageTextImageRequest;
typedef struct { double x, y, width, height; uint32_t handle; bool in_line, covered; } LoomPageTextImage;
typedef struct { const LoomPageTextImage *_Nonnull data; size_t length; } LoomPageTextImages;
typedef void (*LoomPageTextImagesAsk)(const char *_Nonnull host, uint64_t generation, LoomPageTextImageRequest request);
void loom_host_page_text_images(double width, double height, uint32_t tint, const char *_Nonnull names, LoomPageTextImages places);
static inline void loom_host_page_text_images_set(double width, double height, uint32_t tint,
                                                  const char *_Nonnull names, const LoomPageTextImage *_Nullable places, size_t count) {
    static const LoomPageTextImage empty = {0};
    loom_host_page_text_images(width, height, tint, names, (LoomPageTextImages){places && count ? places : &empty, places ? count : 0});
}
typedef void (*LoomInlineMediaSource)(uint64_t owner, uint32_t tint, uint32_t index, uint32_t count, const char *_Nonnull name, double x, double y, double width, double height, bool covered);
bool loom_host_page_inline_reply(uint32_t index, uint32_t handle, double x, double y, double width, double height);
uint64_t loom_host_page_image_child(void);
typedef uint8_t (*LoomImageRelation)(const char *_Nonnull oldName, const char *_Nonnull newName);
void loom_host_page_image_source(LoomPageImageSource _Nullable source);
typedef void (*LoomPageModelSource)(const char *_Nonnull name, uint64_t ticket);
bool loom_ca_scene_asset(uint64_t id, size_t width, size_t height, const uint8_t *_Nonnull data, size_t count);
typedef struct { uint64_t version; uint32_t handle; } LoomRegisteredAsset;
typedef LoomRegisteredAsset (*LoomPageImageVersion)(const char *_Nonnull name);
void loom_host_page_registered_image_changed(void);
void loom_host_page_media_source(LoomPageTextImagesAsk _Nullable text, LoomPageImageVersion _Nullable versions, LoomImageRelation _Nullable relation,
                                 LoomInlineMediaSource _Nullable inlineMedia, LoomPageImageSource _Nullable source, LoomPageModelSource _Nullable models);
void loom_host_stage_frame(float width, float height, float scale, double time, void (*_Nonnull frame)(float width, float height, float scale, double time));
typedef struct { uint32_t rows, count, id, tint, stamp; } LoomKeptPicture;
LoomKeptPicture loom_host_page_kept_picture(uint64_t handle, uint32_t index);
void loom_host_page_begin_at(double time, bool content, bool view, uint32_t raised_scrolls, bool scenes, bool plays);
bool loom_host_page_shows_picture(uint32_t id);
bool loom_host_page_element_picture(uint64_t handle, uint64_t element, float width, float height, float scale, float x, float y, bool isolated);
typedef struct { bool success, guarded, played, menu; } LoomHostPagePlacement;
LoomHostPagePlacement loom_host_page_place(uint64_t handle, float width, float height, float scale, float x, float y, float zoom, double opacity, bool is_flat, uint32_t background,
                         const char *_Nonnull tooltip, double tip_x, double tip_y,
                         uint32_t tip_text, uint32_t tip_fill, uint32_t tip_border);
void loom_host_page_child_ready(uint64_t owner, uint64_t occurrence);
size_t loom_host_word_specks(double time, double x, double y, double w, double h, double births, uint64_t stream, double from, double until, LoomSeconds output);
static inline size_t loom_word_specks(double time, double x, double y, double w, double h, double births, uint64_t stream, double from, double until, double *_Nonnull output, size_t length) {
    return loom_host_word_specks(time, x, y, w, h, births, stream, from, until, (LoomSeconds){output, length});
}
typedef struct { int32_t count; double tick; } LoomDustStatus;
LoomDustStatus loom_host_page_dust_count(uint64_t handle);
void loom_host_page_blink(const char *_Nonnull name, uint32_t color, double first, double interval);
bool loom_host_page_dust(const char *_Nonnull name, double width, double height, uint32_t color, double time, double x, double y, double w, double h, double births, uint64_t stream, double from, double until, bool frozen);
void loom_host_page_presented_scene(const char *_Nonnull name, uint64_t handle, uint64_t root, double x, double y, double left, double top, bool foreground);
bool loom_host_page_child(const char *_Nonnull name, uint64_t handle, uint32_t background, bool media_only);
typedef struct {
    int64_t id;
    uint32_t instance, part;
    bool leaving, moving;
    double x, y, scale, opacity, shake, wake;
} LoomPresentedChip;
size_t loom_host_blink_count(void);
double loom_host_blink_tick(size_t index, double elapsed);
void loom_host_scene_draw_ms(double ms);
typedef struct { size_t count, bytes, width, height; } LoomSceneFrame;
typedef struct { uint32_t tag; double x, y, width, height, alpha; } LoomPaintedImage;
void loom_host_watch_image(uint32_t tag, const char *_Nonnull name);
LoomPaintedImage loom_host_painted_image(uint32_t index);
LoomSceneFrame loom_host_page_scene(uint64_t handle, size_t index, LoomMaskBuffer pixels);
static inline LoomSceneFrame loom_host_scene_frame(uint64_t handle, size_t index, uint8_t *_Nullable data, size_t length) {
    uint8_t empty = 0;
    return loom_host_page_scene(handle, index, (LoomMaskBuffer){data ? data : &empty, data ? length : 0});
}
LoomPresentedChip loom_host_page_chip(uint64_t handle, uint32_t index);
bool loom_host_page_draw(uint64_t handle, float width, float height, float scale);
double loom_host_refresh(void);
typedef struct {
    uint64_t clock, layer, view;
    double time, target, base, left, top, width, height, gripLeft, gripWidth;
    size_t first, end, views, tracks;
    uint8_t property;
    double extent, distance, speed, depth, active_x, previous_x;
    bool active, full, rtl, inverted;
    double shapeX, shapeY, shapeWidth, shapeHeight, strokeWidth;
    uint32_t stroke;
} LoomPageTrack;
bool loom_host_redraw_window(uint32_t id, LoomPageTrack track, uint32_t reason);
void loom_show_damage(bool on);
bool loom_host_active(void);
bool loom_app_active(void);
bool loom_window_hidden(uint32_t id);
void loom_host_presence(void (*_Nonnull changed)(bool active, bool visible));
void loom_host_low_memory(void (*_Nonnull low)(void));
void loom_host_activate_window(uint32_t id);
void loom_host_activate_main(void);
void loom_host_activation_token(char const *_Nonnull token);
void loom_host_hide(void);
void loom_host_stay_in_tray(bool wanted);
void loom_host_start_hidden(bool wanted);
bool loom_host_hide_in_tray(void);
void loom_host_attention(void);
void loom_host_wake(double seconds, uint32_t reason);
double loom_host_page_pace(void);
void loom_host_link(double seconds);
void loom_host_shield(bool wanted);
typedef struct { const float *_Nonnull data; size_t length; } LoomAudioSamples;
typedef struct {
    double red, green, blue, alpha;
    bool dark, reduced_motion, reduced_transparency;
} LoomAppearance;
#if defined(_WIN32) || (defined(__linux__) && !defined(__ANDROID__))
LoomAppearance loom_appearance_observe(void (*_Nonnull changed)(LoomAppearance now, bool look, bool display));
bool loom_assistive_observe(void (*_Nonnull changed)(bool reads));
void loom_memory_observe(void (*_Nonnull changed)(uint32_t level));
void loom_memory_stop(void);
typedef struct { double seconds; uint64_t memory; bool timed, measured; } LoomProcessUsage;
LoomProcessUsage loom_process_usage(void);
typedef struct { int64_t started; uint64_t window; uint32_t process; } LoomProcess;
LoomProcess loom_process_foreground(void);
bool loom_process_running(LoomProcess process);
bool loom_process_can_activate(LoomProcess process);
void loom_process_activate(LoomProcess process);
typedef struct {
    double x, y, width, height;
    double work_x, work_y, work_width, work_height;
    double scale;
    uint32_t id, rate;
    bool active;
} LoomScreen;
bool loom_displays_observe(void (*_Nonnull changed)(void));
void loom_displays_screens(void (*_Nonnull screen)(LoomScreen screen));
typedef void (*LoomTextFound)(const char *_Nonnull text);
void loom_device_model(LoomTextFound _Nonnull found);
void loom_keyboard_languages(void (*_Nonnull found)(const char *_Nonnull language, bool selected));
void loom_power_observe(uint64_t id, void (*_Nonnull changed)(uint64_t id, bool present, double percentage));
void loom_power_stop(uint64_t id);
void loom_session_observe(void (*_Nonnull changed)(uint32_t events, int32_t lock, uint64_t delay));
#ifdef _WIN32
bool loom_display_awake(bool holds);
#else
void loom_session_allow_sleep(uint64_t delay);
#endif
typedef struct { uint8_t bytes[16]; } LoomLocalAddress;
LoomLocalAddress loom_local_address(void);
void loom_window_icon_push(uint32_t width, uint32_t height, LoomImageBytes rgba);
static inline void loom_window_icon(uint32_t width, uint32_t height, const uint8_t *_Nonnull rgba, size_t length) {
    loom_window_icon_push(width, height, (LoomImageBytes){rgba, length});
}
typedef struct { const uint8_t *_Nonnull ptr; size_t len; } LoomVideoPixels;
typedef struct { uint32_t width, height, turn; bool bt601, full; int64_t time; } LoomCameraFrame;
void loom_camera_start(uint32_t id, const char *_Nonnull device, void (*_Nonnull frame)(uint32_t, LoomCameraFrame, LoomVideoPixels), void (*_Nonnull finish)(uint32_t, uint32_t));
typedef struct {
    uint64_t window;
    uint32_t device, width, height;
    double frames_per_second;
    bool cursor;
} LoomScreenShare;
bool loom_screen_share_start(uint32_t id, LoomScreenShare share, void (*_Nonnull frame)(uint32_t, LoomCameraFrame, LoomVideoPixels), void (*_Nonnull finish)(uint32_t, uint32_t));
#ifdef _WIN32
typedef enum : uint32_t { LoomScreenShareScreen, LoomScreenShareWindow } __attribute__((enum_extensibility(closed))) LoomScreenShareKind;
typedef struct {
    int64_t number;
    LoomScreenShareKind kind;
    uint32_t width, height;
} LoomScreenShareSource;
void loom_screen_share_list(void (*_Nonnull found)(LoomScreenShareSource source, const char *_Nonnull title));
#else
ptrdiff_t loom_screen_share_sources(LoomMaskBuffer out);
static inline ptrdiff_t loom_screen_share_copy(uint8_t *_Nonnull data, size_t length) {
    return loom_screen_share_sources((LoomMaskBuffer){data, length});
}
#endif
void loom_camera_stop(uint32_t id);
typedef struct { uint32_t width, height, turn, sound_rate, bit_rate; bool bt601, full_range; } LoomMovieFormat;
bool loom_movie_pixels(LoomVideoPixels planes, LoomMovieFormat format, LoomMaskBuffer rgba);
static inline bool loom_movie_still(const uint8_t *_Nonnull planes, size_t count, LoomMovieFormat format, uint8_t *_Nonnull rgba, size_t length) {
    return count > 0 && length > 0 && loom_movie_pixels((LoomVideoPixels){planes, count}, format, (LoomMaskBuffer){rgba, length});
}
typedef struct { const uint8_t *_Nonnull ptr; size_t len; } LoomSoundBytes;
bool loom_sound_audible(void);
uint32_t loom_sound_start(LoomSoundBytes bytes, float volume, int32_t repeats);
static inline uint32_t loom_start_sound(const uint8_t *_Nonnull data, size_t length, float volume, int32_t repeats) {
    return loom_sound_start((LoomSoundBytes){data, length}, volume, repeats);
}
void loom_sound_volume(uint32_t id, float volume);
void loom_sound_stop(uint32_t id);
bool loom_shortcuts_observe(uint32_t id, void (*_Nonnull heard)(uint32_t id, uint32_t kind, uint32_t code, uint32_t flags));
void loom_shortcuts_stop(uint32_t id);
size_t loom_capture_devices(void);
typedef struct { size_t length; bool changed; } LoomSoundRates;
LoomSoundRates loom_sound_rates(const char *_Nonnull outputs, const char *_Nonnull known);
int32_t loom_microphone_open(uint32_t id, const char *_Nonnull device, void (*_Nonnull changed)(uint32_t id));
ptrdiff_t loom_microphone_read(uint32_t id, LoomMaskBuffer samples);
static inline ptrdiff_t loom_microphone_copy(uint32_t id, uint8_t *_Nonnull data, size_t length) {
    return length > 0 ? loom_microphone_read(id, (LoomMaskBuffer){data, length}) : 0;
}
void loom_microphone_close(uint32_t id);
size_t loom_sound_open(const char *_Nonnull name, const char *_Nonnull data_folders);
typedef struct { uint8_t *_Nonnull data; size_t length; } LoomFileBuffer;
bool loom_file_picture_read(LoomFileBuffer buffer);
static inline bool loom_file_picture_copy(uint8_t *_Nonnull data, size_t length) {
    return length > 0 && loom_file_picture_read((LoomFileBuffer){data, length});
}
#endif

void loom_host_attend(void (*_Nonnull work)(void));
void loom_host_signal(void);
bool loom_host_asks(void);
#ifdef __linux__
bool loom_host_watch_main_queue(void);
bool loom_host_main_queue_waits(void);
#endif
typedef struct { uint8_t *_Nonnull data; size_t length; } LoomClipboardBuffer;
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomClipboardBytes;
size_t loom_clipboard_file_path(LoomClipboardBytes address, LoomClipboardBuffer path);
static inline size_t loom_file_path(const uint8_t *_Nonnull address, size_t length, uint8_t *_Nonnull path, size_t count) {
    return count > 0 ? loom_clipboard_file_path((LoomClipboardBytes){address, length}, (LoomClipboardBuffer){path, count}) : 0;
}
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomInheritedBytes;
typedef struct { uint8_t *_Nonnull data; size_t length; } LoomInheritedBuffer;
void loom_inherited_begin(uint32_t operation);
void loom_inherited_argument(LoomInheritedBytes bytes);
uint32_t loom_inherited_step(uint32_t status);
size_t loom_inherited_count(void);
size_t loom_inherited_size(size_t index);
bool loom_inherited_read(size_t index, LoomInheritedBuffer bytes);
void loom_inherited_finish(void);
static inline void loom_inherited_give(const uint8_t *_Nonnull data, size_t length) {
    loom_inherited_argument((LoomInheritedBytes){data, length});
}
static inline bool loom_inherited_take(size_t index, uint8_t *_Nonnull data, size_t length) {
    return loom_inherited_read(index, (LoomInheritedBuffer){data, length});
}
uint64_t loom_host_speller(void);
#ifdef _WIN32
#include <stddef.h>
void loom_host_run_main_queue(void);
bool loom_host_watch_main_queue(void (*_Nonnull filled)(void));
void loom_host_hold_main_queue(bool held);
typedef struct { bool connected, metered; } LoomNetwork;
typedef struct {
    uint32_t failure;
    double latitude, longitude, accuracy, altitude, altitude_accuracy, heading, speed, time;
} LoomPlace;
typedef struct { uint32_t width, height; } LoomShellPicture;
typedef struct { double x, y, width, height; int32_t process, layer; } LoomScreenWindow;
bool loom_taskbar_badge(uint32_t count, const char *_Nonnull description);
void loom_taskbar_flash(uint32_t times);
void loom_window_observe(void (*_Nonnull changed)(uint64_t window, bool active, bool visible, bool minimized), void (*_Nonnull ending)(void));
bool loom_workspace_reveal(const char *_Nonnull addresses);
bool loom_workspace_open(const char *_Nonnull item, bool address);
bool loom_workspace_visit(const char *_Nonnull link, const char *_Nonnull program);
void loom_workspace_program(const char *_Nonnull scheme, LoomTextFound _Nonnull found);
void loom_workspace_recycle(uint32_t id, const char *_Nonnull paths, void (*_Nonnull event)(uint32_t id, uint32_t kind, const char *_Nonnull text));
LoomShellPicture loom_shell_file_icon(const char *_Nonnull path, double width, double height);
LoomShellPicture loom_shell_type_icon(const char *_Nonnull extension, double width, double height);
void loom_thumbnail_start(uint32_t id, const char *_Nonnull address, double width, double height, double scale, void (*_Nonnull reply)(uint32_t id, LoomShellPicture picture, double scale));
bool loom_shell_picture_read(LoomClipboardBuffer bytes);
static inline bool loom_copy_picture(uint8_t *_Nonnull data, size_t length) {
    return loom_shell_picture_read((LoomClipboardBuffer){data, length});
}
double loom_idle_time(void);
void loom_keyboard_observe(void (*_Nonnull changed)(void));
bool loom_dialog_show(uint32_t id, uint64_t owner, const char *_Nonnull request, void (*_Nonnull event)(uint32_t id, uint32_t kind, const char *_Nonnull text));
void loom_dialog_cancel(uint32_t id);
char *_Nullable loom_file_association(const char *_Nonnull value, bool extension, char *_Nullable (*_Nonnull reply)(const char *_Nonnull text));
bool loom_share_show(uint32_t id, uint64_t window, const char *_Nonnull text, const char *_Nonnull link, const char *_Nonnull files,
                     void (*_Nonnull reply)(uint32_t id, bool shared));
LoomNetwork loom_network_state(void);
void loom_network_observe(void (*_Nonnull changed)(void));
int32_t loom_capability_access(const char *_Nonnull name);
void loom_capability_request(uint32_t id, const char *_Nonnull name, void (*_Nonnull reply)(uint32_t id, int32_t status));
void loom_location_find(uint32_t id, uint32_t meters, void (*_Nonnull reply)(uint32_t id, LoomPlace place));
void loom_location_cancel(uint32_t id);
LoomProcess loom_process_find(uint32_t process);
void loom_process_name(LoomProcess process, LoomTextFound _Nonnull found);
void loom_process_app(LoomProcess process, LoomTextFound _Nonnull found);
void loom_process_screen_window(uint64_t window, void (*_Nonnull found)(LoomScreenWindow window, const char *_Nullable name, const char *_Nullable title));
bool loom_shield_window(uint64_t window, uint32_t affinity);
int64_t loom_protection_run(bool opens, LoomClipboardBytes data, LoomClipboardBytes entropy);
bool loom_protection_take(LoomClipboardBuffer bytes);
void loom_time_zone(void (*_Nonnull found)(const char *_Nonnull name));
void loom_region_observe(void (*_Nonnull changed)(void));
void loom_sound_beep(void);
typedef struct { const float *_Nonnull data; size_t length; } LoomSpeechSamples;
typedef enum : uint32_t {
    LoomSpeechPartial, LoomSpeechPhrase, LoomSpeechStopped, LoomSpeechFailed,
} __attribute__((enum_extensibility(closed))) LoomSpeechEvent;
void loom_speech_locales(void (*_Nonnull found)(const char *_Nonnull locale));
bool loom_speech_supports(const char *_Nonnull locale);
uint32_t loom_speech_open(const char *_Nonnull locale, double rate);
bool loom_speech_start(uint32_t id, void (*_Nonnull event)(uint32_t id, LoomSpeechEvent event, const char *_Nonnull text));
void loom_speech_write(uint32_t id, LoomSpeechSamples samples);
void loom_speech_finish(uint32_t id);
void loom_speech_close(uint32_t id);
static inline void loom_speech_samples(uint32_t id, const float *_Nonnull data, size_t length) {
    if (length > 0) { loom_speech_write(id, (LoomSpeechSamples){data, length}); }
}
typedef struct { int32_t x, y, width, height; } LoomWebArea;
typedef struct { const LoomWebArea *_Nonnull data; size_t length; } LoomWebAreas;
uint64_t loom_window_handle(uint32_t id);
typedef enum : uint32_t {
    LoomWebAddress, LoomWebStarted, LoomWebRedirected, LoomWebCommitted, LoomWebFinished, LoomWebFailed, LoomWebTitle, LoomWebProgress, LoomWebBack, LoomWebItems, LoomWebDecide,
    LoomWebMessage, LoomWebWindow, LoomWebAlert, LoomWebConfirm, LoomWebPermission, LoomWebResource, LoomWebAnswer, LoomWebClosed, LoomWebFocused, LoomWebLeft, LoomWebPressed,
} __attribute__((enum_extensibility(closed))) LoomWebEventKind;
bool loom_web_available(void);
void loom_web_observe(bool (*_Nonnull takes)(uint32_t id, const char *_Nonnull key, uint32_t modifiers),
                      void (*_Nonnull receive)(uint32_t id, LoomWebEventKind kind, uint64_t number, int32_t value, const char *_Nonnull first, const char *_Nonnull second));
bool loom_web_open(uint32_t id, const char *_Nonnull options);
void loom_web_load(uint32_t id, uint32_t load, const char *_Nonnull url, const char *_Nullable referrer);
void loom_web_reload(uint32_t id);
void loom_web_stop(uint32_t id);
bool loom_web_ask(uint32_t id, uint64_t ticket, const char *_Nonnull action, const char *_Nonnull values);
void loom_web_set_background(uint32_t id, uint8_t red, uint8_t green, uint8_t blue);
void loom_web_place(uint32_t id, uint64_t window, LoomWebArea area, LoomWebArea clip, double scale, LoomWebAreas covers, bool reachable, bool is_dark);
static inline void loom_web_place_under(uint32_t id, uint64_t window, LoomWebArea area, LoomWebArea clip, double scale, const LoomWebArea *_Nonnull covers, size_t count, bool reachable, bool is_dark) {
    loom_web_place(id, window, area, clip, scale, (LoomWebAreas){covers, count}, reachable, is_dark);
}
void loom_web_focus(uint32_t id, bool takes, int32_t step);
void loom_web_answer(uint32_t id, uint64_t ticket, int32_t answer);
void loom_web_respond(uint32_t id, uint64_t ticket, int32_t status, const char *_Nonnull headers, LoomClipboardBytes body);
static inline void loom_web_respond_bytes(uint32_t id, uint64_t ticket, int32_t status, const char *_Nonnull headers, const uint8_t *_Nonnull data, size_t length) {
    loom_web_respond(id, ticket, status, headers, (LoomClipboardBytes){data, length});
}
void loom_web_close(uint32_t id);
void loom_web_clear_cache(const char *_Nonnull folder);
bool loom_hello_state(uint32_t id, void (*_Nonnull reply)(uint32_t id, int32_t availability, uint32_t present, uint32_t enrolled));
bool loom_hello_verify(uint32_t id, uint64_t window, const char *_Nonnull message, void (*_Nonnull reply)(uint32_t id, int32_t result));
void loom_hello_cancel(uint32_t id);
typedef struct { const int32_t *_Nonnull data; size_t length; } LoomPasskeyAlgorithms;
typedef struct { uint32_t user_verification, attestation, timeout; bool resident_key; } LoomPasskeyOptions;
typedef void (*LoomPasskeyReply)(uint32_t id, int32_t status, size_t credential, size_t attestation);
bool loom_passkey_supported(void);
bool loom_passkey_create(uint32_t id, uint64_t window, const char *_Nonnull relying_party, LoomClipboardBytes user, const char *_Nonnull user_name, const char *_Nonnull client_data,
                         const char *_Nonnull hash_algorithm, LoomPasskeyAlgorithms algorithms, LoomPasskeyOptions options, LoomPasskeyReply _Nonnull reply);
bool loom_passkey_take(uint32_t id, LoomClipboardBuffer bytes);
void loom_passkey_stop(uint32_t id);
static inline bool loom_passkey_make(uint32_t id, uint64_t window, const char *_Nonnull relying_party, const uint8_t *_Nonnull user, size_t user_length, const char *_Nonnull user_name,
                                     const char *_Nonnull client_data, const char *_Nonnull hash_algorithm, const int32_t *_Nonnull algorithms, size_t algorithm_count,
                                     LoomPasskeyOptions options, LoomPasskeyReply _Nonnull reply) {
    return user_length > 0 && algorithm_count > 0
        && loom_passkey_create(id, window, relying_party, (LoomClipboardBytes){user, user_length}, user_name, client_data, hash_algorithm,
                               (LoomPasskeyAlgorithms){algorithms, algorithm_count}, options, reply);
}
static inline bool loom_passkey_copy(uint32_t id, uint8_t *_Nonnull data, size_t length) {
    return length > 0 && loom_passkey_take(id, (LoomClipboardBuffer){data, length});
}
uint32_t loom_movie_start(const char *_Nonnull path, LoomMovieFormat format);
uint32_t loom_movie_frame(uint32_t id, LoomVideoPixels planes, int64_t ticks, int32_t timescale);
uint32_t loom_movie_sound(uint32_t id, LoomVideoPixels samples);
void loom_movie_finish(uint32_t id, int64_t ticks, int32_t timescale, uint32_t reply, void (*_Nonnull finished)(uint32_t reply, bool done));
void loom_movie_cancel(uint32_t id);
bool loom_movie_join(uint32_t id, const char *_Nonnull paths, const char *_Nonnull output, double start, double end, void (*_Nonnull finished)(uint32_t id, double seconds));
void loom_movie_join_stop(uint32_t id);
static inline uint32_t loom_movie_add_frame(uint32_t id, const uint8_t *_Nonnull data, size_t length, int64_t ticks, int32_t timescale) {
    return length > 0 ? loom_movie_frame(id, (LoomVideoPixels){data, length}, ticks, timescale) : 2;
}
static inline uint32_t loom_movie_add_sound(uint32_t id, const uint8_t *_Nonnull data, size_t length) {
    return length > 0 ? loom_movie_sound(id, (LoomVideoPixels){data, length}) : 2;
}
typedef enum : uint32_t {
    LoomToastOpened, LoomToastDismissed, LoomToastReplied, LoomToastForgotten,
} __attribute__((enum_extensibility(closed))) LoomToastAnswer;
bool loom_toasts_connect(const char *_Nonnull app, const char *_Nonnull name, const char *_Nonnull icon,
                         void (*_Nonnull event)(uint64_t ticket, LoomToastAnswer answer, const char *_Nonnull text));
uint32_t loom_toasts_setting(void);
void loom_toasts_clear(void);
uint64_t loom_toasts_post(bool has_account, int64_t account, const char *_Nonnull identifier,
                          const char *_Nonnull title, const char *_Nonnull subtitle, const char *_Nonnull body,
                          const char *_Nullable sound, const char *_Nullable dismiss, const char *_Nullable reply, const char *_Nonnull placeholder,
                          uint32_t width, uint32_t height, LoomClipboardBytes premultiplied);
static inline uint64_t loom_post_toast(bool has_account, int64_t account, const char *_Nonnull identifier,
                                       const char *_Nonnull title, const char *_Nonnull subtitle, const char *_Nonnull body,
                                       const char *_Nullable sound, const char *_Nullable dismiss, const char *_Nullable reply, const char *_Nonnull placeholder,
                                       uint32_t width, uint32_t height, const uint8_t *_Nonnull premultiplied, size_t length) {
    return loom_toasts_post(has_account, account, identifier, title, subtitle, body, sound, dismiss, reply, placeholder,
                            width, height, (LoomClipboardBytes){premultiplied, length});
}
void loom_toasts_list(void (*_Nonnull shown)(uint64_t ticket));
static inline int64_t loom_protect_bytes(bool opens, const uint8_t *_Nonnull data, size_t length, const uint8_t *_Nonnull entropy, size_t entropy_length) {
    return loom_protection_run(opens, (LoomClipboardBytes){data, length}, (LoomClipboardBytes){entropy, entropy_length});
}
static inline bool loom_take_protected(uint8_t *_Nonnull data, size_t length) {
    return loom_protection_take((LoomClipboardBuffer){data, length});
}
#endif
#if defined(_WIN32) || (defined(__linux__) && !defined(__ANDROID__))
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomNotificationBytes;
void loom_notifications_remove_delivered(uint32_t connection, LoomNotificationBytes identifiers);
#if defined(__linux__)
void loom_notifications_remove_shown(uint32_t connection);
#endif
static inline void loom_notifications_remove(void (*_Nonnull remove)(uint32_t, LoomNotificationBytes), uint32_t connection, const uint8_t *_Nonnull data, size_t length) {
    static const uint8_t empty = 0;
    remove(connection, (LoomNotificationBytes){data && length ? data : &empty, data ? length : 0});
}
typedef enum : uint32_t {
    LoomPlayerPlay, LoomPlayerPause, LoomPlayerTogglePlayPause, LoomPlayerNextTrack, LoomPlayerPreviousTrack, LoomPlayerSeek, LoomPlayerLost,
} __attribute__((enum_extensibility(closed))) LoomPlayerEventKind;
typedef struct { LoomPlayerEventKind kind; uint32_t connection; double seconds; } LoomPlayerEvent;
typedef enum : uint32_t { LoomPlayerAudio, LoomPlayerVideo } __attribute__((enum_extensibility(closed))) LoomPlayerKind;
typedef enum : uint32_t { LoomPlayerPlaying, LoomPlayerPaused, LoomPlayerStopped } __attribute__((enum_extensibility(closed))) LoomPlayerState;
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomPlayerBytes;
typedef struct { bool fresh; uint32_t width, height; LoomPlayerBytes pixels; } LoomPlayerArtwork;
typedef struct {
    LoomPlayerBytes title, artist;
    bool has_artist;
    LoomPlayerKind kind;
    LoomPlayerState state;
    double duration, elapsed, rate;
    LoomPlayerBytes track_identity;
    bool has_track_identity;
    LoomPlayerArtwork artwork;
} LoomPlayerItem;
typedef struct { bool next, previous, seek; } LoomPlayerAvailable;
uint32_t loom_player_connect(void (*_Nonnull event)(LoomPlayerEvent event));
bool loom_player_publish(uint32_t connection, const LoomPlayerItem *_Nullable item, const LoomPlayerAvailable *_Nullable available);
static inline bool loom_player_post(uint32_t connection,
                                    const uint8_t *_Nonnull title, size_t title_length,
                                    bool has_artist, const uint8_t *_Nonnull artist, size_t artist_length,
                                    LoomPlayerKind kind, LoomPlayerState state,
                                    double duration, double elapsed, double rate,
                                    bool has_track_identity, const uint8_t *_Nonnull track_identity, size_t track_identity_length,
                                    bool fresh, uint32_t width, uint32_t height, const uint8_t *_Nonnull pixels, size_t bytes) {
    LoomPlayerItem item = {
        {title, title_length}, {artist, artist_length}, has_artist, kind, state,
        duration, elapsed, rate,
        {track_identity, track_identity_length}, has_track_identity,
        {fresh, width, height, {pixels, bytes}},
    };
    return loom_player_publish(connection, &item, 0);
}
static inline bool loom_player_set_available(uint32_t connection, bool next, bool previous, bool seek) {
    LoomPlayerAvailable available = {next, previous, seek};
    return loom_player_publish(connection, 0, &available);
}
void loom_player_withdraw(uint32_t connection);
typedef struct { size_t start, end; } LoomTrayString;
typedef struct {
    size_t children;
    LoomTrayString name, key, label;
    bool separator, checked, enabled;
} LoomTrayEntry;
typedef struct { const LoomTrayEntry *_Nonnull data; size_t length; } LoomTrayEntries;
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomTrayText;
uint32_t loom_tray_connect(void (*_Nonnull event)(uint32_t connection, uint32_t kind, LoomTrayText name));
bool loom_tray_publish(uint32_t connection, const char *_Nonnull id, const char *_Nonnull title, const char *_Nonnull icon, const char *_Nonnull tooltip,
                       LoomTrayEntries entries, LoomTrayText text);
static inline bool loom_tray_publish_menu(uint32_t connection, const char *_Nonnull id, const char *_Nonnull title, const char *_Nonnull icon, const char *_Nonnull tooltip,
                                          const LoomTrayEntry *_Nonnull entries, size_t count, const uint8_t *_Nonnull text, size_t length) {
    return loom_tray_publish(connection, id, title, icon, tooltip, (LoomTrayEntries){entries, count}, (LoomTrayText){text, length});
}
void loom_tray_withdraw(uint32_t connection);
typedef enum : uint32_t { LoomProxyDirect, LoomProxySocks, LoomProxyHTTP, LoomProxyUnavailable } __attribute__((enum_extensibility(closed))) LoomProxyRoute;
void loom_proxy_resolve(uint32_t id, const char *_Nonnull url, void (*_Nonnull found)(uint32_t id, LoomProxyRoute route, const char *_Nonnull host, uint16_t port));
void loom_proxy_observe(void (*_Nullable changed)(void));
void loom_file_preview_show(uint32_t id, uint64_t owner, const char *_Nonnull address, const char *_Nonnull title,
                            void (*_Nonnull ended)(uint32_t id, bool refused));
void loom_file_preview_hide(void);
#endif
#if defined(__linux__) && !defined(__ANDROID__)
typedef enum : uint32_t {
    LoomWebkitWaiting, LoomWebkitStarted, LoomWebkitRedirected, LoomWebkitCommitted, LoomWebkitFinished, LoomWebkitFailed, LoomWebkitAddress,
    LoomWebkitTitle, LoomWebkitProgress, LoomWebkitHistoryChanged, LoomWebkitMessage, LoomWebkitWindow, LoomWebkitClosed, LoomWebkitDecide,
    LoomWebkitAlert, LoomWebkitConfirm, LoomWebkitFiles, LoomWebkitCapture, LoomWebkitResource, LoomWebkitCursor, LoomWebkitFieldChanged,
    LoomWebkitOffered, LoomWebkitPaste, LoomWebkitCopied, LoomWebkitAnswer, LoomWebkitFullScreen, LoomWebkitPicture, LoomWebkitKey,
    LoomWebkitEnded, LoomWebkitAbandoned,
} __attribute__((enum_extensibility(closed))) LoomWebkitEventKind;
typedef struct { double x, y, width, height; } LoomWebkitArea;
typedef struct { double red, green, blue, alpha; } LoomWebkitColor;
typedef struct { double size; LoomWebkitColor ink, paper; bool secret; } LoomWebkitField;
typedef struct { const char *_Nonnull title, *_Nullable command, *_Nullable key; bool enabled, header, checked; } LoomWebkitOption;
typedef struct { const LoomWebkitOption *_Nullable data; size_t length; } LoomWebkitOptions;
typedef struct { const int64_t *_Nullable data; size_t back, forward; } LoomWebkitHistory;
typedef struct {
    LoomWebkitEventKind kind;
    uint32_t page, ticket, code;
    bool flag;
    double value;
    const char *_Nullable text, *_Nullable detail;
    LoomWebkitArea area;
    LoomWebkitField field;
    LoomWebkitOptions options;
    LoomWebkitHistory history;
} LoomWebkitEvent;
static inline LoomWebkitOption loom_webkit_option(LoomWebkitOptions options, size_t index) { return options.data[index]; }
static inline int64_t loom_webkit_item(LoomWebkitHistory history, size_t index) { return history.data[index]; }
typedef enum : uint32_t { LoomWebkitMove, LoomWebkitPress, LoomWebkitRelease, LoomWebkitWheel, LoomWebkitShow, LoomWebkitHide } __attribute__((enum_extensibility(closed))) LoomWebkitInputKind;
typedef struct { LoomWebkitInputKind kind; double x, y, dx, dy; uint32_t button, clicks, modifiers; } LoomWebkitInput;
bool loom_webkit_start(const char *_Nonnull path, bool (*_Nonnull event)(LoomWebkitEvent event));
void loom_webkit_receive(void);
uint32_t loom_webkit_open(const char *_Nonnull options);
bool loom_webkit_send(uint32_t page, const char *_Nonnull action, uint32_t ticket, const char *_Nonnull values);
bool loom_webkit_input(uint32_t page, LoomWebkitInput input);
void loom_webkit_focus(uint32_t page, bool focused, int32_t step);
void loom_webkit_close(uint32_t page);
typedef struct { double value; bool known; } LoomReading;
typedef struct {
    double latitude, longitude, accuracy;
    LoomReading altitude, speed, heading;
    uint64_t seconds, microseconds;
    bool dated;
} LoomLocation;
typedef enum : uint32_t {
    LoomPortalConnected, LoomPortalReplied, LoomPortalAnswered, LoomPortalClosed,
    LoomPortalNetworkChanged, LoomPortalRestarted, LoomPortalLost,
} __attribute__((enum_extensibility(closed))) LoomPortalEventKind;
typedef struct { const char *_Nonnull text; } LoomPortalItem;
typedef struct { const LoomPortalItem *_Nullable data; size_t length; } LoomPortalItems;
typedef struct { bool connected, metered; } LoomPortalNetwork;
typedef struct {
    LoomPortalEventKind kind;
    uint32_t id, code, value;
    const char *_Nullable text;
    LoomPortalItems items;
    LoomPortalNetwork network;
    LoomLocation place;
} LoomPortalEvent;
static inline LoomPortalItem loom_portal_item(LoomPortalItems items, size_t index) { return items.data[index]; }
bool loom_portal_connect(void (*_Nonnull event)(LoomPortalEvent event));
void loom_portal_dialog(uint32_t id, bool save, bool modal, bool multiple, bool directory, const char *_Nonnull parent, const char *_Nonnull title,
                        const char *_Nonnull button, const char *_Nonnull folder, const char *_Nonnull name, const char *_Nonnull filters);
void loom_portal_location(uint32_t id, uint32_t accuracy);
void loom_portal_cancel(uint32_t id);
void loom_portal_inhibit(const char *_Nonnull token, const char *_Nonnull reason);
void loom_portal_access_camera(uint32_t id);
void loom_portal_network(uint32_t id);
void loom_portal_screencast(uint32_t id);
void loom_portal_close(const char *_Nonnull handle);
bool loom_portal_open(const char *_Nonnull target);
void loom_portal_reveal(const char *_Nonnull paths);
bool loom_portal_open_settings(uint32_t page);
typedef enum : uint32_t {
    LoomNotificationConnecting, LoomNotificationReady, LoomNotificationUnavailable, LoomNotificationCompleted,
    LoomNotificationDelivered, LoomNotificationOpened, LoomNotificationDismissed, LoomNotificationReplied,
    LoomNotificationReleased, LoomNotificationSync, LoomNotificationLost,
} __attribute__((enum_extensibility(closed))) LoomNotificationEventKind;
typedef enum : uint32_t {
    LoomNotificationStatusOk, LoomNotificationStatusUnavailable, LoomNotificationStatusRejected, LoomNotificationStatusCancelled,
} __attribute__((enum_extensibility(closed))) LoomNotificationStatus;
typedef struct {
    LoomNotificationEventKind kind;
    uint32_t connection;
    uint64_t ticket;
    LoomNotificationStatus status;
    const char *_Nullable text;
    const uint64_t *_Nullable tickets;
    size_t pending_count, delivered_count;
} LoomNotificationEvent;
typedef struct { size_t start, end; } LoomNotificationRange;
typedef struct {
    bool has_account;
    int64_t account;
    LoomNotificationRange identifier, title, subtitle, body, sound, dismiss, reply_title, reply_placeholder, reply_submit;
    bool has_subtitle, has_sound, has_dismiss, has_reply;
    uint32_t image_width, image_height;
} LoomNotificationPost;
typedef struct { uint64_t ticket; LoomNotificationStatus status; } LoomNotificationSendResult;
uint32_t loom_notifications_connect(void (*_Nonnull event)(LoomNotificationEvent event));
LoomNotificationSendResult loom_notifications_send(uint32_t connection, const LoomNotificationPost *_Nonnull post, LoomNotificationBytes text, LoomNotificationBytes image_rgba);
void loom_notifications_remove_pending(uint32_t connection, LoomNotificationBytes identifiers);
static inline LoomNotificationSendResult loom_notifications_send_bytes(uint32_t connection, const LoomNotificationPost *_Nonnull post,
                                                                       const uint8_t *_Nonnull text, size_t text_length,
                                                                       const uint8_t *_Nonnull image_rgba, size_t image_length) {
    static const uint8_t empty = 0;
    return loom_notifications_send(connection, post,
                                   (LoomNotificationBytes){text && text_length ? text : &empty, text ? text_length : 0},
                                   (LoomNotificationBytes){image_rgba && image_length ? image_rgba : &empty, image_rgba ? image_length : 0});
}
bool loom_fprint_connect(uint64_t generation, void (*_Nonnull event)(uint64_t generation, uint32_t kind, uint32_t id, uint32_t code, const char *_Nonnull text));
bool loom_fprint_call(uint64_t generation, uint32_t id, const char *_Nonnull member, const char *_Nonnull device);
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomSearchBytes;
void loom_search_connect(const char *_Nonnull name, const char *_Nonnull path, uint64_t token,
                         void (*_Nonnull call)(uint64_t token, LoomSearchBytes ids, LoomSearchBytes terms));
void loom_search_disconnect(uint64_t token);
typedef struct { size_t offset, length; } LoomSearchRange;
typedef struct {
    LoomSearchRange id, name, detail, pixels;
    int32_t width, height;
    bool remove;
} LoomSearchRow;
typedef struct { const LoomSearchRow *_Nonnull data; size_t length; } LoomSearchRows;
void loom_search_update(uint64_t token, LoomSearchRows rows, LoomSearchBytes bytes);
static inline void loom_search_publish(uint64_t token, const LoomSearchRow *_Nonnull rows, size_t count, const uint8_t *_Nonnull bytes, size_t length) {
    loom_search_update(token, (LoomSearchRows){rows, count}, (LoomSearchBytes){bytes, length});
}
size_t loom_host_identify(void);
void loom_launcher_update(const char *_Nullable label);
typedef struct { uint32_t width, height, uri, modified; } LoomFilePicture;
LoomFilePicture loom_file_picture(const char *_Nonnull path, uint32_t pixels);
size_t loom_file_type(const char *_Nonnull file_name, const char *_Nonnull data_folders);
LoomFilePicture loom_file_icon(const char *_Nonnull icon_name, uint32_t pixels, const char *_Nonnull data_folders, const char *_Nonnull home);
bool loom_thumbnails_connect(void (*_Nonnull finished)(uint32_t id));
bool loom_thumbnails_queue(uint32_t id, const char *_Nonnull uri, const char *_Nonnull type, const char *_Nonnull flavor);
void loom_thumbnails_cancel(uint32_t id);
double loom_idle_time(bool wayland);
bool loom_keyboard_observe(void (*_Nonnull changed)(void));
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomSecretBytes;
typedef struct { uint8_t *_Nonnull data; size_t length; } LoomSecretBuffer;
void loom_secrets_argument(LoomSecretBytes bytes);
bool loom_secrets_call(uint32_t operation);
size_t loom_secrets_count(void);
size_t loom_secrets_size(size_t index);
bool loom_secrets_read(size_t index, LoomSecretBuffer bytes);
void loom_secrets_finish(void);
static inline void loom_secrets_give(const uint8_t *_Nonnull data, size_t length) {
    loom_secrets_argument((LoomSecretBytes){data, length});
}
static inline bool loom_secrets_take(size_t index, uint8_t *_Nonnull data, size_t length) {
    return loom_secrets_read(index, (LoomSecretBuffer){data, length});
}
#endif
#if defined(_WIN32) || (defined(__linux__) && !defined(__ANDROID__))
typedef struct {
    const char *_Nonnull executable;
    const char *_Nonnull home;
    const char *_Nonnull scheme;
    const char *_Nonnull handler_file;
    const char *_Nonnull installed_file;
    const char *_Nonnull handler_title;
    const char *_Nonnull share_file;
    const char *_Nonnull share_title;
    const char *_Nonnull share_option;
    const char *_Nonnull share_marker;
    const char *_Nullable share_icon;
} LoomDesktopProgram;
void loom_desktop_register(const LoomDesktopProgram *_Nonnull program);
bool loom_desktop_autostart(const char *_Nonnull executable, const char *_Nonnull home, const char *_Nonnull file, const char *_Nonnull title, const bool *_Nullable on);
typedef struct { const uint8_t *_Nonnull data; size_t length; } LoomPasteboardBytes;
typedef struct {
    int64_t change_count;
    int64_t available;
    bool has_string;
    bool can_read_image;
} LoomPasteboardState;
typedef void (*LoomPasteboardOffer)(void);
typedef void (*LoomPasteboardFound)(LoomPasteboardBytes bytes);
#ifndef _WIN32
bool loom_pasteboard_connect(void (*_Nonnull schedule)(LoomPasteboardOffer _Nonnull offer));
#else
enum { LOOM_PASTEBOARD_OVER = 0, LOOM_PASTEBOARD_TRY = 1, LOOM_PASTEBOARD_DONE = 2 };
uint32_t loom_pasteboard_turn(bool cancelled);
#endif
LoomPasteboardState loom_pasteboard_query(LoomPasteboardBytes wanted, LoomPasteboardFound _Nullable items);
bool loom_pasteboard_read(const char *_Nonnull kind, bool text, LoomPasteboardFound _Nonnull found);
int64_t loom_pasteboard_declare(LoomPasteboardBytes types, bool replace);
bool loom_pasteboard_set(const char *_Nonnull kind, bool has_data, LoomPasteboardBytes bytes);
bool loom_pasteboard_write(LoomPasteboardBytes files, LoomPasteboardBytes png);
bool loom_pasteboard_png(uint32_t width, uint32_t height, LoomPasteboardBytes bytes, LoomPasteboardFound _Nonnull found);
static inline LoomPasteboardState loom_pasteboard_query_bytes(const uint8_t *_Nullable data, size_t length, LoomPasteboardFound _Nullable items) {
    static const uint8_t empty = 0;
    return loom_pasteboard_query((LoomPasteboardBytes){data && length ? data : &empty, data ? length : 0}, items);
}
static inline int64_t loom_pasteboard_declare_bytes(const uint8_t *_Nullable data, size_t length, bool replace) {
    static const uint8_t empty = 0;
    return loom_pasteboard_declare((LoomPasteboardBytes){data && length ? data : &empty, data ? length : 0}, replace);
}
static inline bool loom_pasteboard_set_bytes(const char *_Nonnull kind, bool has_data, const uint8_t *_Nullable data, size_t length) {
    static const uint8_t empty = 0;
    return loom_pasteboard_set(kind, has_data, (LoomPasteboardBytes){data && length ? data : &empty, data ? length : 0});
}
static inline bool loom_pasteboard_write_bytes(const uint8_t *_Nullable files, size_t files_length, const uint8_t *_Nullable png, size_t png_length) {
    static const uint8_t empty = 0;
    return loom_pasteboard_write((LoomPasteboardBytes){files && files_length ? files : &empty, files ? files_length : 0},
                                 (LoomPasteboardBytes){png && png_length ? png : &empty, png ? png_length : 0});
}
static inline bool loom_pasteboard_encode(uint32_t width, uint32_t height, const uint8_t *_Nonnull data, size_t length, LoomPasteboardFound _Nonnull found) {
    return loom_pasteboard_png(width, height, (LoomPasteboardBytes){data, length}, found);
}
#endif
bool loom_host_drag_file(const char *_Nonnull path);
bool loom_host_drag_text(const char *_Nonnull text);
bool loom_host_drag_picture(uint32_t image, float x, float y, float w, float h);
void loom_host_on_drop_content(void (*_Nonnull carry)(bool has_text, const char *_Nonnull text, bool has_picture, const char *_Nonnull type, size_t count));
bool loom_host_drop_picture_read(LoomMaskBuffer bytes);
static inline bool loom_host_drop_picture(uint8_t *_Nonnull data, size_t length) {
    return length > 0 && loom_host_drop_picture_read((LoomMaskBuffer){data, length});
}
typedef struct { double distance, velocity, age; bool tracked; } LoomScrollState;
void loom_host_on_paste(void (*_Nonnull paste)(bool plain));
void loom_host_on_fonts(void (*_Nonnull changed)(void));
void loom_host_paste(bool primary);
void loom_host_copy(const char *_Nonnull text);
void loom_host_select(const char *_Nonnull text);
void loom_host_open_url(const char *_Nonnull url);
void loom_host_quit(void);

typedef struct {
    uint32_t kind;
    uint32_t width;
    uint32_t height;
    uint32_t first;
    uint32_t count;
    uint32_t step;
    uint64_t request;
    uint32_t key_length;
    uint32_t ink;
    LoomDerivedImage image;
    uint64_t owner;
    uint64_t element;
    double scale;
} LoomFrameAsk;

typedef struct { uint8_t *data; size_t length; } LoomFrameKeyBuffer;

LoomFrameAsk loom_frames_take_ask(LoomFrameKeyBuffer key);
void loom_frames_opened(LoomPixels key, uint32_t width, uint32_t height, uint32_t frames, uint32_t rate, bool tintable);
bool loom_frames_deliver(LoomFrameAsk ask, uint32_t row_bytes, LoomPixels bytes);
static inline LoomFrameAsk loom_frames_ask_into(uint8_t *_Nonnull data, size_t length) {
    return loom_frames_take_ask((LoomFrameKeyBuffer){data, length});
}
static inline void loom_frames_source_opened(const uint8_t *_Nonnull key, size_t length, uint32_t width, uint32_t height, uint32_t frames, uint32_t rate, bool tintable) {
    loom_frames_opened((LoomPixels){key, length}, width, height, frames, rate, tintable);
}
static inline bool loom_frames_answer(LoomFrameAsk ask, uint32_t row_bytes, const uint8_t *_Nonnull data, size_t length) {
    return loom_frames_deliver(ask, row_bytes, (LoomPixels){data, length});
}

#endif
