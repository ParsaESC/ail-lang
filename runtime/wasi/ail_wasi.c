/*
 * AIL WASI runtime (wasm32-wasi target).
 *
 * Freestanding implementation of the AIL runtime subset declared in
 * include/ail_runtime.h, directly over wasi_snapshot_preview1 imports.
 * No libc and no wasi-sdk are involved: `ailc-rs build --target
 * wasm32-wasi` compiles the emitted C11 plus this file with
 * `clang --target=wasm32 -nostdlib`.
 *
 * Capability model (deny-by-default, docs/wasi.md): the only host
 * authority used is stdout/stderr (fd_write), argv/environ
 * (args and environ imports), clocks (clock_time_get, poll_oneoff
 * for sleep), proc_exit, and @fs over a host-granted preopen
 * (path_open under the first preopened dir; relative paths only,
 * absolute/`..` denied lexically, no preopen = graceful failure).
 * There is no network access: @net programs are rejected at compile
 * time with E0603 (preview1 has no sockets).
 *
 * Allocation is a bump allocator over wasm linear memory (memory.grow
 * on demand); free() is a no-op and realloc() copies. Memory is
 * therefore reclaimed only at process exit — the same lifetime model
 * as a short-lived CLI command module. alloc_count/alloc_live_count
 * builtins are not provided (E0603) rather than faked.
 *
 * Pure-compute sections (Vec/Map/String/rand/hex/base64/JSON/str_*)
 * are adapted from runtime/src/ail_runtime.c with identical
 * semantics; host-touching parts (I/O, args, env, time, exit) are
 * written against WASI here.
 */
#include "ail_runtime.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <stdarg.h>

/* ── WASI preview1 imports ─────────────────────────────────────────── */
typedef uint32_t wasi_errno_t;
typedef uint32_t wasi_fd_t;
typedef struct { const void* buf; uint32_t buf_len; } wasi_iovec_t;

__attribute__((import_module("wasi_snapshot_preview1"), import_name("fd_write")))
wasi_errno_t wasi_fd_write(wasi_fd_t fd, const wasi_iovec_t* iovs,
                           uint32_t iovs_len, uint32_t* nwritten);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("proc_exit")))
__attribute__((noreturn)) void wasi_proc_exit(uint32_t code);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("args_sizes_get")))
wasi_errno_t wasi_args_sizes_get(uint32_t* argc, uint32_t* argv_buf_size);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("args_get")))
wasi_errno_t wasi_args_get(char** argv, char* argv_buf);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("environ_sizes_get")))
wasi_errno_t wasi_environ_sizes_get(uint32_t* count, uint32_t* buf_size);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("environ_get")))
wasi_errno_t wasi_environ_get(char** environ, char* buf);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("clock_time_get")))
wasi_errno_t wasi_clock_time_get(uint32_t clock_id, uint64_t precision, uint64_t* result);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("poll_oneoff")))
wasi_errno_t wasi_poll_oneoff(const void* in, void* out, uint32_t nsubscriptions,
                              uint32_t* nevents);

#define WASI_FD_STDOUT 1
#define WASI_FD_STDERR 2
#define WASI_CLOCK_REALTIME 0
#define WASI_CLOCK_MONOTONIC 1

static void wasi_write_all(uint32_t fd, const char* s, size_t len) {
    while (len > 0) {
        wasi_iovec_t iov = { s, (uint32_t)len };
        uint32_t written = 0;
        if (wasi_fd_write(fd, &iov, 1, &written) != 0 || written == 0) return;
        s += written;
        len -= written;
    }
}
static void wasi_write_str(uint32_t fd, const char* s) {
    if (!s) s = "";
    size_t n = 0;
    while (s[n]) n++;
    wasi_write_all(fd, s, n);
}

/* ── Bump allocator over linear memory ─────────────────────────────── */
extern unsigned char __heap_base;
static unsigned char* g_heap_ptr = NULL;

static void* bump_alloc(size_t size) {
    if (!g_heap_ptr) {
        uintptr_t base = (uintptr_t)&__heap_base;
        g_heap_ptr = (unsigned char*)((base + 15u) & ~(uintptr_t)15u);
    }
    size_t total = ((size + 15u) & ~(size_t)15u) + 16u; /* + size header */
    uintptr_t cur = (uintptr_t)g_heap_ptr;
    uintptr_t end = cur + total;
    size_t mem_bytes = (size_t)__builtin_wasm_memory_size(0) * 65536u;
    if (end > mem_bytes) {
        size_t need = end - mem_bytes;
        size_t pages = (need + 65535u) / 65536u;
        if (__builtin_wasm_memory_grow(0, pages) == (size_t)-1) return NULL;
    }
    unsigned char* raw = g_heap_ptr;
    g_heap_ptr += total;
    *(size_t*)raw = size;
    return raw + 16;
}

void* malloc(size_t size) { return bump_alloc(size ? size : 1); }
void* calloc(size_t nmemb, size_t size) {
    if (size && nmemb > (size_t)-1 / size) return NULL;
    size_t total = nmemb * size;
    void* p = bump_alloc(total ? total : 1);
    if (p) memset(p, 0, total);
    return p;
}
void free(void* ptr) { (void)ptr; /* bump allocator: reclaimed at exit */ }
void* realloc(void* ptr, size_t size) {
    if (!ptr) return malloc(size);
    if (size == 0) return ptr;
    size_t old = *(size_t*)((unsigned char*)ptr - 16);
    void* next = bump_alloc(size);
    if (!next) return NULL;
    memcpy(next, ptr, old < size ? old : size);
    return next;
}
void exit(int status) { wasi_proc_exit((uint32_t)status); }
void abort(void) { __builtin_trap(); }
long long llabs(long long j) { return j < 0 ? -j : j; }
long labs(long j) { return j < 0 ? -j : j; }
int abs(int j) { return j < 0 ? -j : j; }
int atoi(const char* nptr) {
    if (!nptr) return 0;
    while (*nptr == ' ' || *nptr == '\t' || *nptr == '\n') nptr++;
    int neg = 0;
    if (*nptr == '-' || *nptr == '+') { neg = (*nptr == '-'); nptr++; }
    long v = 0;
    while (*nptr >= '0' && *nptr <= '9') v = v * 10 + (*nptr++ - '0');
    return (int)(neg ? -v : v);
}

/* ── Freestanding string/memory (also satisfies compiler idioms) ──── */
void* memcpy(void* dest, const void* src, size_t n) {
    unsigned char* d = (unsigned char*)dest;
    const unsigned char* s = (const unsigned char*)src;
    for (size_t i = 0; i < n; i++) d[i] = s[i];
    return dest;
}
void* memmove(void* dest, const void* src, size_t n) {
    unsigned char* d = (unsigned char*)dest;
    const unsigned char* s = (const unsigned char*)src;
    if (d < s) { for (size_t i = 0; i < n; i++) d[i] = s[i]; }
    else { for (size_t i = n; i > 0; i--) d[i - 1] = s[i - 1]; }
    return dest;
}
void* memset(void* s, int c, size_t n) {
    unsigned char* d = (unsigned char*)s;
    for (size_t i = 0; i < n; i++) d[i] = (unsigned char)c;
    return s;
}
int memcmp(const void* s1, const void* s2, size_t n) {
    const unsigned char* a = (const unsigned char*)s1;
    const unsigned char* b = (const unsigned char*)s2;
    for (size_t i = 0; i < n; i++) if (a[i] != b[i]) return a[i] < b[i] ? -1 : 1;
    return 0;
}
size_t strlen(const char* s) { size_t n = 0; while (s[n]) n++; return n; }
int strcmp(const char* s1, const char* s2) {
    while (*s1 && *s1 == *s2) { s1++; s2++; }
    return (unsigned char)*s1 < (unsigned char)*s2 ? -1
         : (unsigned char)*s1 > (unsigned char)*s2 ? 1 : 0;
}
int strncmp(const char* s1, const char* s2, size_t n) {
    for (size_t i = 0; i < n; i++) {
        if (s1[i] != s2[i] || !s1[i])
            return (unsigned char)s1[i] < (unsigned char)s2[i] ? -1
                 : (unsigned char)s1[i] > (unsigned char)s2[i] ? 1 : 0;
    }
    return 0;
}
char* strcpy(char* dest, const char* src) {
    size_t i = 0;
    while ((dest[i] = src[i]) != '\0') i++;
    return dest;
}
char* strncpy(char* dest, const char* src, size_t n) {
    size_t i = 0;
    for (; i < n && src[i]; i++) dest[i] = src[i];
    for (; i < n; i++) dest[i] = '\0';
    return dest;
}
char* strcat(char* dest, const char* src) {
    strcpy(dest + strlen(dest), src);
    return dest;
}
char* strchr(const char* s, int c) {
    for (;; s++) {
        if (*s == (char)c) return (char*)s;
        if (!*s) return NULL;
    }
}
char* strstr(const char* haystack, const char* needle) {
    if (!*needle) return (char*)haystack;
    size_t nn = strlen(needle);
    for (; *haystack; haystack++)
        if (strncmp(haystack, needle, nn) == 0) return (char*)haystack;
    return NULL;
}
char* strdup(const char* s) {
    size_t n = strlen(s) + 1;
    char* p = (char*)malloc(n);
    if (p) memcpy(p, s, n);
    return p;
}

/* qsort/bsearch: generic Vec<T>.sort() in emitted C uses qsort. */
static void byte_swap(unsigned char* a, unsigned char* b, size_t size) {
    for (size_t i = 0; i < size; i++) {
        unsigned char t = a[i]; a[i] = b[i]; b[i] = t;
    }
}
void qsort(void* base, size_t nmemb, size_t size,
           int (*compar)(const void*, const void*)) {
    if (nmemb < 2 || size == 0) return;
    unsigned char* b = (unsigned char*)base;
    /* Iterative quicksort with median-of-three pivot; stack depth is
     * bounded by always recursing into the smaller partition. */
    struct { size_t lo, hi; } stack[64];
    int sp = 0;
    stack[sp].lo = 0; stack[sp].hi = nmemb - 1; sp++;
    while (sp > 0) {
        sp--;
        size_t lo = stack[sp].lo, hi = stack[sp].hi;
        while (hi - lo >= 1) {
            size_t mid = lo + (hi - lo) / 2;
            if (compar(b + mid * size, b + lo * size) < 0)
                byte_swap(b + mid * size, b + lo * size, size);
            if (compar(b + hi * size, b + lo * size) < 0)
                byte_swap(b + hi * size, b + lo * size, size);
            if (compar(b + hi * size, b + mid * size) < 0)
                byte_swap(b + hi * size, b + mid * size, size);
            /* pivot = element at mid, stashed at hi-1 when possible */
            size_t pivot_idx = mid;
            size_t i = lo, j = hi;
            for (;;) {
                while (compar(b + i * size, b + pivot_idx * size) < 0) i++;
                while (compar(b + j * size, b + pivot_idx * size) > 0) j--;
                if (i >= j) break;
                byte_swap(b + i * size, b + j * size, size);
                if (pivot_idx == i) pivot_idx = j;
                else if (pivot_idx == j) pivot_idx = i;
                i++; j--;
            }
            /* partitions: [lo, j] and [j+1, hi] (j < hi here) */
            if (j - lo < hi - (j + 1)) {
                if (j + 1 < hi && sp < 64) {
                    stack[sp].lo = j + 1; stack[sp].hi = hi; sp++;
                }
                if (j <= lo) break;
                hi = j;
            } else {
                if (lo < j && sp < 64) {
                    stack[sp].lo = lo; stack[sp].hi = j; sp++;
                }
                lo = j + 1;
                if (lo >= hi) break;
            }
        }
    }
}
void* bsearch(const void* key, const void* base, size_t nmemb, size_t size,
              int (*compar)(const void*, const void*)) {
    const unsigned char* b = (const unsigned char*)base;
    size_t lo = 0, hi = nmemb;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        int c = compar(key, b + mid * size);
        if (c == 0) return (void*)(b + mid * size);
        if (c < 0) hi = mid; else lo = mid + 1;
    }
    return NULL;
}

