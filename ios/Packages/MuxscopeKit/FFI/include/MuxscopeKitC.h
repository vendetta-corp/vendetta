// The kit's plain C calls for per-frame canvas and stroke math
// (crates/kit/src/ffi_c.rs): change both together.
#pragma once
#include <stdbool.h>
#include <stddef.h>

typedef struct { double x, y; } KitCPoint;
typedef struct { double x, y, w, h; } KitCRect;
typedef struct { double x, y, zoom; } KitCCamera;
typedef struct { KitCPoint from, control1, control2, to; } KitCCurve;
typedef struct { bool moves; KitCPoint velocity; double duration; KitCPoint distance; } KitCGlide;
typedef struct { bool some; KitCRect rect; } KitCRegion;
typedef struct { KitCPoint points[4]; } KitCRoute;

KitCCamera muxscope_kit_c_camera_between(KitCCamera from, KitCCamera to, KitCPoint anchor, double progress);
KitCCamera muxscope_kit_c_camera_zoomed_by(KitCCamera camera, double factor, KitCPoint kept, KitCPoint at);
KitCGlide muxscope_kit_c_glide(KitCPoint velocity, KitCCamera camera, bool has_content, KitCRect content, KitCPoint viewport);
KitCPoint muxscope_kit_c_glide_travel(KitCPoint velocity, double t);
KitCCurve muxscope_kit_c_edge_route(KitCRect parent, KitCRect child, double bend);
KitCRoute muxscope_kit_c_tree_route(KitCRect parent, KitCRect child);
double muxscope_kit_c_picture_zoom(double zoom);
KitCRegion muxscope_kit_c_detail_region(bool has_current, KitCRect current, KitCRect visible);
KitCRect muxscope_kit_c_stroke_bounds(double width, const KitCPoint *points, size_t count, double aspect);
bool muxscope_kit_c_stroke_valid(double width, const KitCPoint *points, size_t count);
size_t muxscope_kit_c_stroke_points(const KitCPoint *points, size_t count, double aspect, KitCPoint *out, size_t capacity);
size_t muxscope_kit_c_simplify(const KitCPoint *points, size_t count, size_t max, double aspect, KitCPoint *out, size_t capacity);
