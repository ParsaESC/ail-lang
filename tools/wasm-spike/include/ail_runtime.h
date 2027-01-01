/* Minimal freestanding runtime shim for the WASM spike (compute subset).
   Checked i64 arithmetic traps via __builtin_trap, mirroring native
   AIL PANIC semantics for overflow / division by zero. */
#ifndef AIL_RUNTIME_H
#define AIL_RUNTIME_H
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
static inline void ail_panic(const char* msg) { (void)msg; __builtin_trap(); }
static inline int64_t ail_i64_add(int64_t a, int64_t b) {
    int64_t r; if (__builtin_add_overflow(a, b, &r)) ail_panic("overflow"); return r;
}
static inline int64_t ail_i64_sub(int64_t a, int64_t b) {
    int64_t r; if (__builtin_sub_overflow(a, b, &r)) ail_panic("overflow"); return r;
}
static inline int64_t ail_i64_mul(int64_t a, int64_t b) {
    int64_t r; if (__builtin_mul_overflow(a, b, &r)) ail_panic("overflow"); return r;
}
static inline int64_t ail_i64_div(int64_t a, int64_t b) {
    if (b == 0 || (a == INT64_MIN && b == -1)) ail_panic("div"); return a / b;
}
static inline int64_t ail_i64_mod(int64_t a, int64_t b) {
    if (b == 0 || (a == INT64_MIN && b == -1)) ail_panic("mod"); return a % b;
}
static inline int64_t ail_i64_neg(int64_t a) {
    if (a == INT64_MIN) ail_panic("neg"); return -a;
}
void ail_init_args(int argc, char** argv);
void ail_println_str(const char* s);
const char* ail_fmt_i64(int64_t v);
#endif
