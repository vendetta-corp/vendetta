// The kit's plain C calls for per-touch stroke math
// (crates/kit/src/ffi_c.rs): change both together.
#pragma once
#include <stdbool.h>
#include <stddef.h>

typedef struct { double x, y; } KitCPoint;
typedef struct { double x, y, w, h; } KitCRect;

KitCRect muxscope_kit_c_stroke_bounds(double width, const KitCPoint *points, size_t count, double aspect);
bool muxscope_kit_c_stroke_valid(double width, const KitCPoint *points, size_t count);
size_t muxscope_kit_c_stroke_points(const KitCPoint *points, size_t count, double aspect, KitCPoint *out, size_t capacity);
size_t muxscope_kit_c_simplify(const KitCPoint *points, size_t count, size_t max, double aspect, KitCPoint *out, size_t capacity);
