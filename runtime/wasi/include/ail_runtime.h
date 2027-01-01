/*
 * AIL WASI runtime — public C11 ABI header (subset).
 *
 * This is the header emitted AIL C11 is compiled against for
 * `--target wasm32-wasi`: `clang --target=wasm32 -nostdlib` with this
 * include directory first, so <stdio.h>/<stdlib.h>/<string.h>/<math.h>
 * resolve to the freestanding declarations beside this file and
 * "ail_runtime.h" resolves here. The implementation
 * (runtime/wasi/ail_wasi.c) provides exactly the symbols declared
 * below, directly over wasi_snapshot_preview1 imports — no libc,
 * no wasi-sdk. Anything not declared here is rejected at compile time
 * with E0603 (see docs/wasi.md); there are no stub implementations.
 *
 * Struct layouts and the checked-arithmetic helpers are identical to
 * the native runtime (runtime/include/ail_runtime.h); the arithmetic
 * block below is copied verbatim from it. Keep them in sync.
 */
#ifndef AIL_RUNTIME_H
#define AIL_RUNTIME_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include <string.h> /* freestanding memcpy decl, used by arith helpers */

#ifdef __cplusplus
extern "C" {
#endif

/* ── Core & Assertions ─────────────────────────────────────────────── */
void ail_init_args(int argc, char** argv);
int64_t ail_argc(void);
const char* ail_argv(int64_t idx);

void ail_print_str(const char* s);
void ail_println_str(const char* s);
void ail_print_i64(int64_t v);
void ail_println_i64(int64_t v);
void ail_print_f64(double v);
void ail_println_f64(double v);
void ail_print_bool(bool v);
void ail_println_bool(bool v);

void ail_assert(bool cond, const char* msg);
void ail_assert_eq_i64(int64_t a, int64_t b, const char* msg);
void ail_assert_near_f64(double a, double b, double eps, const char* msg);
void ail_panic(const char* msg);

/* ── Checked Integer Arithmetic ────────────────────────────────────── */
/* Generated code routes every integer +, -, *, /, %, <<, >>, compound
 * assignment, and unary - through these helpers. Overflow, division/
 * modulo by zero, INT_MIN / -1 (and INT_MIN % -1), and shift counts
 * outside 0 <= n < width trap via ail_panic ("AIL PANIC: ...", exit 1)
 * instead of invoking C undefined behavior or silently wrapping.
 * Unsigned overflow traps too, even though C defines it as wrapping.
 * The only wrapping arithmetic is the explicit wrapping_add/sub/mul/
 * shl/shr builtins (ail_<ty>_wrapping_* below): two's-complement wrap
 * for + - *, and shift counts masked modulo the type width.
 * Helpers are static inline: with GCC/Clang they compile to the raw
 * operator plus a single predictable overflow-flag branch; the portable
 * fallback uses pre-checks and needs no compiler extensions. */
#if defined(__GNUC__) || defined(__clang__)
#define AIL_HAS_OVERFLOW_BUILTINS 1
#endif

static inline int64_t ail_i64_add(int64_t a, int64_t b) {
#if defined(AIL_HAS_OVERFLOW_BUILTINS)
    int64_t r;
    if (__builtin_add_overflow(a, b, &r)) ail_panic("integer overflow: i64 addition");
    return r;
#else
    if ((b > 0 && a > INT64_MAX - b) || (b < 0 && a < INT64_MIN - b))
        ail_panic("integer overflow: i64 addition");
    return a + b;
#endif
}
static inline int64_t ail_i64_sub(int64_t a, int64_t b) {
#if defined(AIL_HAS_OVERFLOW_BUILTINS)
    int64_t r;
    if (__builtin_sub_overflow(a, b, &r)) ail_panic("integer overflow: i64 subtraction");
    return r;
#else
    if ((b < 0 && a > INT64_MAX + b) || (b > 0 && a < INT64_MIN + b))
        ail_panic("integer overflow: i64 subtraction");
    return a - b;
#endif
}
static inline int64_t ail_i64_mul(int64_t a, int64_t b) {
#if defined(AIL_HAS_OVERFLOW_BUILTINS)
    int64_t r;
    if (__builtin_mul_overflow(a, b, &r)) ail_panic("integer overflow: i64 multiplication");
    return r;
#else
    uint64_t ua = a < 0 ? (uint64_t)(-(a + 1)) + UINT64_C(1) : (uint64_t)a;
    uint64_t ub = b < 0 ? (uint64_t)(-(b + 1)) + UINT64_C(1) : (uint64_t)b;
    if (ua != 0 && ub > UINT64_MAX / ua)
        ail_panic("integer overflow: i64 multiplication");
    uint64_t p = ua * ub;
    if ((a < 0) != (b < 0)) {
        if (p > (uint64_t)INT64_MAX + UINT64_C(1))
            ail_panic("integer overflow: i64 multiplication");
        return p == (uint64_t)INT64_MAX + UINT64_C(1) ? INT64_MIN : -(int64_t)p;
    }
    if (p > (uint64_t)INT64_MAX)
        ail_panic("integer overflow: i64 multiplication");
    return (int64_t)p;
#endif
}
static inline int64_t ail_i64_div(int64_t a, int64_t b) {
    if (b == 0) ail_panic("integer division by zero");
    if (a == INT64_MIN && b == -1) ail_panic("integer overflow: i64 division");
    return a / b;
}
static inline int64_t ail_i64_mod(int64_t a, int64_t b) {
    if (b == 0) ail_panic("integer modulo by zero");
    if (a == INT64_MIN && b == -1) ail_panic("integer overflow: i64 modulo");
    return a % b;
}
static inline int64_t ail_i64_neg(int64_t a) {
    if (a == INT64_MIN) ail_panic("integer overflow: i64 negation");
    return -a;
}

static inline int32_t ail_i32_add(int32_t a, int32_t b) {
    int64_t r = (int64_t)a + (int64_t)b;
    if (r > INT32_MAX || r < INT32_MIN) ail_panic("integer overflow: i32 addition");
    return (int32_t)r;
}
static inline int32_t ail_i32_sub(int32_t a, int32_t b) {
    int64_t r = (int64_t)a - (int64_t)b;
    if (r > INT32_MAX || r < INT32_MIN) ail_panic("integer overflow: i32 subtraction");
    return (int32_t)r;
}
static inline int32_t ail_i32_mul(int32_t a, int32_t b) {
    int64_t r = (int64_t)a * (int64_t)b;
    if (r > INT32_MAX || r < INT32_MIN) ail_panic("integer overflow: i32 multiplication");
    return (int32_t)r;
}
static inline int32_t ail_i32_div(int32_t a, int32_t b) {
    if (b == 0) ail_panic("integer division by zero");
    if (a == INT32_MIN && b == -1) ail_panic("integer overflow: i32 division");
    return a / b;
}
static inline int32_t ail_i32_mod(int32_t a, int32_t b) {
    if (b == 0) ail_panic("integer modulo by zero");
    if (a == INT32_MIN && b == -1) ail_panic("integer overflow: i32 modulo");
    return a % b;
}
static inline int32_t ail_i32_neg(int32_t a) {
    if (a == INT32_MIN) ail_panic("integer overflow: i32 negation");
    return (int32_t)-a;
}

static inline uint64_t ail_u64_add(uint64_t a, uint64_t b) {
#if defined(AIL_HAS_OVERFLOW_BUILTINS)
    uint64_t r;
    if (__builtin_add_overflow(a, b, &r)) ail_panic("integer overflow: u64 addition");
    return r;
#else
    if (a > UINT64_MAX - b) ail_panic("integer overflow: u64 addition");
    return a + b;
#endif
}
static inline uint64_t ail_u64_sub(uint64_t a, uint64_t b) {
    if (a < b) ail_panic("integer overflow: u64 subtraction");
    return a - b;
}
static inline uint64_t ail_u64_mul(uint64_t a, uint64_t b) {
#if defined(AIL_HAS_OVERFLOW_BUILTINS)
    uint64_t r;
    if (__builtin_mul_overflow(a, b, &r)) ail_panic("integer overflow: u64 multiplication");
    return r;
#else
    if (a != 0 && b > UINT64_MAX / a) ail_panic("integer overflow: u64 multiplication");
    return a * b;
#endif
}
static inline uint64_t ail_u64_div(uint64_t a, uint64_t b) {
    if (b == 0) ail_panic("integer division by zero");
    return a / b;
}
static inline uint64_t ail_u64_mod(uint64_t a, uint64_t b) {
    if (b == 0) ail_panic("integer modulo by zero");
    return a % b;
}
static inline uint64_t ail_u64_neg(uint64_t a) {
    if (a != 0) ail_panic("integer overflow: u64 negation");
    return a;
}

static inline uint32_t ail_u32_add(uint32_t a, uint32_t b) {
    uint64_t r = (uint64_t)a + (uint64_t)b;
    if (r > UINT32_MAX) ail_panic("integer overflow: u32 addition");
    return (uint32_t)r;
}
static inline uint32_t ail_u32_sub(uint32_t a, uint32_t b) {
    if (a < b) ail_panic("integer overflow: u32 subtraction");
    return a - b;
}
static inline uint32_t ail_u32_mul(uint32_t a, uint32_t b) {
    uint64_t r = (uint64_t)a * (uint64_t)b;
    if (r > UINT32_MAX) ail_panic("integer overflow: u32 multiplication");
    return (uint32_t)r;
}
static inline uint32_t ail_u32_div(uint32_t a, uint32_t b) {
    if (b == 0) ail_panic("integer division by zero");
    return a / b;
}
static inline uint32_t ail_u32_mod(uint32_t a, uint32_t b) {
    if (b == 0) ail_panic("integer modulo by zero");
    return a % b;
}
static inline uint32_t ail_u32_neg(uint32_t a) {
    if (a != 0) ail_panic("integer overflow: u32 negation");
    return a;
}

/* ── Checked Shifts & Wrapping Arithmetic ──────────────────────────── */
/* `<<`/`>>` check only the count (0 <= n < width); the bit result is
 * the two's-complement pattern, so 1i64 << 63 == INT64_MIN and signed
 * `>>` is arithmetic. Signed results are built in the unsigned domain
 * and bit-copied with memcpy, so no C undefined or implementation-
 * defined behavior is involved on any conforming C11 compiler.
 * wrapping_* is the explicit escape hatch: + - * wrap modulo 2^width
 * and wrapping shifts mask the count modulo the width (so a count of
 * -1 shifts by width-1). */

static inline int64_t ail_i64_shl(int64_t a, int64_t n) {
    if (n < 0 || n >= 64) ail_panic("integer shift out of range: i64 shift");
    uint64_t u = (uint64_t)a << (unsigned)n;
    int64_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int64_t ail_i64_shr(int64_t a, int64_t n) {
    if (n < 0 || n >= 64) ail_panic("integer shift out of range: i64 shift");
    if (a >= 0) return a >> (unsigned)n;
    return -1 - ((-(a + 1)) >> (unsigned)n);
}
static inline int64_t ail_i64_wrapping_add(int64_t a, int64_t b) {
    uint64_t u = (uint64_t)a + (uint64_t)b;
    int64_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int64_t ail_i64_wrapping_sub(int64_t a, int64_t b) {
    uint64_t u = (uint64_t)a - (uint64_t)b;
    int64_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int64_t ail_i64_wrapping_mul(int64_t a, int64_t b) {
    uint64_t u = (uint64_t)a * (uint64_t)b;
    int64_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int64_t ail_i64_wrapping_shl(int64_t a, int64_t n) {
    uint64_t u = (uint64_t)a << ((uint64_t)n & UINT64_C(63));
    int64_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int64_t ail_i64_wrapping_shr(int64_t a, int64_t n) {
    unsigned m = (unsigned)((uint64_t)n & UINT64_C(63));
    if (a >= 0) return a >> m;
    return -1 - ((-(a + 1)) >> m);
}

static inline int32_t ail_i32_shl(int32_t a, int64_t n) {
    if (n < 0 || n >= 32) ail_panic("integer shift out of range: i32 shift");
    uint32_t u = (uint32_t)a << (unsigned)n;
    int32_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int32_t ail_i32_shr(int32_t a, int64_t n) {
    if (n < 0 || n >= 32) ail_panic("integer shift out of range: i32 shift");
    if (a >= 0) return (int32_t)(a >> (unsigned)n);
    return (int32_t)(-1 - ((-(a + 1)) >> (unsigned)n));
}
static inline int32_t ail_i32_wrapping_add(int32_t a, int32_t b) {
    uint32_t u = (uint32_t)a + (uint32_t)b;
    int32_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int32_t ail_i32_wrapping_sub(int32_t a, int32_t b) {
    uint32_t u = (uint32_t)a - (uint32_t)b;
    int32_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int32_t ail_i32_wrapping_mul(int32_t a, int32_t b) {
    uint32_t u = (uint32_t)a * (uint32_t)b;
    int32_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int32_t ail_i32_wrapping_shl(int32_t a, int64_t n) {
    uint32_t u = (uint32_t)a << ((uint64_t)n & UINT64_C(31));
    int32_t r;
    memcpy(&r, &u, sizeof r);
    return r;
}
static inline int32_t ail_i32_wrapping_shr(int32_t a, int64_t n) {
    unsigned m = (unsigned)((uint64_t)n & UINT64_C(31));
    if (a >= 0) return (int32_t)(a >> m);
    return (int32_t)(-1 - ((-(a + 1)) >> m));
}

static inline uint64_t ail_u64_shl(uint64_t a, int64_t n) {
    if (n < 0 || n >= 64) ail_panic("integer shift out of range: u64 shift");
    return a << (unsigned)n;
}
static inline uint64_t ail_u64_shr(uint64_t a, int64_t n) {
    if (n < 0 || n >= 64) ail_panic("integer shift out of range: u64 shift");
    return a >> (unsigned)n;
}
static inline uint64_t ail_u64_wrapping_add(uint64_t a, uint64_t b) { return a + b; }
static inline uint64_t ail_u64_wrapping_sub(uint64_t a, uint64_t b) { return a - b; }
static inline uint64_t ail_u64_wrapping_mul(uint64_t a, uint64_t b) { return a * b; }
static inline uint64_t ail_u64_wrapping_shl(uint64_t a, int64_t n) {
    return a << ((uint64_t)n & UINT64_C(63));
}
static inline uint64_t ail_u64_wrapping_shr(uint64_t a, int64_t n) {
    return a >> ((uint64_t)n & UINT64_C(63));
}

static inline uint32_t ail_u32_shl(uint32_t a, int64_t n) {
    if (n < 0 || n >= 32) ail_panic("integer shift out of range: u32 shift");
    return (uint32_t)(a << (unsigned)n);
}
static inline uint32_t ail_u32_shr(uint32_t a, int64_t n) {
    if (n < 0 || n >= 32) ail_panic("integer shift out of range: u32 shift");
    return a >> (unsigned)n;
}
static inline uint32_t ail_u32_wrapping_add(uint32_t a, uint32_t b) {
    return (uint32_t)(a + b);
}
static inline uint32_t ail_u32_wrapping_sub(uint32_t a, uint32_t b) {
    return (uint32_t)(a - b);
}
static inline uint32_t ail_u32_wrapping_mul(uint32_t a, uint32_t b) {
    return (uint32_t)(a * b);
}
static inline uint32_t ail_u32_wrapping_shl(uint32_t a, int64_t n) {
    return (uint32_t)(a << ((uint64_t)n & UINT64_C(31)));
}
static inline uint32_t ail_u32_wrapping_shr(uint32_t a, int64_t n) {
    return a >> ((uint64_t)n & UINT64_C(31));
}

/* ── Sub-32-bit Integers (i8/i16/u8/u16) ───────────────────────────── */
/* Distinct C representations (int8_t etc.) with the same checked
 * semantics as the wider types: arithmetic is computed promoted and
 * range-checked against the narrow type, so i8 127 + 1 traps instead
 * of wrapping, and shift counts are checked against 8/16. */
#define AIL_DEFINE_SIGNED_SMALL(NAME, CTY, UTY, MINV, MAXV, WIDTH) \
    static inline CTY ail_##NAME##_add(CTY a, CTY b) { \
        int32_t r = (int32_t)a + (int32_t)b; \
        if (r > (MAXV) || r < (MINV)) ail_panic("integer overflow: " #NAME " addition"); \
        return (CTY)r; \
    } \
    static inline CTY ail_##NAME##_sub(CTY a, CTY b) { \
        int32_t r = (int32_t)a - (int32_t)b; \
        if (r > (MAXV) || r < (MINV)) ail_panic("integer overflow: " #NAME " subtraction"); \
        return (CTY)r; \
    } \
    static inline CTY ail_##NAME##_mul(CTY a, CTY b) { \
        int32_t r = (int32_t)a * (int32_t)b; \
        if (r > (MAXV) || r < (MINV)) ail_panic("integer overflow: " #NAME " multiplication"); \
        return (CTY)r; \
    } \
    static inline CTY ail_##NAME##_div(CTY a, CTY b) { \
        if (b == 0) ail_panic("integer division by zero"); \
        if (a == (MINV) && b == -1) ail_panic("integer overflow: " #NAME " division"); \
        return (CTY)(a / b); \
    } \
    static inline CTY ail_##NAME##_mod(CTY a, CTY b) { \
        if (b == 0) ail_panic("integer modulo by zero"); \
        if (a == (MINV) && b == -1) ail_panic("integer overflow: " #NAME " modulo"); \
        return (CTY)(a % b); \
    } \
    static inline CTY ail_##NAME##_neg(CTY a) { \
        if (a == (MINV)) ail_panic("integer overflow: " #NAME " negation"); \
        return (CTY)-a; \
    } \
    static inline CTY ail_##NAME##_shl(CTY a, int64_t n) { \
        if (n < 0 || n >= (WIDTH)) ail_panic("integer shift out of range: " #NAME " shift"); \
        UTY u = (UTY)((UTY)a << (unsigned)n); \
        CTY r; \
        memcpy(&r, &u, sizeof r); \
        return r; \
    } \
    static inline CTY ail_##NAME##_shr(CTY a, int64_t n) { \
        if (n < 0 || n >= (WIDTH)) ail_panic("integer shift out of range: " #NAME " shift"); \
        if (a >= 0) return (CTY)(a >> (unsigned)n); \
        return (CTY)(-1 - ((-(a + 1)) >> (unsigned)n)); \
    } \
    static inline CTY ail_##NAME##_wrapping_add(CTY a, CTY b) { \
        UTY u = (UTY)((UTY)a + (UTY)b); \
        CTY r; \
        memcpy(&r, &u, sizeof r); \
        return r; \
    } \
    static inline CTY ail_##NAME##_wrapping_sub(CTY a, CTY b) { \
        UTY u = (UTY)((UTY)a - (UTY)b); \
        CTY r; \
        memcpy(&r, &u, sizeof r); \
        return r; \
    } \
    static inline CTY ail_##NAME##_wrapping_mul(CTY a, CTY b) { \
        UTY u = (UTY)((UTY)a * (UTY)b); \
        CTY r; \
        memcpy(&r, &u, sizeof r); \
        return r; \
    } \
    static inline CTY ail_##NAME##_wrapping_shl(CTY a, int64_t n) { \
        UTY u = (UTY)((UTY)a << ((uint64_t)n & (uint64_t)((WIDTH) - 1))); \
        CTY r; \
        memcpy(&r, &u, sizeof r); \
        return r; \
    } \
    static inline CTY ail_##NAME##_wrapping_shr(CTY a, int64_t n) { \
        unsigned m = (unsigned)((uint64_t)n & (uint64_t)((WIDTH) - 1)); \
        if (a >= 0) return (CTY)(a >> m); \
        return (CTY)(-1 - ((-(a + 1)) >> m)); \
    }

#define AIL_DEFINE_UNSIGNED_SMALL(NAME, CTY, MAXV, WIDTH) \
    static inline CTY ail_##NAME##_add(CTY a, CTY b) { \
        uint32_t r = (uint32_t)a + (uint32_t)b; \
        if (r > (uint32_t)(MAXV)) ail_panic("integer overflow: " #NAME " addition"); \
        return (CTY)r; \
    } \
    static inline CTY ail_##NAME##_sub(CTY a, CTY b) { \
        if (a < b) ail_panic("integer overflow: " #NAME " subtraction"); \
        return (CTY)(a - b); \
    } \
    static inline CTY ail_##NAME##_mul(CTY a, CTY b) { \
        uint32_t r = (uint32_t)a * (uint32_t)b; \
        if (r > (uint32_t)(MAXV)) ail_panic("integer overflow: " #NAME " multiplication"); \
        return (CTY)r; \
    } \
    static inline CTY ail_##NAME##_div(CTY a, CTY b) { \
        if (b == 0) ail_panic("integer division by zero"); \
        return (CTY)(a / b); \
    } \
    static inline CTY ail_##NAME##_mod(CTY a, CTY b) { \
        if (b == 0) ail_panic("integer modulo by zero"); \
        return (CTY)(a % b); \
    } \
    static inline CTY ail_##NAME##_neg(CTY a) { \
        if (a != 0) ail_panic("integer overflow: " #NAME " negation"); \
        return a; \
    } \
    static inline CTY ail_##NAME##_shl(CTY a, int64_t n) { \
        if (n < 0 || n >= (WIDTH)) ail_panic("integer shift out of range: " #NAME " shift"); \
        return (CTY)(a << (unsigned)n); \
    } \
    static inline CTY ail_##NAME##_shr(CTY a, int64_t n) { \
        if (n < 0 || n >= (WIDTH)) ail_panic("integer shift out of range: " #NAME " shift"); \
        return (CTY)(a >> (unsigned)n); \
    } \
    static inline CTY ail_##NAME##_wrapping_add(CTY a, CTY b) { \
        return (CTY)(a + b); \
    } \
    static inline CTY ail_##NAME##_wrapping_sub(CTY a, CTY b) { \
        return (CTY)(a - b); \
    } \
    static inline CTY ail_##NAME##_wrapping_mul(CTY a, CTY b) { \
        return (CTY)(a * b); \
    } \
    static inline CTY ail_##NAME##_wrapping_shl(CTY a, int64_t n) { \
        return (CTY)(a << ((uint64_t)n & (uint64_t)((WIDTH) - 1))); \
    } \
    static inline CTY ail_##NAME##_wrapping_shr(CTY a, int64_t n) { \
        return (CTY)(a >> ((uint64_t)n & (uint64_t)((WIDTH) - 1))); \
    }