/* ── math: single wasm instructions ────────────────────────────────── */
double sqrt(double x) { return __builtin_sqrt(x); }
double fabs(double x) { return __builtin_fabs(x); }
double floor(double x) { return __builtin_floor(x); }
double ceil(double x) { return __builtin_ceil(x); }

/* ── stdio subset over fd_write ────────────────────────────────────── */
struct AilWasiFile { uint32_t fd; };
static struct AilWasiFile g_stdout_file = { WASI_FD_STDOUT };
static struct AilWasiFile g_stderr_file = { WASI_FD_STDERR };
FILE* const stdout = (FILE*)&g_stdout_file;
FILE* const stderr = (FILE*)&g_stderr_file;
int fputs(const char* s, FILE* stream) {
    wasi_write_str(stream ? stream->fd : WASI_FD_STDOUT, s);
    return 0;
}
int puts(const char* s) {
    wasi_write_str(WASI_FD_STDOUT, s);
    wasi_write_all(WASI_FD_STDOUT, "\n", 1);
    return 0;
}
int putchar(int c) {
    char ch = (char)c;
    wasi_write_all(WASI_FD_STDOUT, &ch, 1);
    return c;
}
int fflush(FILE* stream) { (void)stream; return 0; /* unbuffered */ }

/* ── Number formatting (printf %.6g / %.6f / %.8f equivalents) ──────
 * Native ail_fmt_f64 is snprintf("%.6g"), ail_println_f64 is
 * printf("%.6f\n"). These formatters reproduce that output for finite
 * values in the normal range; for |v| >= 1e15 the integer part of
 * %.6f may lose low digits beyond f64 integer precision (native
 * printf prints the exact decimal expansion). inf/nan match printf.
 */
static const double AIL_POW10[] = {
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11,
    1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22
};
static double ail_pow10(int e) {
    double r = 1.0;
    if (e >= 0) {
        while (e > 22) { r *= 1e22; e -= 22; }
        return r * AIL_POW10[e];
    }
    e = -e;
    while (e > 22) { r /= 1e22; e -= 22; }
    return r / AIL_POW10[e];
}
static int ail_is_nan(double v) { return v != v; }
static int ail_is_inf(double v) { return v > 1.7976931348623157e308 || v < -1.7976931348623157e308; }

/* Write unsigned decimal into buf (no NUL), return length. */
static int fmt_u64(char* buf, uint64_t v) {
    char tmp[20];
    int n = 0;
    if (v == 0) { buf[0] = '0'; return 1; }
    while (v) { tmp[n++] = (char)('0' + (v % 10)); v /= 10; }
    for (int i = 0; i < n; i++) buf[i] = tmp[n - 1 - i];
    return n;
}
static int fmt_i64(char* buf, int64_t v) {
    if (v < 0) {
        buf[0] = '-';
        return 1 + fmt_u64(buf + 1, (uint64_t)(-(v + 1)) + 1u);
    }
    return fmt_u64(buf, (uint64_t)v);
}

/* %.6f-style fixed formatting with `prec` fraction digits. */
static int fmt_f64_fixed(char* buf, double v, int prec) {
    if (ail_is_nan(v)) { memcpy(buf, "nan", 3); return 3; }
    int pos = 0;
    if (v < 0 || (v == 0 && 1.0 / v < 0)) { buf[pos++] = '-'; v = -v; }
    if (ail_is_inf(v)) { memcpy(buf + pos, "inf", 3); return pos + 3; }
    double scale = ail_pow10(prec);
    double int_part = __builtin_floor(v);
    double frac = v - int_part;
    uint64_t frac_int = (uint64_t)__builtin_floor(frac * scale + 0.5);
    if (frac_int >= (uint64_t)scale) { int_part += 1.0; frac_int = 0; }
    if (int_part < 18446744073709551616.0) {
        pos += fmt_u64(buf + pos, (uint64_t)int_part);
    } else {
        /* Huge magnitude: emit digits by repeated division (low digits
         * beyond f64 precision are approximate; see header note). */
        char tmp[400];
        int n = 0;
        double x = int_part;
        while (x >= 1.0 && n < 390) {
            double q = __builtin_floor(x / 10.0);
            int d = (int)(x - q * 10.0);
            if (d < 0) d = 0; if (d > 9) d = 9;
            tmp[n++] = (char)('0' + d);
            x = q;
        }
        for (int i = 0; i < n; i++) buf[pos++] = tmp[n - 1 - i];
    }
    if (prec > 0) {
        buf[pos++] = '.';
        char fbuf[24];
        int fl = fmt_u64(fbuf, frac_int);
        for (int i = fl; i < prec; i++) buf[pos++] = '0';
        memcpy(buf + pos, fbuf, (size_t)fl);
        pos += fl;
    }
    return pos;
}

/* %.6g-style formatting: 6 significant digits, trailing zeros removed. */
static int fmt_f64_g6(char* buf, double v) {
    if (ail_is_nan(v)) { memcpy(buf, "nan", 3); return 3; }
    int pos = 0;
    if (v < 0 || (v == 0 && 1.0 / v < 0)) { buf[pos++] = '-'; v = -v; }
    if (ail_is_inf(v)) { memcpy(buf + pos, "inf", 3); return pos + 3; }
    if (v == 0) { buf[pos++] = '0'; return pos; }
    /* decimal exponent e with 1 <= v/10^e < 10 */
    int e = 0;
    double m = v;
    while (m >= 10.0) { m /= 10.0; e++; }
    while (m < 1.0) { m *= 10.0; e--; }
    /* Rescale with an exact power of ten: repeated division drift
     * turns 999999.5 into 999999.4999... and misrounds %.6g. */
    m = v / ail_pow10(e);
    if (m >= 10.0) { m /= 10.0; e++; }
    if (m < 1.0) { m *= 10.0; e--; }
    /* round to 6 significant digits */
    uint64_t digits = (uint64_t)__builtin_floor(m * 100000.0 + 0.5);
    if (digits >= 1000000u) { digits = 100000u; e++; }
    char dbuf[8];
    int dl = fmt_u64(dbuf, digits); /* 6 digits, first non-zero */
    while (dl < 6) { /* m was slightly below 1 after scaling */
        memmove(dbuf + 1, dbuf, (size_t)dl);
        dbuf[0] = '0';
        dl++;
    }
    if (e >= -4 && e < 6) {
        /* fixed notation */
        if (e >= 0) {
            int int_digits = e + 1;
            memcpy(buf + pos, dbuf, (size_t)int_digits);
            pos += int_digits;
            int frac_len = 6 - int_digits;
            while (frac_len > 0 && dbuf[int_digits + frac_len - 1] == '0') frac_len--;
            if (frac_len > 0) {
                buf[pos++] = '.';
                memcpy(buf + pos, dbuf + int_digits, (size_t)frac_len);
                pos += frac_len;
            }
        } else {
            buf[pos++] = '0';
            buf[pos++] = '.';
            for (int i = 0; i < -e - 1; i++) buf[pos++] = '0';
            int frac_len = 6;
            while (frac_len > 0 && dbuf[frac_len - 1] == '0') frac_len--;
            memcpy(buf + pos, dbuf, (size_t)frac_len);
            pos += frac_len;
        }
    } else {
        /* scientific: d.ddddd e±XX */
        buf[pos++] = dbuf[0];
        int frac_len = 5;
        while (frac_len > 0 && dbuf[frac_len] == '0') frac_len--;
        if (frac_len > 0) {
            buf[pos++] = '.';
            memcpy(buf + pos, dbuf + 1, (size_t)frac_len);
            pos += frac_len;
        }
        buf[pos++] = 'e';
        buf[pos++] = e < 0 ? '-' : '+';
        int ae = e < 0 ? -e : e;
        if (ae < 10) buf[pos++] = '0';
        pos += fmt_u64(buf + pos, (uint64_t)ae);
    }
    return pos;
}

/* ── Args / environ storage (filled by _start) ─────────────────────── */
static int g_argc = 0;
static char** g_argv = NULL;
static char** g_environ = NULL;
static uint32_t g_environ_count = 0;

void ail_init_args(int argc, char** argv) { g_argc = argc; g_argv = argv; }
int64_t ail_argc(void) { return (int64_t)g_argc; }
const char* ail_argv(int64_t idx) {
    if (idx < 0 || idx >= (int64_t)g_argc || g_argv == NULL) return "";
    return g_argv[idx];
}

/* ── Printing, panic, assertions (native-identical messages) ──────── */
void ail_print_str(const char* s) { wasi_write_str(WASI_FD_STDOUT, s); }
void ail_println_str(const char* s) {
    wasi_write_str(WASI_FD_STDOUT, s);
    wasi_write_all(WASI_FD_STDOUT, "\n", 1);
}
void ail_print_i64(int64_t v) {
    char buf[24];
    int n = fmt_i64(buf, v);
    wasi_write_all(WASI_FD_STDOUT, buf, (size_t)n);
}
void ail_println_i64(int64_t v) { ail_print_i64(v); wasi_write_all(WASI_FD_STDOUT, "\n", 1); }
void ail_print_f64(double v) {
    char buf[512];
    int n = fmt_f64_fixed(buf, v, 6);
    wasi_write_all(WASI_FD_STDOUT, buf, (size_t)n);
}
void ail_println_f64(double v) { ail_print_f64(v); wasi_write_all(WASI_FD_STDOUT, "\n", 1); }
void ail_print_bool(bool v) { wasi_write_str(WASI_FD_STDOUT, v ? "true" : "false"); }
void ail_println_bool(bool v) { ail_print_bool(v); wasi_write_all(WASI_FD_STDOUT, "\n", 1); }

void ail_panic(const char* msg) {
    wasi_write_str(WASI_FD_STDERR, "AIL PANIC: ");
    wasi_write_str(WASI_FD_STDERR, msg ? msg : "unknown error");
    wasi_write_all(WASI_FD_STDERR, "\n", 1);
    wasi_proc_exit(1);
}
/* Bounds violations: native prints this then abort()s (SIGABRT);
 * here the same message is printed, then the module traps. */
