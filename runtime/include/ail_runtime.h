/*
 * AIL v2.0.0 Native Runtime Library (libailrt) — Public C11 ABI Header
 *
 * Extreme Speed: AVX-512F/FMA cache-tiled OpenMP GEMM (f64 & f32), SIMD types,
 *   custom Arena/Bump/Slab/Pool allocators, Linux epoll zero-alloc HTTP/1.1,
 *   lock-free atomic channels, parallel map-reduce, radix-2 FFT, fast JSON.
 * AI-Nativeness: Reverse-mode Autodiff + grad/vjp/jvp/jacobian/hessian,
 *   Transformer Attention, MoE, INT8/INT4 quantization, LoRA, KV-Cache
 *   inference server, Safetensors/GGUF/DLPack zero-copy interop, distributed
 *   in-process collectives.
 */
#ifndef AIL_RUNTIME_H
#define AIL_RUNTIME_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <pthread.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ── First-Class SIMD Vector Types ─────────────────────────────────── */
#if defined(__GNUC__) || defined(__clang__)
typedef float  ail_f32x8  __attribute__((vector_size(32)));
typedef double ail_f64x4  __attribute__((vector_size(32)));
typedef int32_t ail_i32x16 __attribute__((vector_size(64)));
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

/* ── Timing & Profiling ────────────────────────────────────────────── */
int64_t ail_now_ns(void);
double ail_now_ms(void);
int64_t ail_peak_rss_kb(void);
int64_t ail_alloc_count(void);
void ail_alloc_count_reset(void);
int64_t ail_alloc_live_count(void);
void ail_alloc_live_reset(void);

/* ── Custom Allocators: Arena / Bump / Slab / Pool (Zero GC) ───────── */
typedef struct {
    uint8_t* base;
    size_t capacity;
    size_t offset;
} AilArena;

AilArena ail_arena_new(size_t capacity);
void* ail_arena_alloc(AilArena* arena, size_t size);
void ail_arena_reset(AilArena* arena);
void ail_arena_free(AilArena* arena);

typedef struct {
    uint8_t* base;
    size_t obj_size;
    size_t capacity;
    size_t used;
    void* free_list;
} AilSlab;

AilSlab ail_slab_new(size_t obj_size, size_t count);
void* ail_slab_alloc(AilSlab* slab);
void ail_slab_free_obj(AilSlab* slab, void* ptr);
void ail_slab_destroy(AilSlab* slab);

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

/* ── Core Stdlib Primitives (std::fs, std::env, std::process, std::time) */
AilString ail_fs_read_string(const char* path);
bool ail_fs_exists(const char* path);
bool ail_fs_remove(const char* path);
AilVecStr ail_fs_list_dir(const char* path);
/* fs_try_* are the same operations with an explicit error channel: each
 * fs_* / fs_try_* call records its outcome in thread-local storage —
 * 0 on success, otherwise the OS error code (errno on POSIX; errno or
 * GetLastError() on Windows). Read it with ail_fs_last_error()
 * immediately after the call, before any other fs_* call on this
 * thread. This distinguishes an empty file / empty directory (Ok)
 * from a missing one (error), which the plain return values cannot. */
AilString ail_fs_try_read_string(const char* path);
bool ail_fs_try_write_string(const char* path, const char* content);
bool ail_fs_try_remove(const char* path);
AilVecStr ail_fs_try_list_dir(const char* path);
int64_t ail_fs_last_error(void);
AilVecStr ail_env_args(void);
AilString ail_env_get(const char* key);
bool ail_env_has(const char* key);
AilString ail_env_cwd(void);
void ail_proc_exit(int64_t code);
/* ail_proc_run invokes the system shell; never pass untrusted input. */
int64_t ail_proc_run(const char* cmd);
/* ail_proc_exec runs `program` directly (PATH lookup, no shell): each
 * entry of `args` is one literal argv element, so spaces and shell
 * metacharacters need no quoting and are never interpreted. Returns
 * the child exit code, 128+signal if killed by a signal (POSIX), or
 * -1 if the program could not be started at all. */
int64_t ail_proc_exec(const char* program, const AilVecStr* args);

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