AIL_DEFINE_SIGNED_SMALL(i8, int8_t, uint8_t, INT8_MIN, INT8_MAX, 8)
AIL_DEFINE_SIGNED_SMALL(i16, int16_t, uint16_t, INT16_MIN, INT16_MAX, 16)
AIL_DEFINE_UNSIGNED_SMALL(u8, uint8_t, UINT8_MAX, 8)
AIL_DEFINE_UNSIGNED_SMALL(u16, uint16_t, UINT16_MAX, 16)
#undef AIL_DEFINE_SIGNED_SMALL
#undef AIL_DEFINE_UNSIGNED_SMALL

/* ── Timing (clock_time_get) ─────────────────────────────────── */
int64_t ail_now_ns(void);
double ail_now_ms(void);

/* ── Dynamic Arrays (VecI64 / VecF64) ──────────────────────────────── */
typedef struct { int64_t* data; int64_t len; int64_t cap; } AilVecI64;
AilVecI64 ail_vec_i64_new(void);
void ail_vec_i64_push(AilVecI64* v, int64_t val);
int64_t ail_vec_i64_get(const AilVecI64* v, int64_t idx);
void ail_vec_i64_set(AilVecI64* v, int64_t idx, int64_t val);
int64_t ail_vec_i64_len(const AilVecI64* v);
int64_t ail_vec_i64_pop(AilVecI64* v);
void ail_vec_i64_clear(AilVecI64* v);
void ail_vec_i64_free(AilVecI64* v);
AilVecI64 ail_vec_i64_clone(const AilVecI64* v);