static void ail_index_abort(const char* fn, int64_t idx, int64_t len) {
    char buf[64];
    wasi_write_str(WASI_FD_STDERR, "AIL runtime error: ");
    wasi_write_str(WASI_FD_STDERR, fn);
    wasi_write_str(WASI_FD_STDERR, " index ");
    int n = fmt_i64(buf, idx);
    wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
    wasi_write_str(WASI_FD_STDERR, " out of bounds (len ");
    n = fmt_i64(buf, len);
    wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
    wasi_write_str(WASI_FD_STDERR, ")\n");
    __builtin_trap();
}
void ail_assert(bool cond, const char* msg) {
    if (!cond) {
        wasi_write_str(WASI_FD_STDERR, "AIL ASSERTION FAILED: ");
        wasi_write_str(WASI_FD_STDERR, msg ? msg : "");
        wasi_write_all(WASI_FD_STDERR, "\n", 1);
        wasi_proc_exit(1);
    }
}
void ail_assert_eq_i64(int64_t a, int64_t b, const char* msg) {
    if (a != b) {
        char buf[24];
        wasi_write_str(WASI_FD_STDERR, "AIL ASSERT_EQ FAILED (");
        wasi_write_str(WASI_FD_STDERR, msg ? msg : "");
        wasi_write_str(WASI_FD_STDERR, "): ");
        int n = fmt_i64(buf, a);
        wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
        wasi_write_str(WASI_FD_STDERR, " != ");
        n = fmt_i64(buf, b);
        wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
        wasi_write_all(WASI_FD_STDERR, "\n", 1);
        wasi_proc_exit(1);
    }
}
void ail_assert_near_f64(double a, double b, double eps, const char* msg) {
    if (fabs(a - b) > eps) {
        char buf[512];
        wasi_write_str(WASI_FD_STDERR, "AIL ASSERT_NEAR FAILED (");
        wasi_write_str(WASI_FD_STDERR, msg ? msg : "");
        wasi_write_str(WASI_FD_STDERR, "): ");
        int n = fmt_f64_fixed(buf, a, 8);
        wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
        wasi_write_str(WASI_FD_STDERR, " vs ");
        n = fmt_f64_fixed(buf, b, 8);
        wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
        wasi_write_all(WASI_FD_STDERR, "\n", 1);
        wasi_proc_exit(1);
    }
}

/* ── fmt ring (same 32x4096 rotation as native) ────────────────────── */
static char ail_fmt_ring[32][4096];
static unsigned int ail_fmt_ring_idx = 0;
static char* ail_fmt_next_slot(void) {
    unsigned int idx = ail_fmt_ring_idx++ & 31u;
    ail_fmt_ring[idx][0] = '\0';
    return ail_fmt_ring[idx];
}
const char* ail_fmt_i64(int64_t v) {
    char* slot = ail_fmt_next_slot();
    int n = fmt_i64(slot, v);
    slot[n] = '\0';
    return slot;
}
const char* ail_fmt_f64(double v) {
    char* slot = ail_fmt_next_slot();
    int n = fmt_f64_g6(slot, v);
    slot[n] = '\0';
    return slot;
}
const char* ail_fmt_bool(bool v) { return v ? "true" : "false"; }

const char* ail_fmt_char(int64_t v) {
    char* slot = ail_fmt_next_slot();
    uint32_t cp = (uint32_t)v;
    if (v < 0 || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu)) cp = 0xFFFDu;
    int n = 0;
    if (cp < 0x80u) {
        slot[n++] = (char)cp;
    } else if (cp < 0x800u) {
        slot[n++] = (char)(0xC0u | (cp >> 6));
        slot[n++] = (char)(0x80u | (cp & 0x3Fu));
    } else if (cp < 0x10000u) {
        slot[n++] = (char)(0xE0u | (cp >> 12));
        slot[n++] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
        slot[n++] = (char)(0x80u | (cp & 0x3Fu));
    } else {
        slot[n++] = (char)(0xF0u | (cp >> 18));
        slot[n++] = (char)(0x80u | ((cp >> 12) & 0x3Fu));
        slot[n++] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
        slot[n++] = (char)(0x80u | (cp & 0x3Fu));
    }
    slot[n] = '\0';
    return slot;
}

/* Contract failure: same JSON shape as native, on stderr, exit 1. */
static void wasi_write_json_str(const char* s) {
    wasi_write_all(WASI_FD_STDERR, "\"", 1);
    for (const unsigned char* p = (const unsigned char*)s; *p; p++) {
        unsigned char c = *p;
        if (c == '"' || c == '\\') {
            char esc[2] = { '\\', (char)c };
            wasi_write_all(WASI_FD_STDERR, esc, 2);
        } else if (c == '\n') wasi_write_str(WASI_FD_STDERR, "\\n");
        else if (c == '\r') wasi_write_str(WASI_FD_STDERR, "\\r");
        else if (c == '\t') wasi_write_str(WASI_FD_STDERR, "\\t");
        else if (c < 0x20) {
            static const char HEX[] = "0123456789abcdef";
            char u[6] = { '\\', 'u', '0', '0', HEX[(c >> 4) & 0xF], HEX[c & 0xF] };
            wasi_write_all(WASI_FD_STDERR, u, 6);
        } else {
            wasi_write_all(WASI_FD_STDERR, (const char*)p, 1);
        }
    }
    wasi_write_all(WASI_FD_STDERR, "\"", 1);
}
void ail_contract_fail(const char* kind, const char* fn, const char* cond,
                       const char* file, int64_t line) {
    char buf[24];
    wasi_write_str(WASI_FD_STDERR, "{\"contract_failure\":{\"kind\":");
    wasi_write_json_str(kind ? kind : "pre");
    wasi_write_str(WASI_FD_STDERR, ",\"fn\":");
    wasi_write_json_str(fn ? fn : "");
    wasi_write_str(WASI_FD_STDERR, ",\"cond\":");
    wasi_write_json_str(cond ? cond : "");
    wasi_write_str(WASI_FD_STDERR, ",\"file\":");
    wasi_write_json_str(file ? file : "");
    wasi_write_str(WASI_FD_STDERR, ",\"line\":");
    int n = fmt_i64(buf, line);
    wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
    wasi_write_str(WASI_FD_STDERR, "}}\n");
    wasi_proc_exit(1);
}


/* ── Numeric parsers (strtoll/strtod replacements) ───────────────────
 * Strict i64: optional sign, digits, exact range check (mirrors the
 * native strtoll+ERANGE behavior, including accepting a leading '+').
 * f64: decimal mantissa accumulated in u64 (up to 19 significant
 * digits, further digits only adjust the exponent) scaled by a power
 * of ten. Correctly rounded for typical inputs; may differ by 1 ulp
 * from libc strtod on hard cases. */
static bool ail_parse_i64_prefix(const char* s, int64_t* out, const char** endp) {
    const char* p = s;
    int neg = 0;
    if (*p == '-' || *p == '+') { neg = (*p == '-'); p++; }
    if (!(*p >= '0' && *p <= '9')) return false;
    uint64_t limit = neg ? (uint64_t)INT64_MAX + 1u : (uint64_t)INT64_MAX;
    uint64_t v = 0;
    for (; *p >= '0' && *p <= '9'; p++) {
        uint64_t d = (uint64_t)(*p - '0');
        if (v > (limit - d) / 10u) return false; /* overflow */
        v = v * 10u + d;
    }
    if (out) *out = neg ? (v == (uint64_t)INT64_MAX + 1u ? INT64_MIN : -(int64_t)v)
                        : (int64_t)v;
    if (endp) *endp = p;
    return true;
}
static bool ail_parse_f64_prefix(const char* s, double* out, const char** endp) {
    const char* p = s;
    int neg = 0;
    if (*p == '-' || *p == '+') { neg = (*p == '-'); p++; }
    uint64_t mant = 0;
    int mant_digits = 0;
    int exp10 = 0;
    int any = 0;
    for (; *p >= '0' && *p <= '9'; p++) {
        any = 1;
        if (mant_digits < 19) { mant = mant * 10u + (uint64_t)(*p - '0'); mant_digits++; }
        else exp10++;
    }
    if (*p == '.') {
        p++;
        for (; *p >= '0' && *p <= '9'; p++) {
            any = 1;
            if (mant_digits < 19) {
                mant = mant * 10u + (uint64_t)(*p - '0');
                mant_digits++;
                exp10--;
            }
        }
    }
    if (!any) return false;
    if (*p == 'e' || *p == 'E') {
        const char* save = p;
        p++;
        int eneg = 0;
        if (*p == '-' || *p == '+') { eneg = (*p == '-'); p++; }
        if (*p >= '0' && *p <= '9') {
            int ev = 0;
            for (; *p >= '0' && *p <= '9'; p++)
                if (ev < 100000) ev = ev * 10 + (*p - '0');
            exp10 += eneg ? -ev : ev;
        } else {
            p = save;
        }
    }
    double v = (double)mant * ail_pow10(exp10);
    if (out) *out = neg ? -v : v;
    if (endp) *endp = p;
    return true;
}


/* ── Pure-compute sections adapted from runtime/src/ail_runtime.c ── */