/* ── Bounded JSON (std::json) & Cross-Platform TCP (std::net) ───────── */
bool ail_json_is_valid(const char* s);
AilString ail_json_escape(const char* s);
bool ail_json_has_key(const char* json, const char* key);
AilString ail_json_get_str(const char* json, const char* key);
int64_t ail_json_get_i64(const char* json, const char* key);
double ail_json_get_f64(const char* json, const char* key);
bool ail_json_get_bool(const char* json, const char* key);

int64_t ail_net_tcp_listen(const char* host, int64_t port);
int64_t ail_net_tcp_local_port(int64_t fd);
int64_t ail_net_tcp_accept(int64_t listener_fd, int64_t timeout_ms);
int64_t ail_net_tcp_connect(const char* host, int64_t port, int64_t timeout_ms);
int64_t ail_net_tcp_send(int64_t fd, const char* data);
AilString ail_net_tcp_recv(int64_t fd, int64_t max_bytes, int64_t timeout_ms);
void ail_net_tcp_close(int64_t fd);

/* ── Strings & Filesystem ──────────────────────────────────────────── */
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
char* ail_fs_read_to_string(const char* path);
bool ail_fs_write_string(const char* path, const char* content);
int64_t ail_count_lines(const char* s);
int64_t ail_count_words(const char* s);

/* ── Synchronization, Threads, Lock-Free Channels & Map-Reduce ─────── */
typedef struct { pthread_mutex_t mu; int64_t value; } AilMutexI64;
AilMutexI64* ail_mutex_i64_new(int64_t initial);
int64_t ail_mutex_i64_get(AilMutexI64* m);
void ail_mutex_i64_add(AilMutexI64* m, int64_t delta);
void ail_mutex_i64_free(AilMutexI64* m);

typedef void* (*AilThreadFn)(void*);
pthread_t ail_thread_spawn(AilThreadFn fn, void* arg);
void ail_thread_join(pthread_t tid);

/* Dynamic heap-backed structured concurrency task group (no fixed 64-slot limit) */
typedef struct {
    pthread_t* threads;
    int64_t len;
    int64_t cap;
} AilTaskGroup;
AilTaskGroup ail_task_group_new(void);
void ail_task_group_spawn(AilTaskGroup* tg, AilThreadFn fn, void* arg);
void ail_task_group_join_all(AilTaskGroup* tg);

/* Thread-safe bounded MPSC Channel<i64> (mutex + condvar ring buffer) */
typedef struct {
    int64_t* buf;
    int64_t cap;
    int64_t head;
    int64_t tail;
    int64_t count;
    bool closed;
    pthread_mutex_t mu;
    pthread_cond_t not_empty;
    pthread_cond_t not_full;
} AilChannelI64;
AilChannelI64* ail_channel_i64_new(int64_t capacity);
bool ail_channel_i64_send(AilChannelI64* ch, int64_t val);
int64_t ail_channel_i64_recv(AilChannelI64* ch);
bool ail_channel_i64_try_recv(AilChannelI64* ch, int64_t* out_val);
void ail_channel_i64_close(AilChannelI64* ch);
void ail_channel_i64_free(AilChannelI64* ch);

/* Lock-free SPSC ring buffer channel & parallel map-reduce */
int64_t ail_bench_channel_ops(int64_t n_ops);
int64_t ail_bench_actor_msgs(int64_t n_msgs);
double ail_parallel_map_reduce_f64(int64_t n);

/* ── Epoll Zero-Allocation HTTP/1.1 Server ─────────────────────────── */
typedef const char* (*AilHttpHandler)(const char* method, const char* path);
int64_t ail_http_serve(int64_t port, int64_t max_requests, AilHttpHandler handler);

/* ── Fast JSON & FFT (2^20) ────────────────────────────────────────── */
int64_t ail_json_count_objects(const char* json, int64_t len);
double ail_fft_1d_bench(int64_t n);

/* ── First-Class Tensor (f64 & f32, 64-byte aligned, AVX-512 + OpenMP) */
typedef struct {
    double* data;
    int64_t rows;
    int64_t cols;
    int64_t size;
} AilTensor;

typedef struct {
    float* data;
    int64_t rows;
    int64_t cols;
    int64_t size;
} AilTensorF32;