typedef struct { double* data; int64_t len; int64_t cap; } AilVecF64;
AilVecF64 ail_vec_f64_new(void);
void ail_vec_f64_push(AilVecF64* v, double val);
double ail_vec_f64_get(const AilVecF64* v, int64_t idx);
void ail_vec_f64_set(AilVecF64* v, int64_t idx, double val);
int64_t ail_vec_f64_len(const AilVecF64* v);
double ail_vec_f64_pop(AilVecF64* v);
void ail_vec_f64_clear(AilVecF64* v);
void ail_vec_f64_free(AilVecF64* v);
AilVecF64 ail_vec_f64_clone(const AilVecF64* v);

/* ── Owned String Vector (VecStr) ──────────────────────────────────── */
typedef struct { char** data; int64_t len; int64_t cap; } AilVecStr;
AilVecStr ail_vec_str_new(void);
void ail_vec_str_push(AilVecStr* v, const char* s);
const char* ail_vec_str_get(const AilVecStr* v, int64_t idx);
void ail_vec_str_set(AilVecStr* v, int64_t idx, const char* s);
int64_t ail_vec_str_len(const AilVecStr* v);
const char* ail_vec_str_pop(AilVecStr* v);
void ail_vec_str_clear(AilVecStr* v);
AilVecStr ail_vec_str_clone(const AilVecStr* v);
void ail_vec_str_free(AilVecStr* v);