/* ── Strings & Filesystem ──────────────────────────────────────────── */
int64_t ail_str_len(const char* s) { return s ? (int64_t)strlen(s) : 0; }
bool ail_str_eq(const char* a, const char* b) {
    if (!a && !b) return true;
    if (!a || !b) return false;
    return strcmp(a, b) == 0;
}
char* ail_str_concat(const char* a, const char* b) {
    size_t la = a ? strlen(a) : 0, lb = b ? strlen(b) : 0;
    char* out = (char*)malloc(la + lb + 1);
    if (!out) ail_panic("str_concat OOM");
    if (la) memcpy(out, a, la);
    if (lb) memcpy(out + la, b, lb);
    out[la + lb] = '\0';
    return out;
}
int64_t ail_count_lines(const char* s) {
    if (!s || !*s) return 0;
    int64_t lines = 0;
    for (const char* p = s; *p; p++) if (*p == '\n') lines++;
    if (s[strlen(s) - 1] != '\n') lines++;
    return lines;
}
int64_t ail_count_words(const char* s) {
    if (!s) return 0;
    int64_t words = 0;
    bool in_w = false;
    for (const char* p = s; *p; p++) {
        bool ws = (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r');
        if (!ws && !in_w) { words++; in_w = true; }
        else if (ws) in_w = false;
    }
    return words;
}
/* ── Owned RAII String (AilString) ─────────────────────────────────── */
static void ail_string_reserve(AilString* s, int64_t needed_cap) {
    if (!s) return;
    if (needed_cap < 0 || (uint64_t)needed_cap > (uint64_t)(SIZE_MAX / 2)) {
        ail_panic("AilString capacity overflow");
    }
    if (needed_cap <= s->cap) return;
    int64_t nc = s->cap > 0 ? s->cap : 32;
    while (nc < needed_cap) {
        if (nc > INT64_MAX / 2) {
            nc = needed_cap;
            break;
        }
        nc *= 2;
    }
    char* nd = (char*)realloc(s->data, (size_t)nc);
    if (!nd) ail_panic("AilString OOM");
    if (!s->data) {
    }
    s->data = nd;
    s->cap = nc;
}

AilString ail_string_with_capacity(int64_t cap) {
    if (cap < 0 || cap >= INT64_MAX) ail_panic("AilString capacity overflow");
    AilString s = { NULL, 0, 0 };
    if (cap > 0) {
        ail_string_reserve(&s, cap + 1);
        s.data[0] = '\0';
    }
    return s;
}

AilString ail_string_new(const char* raw) {
    AilString s = { NULL, 0, 0 };
    if (!raw || !*raw) return s;
    size_t n = strlen(raw);
    ail_string_reserve(&s, (int64_t)n + 1);
    memcpy(s.data, raw, n + 1);
    s.len = (int64_t)n;
    return s;
}

AilString ail_string_from(const char* raw) {
    return ail_string_new(raw);
}

int64_t ail_string_len(const AilString* s) {
    return s ? s->len : 0;
}

bool ail_string_is_empty(const AilString* s) {
    return !s || s->len == 0;
}

void ail_string_push_str(AilString* s, const char* suffix) {
    if (!s || !suffix) return;
    size_t add_len = strlen(suffix);
    if (add_len == 0) return;
    bool aliased = (s->data != NULL && suffix >= s->data && suffix < s->data + s->cap);
    size_t alias_off = aliased ? (size_t)(suffix - s->data) : 0;
    int64_t new_len = s->len + (int64_t)add_len;
    if (new_len + 1 > s->cap) {
        ail_string_reserve(s, new_len + 1);
        if (aliased) suffix = s->data + alias_off;
    }
    memmove(s->data + s->len, suffix, add_len);
    s->len = new_len;
    s->data[s->len] = '\0';
}

const char* ail_string_as_str(const AilString* s) {
    return (s && s->data) ? s->data : "";
}

AilString ail_string_clone(const AilString* s) {
    AilString out = { NULL, 0, 0 };
    if (!s || !s->data || s->len == 0) return out;
    ail_string_reserve(&out, s->len + 1);
    memcpy(out.data, s->data, (size_t)s->len + 1);
    out.len = s->len;
    return out;
}

void ail_string_clear(AilString* s) {
    if (!s) return;
    s->len = 0;
    if (s->data) s->data[0] = '\0';
}

bool ail_string_eq(const AilString* a, const AilString* b) {
    int64_t la = a ? a->len : 0;
    int64_t lb = b ? b->len : 0;
    if (la != lb) return false;
    if (la == 0) return true;
    return memcmp(a->data, b->data, (size_t)la) == 0;
}

bool ail_string_eq_str(const AilString* a, const char* b) {
    int64_t la = a ? a->len : 0;
    size_t lb = b ? strlen(b) : 0;
    if ((size_t)la != lb) return false;
    if (la == 0) return true;
    return memcmp(a->data, b, lb) == 0;
}

void ail_string_free(AilString* s) {
    if (!s) return;
    if (s->data) {
        free(s->data);
    }
    s->data = NULL;
    s->len = 0;
    s->cap = 0;
}

/* ── VecI64 / VecF64 ───────────────────────────────────────────────── */
AilVecI64 ail_vec_i64_new(void) { AilVecI64 v = { NULL, 0, 0 }; return v; }
void ail_vec_i64_push(AilVecI64* v, int64_t val) {
    if (v->len >= v->cap) {
        if (v->cap < 0 || v->cap > INT64_MAX / 2 || (size_t)v->cap > (SIZE_MAX / sizeof(int64_t)) / 2) {
            ail_panic("vec_i64 capacity overflow");
        }
        int64_t ncap = v->cap == 0 ? 16 : v->cap * 2;
        v->data = (int64_t*)realloc(v->data, (size_t)ncap * sizeof(int64_t));
        if (!v->data) ail_panic("vec_i64 OOM");
        v->cap = ncap;
    }
    v->data[v->len++] = val;
}
int64_t ail_vec_i64_get(const AilVecI64* v, int64_t idx) {
    if (!v || !v->data || idx < 0 || idx >= v->len) ail_index_abort("ail_vec_i64_get", idx, v ? v->len : 0);
    return v->data[idx];
}
void ail_vec_i64_set(AilVecI64* v, int64_t idx, int64_t val) {
    if (!v || !v->data || idx < 0 || idx >= v->len) ail_index_abort("ail_vec_i64_set", idx, v ? v->len : 0);
    v->data[idx] = val;
}
int64_t ail_vec_i64_len(const AilVecI64* v) { return v ? v->len : 0; }
int64_t ail_vec_i64_pop(AilVecI64* v) {
    if (!v || !v->data || v->len <= 0) ail_index_abort("ail_vec_i64_pop", v ? v->len - 1 : -1, v ? v->len : 0);
    return v->data[--v->len];
}
void ail_vec_i64_clear(AilVecI64* v) { if (v) v->len = 0; }
AilVecI64 ail_vec_i64_clone(const AilVecI64* v) {
    AilVecI64 out = ail_vec_i64_new();
    if (!v) return out;
    for (int64_t i = 0; i < v->len; i++) ail_vec_i64_push(&out, v->data[i]);
    return out;
}

void ail_vec_i64_free(AilVecI64* v) { if (!v) return; free(v->data); v->data = NULL; v->len = v->cap = 0; }
AilVecF64 ail_vec_f64_new(void) { AilVecF64 v = { NULL, 0, 0 }; return v; }
void ail_vec_f64_push(AilVecF64* v, double val) {
    if (v->len >= v->cap) {
        if (v->cap < 0 || v->cap > INT64_MAX / 2 || (size_t)v->cap > (SIZE_MAX / sizeof(double)) / 2) {
            ail_panic("vec_f64 capacity overflow");
        }
        int64_t ncap = v->cap == 0 ? 16 : v->cap * 2;
        v->data = (double*)realloc(v->data, (size_t)ncap * sizeof(double));
        if (!v->data) ail_panic("vec_f64 OOM");
        v->cap = ncap;
    }
    v->data[v->len++] = val;
}
double ail_vec_f64_get(const AilVecF64* v, int64_t idx) {
    if (!v || !v->data || idx < 0 || idx >= v->len) ail_index_abort("ail_vec_f64_get", idx, v ? v->len : 0);
    return v->data[idx];
}
void ail_vec_f64_set(AilVecF64* v, int64_t idx, double val) {
    if (!v || !v->data || idx < 0 || idx >= v->len) ail_index_abort("ail_vec_f64_set", idx, v ? v->len : 0);
    v->data[idx] = val;
}
int64_t ail_vec_f64_len(const AilVecF64* v) { return v ? v->len : 0; }
double ail_vec_f64_pop(AilVecF64* v) {
    if (!v || !v->data || v->len <= 0) ail_index_abort("ail_vec_f64_pop", v ? v->len - 1 : -1, v ? v->len : 0);
    return v->data[--v->len];
}
void ail_vec_f64_clear(AilVecF64* v) { if (v) v->len = 0; }
AilVecF64 ail_vec_f64_clone(const AilVecF64* v) {
    AilVecF64 out = ail_vec_f64_new();
    if (!v) return out;
    for (int64_t i = 0; i < v->len; i++) ail_vec_f64_push(&out, v->data[i]);
    return out;
}

void ail_vec_f64_free(AilVecF64* v) { if (!v) return; free(v->data); v->data = NULL; v->len = v->cap = 0; }

/* ── Owned String Vector (VecStr) & HashMap (MapI64) ───────────────── */
static char* ail_heap_strdup(const char* s) {
    const char* src = s ? s : "";
    size_t n = strlen(src);
    char* copy = (char*)malloc(n + 1);
    if (!copy) ail_panic("str dup OOM");
    memcpy(copy, src, n + 1);
    return copy;
}
static void ail_heap_strfree(char* s) {
    if (!s) return;
    free(s);
}
AilVecStr ail_vec_str_new(void) { AilVecStr v = { NULL, 0, 0 }; return v; }
void ail_vec_str_push(AilVecStr* v, const char* s) {
    if (!v) return;
    char* copy = ail_heap_strdup(s);
    if (v->len >= v->cap) {
        if (v->cap < 0 || v->cap > INT64_MAX / 2 || (size_t)v->cap > (SIZE_MAX / sizeof(char*)) / 2) {
            ail_heap_strfree(copy);
            ail_panic("vec_str capacity overflow");
        }
        int64_t ncap = v->cap == 0 ? 16 : v->cap * 2;
        char** nd = (char**)realloc(v->data, (size_t)ncap * sizeof(char*));
        if (!nd) { ail_heap_strfree(copy); ail_panic("vec_str OOM"); }
        v->data = nd;
        v->cap = ncap;
    }
    v->data[v->len++] = copy;
}
const char* ail_vec_str_get(const AilVecStr* v, int64_t idx) {
    if (!v || idx < 0 || idx >= v->len || !v->data[idx]) return "";
    return v->data[idx];
}
void ail_vec_str_set(AilVecStr* v, int64_t idx, const char* s) {
    if (!v || idx < 0 || idx >= v->len) return;
    char* copy = ail_heap_strdup(s);
    ail_heap_strfree(v->data[idx]);
    v->data[idx] = copy;
}
int64_t ail_vec_str_len(const AilVecStr* v) { return v ? v->len : 0; }
const char* ail_vec_str_pop(AilVecStr* v) {
    if (!v || v->len <= 0) return "";
    char* s = v->data[--v->len];
    v->data[v->len] = NULL;
    char* slot = ail_fmt_next_slot();
    if (s) {
        size_t n = strlen(s);
        if (n >= 4096) n = 4095;
        memcpy(slot, s, n);
        slot[n] = '\0';
        ail_heap_strfree(s);
    } else {
        slot[0] = '\0';
    }
    return slot;
}
void ail_vec_str_clear(AilVecStr* v) {
    if (!v) return;
    for (int64_t i = 0; i < v->len; i++) {
        ail_heap_strfree(v->data[i]);
        v->data[i] = NULL;
    }
    v->len = 0;
}
AilVecStr ail_vec_str_clone(const AilVecStr* v) {
    AilVecStr out = ail_vec_str_new();
    if (!v) return out;
    for (int64_t i = 0; i < v->len; i++) ail_vec_str_push(&out, v->data[i]);
    return out;
}
void ail_vec_str_free(AilVecStr* v) {
    if (!v) return;
    ail_vec_str_clear(v);
    if (v->data) {
        free(v->data);
    }
    v->data = NULL;
    v->len = v->cap = 0;
}

static uint64_t ail_map_hash_raw(const char* s) {
    uint64_t h = 14695981039346656037ULL;
    if (s) {
        for (const unsigned char* p = (const unsigned char*)s; *p; ++p) {
            h ^= (uint64_t)(*p);
            h *= 1099511628211ULL;
        }
    }
    return h;
}
static void ail_map_i64_rehash(AilMapI64* m, int64_t new_cap) {
    if (new_cap <= 0 || (uint64_t)new_cap > (uint64_t)(SIZE_MAX / sizeof(char*))) {
        ail_panic("map_i64 capacity overflow");
    }
    char** nkeys = (char**)calloc((size_t)new_cap, sizeof(char*));
    int64_t* nvals = (int64_t*)calloc((size_t)new_cap, sizeof(int64_t));
    uint8_t* nstates = (uint8_t*)calloc((size_t)new_cap, sizeof(uint8_t));
    if (!nkeys || !nvals || !nstates) {
        free(nkeys); free(nvals); free(nstates);
        ail_panic("map_i64 OOM");
    }
    uint64_t mask = (uint64_t)(new_cap - 1);
    int64_t old_cap = m->cap;
    for (int64_t i = 0; i < old_cap; i++) {
        if (m->states[i] == 1) {
            uint64_t idx = ail_map_hash_raw(m->keys[i]) & mask;
            while (nstates[idx] == 1) idx = (idx + 1) & mask;
            nkeys[idx] = m->keys[i];
            nvals[idx] = m->vals[i];
            nstates[idx] = 1;
        }
    }
    if (m->keys) {
        free(m->keys);
        free(m->vals);
        free(m->states);
    }
    m->keys = nkeys;
    m->vals = nvals;
    m->states = nstates;
    m->cap = new_cap;
    m->used = m->len;
}
AilMapI64 ail_map_i64_new(void) {
    AilMapI64 m = { NULL, NULL, NULL, 0, 0, 0 };
    return m;
}
bool ail_map_i64_set(AilMapI64* m, const char* key, int64_t val) {
    if (!m) return false;
    const char* k = key ? key : "";
    if (m->cap == 0) {
        ail_map_i64_rehash(m, 16);
    } else if ((m->used + 1) * 10 >= m->cap * 7) {
        int64_t ncap = (m->len * 2 >= m->cap) ? (m->cap * 2) : m->cap;
        ail_map_i64_rehash(m, ncap);
    }
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = ail_map_hash_raw(k) & mask;
    int64_t first_tomb = -1;
    while (true) {
        uint8_t st = m->states[idx];
        if (st == 0) {
            int64_t dst = (first_tomb >= 0) ? first_tomb : (int64_t)idx;
            if (m->states[dst] == 0) m->used++;
            m->keys[dst] = ail_heap_strdup(k);
            m->vals[dst] = val;
            m->states[dst] = 1;
            m->len++;
            return true;
        }
        if (st == 1 && strcmp(m->keys[idx], k) == 0) {
            m->vals[idx] = val;
            return false;
        }
        if (st == 2 && first_tomb < 0) first_tomb = (int64_t)idx;
        idx = (idx + 1) & mask;
    }
}
static int64_t ail_map_i64_find_slot(const AilMapI64* m, const char* key) {
    if (!m || m->cap == 0 || m->len == 0) return -1;
    const char* k = key ? key : "";
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = ail_map_hash_raw(k) & mask;
    for (int64_t step = 0; step < m->cap; step++) {
        uint8_t st = m->states[idx];
        if (st == 0) return -1;
        if (st == 1 && strcmp(m->keys[idx], k) == 0) return (int64_t)idx;
        idx = (idx + 1) & mask;
    }
    return -1;
}
bool ail_map_i64_has(const AilMapI64* m, const char* key) {
    return ail_map_i64_find_slot(m, key) >= 0;
}
int64_t ail_map_i64_get(const AilMapI64* m, const char* key) {
    int64_t slot = ail_map_i64_find_slot(m, key);
    return slot >= 0 ? m->vals[slot] : 0;
}
bool ail_map_i64_del(AilMapI64* m, const char* key) {
    int64_t slot = ail_map_i64_find_slot(m, key);
    if (slot < 0) return false;
    ail_heap_strfree(m->keys[slot]);
    m->keys[slot] = NULL;
    m->vals[slot] = 0;
    m->states[slot] = 2;
    m->len--;
    return true;
}
int64_t ail_map_i64_len(const AilMapI64* m) { return m ? m->len : 0; }
void ail_map_i64_clear(AilMapI64* m) {
    if (!m || !m->keys) return;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->states[i] == 1) {
            ail_heap_strfree(m->keys[i]);
            m->keys[i] = NULL;
        }
        m->states[i] = 0;
        m->vals[i] = 0;
    }
    m->len = 0;
    m->used = 0;
}
AilMapI64 ail_map_i64_clone(const AilMapI64* m) {
    AilMapI64 out = ail_map_i64_new();
    if (!m || !m->keys) return out;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->states[i] == 1) ail_map_i64_set(&out, m->keys[i], m->vals[i]);
    }
    return out;
}
AilVecStr ail_map_i64_keys(const AilMapI64* m) {
    AilVecStr out = ail_vec_str_new();
    if (!m || !m->keys) return out;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->states[i] == 1) ail_vec_str_push(&out, m->keys[i]);
    }
    return out;
}
void ail_map_i64_free(AilMapI64* m) {
    if (!m) return;
    ail_map_i64_clear(m);
    if (m->keys) {
        free(m->keys);
        free(m->vals);
        free(m->states);
    }
    m->keys = NULL;
    m->vals = NULL;
    m->states = NULL;
    m->len = m->cap = m->used = 0;
}