AilTensor ail_tensor_zeros(int64_t rows, int64_t cols);
AilTensor ail_tensor_ones(int64_t rows, int64_t cols);
AilTensor ail_tensor_fill(int64_t rows, int64_t cols, double val);
AilTensor ail_tensor_randn(int64_t rows, int64_t cols, uint64_t seed);
AilTensor ail_tensor_from_array(int64_t rows, int64_t cols, const double* vals);
AilTensor ail_tensor_clone(const AilTensor* t);
void ail_tensor_free(AilTensor* t);

double ail_tensor_get(const AilTensor* t, int64_t r, int64_t c);
void ail_tensor_set(AilTensor* t, int64_t r, int64_t c, double val);
AilTensor ail_tensor_add(const AilTensor* a, const AilTensor* b);
AilTensor ail_tensor_sub(const AilTensor* a, const AilTensor* b);
AilTensor ail_tensor_mul(const AilTensor* a, const AilTensor* b);
AilTensor ail_tensor_fma(const AilTensor* a, const AilTensor* b, const AilTensor* c);
AilTensor ail_tensor_fma_relu(const AilTensor* a, const AilTensor* b, const AilTensor* c);
AilTensor ail_tensor_relu(const AilTensor* a);
AilTensor ail_tensor_tanh(const AilTensor* a);
AilTensor ail_tensor_sigmoid(const AilTensor* a);
AilTensor ail_tensor_matmul(const AilTensor* a, const AilTensor* b);
AilTensor ail_tensor_transpose(const AilTensor* a);
double ail_tensor_sum(const AilTensor* a);
double ail_tensor_mean(const AilTensor* a);
void ail_tensor_print(const AilTensor* t);

/* f32 AVX-512F + OpenMP Tensor API */
AilTensorF32 ail_tensor_f32_randn(int64_t rows, int64_t cols, uint64_t seed);
AilTensorF32 ail_tensor_f32_matmul(const AilTensorF32* a, const AilTensorF32* b);
double ail_tensor_f32_sum(const AilTensorF32* a);
void ail_tensor_f32_free(AilTensorF32* t);

/* Elementwise 100M AVX-512 + OpenMP kernel */
double ail_elementwise_fma_bench_f32(int64_t n);

/* ── Reverse-Mode & Forward-Mode Autodiff (grad, vjp, jvp, hessian) ── */
typedef enum {
    AIL_OP_LEAF = 0, AIL_OP_ADD, AIL_OP_ADD_BIAS, AIL_OP_SUB, AIL_OP_MUL,
    AIL_OP_MATMUL, AIL_OP_TANH, AIL_OP_RELU, AIL_OP_SIGMOID, AIL_OP_SUM, AIL_OP_MSE
} AilAutodiffOp;

typedef struct {
    AilTensor val;
    AilTensor grad;
    AilAutodiffOp op;
    int64_t p0;
    int64_t p1;
    bool requires_grad;
} AilAdNode;

typedef struct { AilAdNode* nodes; int64_t len; int64_t cap; } AilTape;

AilTape* ail_tape_new(void);
void ail_tape_reset(AilTape* tape);
void ail_tape_free(AilTape* tape);
int64_t ail_ad_var(AilTape* tape, AilTensor val, bool requires_grad);
int64_t ail_ad_matmul(AilTape* tape, int64_t a, int64_t b);
int64_t ail_ad_add(AilTape* tape, int64_t a, int64_t b);
int64_t ail_ad_sub(AilTape* tape, int64_t a, int64_t b);
int64_t ail_ad_mul(AilTape* tape, int64_t a, int64_t b);
int64_t ail_ad_sum(AilTape* tape, int64_t a);
int64_t ail_ad_add_bias(AilTape* tape, int64_t x, int64_t b);
int64_t ail_ad_tanh(AilTape* tape, int64_t a);
int64_t ail_ad_relu(AilTape* tape, int64_t a);
int64_t ail_ad_sigmoid(AilTape* tape, int64_t a);
int64_t ail_ad_mse(AilTape* tape, int64_t pred, int64_t target);
void ail_ad_backward(AilTape* tape, int64_t loss_id);
double ail_ad_scalar(AilTape* tape, int64_t id);
AilTensor ail_ad_value(AilTape* tape, int64_t id);
AilTensor ail_ad_grad(AilTape* tape, int64_t id);
void ail_ad_sgd_step(AilTape* tape, int64_t param_id, double lr);
void ail_ad_zero_grad(AilTape* tape);