/* ── Owned String->i64 HashMap (MapI64) ────────────────────────────── */
typedef struct {
    char** keys;
    int64_t* vals;
    uint8_t* states;
    int64_t len;
    int64_t cap;
    int64_t used;
} AilMapI64;
AilMapI64 ail_map_i64_new(void);
bool ail_map_i64_set(AilMapI64* m, const char* key, int64_t val);
bool ail_map_i64_has(const AilMapI64* m, const char* key);
int64_t ail_map_i64_get(const AilMapI64* m, const char* key);
bool ail_map_i64_del(AilMapI64* m, const char* key);
int64_t ail_map_i64_len(const AilMapI64* m);
void ail_map_i64_clear(AilMapI64* m);
AilMapI64 ail_map_i64_clone(const AilMapI64* m);
AilVecStr ail_map_i64_keys(const AilMapI64* m);
void ail_map_i64_free(AilMapI64* m);

/* ── Owned RAII String (String) ─────────────────────────────────────── */
typedef struct {
    char* data;
    int64_t len;
    int64_t cap;
} AilString;
AilString ail_string_new(const char* s);
AilString ail_string_from(const char* s);
AilString ail_string_with_capacity(int64_t cap);
int64_t ail_string_len(const AilString* s);
bool ail_string_is_empty(const AilString* s);
void ail_string_push_str(AilString* s, const char* suffix);
const char* ail_string_as_str(const AilString* s);
AilString ail_string_clone(const AilString* s);
void ail_string_clear(AilString* s);
bool ail_string_eq(const AilString* a, const AilString* b);
bool ail_string_eq_str(const AilString* a, const char* b);
void ail_string_free(AilString* s);