const char* ail_str_join_n(int count, ...) {
    char* slot = ail_fmt_next_slot();
    size_t pos = 0;
    va_list ap;
    va_start(ap, count);
    for (int i = 0; i < count; ++i) {
        const char* s = va_arg(ap, const char*);
        if (!s) continue;
        size_t len = strlen(s);
        if (pos + len >= 4095) len = 4095 - pos;
        if (len > 0) {
            memcpy(slot + pos, s, len);
            pos += len;
        }
    }
    va_end(ap);
    slot[pos] = '\0';
    return slot;
}

bool ail_str_starts_with(const char* s, const char* prefix) {
    if (!s || !prefix) return false;
    size_t lp = strlen(prefix);
    return strncmp(s, prefix, lp) == 0;
}
int64_t ail_str_find(const char* s, const char* needle) {
    if (!s || !needle) return -1;
    const char* p = strstr(s, needle);
    return p ? (int64_t)(p - s) : -1;
}
const char* ail_str_slice(const char* s, int64_t start, int64_t end) {
    char* slot = ail_fmt_next_slot();
    if (!s) { slot[0] = '\0'; return slot; }
    int64_t len = (int64_t)strlen(s);
    if (start < 0) start = 0;
    if (end > len) end = len;
    if (end <= start) { slot[0] = '\0'; return slot; }
    size_t n = (size_t)(end - start);
    if (n >= 4095) n = 4095;
    memcpy(slot, s + start, n);
    slot[n] = '\0';
    return slot;
}
/* Byte length of the UTF-8 scalar starting at idx (1..4). Invalid or
   truncated sequences yield 1 so iteration always makes progress and
   never reads past the NUL terminator. */
int64_t ail_str_char_len(const char* s, int64_t idx) {
    if (!s || idx < 0) return 1;
    const unsigned char* p = (const unsigned char*)s + idx;
    unsigned char c = p[0];
    if (c == 0) return 1;
    int64_t n = (c < 0x80) ? 1 : (c >> 5) == 0x6 ? 2 : (c >> 4) == 0xE ? 3 : (c >> 3) == 0x1E ? 4 : 1;
    for (int64_t i = 1; i < n; i++) {
        if ((p[i] & 0xC0) != 0x80) return 1;
    }
    return n;
}
int64_t ail_str_byte_at(const char* s, int64_t idx) {
    if (!s || idx < 0) return -1;
    int64_t len = (int64_t)strlen(s);
    if (idx >= len) return -1;
    return (int64_t)(unsigned char)s[idx];
}
bool ail_str_is_i64(const char* s) {
    if (!s || !*s || s[0] == ' ' || s[0] == '\t' || s[0] == '\n' ||
        s[0] == '\r' || s[0] == '\v' || s[0] == '\f') return false;
    const char* endp = NULL;
    return ail_parse_i64_prefix(s, NULL, &endp) && endp && *endp == '\0';
}
int64_t ail_str_parse_i64(const char* s) {
    if (!s || !*s || s[0] == ' ' || s[0] == '\t' || s[0] == '\n' ||
        s[0] == '\r' || s[0] == '\v' || s[0] == '\f') return 0;
    int64_t v = 0;
    const char* endp = NULL;
    return (ail_parse_i64_prefix(s, &v, &endp) && endp && *endp == '\0') ? v : 0;
}
int64_t ail_str_hash(const char* s) {
    uint64_t h = 14695981039346656037ULL;
    if (s) {
        for (const unsigned char* p = (const unsigned char*)s; *p; ++p) {
            h ^= (uint64_t)(*p);
            h *= 1099511628211ULL;
        }
    }
    return (int64_t)(h & 0x7FFFFFFFFFFFFFFFULL);
}

/* ── Deterministic Random (SplitMix64) ─────────────────────────────── */
/* The state is caller-owned and threaded explicitly (&mut i64 in AIL),
 * so streams are reproducible and independent per state variable.
 * SplitMix64 has a 2^64 period and passes standard statistical tests;
 * it is not cryptographic and must not be used for secrets/tokens. */
static uint64_t ail_rand_next_u64(int64_t* state) {
    uint64_t z = (uint64_t)*state + UINT64_C(0x9E3779B97F4A7C15);
    *state = (int64_t)z;
    z = (z ^ (z >> 30)) * UINT64_C(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)) * UINT64_C(0x94D049BB133111EB);
    return z ^ (z >> 31);
}

int64_t ail_rand_next(int64_t* state) {
    if (!state) return 0;
    return (int64_t)ail_rand_next_u64(state);
}

/* Uniform in [0, n) by mask rejection: no modulo bias. n >= 1. */
static uint64_t ail_rand_below_u64(int64_t* state, uint64_t n) {
    uint64_t mask = n - 1;
    mask |= mask >> 1;
    mask |= mask >> 2;
    mask |= mask >> 4;
    mask |= mask >> 8;
    mask |= mask >> 16;
    mask |= mask >> 32;
    for (;;) {
        uint64_t v = ail_rand_next_u64(state) & mask;
        if (v < n) return v;
    }
}

int64_t ail_rand_below(int64_t* state, int64_t n) {
    if (!state || n <= 0) return -1;
    return (int64_t)ail_rand_below_u64(state, (uint64_t)n);
}

int64_t ail_rand_range(int64_t* state, int64_t lo, int64_t hi) {
    if (!state || hi <= lo) return lo;
    /* Unsigned span arithmetic: [INT64_MIN, INT64_MAX) cannot overflow. */
    uint64_t span = (uint64_t)hi - (uint64_t)lo;
    return (int64_t)((uint64_t)lo + ail_rand_below_u64(state, span));
}

