// The kit's plain C calls for per-touch stroke math, a message read from its
// JSON, and Markdown (crates/kit/src/ffi_c.rs): change both together.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct { double x, y; } KitCPoint;
typedef struct { double x, y, w, h; } KitCRect;

KitCRect vendetta_kit_c_stroke_bounds(double width, const KitCPoint *points, size_t count, double aspect);
bool vendetta_kit_c_stroke_valid(double width, const KitCPoint *points, size_t count);
size_t vendetta_kit_c_stroke_points(const KitCPoint *points, size_t count, double aspect, KitCPoint *out, size_t capacity);
uint8_t *vendetta_kit_c_message_from_json(const uint8_t *json, size_t count, size_t *len);
uint8_t *vendetta_kit_c_markdown_blocks(const uint8_t *text, size_t count, size_t *len);
uint8_t *vendetta_kit_c_markdown_rendered(const uint8_t *text, size_t count, size_t *len);
uint8_t *vendetta_kit_c_markdown_inline(const uint8_t *text, size_t count, size_t *len);
uint8_t *vendetta_kit_c_markdown_linked(const uint8_t *text, size_t count, size_t *len);
void vendetta_kit_c_free(uint8_t *bytes, size_t len);