/* ── Filesystem over host-granted preopen (@fs) ──────────────────
 * Relative paths only, resolved under the first preopened directory;
 * absolute paths and ".." escapes are denied (error set, empty/false
 * returned). With no preopen granted every op fails gracefully. */
char* ail_fs_read_to_string(const char* path);
AilString ail_fs_read_string(const char* path);
AilString ail_fs_try_read_string(const char* path);
bool ail_fs_write_string(const char* path, const char* content);
bool ail_fs_try_write_string(const char* path, const char* content);
bool ail_fs_exists(const char* path);
bool ail_fs_remove(const char* path);
bool ail_fs_try_remove(const char* path);
AilVecStr ail_fs_list_dir(const char* path);
AilVecStr ail_fs_try_list_dir(const char* path);
int64_t ail_fs_last_error(void);

/* ── Environment + process exit (args/environ/proc_exit) ─────── */
AilVecStr ail_env_args(void);
AilString ail_env_get(const char* key);
bool ail_env_has(const char* key);
void ail_proc_exit(int64_t code);

/* ── Deterministic Random (std::rand, SplitMix64) ──────────────────── */
/* Explicit i64 state threaded by the caller: same seed, same stream,
 * on every platform. NOT cryptographic — never use for secrets. */
int64_t ail_rand_next(int64_t* state);
int64_t ail_rand_below(int64_t* state, int64_t n); /* [0, n); n <= 0 -> -1, state untouched */
int64_t ail_rand_range(int64_t* state, int64_t lo, int64_t hi); /* [lo, hi); hi <= lo -> lo, state untouched */
double ail_rand_f64(int64_t* state); /* [0, 1) */
bool ail_rand_bool(int64_t* state);