double ail_rand_f64(int64_t* state) {
    if (!state) return 0.0;
    /* Top 53 bits scaled by 2^-53: uniform in [0, 1). */
    return (double)(ail_rand_next_u64(state) >> 11) * (1.0 / 9007199254740992.0);
}

bool ail_rand_bool(int64_t* state) {
    if (!state) return false;
    return (ail_rand_next_u64(state) >> 63) != 0;
}

/* ── Hex / Base64 (std::encoding) ───────────────────────────────────── */
static int ail_hex_digit(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return 10 + (c - 'a');
    if (c >= 'A' && c <= 'F') return 10 + (c - 'A');
    return -1;
}

bool ail_hex_is_valid(const char* s) {
    if (!s) return false;
    size_t n = strlen(s);
    if (n % 2 != 0) return false;
    for (size_t i = 0; i < n; i++) {
        if (ail_hex_digit(s[i]) < 0) return false;
    }
    return true;
}

AilString ail_hex_encode(const char* s) {
    AilString out = { NULL, 0, 0 };
    if (!s || !*s) return out;
    static const char digits[] = "0123456789abcdef";
    size_t n = strlen(s);
    if (n > (size_t)INT64_MAX / 2) ail_panic("hex_encode size overflow");
    ail_string_reserve(&out, (int64_t)(2 * n) + 1);
    for (size_t i = 0; i < n; i++) {
        unsigned char b = (unsigned char)s[i];
        out.data[2 * i] = digits[b >> 4];
        out.data[2 * i + 1] = digits[b & 0x0F];
    }
    out.len = (int64_t)(2 * n);
    out.data[out.len] = '\0';
    return out;
}

AilString ail_hex_decode(const char* s) {
    AilString out = { NULL, 0, 0 };
    if (!ail_hex_is_valid(s) || !*s) return out;
    size_t n = strlen(s) / 2;
    ail_string_reserve(&out, (int64_t)n + 1);
    for (size_t i = 0; i < n; i++) {
        out.data[i] = (char)((ail_hex_digit(s[2 * i]) << 4) |
                             ail_hex_digit(s[2 * i + 1]));
    }
    out.len = (int64_t)n;
    out.data[out.len] = '\0';
    return out;
}

static int ail_base64_digit(char c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return 26 + (c - 'a');
    if (c >= '0' && c <= '9') return 52 + (c - '0');
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}

bool ail_base64_is_valid(const char* s) {
    if (!s) return false;
    size_t n = strlen(s);
    if (n % 4 != 0) return false;
    size_t pad = 0;
    if (n >= 1 && s[n - 1] == '=') pad++;
    if (n >= 2 && s[n - 2] == '=') pad++;
    for (size_t i = 0; i + pad < n; i++) {
        if (ail_base64_digit(s[i]) < 0) return false;
    }
    return true;
}