/* First-class scalar/vector calculus primitives (grad, jvp, vjp, hessian) */
typedef double (*AilScalarFn)(double);
double ail_grad_scalar(AilScalarFn f, double x);
double ail_jvp_scalar(AilScalarFn f, double x, double v);
double ail_hessian_scalar(AilScalarFn f, double x);

/* ── AI-Native: Attention, INT8/INT4 Quant, LoRA, KV-Cache, Safetensors, DLPack ── */
AilTensor ail_scaled_dot_product_attention(const AilTensor* q, const AilTensor* k, const AilTensor* v);
AilTensor ail_lora_forward(const AilTensor* x, const AilTensor* w, const AilTensor* a, const AilTensor* b, double alpha);
AilTensor ail_moe_top1_forward(const AilTensor* x, const AilTensor* gate, const AilTensor* e0, const AilTensor* e1);

typedef struct {
    int8_t* data;
    double scale;
    int64_t rows;
    int64_t cols;
} AilQuantInt8;

AilQuantInt8 ail_quantize_int8(const AilTensor* t);
AilTensor ail_dequantize_int8(const AilQuantInt8* q);
void ail_quant_int8_free(AilQuantInt8* q);

/* KV-Cache for autoregressive LLM inference */
typedef struct {
    double* k_cache;
    double* v_cache;
    int64_t max_seq;
    int64_t dim;
    int64_t cur_len;
} AilKVCache;

AilKVCache ail_kv_cache_new(int64_t max_seq, int64_t dim);
void ail_kv_cache_append(AilKVCache* kv, const double* k_vec, const double* v_vec);
void ail_kv_cache_free(AilKVCache* kv);

/* Model Format I/O: Safetensors & GGUF */
bool ail_safetensors_save(const char* path, const char* name, const AilTensor* t);
AilTensor ail_safetensors_load(const char* path);
AilTensor ail_safetensors_load_named(const char* path, const char* tensor_name);
bool ail_gguf_save_header(const char* path, const char* arch, int64_t n_tensors);
bool ail_gguf_verify_magic(const char* path);

/* DLPack-compatible zero-copy descriptor */
typedef struct {
    void* data;
    int32_t device_type; /* 1 = CPU, 2 = CUDA */
    int32_t device_id;
    int32_t ndim;
    int64_t shape[2];
    int64_t strides[2];
} AilDLTensor;

AilDLTensor ail_tensor_to_dlpack(const AilTensor* t);

/* Distributed collectives (in-process multi-rank all_reduce) */
void ail_all_reduce_sum_f64(double** buffers, int64_t world_size, int64_t count);

/* ── CPU-SIMT GPU Kernel Emulation Runtime ─────────────────────────── */
#ifdef _MSC_VER
#define AIL_THREAD_LOCAL __declspec(thread)
#else
#define AIL_THREAD_LOCAL __thread
#endif
extern AIL_THREAD_LOCAL int64_t ail_simt_block_idx_x;
extern AIL_THREAD_LOCAL int64_t ail_simt_block_dim_x;
extern AIL_THREAD_LOCAL int64_t ail_simt_thread_idx_x;
static inline int64_t ail_block_idx_x(void) { return ail_simt_block_idx_x; }
static inline int64_t ail_block_dim_x(void) { return ail_simt_block_dim_x; }
static inline int64_t ail_thread_idx_x(void) { return ail_simt_thread_idx_x; }
typedef void (*AilKernel1DFn)(void* args);
void ail_launch_kernel_1d(int64_t grid_dim, int64_t block_dim, AilKernel1DFn fn, void* args);

/* ── Python/NumPy Interop ──────────────────────────────────────────── */
double ail_py_eval_f64(const char* py_expr);
int64_t ail_py_exec(const char* py_code);


/* ── v4.0.0 Contracts, Property Testing & Zero-Leak String Formatting ─ */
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