/* ── Hex / Base64 (std::encoding) ───────────────────────────────────── */
/* Encode is total. Decode is strict (alphabet, length, padding
 * placement; no whitespace) and returns an empty String on invalid
 * input — check ail_hex_is_valid / ail_base64_is_valid first, or use
 * the std::encoding try_decode_* Result wrappers. Decoded bytes are
 * exact, including NUL bytes (AilString.len is authoritative;
 * ail_string_as_str truncates at the first NUL like any C string). */
AilString ail_hex_encode(const char* s);
AilString ail_hex_decode(const char* s);
bool ail_hex_is_valid(const char* s);
AilString ail_base64_encode(const char* s);
AilString ail_base64_decode(const char* s);
bool ail_base64_is_valid(const char* s);
int64_t ail_time_monotonic_ms(void);
int64_t ail_time_unix_ms(void);
void ail_time_sleep_ms(int64_t ms);

/* ── Bounded JSON (pure compute) ─────────────────────────────── */
bool ail_json_is_valid(const char* s);
AilString ail_json_escape(const char* s);
bool ail_json_has_key(const char* json, const char* key);
AilString ail_json_get_str(const char* json, const char* key);
int64_t ail_json_get_i64(const char* json, const char* key);
double ail_json_get_f64(const char* json, const char* key);
bool ail_json_get_bool(const char* json, const char* key);
int64_t ail_json_count_objects(const char* json, int64_t len);