AilString ail_base64_encode(const char* s) {
    AilString out = { NULL, 0, 0 };
    if (!s || !*s) return out;
    static const char digits[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t n = strlen(s);
    if (n > (size_t)INT64_MAX / 2) ail_panic("base64_encode size overflow");
    size_t out_len = 4 * ((n + 2) / 3);
    ail_string_reserve(&out, (int64_t)out_len + 1);
    size_t o = 0;
    for (size_t i = 0; i < n; i += 3) {
        size_t rem = n - i;
        uint32_t v = (uint32_t)(unsigned char)s[i] << 16;
        if (rem > 1) v |= (uint32_t)(unsigned char)s[i + 1] << 8;
        if (rem > 2) v |= (uint32_t)(unsigned char)s[i + 2];
        out.data[o++] = digits[(v >> 18) & 63];
        out.data[o++] = digits[(v >> 12) & 63];
        out.data[o++] = rem > 1 ? digits[(v >> 6) & 63] : '=';
        out.data[o++] = rem > 2 ? digits[v & 63] : '=';
    }
    out.len = (int64_t)o;
    out.data[out.len] = '\0';
    return out;
}

AilString ail_base64_decode(const char* s) {
    AilString out = { NULL, 0, 0 };
    if (!ail_base64_is_valid(s) || !*s) return out;
    size_t n = strlen(s);
    size_t pad = 0;
    if (s[n - 1] == '=') pad++;
    if (s[n - 2] == '=') pad++;
    size_t out_len = (n / 4) * 3 - pad;
    ail_string_reserve(&out, (int64_t)out_len + 1);
    size_t o = 0;
    for (size_t i = 0; i < n; i += 4) {
        uint32_t v = 0;
        for (int j = 0; j < 4; j++) {
            int d = s[i + j] == '=' ? 0 : ail_base64_digit(s[i + j]);
            v = (v << 6) | (uint32_t)d;
        }
        if (o < out_len) out.data[o++] = (char)(v >> 16);
        if (o < out_len) out.data[o++] = (char)(v >> 8);
        if (o < out_len) out.data[o++] = (char)v;
    }
    out.len = (int64_t)out_len;
    out.data[out.len] = '\0';
    return out;
}

int64_t ail_json_count_objects(const char* json, int64_t len) {
    int64_t count = 0;
    bool in_str = false;
    for (int64_t i = 0; i < len; i++) {
        char c = json[i];
        if (c == '"' && (i == 0 || json[i - 1] != '\\')) in_str = !in_str;
        else if (!in_str && c == '{') count++;
    }
    return count;
}

/* ── Bounded, Allocation-Safe JSON (std::json) ─────────────────────── */
#define AIL_MAX_JSON_DEPTH 64

static void ail_json_skip_ws(const char** p) {
    while (**p == ' ' || **p == '\t' || **p == '\n' || **p == '\r') (*p)++;
}

static int ail_hex_val(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return 10 + (c - 'a');
    if (c >= 'A' && c <= 'F') return 10 + (c - 'A');
    return -1;
}

static bool ail_json_parse_string_into(const char** p, AilString* out) {
    if (**p != '"') return false;
    (*p)++;
    while (**p != '\0') {
        unsigned char c = (unsigned char)**p;
        if (c == '"') {
            (*p)++;
            return true;
        }
        if (c < 0x20) return false; /* unescaped control char forbidden by RFC 8259 */
        if (c == '\\') {
            (*p)++;
            char esc = **p;
            if (esc == '\0') return false;
            char ch = 0;
            if (esc == '"' || esc == '\\' || esc == '/') ch = esc;
            else if (esc == 'b') ch = '\b';
            else if (esc == 'f') ch = '\f';
            else if (esc == 'n') ch = '\n';
            else if (esc == 'r') ch = '\r';
            else if (esc == 't') ch = '\t';
            else if (esc == 'u') {
                (*p)++;
                int h[4];
                for (int k = 0; k < 4; k++) {
                    if ((*p)[k] == '\0') return false;
                    h[k] = ail_hex_val((*p)[k]);
                    if (h[k] < 0) return false;
                }
                uint32_t cp = (uint32_t)((h[0] << 12) | (h[1] << 8) | (h[2] << 4) | h[3]);
                (*p) += 4;
                if (out) {
                    char ubuf[4];
                    if (cp < 0x80) {
                        ubuf[0] = (char)cp; ubuf[1] = '\0';
                    } else if (cp < 0x800) {
                        ubuf[0] = (char)(0xC0 | (cp >> 6));
                        ubuf[1] = (char)(0x80 | (cp & 0x3F));
                        ubuf[2] = '\0';
                    } else {
                        ubuf[0] = (char)(0xE0 | (cp >> 12));
                        ubuf[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
                        ubuf[2] = (char)(0x80 | (cp & 0x3F));
                        ubuf[3] = '\0';
                    }
                    ail_string_push_str(out, ubuf);
                }
                continue;
            } else {
                return false;
            }
            (*p)++;
            if (out) {
                char tmp[2] = { ch, '\0' };
                ail_string_push_str(out, tmp);
            }
        } else {
            const char* start = *p;
            while (**p != '\0' && **p != '"' && **p != '\\' && (unsigned char)**p >= 0x20) (*p)++;
            if (out) {
                size_t chunk_len = (size_t)(*p - start);
                int64_t new_len = out->len + (int64_t)chunk_len;
                if (new_len + 1 > out->cap) ail_string_reserve(out, new_len + 1);
                memcpy(out->data + out->len, start, chunk_len);
                out->len = new_len;
                out->data[out->len] = '\0';
            }
        }
    }
    return false;
}

static bool ail_json_parse_number(const char** p) {
    if (**p == '-') (*p)++;
    if (**p == '0') {
        (*p)++;
    } else if (**p >= '1' && **p <= '9') {
        while (**p >= '0' && **p <= '9') (*p)++;
    } else {
        return false;
    }
    if (**p == '.') {
        (*p)++;
        if (!(**p >= '0' && **p <= '9')) return false;
        while (**p >= '0' && **p <= '9') (*p)++;
    }
    if (**p == 'e' || **p == 'E') {
        (*p)++;
        if (**p == '+' || **p == '-') (*p)++;
        if (!(**p >= '0' && **p <= '9')) return false;
        while (**p >= '0' && **p <= '9') (*p)++;
    }
    return true;
}

static bool ail_json_parse_value(const char** p, int depth) {
    if (depth > AIL_MAX_JSON_DEPTH) return false;
    ail_json_skip_ws(p);
    char c = **p;
    if (c == '"') return ail_json_parse_string_into(p, NULL);
    if (c == '-' || (c >= '0' && c <= '9')) return ail_json_parse_number(p);
    if (c == '{') {
        (*p)++;
        ail_json_skip_ws(p);
        if (**p == '}') { (*p)++; return true; }
        for (;;) {
            ail_json_skip_ws(p);
            if (!ail_json_parse_string_into(p, NULL)) return false;
            ail_json_skip_ws(p);
            if (**p != ':') return false;
            (*p)++;
            if (!ail_json_parse_value(p, depth + 1)) return false;
            ail_json_skip_ws(p);
            if (**p == '}') { (*p)++; return true; }
            if (**p != ',') return false;
            (*p)++;
        }
    }
    if (c == '[') {
        (*p)++;
        ail_json_skip_ws(p);
        if (**p == ']') { (*p)++; return true; }
        for (;;) {
            if (!ail_json_parse_value(p, depth + 1)) return false;
            ail_json_skip_ws(p);
            if (**p == ']') { (*p)++; return true; }
            if (**p != ',') return false;
            (*p)++;
        }
    }
    if (strncmp(*p, "true", 4) == 0) { (*p) += 4; return true; }
    if (strncmp(*p, "false", 5) == 0) { (*p) += 5; return true; }
    if (strncmp(*p, "null", 4) == 0) { (*p) += 4; return true; }
    return false;
}

bool ail_json_is_valid(const char* s) {
    if (!s) return false;
    const char* p = s;
    if (!ail_json_parse_value(&p, 0)) return false;
    ail_json_skip_ws(&p);
    return *p == '\0';
}

AilString ail_json_escape(const char* s) {
    AilString out = ail_string_new("");
    if (!s) return out;
    static const char HEX[] = "0123456789abcdef";
    for (const unsigned char* p = (const unsigned char*)s; *p; p++) {
        unsigned char c = *p;
        if (c == '"') ail_string_push_str(&out, "\\\"");
        else if (c == '\\') ail_string_push_str(&out, "\\\\");
        else if (c == '\b') ail_string_push_str(&out, "\\b");
        else if (c == '\f') ail_string_push_str(&out, "\\f");
        else if (c == '\n') ail_string_push_str(&out, "\\n");
        else if (c == '\r') ail_string_push_str(&out, "\\r");
        else if (c == '\t') ail_string_push_str(&out, "\\t");
        else if (c < 0x20) {
            char u[7] = { '\\', 'u', '0', '0', HEX[(c >> 4) & 0xF], HEX[c & 0xF], '\0' };
            ail_string_push_str(&out, u);
        } else {
            char ch[2] = { (char)c, '\0' };
            ail_string_push_str(&out, ch);
        }
    }
    return out;
}

static const char* ail_json_find_top_level_val(const char* json, const char* key) {
    if (!json || !key) return NULL;
    if (!ail_json_is_valid(json)) return NULL;
    const char* p = json;
    ail_json_skip_ws(&p);
    if (*p != '{') return NULL;
    p++;
    ail_json_skip_ws(&p);
    if (*p == '}') return NULL;
    for (;;) {
        ail_json_skip_ws(&p);
        AilString k = ail_string_new("");
        if (!ail_json_parse_string_into(&p, &k)) {
            ail_string_free(&k);
            return NULL;
        }
        bool matched = ail_string_eq_str(&k, key);
        ail_string_free(&k);
        ail_json_skip_ws(&p);
        if (*p != ':') return NULL;
        p++;
        ail_json_skip_ws(&p);
        if (matched) return p;
        if (!ail_json_parse_value(&p, 1)) return NULL;
        ail_json_skip_ws(&p);
        if (*p == '}') return NULL;
        if (*p != ',') return NULL;
        p++;
    }
}

bool ail_json_has_key(const char* json, const char* key) {
    return ail_json_find_top_level_val(json, key) != NULL;
}

AilString ail_json_get_str(const char* json, const char* key) {
    AilString out = ail_string_new("");
    const char* vp = ail_json_find_top_level_val(json, key);
    if (!vp || *vp != '"') return out;
    if (!ail_json_parse_string_into(&vp, &out)) {
        ail_string_free(&out);
    }
    return out;
}

int64_t ail_json_get_i64(const char* json, const char* key) {
    const char* vp = ail_json_find_top_level_val(json, key);
    if (!vp) return 0;
    if (*vp != '-' && !(*vp >= '0' && *vp <= '9')) return 0;
    const char* endp = NULL;
    int64_t v = 0;
    if (!ail_parse_i64_prefix(vp, &v, &endp)) return 0;
    if (*endp == '.' || *endp == 'e' || *endp == 'E') return 0;
    return v;
}

double ail_json_get_f64(const char* json, const char* key) {
    const char* vp = ail_json_find_top_level_val(json, key);
    if (!vp) return 0.0;
    if (*vp != '-' && !(*vp >= '0' && *vp <= '9')) return 0.0;
    const char* endp = NULL;
    double v = 0.0;
    if (!ail_parse_f64_prefix(vp, &v, &endp)) return 0.0;
    return v;
}

bool ail_json_get_bool(const char* json, const char* key) {
    const char* vp = ail_json_find_top_level_val(json, key);
    if (!vp) return false;
    return strncmp(vp, "true", 4) == 0;
}


/* ── Environment (@env capability: args/environ imports) ───────────── */
AilVecStr ail_env_args(void) {
    AilVecStr out = ail_vec_str_new();
    for (int i = 0; i < g_argc; i++) {
        ail_vec_str_push(&out, (g_argv && g_argv[i]) ? g_argv[i] : "");
    }
    return out;
}
static const char* ail_env_lookup(const char* key) {
    if (!key || !*key || !g_environ) return NULL;
    size_t klen = strlen(key);
    for (uint32_t i = 0; i < g_environ_count; i++) {
        const char* e = g_environ[i];
        if (e && strncmp(e, key, klen) == 0 && e[klen] == '=') return e + klen + 1;
    }
    return NULL;
}
AilString ail_env_get(const char* key) {
    const char* val = ail_env_lookup(key);
    return ail_string_new(val ? val : "");
}
bool ail_env_has(const char* key) {
    if (!key || !*key) return false;
    return ail_env_lookup(key) != NULL;
}

/* ── Process exit (@proc reduced to proc_exit) ─────────────────────── */
void ail_proc_exit(int64_t code) { wasi_proc_exit((uint32_t)code); }

/* ── Time (clock_time_get / poll_oneoff) ───────────────────────────── */
static uint64_t wasi_clock_ns(uint32_t clock_id) {
    uint64_t ns = 0;
    if (wasi_clock_time_get(clock_id, 0, &ns) != 0) return 0;
    return ns;
}
int64_t ail_now_ns(void) { return (int64_t)wasi_clock_ns(WASI_CLOCK_MONOTONIC); }
double ail_now_ms(void) { return (double)wasi_clock_ns(WASI_CLOCK_MONOTONIC) / 1e6; }
int64_t ail_time_monotonic_ms(void) {
    return (int64_t)(wasi_clock_ns(WASI_CLOCK_MONOTONIC) / 1000000u);
}
int64_t ail_time_unix_ms(void) {
    return (int64_t)(wasi_clock_ns(WASI_CLOCK_REALTIME) / 1000000u);
}
void ail_time_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
    /* subscription_t (48 bytes): userdata u64, type u8 (=0 clock),
     * clockid u32, timeout u64, precision u64, flags u16 (0=relative).
     * Offsets follow the preview1 layout. */
    unsigned char sub[48];
    unsigned char event[32];
    memset(sub, 0, sizeof sub);
    sub[8] = 0; /* eventtype clock */
    uint32_t clock_id = WASI_CLOCK_MONOTONIC;
    memcpy(sub + 16, &clock_id, 4);
    uint64_t timeout_ns = (uint64_t)ms * 1000000u;
    memcpy(sub + 24, &timeout_ns, 8);
    uint32_t nevents = 0;
    (void)wasi_poll_oneoff(sub, event, 1, &nevents);
}

/* ── str_split_lines (adapted from native; OOM panics) ─────────────── */
AilVecStr ail_str_split_lines(const char* s) {
    AilVecStr out = ail_vec_str_new();
    if (!s || !s[0]) return out;
    const char* p = s;
    while (*p) {
        const char* nl = strchr(p, '\n');
        size_t len = nl ? (size_t)(nl - p) : strlen(p);
        if (len > 0 && p[len - 1] == '\r') len--;
        char* buf = (char*)malloc(len + 1);
        if (!buf) ail_panic("AIL OOM in ail_str_split_lines");
        if (len > 0) memcpy(buf, p, len);
        buf[len] = '\0';
        ail_vec_str_push(&out, buf);
        free(buf);
        if (!nl) break;
        p = nl + 1;
    }
    return out;
}

/* Property-test failure report: same JSON shape as native. (The
 * @test/@prop runner itself is native-only; this keeps the symbol
 * honest if referenced.) */
void ail_prop_fail_i64(const char* fn, int64_t seed, int64_t iter,
                       const int64_t* args, int64_t arity) {
    char buf[24];
    wasi_write_str(WASI_FD_STDERR, "{\"prop_failure\":{\"fn\":");
    wasi_write_json_str(fn ? fn : "");
    wasi_write_str(WASI_FD_STDERR, ",\"seed\":");
    int n = fmt_i64(buf, seed);
    wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
    wasi_write_str(WASI_FD_STDERR, ",\"iter\":");
    n = fmt_i64(buf, iter);
    wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
    wasi_write_str(WASI_FD_STDERR, ",\"args\":[");
    for (int64_t i = 0; i < arity; ++i) {
        if (i > 0) wasi_write_all(WASI_FD_STDERR, ",", 1);
        n = fmt_i64(buf, args ? args[i] : 0);
        wasi_write_all(WASI_FD_STDERR, buf, (size_t)n);
    }
    wasi_write_str(WASI_FD_STDERR, "]}}\n");
    wasi_proc_exit(1);
}

/* ── compiler-rt i128 helpers ────────────────────────────────────────
 * clang lowers some checked 64-bit overflow tests to __int128
 * arithmetic, which needs these libcalls on wasm32. Implemented
 * directly on 64-bit limbs. */
typedef unsigned __int128 ail_u128;
typedef __int128 ail_i128;
ail_i128 __multi3(ail_i128 a, ail_i128 b) {
    uint64_t a_lo = (uint64_t)a, a_hi = (uint64_t)(a >> 64);
    uint64_t b_lo = (uint64_t)b, b_hi = (uint64_t)(b >> 64);
    /* 32-bit limb schoolbook for the low 128 bits */
    uint64_t a0 = (uint32_t)a_lo, a1 = a_lo >> 32;
    uint64_t b0 = (uint32_t)b_lo, b1 = b_lo >> 32;
    uint64_t p0 = a0 * b0;
    uint64_t p1 = a0 * b1 + (p0 >> 32);
    uint64_t p2 = a1 * b0 + (uint32_t)p1;
    uint64_t lo = (p2 << 32) | (uint32_t)p0;
    uint64_t hi = a1 * b1 + (p1 >> 32) + (p2 >> 32) + a_lo * b_hi + a_hi * b_lo;
    return (ail_i128)(((ail_u128)hi << 64) | lo);
}
static ail_u128 ail_udivmod128(ail_u128 a, ail_u128 b, ail_u128* rem) {
    if (b == 0) __builtin_trap();
    ail_u128 q = 0, r = 0;
    for (int i = 127; i >= 0; i--) {
        r = (r << 1) | ((a >> i) & 1);
        if (r >= b) { r -= b; q |= (ail_u128)1 << i; }
    }
    if (rem) *rem = r;
    return q;
}
ail_u128 __udivti3(ail_u128 a, ail_u128 b) { return ail_udivmod128(a, b, NULL); }
ail_u128 __umodti3(ail_u128 a, ail_u128 b) {
    ail_u128 r;
    (void)ail_udivmod128(a, b, &r);
    return r;
}
ail_i128 __divti3(ail_i128 a, ail_i128 b) {
    int neg = (a < 0) != (b < 0);
    ail_u128 ua = a < 0 ? (ail_u128)(-a) : (ail_u128)a;
    ail_u128 ub = b < 0 ? (ail_u128)(-b) : (ail_u128)b;
    ail_u128 q = ail_udivmod128(ua, ub, NULL);
    return neg ? -(ail_i128)q : (ail_i128)q;
}
ail_i128 __modti3(ail_i128 a, ail_i128 b) {
    ail_u128 ua = a < 0 ? (ail_u128)(-a) : (ail_u128)a;
    ail_u128 ub = b < 0 ? (ail_u128)(-b) : (ail_u128)b;
    ail_u128 r;
    (void)ail_udivmod128(ua, ub, &r);
    return a < 0 ? -(ail_i128)r : (ail_i128)r;
}

/* ── Command entry: fetch argv/environ, call main, proc_exit ──────── */
extern int main(int argc, char** argv);
__attribute__((export_name("_start")))
void _start(void) {
    uint32_t argc = 0, argv_buf_size = 0;
    if (wasi_args_sizes_get(&argc, &argv_buf_size) == 0) {
        char** argv = (char**)malloc(sizeof(char*) * (argc + 1));
        char* buf = (char*)malloc(argv_buf_size + 1);
        if (argv && buf && wasi_args_get(argv, buf) == 0) {
            argv[argc] = NULL;
            g_argc = (int)argc;
            g_argv = argv;
        }
    }
    uint32_t env_count = 0, env_buf_size = 0;
    if (wasi_environ_sizes_get(&env_count, &env_buf_size) == 0) {
        char** environ = (char**)malloc(sizeof(char*) * (env_count + 1));
        char* buf = (char*)malloc(env_buf_size + 1);
        if (environ && buf && wasi_environ_get(environ, buf) == 0) {
            environ[env_count] = NULL;
            g_environ = environ;
            g_environ_count = env_count;
        }
    }
    int rc = main(g_argc, g_argv);
    wasi_proc_exit((uint32_t)rc);
}

/* ── Filesystem over host-granted preopen (@fs) ────────────────────
 * Capability model: the host grants zero or more preopened dirs.
 * AIL paths are relative and resolve under the FIRST preopen; the
 * runtime lexically denies absolute paths and any ".." component
 * before any host call, and never requests symlink-follow on the
 * final component, so a symlink inside the sandbox cannot be used
 * to read/write outside it through these builtins. The host's own
 * capability sandbox is the second line of defence. With no preopen
 * every op fails gracefully (empty/false + fs_last_error), matching
 * native error semantics — never a trap. */
typedef struct { const void* buf; uint32_t buf_len; } wasi_ciovec_t;
__attribute__((import_module("wasi_snapshot_preview1"), import_name("fd_prestat_get")))
wasi_errno_t wasi_fd_prestat_get(wasi_fd_t fd, void* buf);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("path_open")))
wasi_errno_t wasi_path_open(wasi_fd_t dirfd, uint32_t dirflags, const char* path,
    uint32_t path_len, uint32_t oflags, uint64_t rights_base,
    uint64_t rights_inheriting, uint32_t fdflags, wasi_fd_t* opened);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("fd_read")))