/* ── Strings ─────────────────────────────────────────────────── */
int64_t ail_str_len(const char* s);
bool ail_str_eq(const char* a, const char* b);
char* ail_str_concat(const char* a, const char* b);
bool ail_str_starts_with(const char* s, const char* prefix);
int64_t ail_str_find(const char* s, const char* needle);
const char* ail_str_slice(const char* s, int64_t start, int64_t end);
AilVecStr ail_str_split_lines(const char* s);
int64_t ail_str_byte_at(const char* s, int64_t idx);
int64_t ail_str_char_len(const char* s, int64_t idx);
bool ail_str_is_i64(const char* s);
int64_t ail_str_parse_i64(const char* s);
int64_t ail_str_hash(const char* s);
int64_t ail_count_lines(const char* s);
int64_t ail_count_words(const char* s);


/* ── Contracts & string formatting ───────────────────────────── */
void ail_contract_fail(const char* kind, const char* fn, const char* cond, const char* file, int64_t line);
void ail_prop_fail_i64(const char* fn, int64_t seed, int64_t iter, const int64_t* args, int64_t arity);
const char* ail_fmt_i64(int64_t v);
const char* ail_fmt_f64(double v);
const char* ail_fmt_bool(bool v);
const char* ail_fmt_char(int64_t v);
const char* ail_str_join_n(int count, ...);

/* ── v4.1.0 Compact Numeric & Collection Helpers (Zero-Cost Inline) ── */
static inline int64_t ail_min_i64(int64_t a, int64_t b) { return a < b ? a : b; }
static inline int64_t ail_max_i64(int64_t a, int64_t b) { return a > b ? a : b; }
static inline int64_t ail_clamp_i64(int64_t x, int64_t lo, int64_t hi) { return x < lo ? lo : (x > hi ? hi : x); }
static inline double ail_min_f64(double a, double b) { return a < b ? a : b; }
static inline double ail_max_f64(double a, double b) { return a > b ? a : b; }
static inline double ail_clamp_f64(double x, double lo, double hi) { return x < lo ? lo : (x > hi ? hi : x); }

static inline int64_t ail_vec_i64_sum(const AilVecI64* v) {
    int64_t acc = 0;
    if (v && v->data) { for (int64_t i = 0; i < v->len; ++i) acc += v->data[i]; }
    return acc;
}
static inline int64_t ail_vec_i64_min(const AilVecI64* v) {
    if (!v || !v->data || v->len <= 0) return 0;
    int64_t m = v->data[0];
    for (int64_t i = 1; i < v->len; ++i) if (v->data[i] < m) m = v->data[i];
    return m;
}
static inline int64_t ail_vec_i64_max(const AilVecI64* v) {
    if (!v || !v->data || v->len <= 0) return 0;
    int64_t m = v->data[0];
    for (int64_t i = 1; i < v->len; ++i) if (v->data[i] > m) m = v->data[i];
    return m;
}
static inline double ail_vec_f64_sum(const AilVecF64* v) {
    double acc = 0.0;
    if (v && v->data) { for (int64_t i = 0; i < v->len; ++i) acc += v->data[i]; }
    return acc;
}
static inline double ail_vec_f64_min(const AilVecF64* v) {
    if (!v || !v->data || v->len <= 0) return 0.0;
    double m = v->data[0];
    for (int64_t i = 1; i < v->len; ++i) if (v->data[i] < m) m = v->data[i];
    return m;
}
static inline double ail_vec_f64_max(const AilVecF64* v) {
    if (!v || !v->data || v->len <= 0) return 0.0;
    double m = v->data[0];
    for (int64_t i = 1; i < v->len; ++i) if (v->data[i] > m) m = v->data[i];
    return m;
}


static inline bool ail_vec_i64_contains(const AilVecI64* v, int64_t val) {
    if (v && v->data) { for (int64_t i = 0; i < v->len; ++i) if (v->data[i] == val) return true; }
    return false;
}
static inline bool ail_vec_f64_contains(const AilVecF64* v, double val) {
    if (v && v->data) { for (int64_t i = 0; i < v->len; ++i) if (v->data[i] == val) return true; }
    return false;
}

static inline AilVecI64 ail_vec_i64_map(const AilVecI64* v, int64_t (*fn)(void*, int64_t), void* env) {
    AilVecI64 out = ail_vec_i64_new();
    if (!v || !fn) return out;
    for (int64_t i = 0; i < v->len; ++i) {
        ail_vec_i64_push(&out, fn(env, v->data[i]));
    }
    return out;
}
static inline AilVecI64 ail_vec_i64_filter(const AilVecI64* v, bool (*fn)(void*, int64_t), void* env) {
    AilVecI64 out = ail_vec_i64_new();
    if (!v || !fn) return out;
    for (int64_t i = 0; i < v->len; ++i) {
        if (fn(env, v->data[i])) ail_vec_i64_push(&out, v->data[i]);
    }
    return out;
}
static inline int64_t ail_vec_i64_fold(const AilVecI64* v, int64_t init, int64_t (*fn)(void*, int64_t, int64_t), void* env) {
    int64_t acc = init;
    if (!v || !fn) return acc;
    for (int64_t i = 0; i < v->len; ++i) {
        acc = fn(env, acc, v->data[i]);
    }
    return acc;
}
static inline AilVecF64 ail_vec_f64_map(const AilVecF64* v, double (*fn)(void*, double), void* env) {
    AilVecF64 out = ail_vec_f64_new();
    if (!v || !fn) return out;
    for (int64_t i = 0; i < v->len; ++i) {
        ail_vec_f64_push(&out, fn(env, v->data[i]));
    }
    return out;
}
static inline AilVecF64 ail_vec_f64_filter(const AilVecF64* v, bool (*fn)(void*, double), void* env) {
    AilVecF64 out = ail_vec_f64_new();
    if (!v || !fn) return out;
    for (int64_t i = 0; i < v->len; ++i) {
        if (fn(env, v->data[i])) ail_vec_f64_push(&out, v->data[i]);
    }
    return out;
}
static inline double ail_vec_f64_fold(const AilVecF64* v, double init, double (*fn)(void*, double, double), void* env) {
    double acc = init;
    if (!v || !fn) return acc;
    for (int64_t i = 0; i < v->len; ++i) {
        acc = fn(env, acc, v->data[i]);
    }
    return acc;
}

#ifdef __cplusplus
}
#endif

#endif /* AIL_RUNTIME_H */