wasi_errno_t wasi_fd_read(wasi_fd_t fd, const wasi_iovec_t* iovs, uint32_t iovs_len, uint32_t* nread);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("fd_close")))
wasi_errno_t wasi_fd_close(wasi_fd_t fd);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("path_filestat_get")))
wasi_errno_t wasi_path_filestat_get(wasi_fd_t fd, uint32_t flags, const char* path, uint32_t path_len, void* buf);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("path_unlink_file")))
wasi_errno_t wasi_path_unlink_file(wasi_fd_t fd, const char* path, uint32_t path_len);
__attribute__((import_module("wasi_snapshot_preview1"), import_name("fd_readdir")))
wasi_errno_t wasi_fd_readdir(wasi_fd_t fd, void* buf, uint32_t buf_len, uint64_t cookie, uint32_t* bufused);

#define WASI_ERR_NOENT 44
#define WASI_ERR_INVAL 28
#define WASI_ERR_NOTCAPABLE 76
#define WASI_RIGHT_FD_READ (1ull << 1)
#define WASI_RIGHT_FD_WRITE (1ull << 6)
#define WASI_RIGHT_PATH_OPEN (1ull << 13)
#define WASI_RIGHT_FD_READDIR (1ull << 14)
#define WASI_RIGHT_PATH_FILESTAT_GET (1ull << 18)
#define WASI_RIGHT_PATH_UNLINK_FILE (1ull << 26)
#define WASI_O_CREAT 1
#define WASI_O_DIRECTORY 2
#define WASI_O_TRUNC 8

static int64_t g_fs_last_error = 0;
int64_t ail_fs_last_error(void) { return g_fs_last_error; }
static void fs_set_err(wasi_errno_t e) { g_fs_last_error = (int64_t)e; }

/* First preopen fd (3,4,...), or -1 when the host granted none. */
static int64_t fs_preopen_fd(void) {
    static int64_t cached = -2;
    if (cached != -2) return cached;
    cached = -1;
    for (wasi_fd_t fd = 3; fd < 64; fd++) {
        unsigned char prestat[8];
        if (wasi_fd_prestat_get(fd, prestat) == 0 && prestat[0] == 0) { cached = (int64_t)fd; break; }
    }
    return cached;
}
/* Lexical sandbox check: relative, non-empty, no ".." component, no
 * backslash (Windows separator smuggling), no NUL (C string anyway). */
static bool fs_path_ok(const char* path) {
    if (!path || !*path) return false;
    if (path[0] == '/') return false;
    const char* p = path;
    while (*p) {
        const char* start = p;
        while (*p && *p != '/') { if (*p == '\\') return false; p++; }
        size_t n = (size_t)(p - start);
        if (n == 2 && start[0] == '.' && start[1] == '.') return false;
        if (*p == '/') p++;
    }
    return true;
}
/* Resolve "." (preopen root) for list_dir; other paths as-is. */
static bool fs_open(const char* path, uint32_t oflags, uint64_t rights, wasi_fd_t* out) {
    int64_t pre = fs_preopen_fd();
    if (pre < 0) { fs_set_err(WASI_ERR_NOTCAPABLE); return false; }
    if (!fs_path_ok(path)) { fs_set_err(WASI_ERR_INVAL); return false; }
    size_t n = 0; while (path[n]) n++;
    wasi_errno_t e = wasi_path_open((wasi_fd_t)pre, 0, path, (uint32_t)n,
        oflags, rights, rights, 0, out);
    if (e != 0) { fs_set_err(e); return false; }
    fs_set_err(0);
    return true;
}
AilString ail_fs_try_read_string(const char* path) {
    AilString out = ail_string_new("");
    wasi_fd_t fd;
    if (!fs_open(path, 0, WASI_RIGHT_FD_READ, &fd)) return out;
    char chunk[4096];
    for (;;) {
        wasi_iovec_t iov = { chunk, sizeof(chunk) - 1 };
        uint32_t nread = 0;
        wasi_errno_t e = wasi_fd_read(fd, &iov, 1, &nread);
        if (e != 0) { fs_set_err(e); wasi_fd_close(fd); ail_string_clear(&out); return out; }
        if (nread == 0) break;
        chunk[nread] = 0;
        ail_string_push_str(&out, chunk);
    }
    wasi_fd_close(fd);
    fs_set_err(0);
    return out;
}
AilString ail_fs_read_string(const char* path) { return ail_fs_try_read_string(path); }
char* ail_fs_read_to_string(const char* path) {
    AilString s = ail_fs_try_read_string(path);
    const char* c = ail_string_as_str(&s);
    size_t n = 0; while (c[n]) n++;
    char* dup = (char*)malloc(n + 1);
    for (size_t i = 0; i <= n; i++) dup[i] = c[i];
    return dup;
}
bool ail_fs_try_write_string(const char* path, const char* content) {
    if (!content) content = "";
    wasi_fd_t fd;
    if (!fs_open(path, WASI_O_CREAT | WASI_O_TRUNC, WASI_RIGHT_FD_WRITE, &fd)) return false;
    size_t n = 0; while (content[n]) n++;
    size_t off = 0;
    while (off < n) {
        wasi_ciovec_t iov = { content + off, (uint32_t)(n - off) };
        uint32_t written = 0;
        wasi_errno_t e = wasi_fd_write(fd, (const wasi_iovec_t*)&iov, 1, &written);
        if (e != 0 || written == 0) { fs_set_err(e ? e : WASI_ERR_INVAL); wasi_fd_close(fd); return false; }
        off += written;
    }
    wasi_errno_t e = wasi_fd_close(fd);
    if (e != 0) { fs_set_err(e); return false; }
    fs_set_err(0);
    return true;
}
bool ail_fs_write_string(const char* path, const char* content) {
    return ail_fs_try_write_string(path, content);
}
bool ail_fs_exists(const char* path) {
    int64_t pre = fs_preopen_fd();
    if (pre < 0) { fs_set_err(WASI_ERR_NOTCAPABLE); return false; }
    if (!fs_path_ok(path)) { fs_set_err(WASI_ERR_INVAL); return false; }
    unsigned char statbuf[64];
    size_t n = 0; while (path[n]) n++;
    wasi_errno_t e = wasi_path_filestat_get((wasi_fd_t)pre, 0, path, (uint32_t)n, statbuf);
    fs_set_err(e);
    return e == 0;
}
bool ail_fs_try_remove(const char* path) {
    int64_t pre = fs_preopen_fd();
    if (pre < 0) { fs_set_err(WASI_ERR_NOTCAPABLE); return false; }
    if (!fs_path_ok(path)) { fs_set_err(WASI_ERR_INVAL); return false; }
    size_t n = 0; while (path[n]) n++;
    wasi_errno_t e = wasi_path_unlink_file((wasi_fd_t)pre, path, (uint32_t)n);
    fs_set_err(e);
    return e == 0;
}
bool ail_fs_remove(const char* path) { return ail_fs_try_remove(path); }
AilVecStr ail_fs_try_list_dir(const char* path) {
    AilVecStr out = ail_vec_str_new();
    wasi_fd_t fd;
    if (!fs_open(path, WASI_O_DIRECTORY, WASI_RIGHT_FD_READDIR, &fd)) return out;
    static unsigned char buf[8192];
    uint64_t cookie = 0;
    for (;;) {
        uint32_t used = 0;
        wasi_errno_t e = wasi_fd_readdir(fd, buf, sizeof(buf), cookie, &used);
        if (e != 0) { fs_set_err(e); wasi_fd_close(fd); ail_vec_str_clear(&out); return out; }
        if (used == 0) break;
        uint32_t off = 0;
        while (off + 24 <= used) {
            uint64_t next; __builtin_memcpy(&next, buf + off, 8);
            uint32_t namlen; __builtin_memcpy(&namlen, buf + off + 16, 4);
            if (off + 24 + namlen > used) { off = used; break; } /* partial tail: refetch */
            char name[512];
            uint32_t m = namlen < sizeof(name) - 1 ? namlen : sizeof(name) - 1;
            __builtin_memcpy(name, buf + off + 24, m); name[m] = 0;
            if (!(m == 1 && name[0] == '.') && !(m == 2 && name[0] == '.' && name[1] == '.'))
                ail_vec_str_push(&out, name);
            cookie = next;
            off += 24 + namlen;
        }
        if (used < sizeof(buf)) break;
    }
    wasi_fd_close(fd);
    fs_set_err(0);
    return out;
}
AilVecStr ail_fs_list_dir(const char* path) { return ail_fs_try_list_dir(path); }
