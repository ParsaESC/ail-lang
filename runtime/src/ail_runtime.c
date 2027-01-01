#define _POSIX_C_SOURCE 200809L
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include "ail_runtime.h"

#include <time.h>
#include <limits.h>
#include <stdatomic.h>
#include <errno.h>
#include <ctype.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <io.h>
#include <direct.h>
#include <malloc.h>
#else
#include <unistd.h>
#include <fcntl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/select.h>
#include <poll.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
#include <dirent.h>
#include <sys/wait.h>
#endif
#if defined(__x86_64__) || defined(_M_X64)
#include <immintrin.h>
#endif
#ifdef AIL_USE_OPENBLAS
#include <cblas.h>
#endif
#ifdef AIL_USE_FFTW3
#include <fftw3.h>
#endif
#ifdef _OPENMP
#include <omp.h>
#endif

static _Atomic int64_t g_alloc_count = 0;
static _Atomic int64_t g_live_allocs = 0;

/* Outcome of the most recent fs_* / fs_try_* call on this thread:
 * 0 = success, otherwise the OS error code. See ail_fs_last_error. */
#if defined(_MSC_VER)
static __declspec(thread) int64_t g_fs_last_error = 0;
#else
static _Thread_local int64_t g_fs_last_error = 0;
#endif
static void ail_fs_set_error(int64_t code) { g_fs_last_error = code; }
static void ail_fs_set_errno(void) { g_fs_last_error = errno != 0 ? (int64_t)errno : -1; }

static void* ail_aligned_alloc64(size_t bytes) {
    if (bytes > SIZE_MAX - 63U) ail_panic("aligned_alloc64 size overflow");
    atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
    size_t sz = (bytes + 63U) & ~(size_t)63U;
    if (sz == 0) sz = 64;
    void* ptr = NULL;
#ifdef _WIN32
    ptr = _aligned_malloc(sz, 64);
    if (!ptr) ail_panic("aligned_alloc64 OOM");
#else
    if (posix_memalign(&ptr, 64, sz) != 0 || !ptr) ail_panic("aligned_alloc64 OOM");
#endif
    return ptr;
}

static void ail_aligned_free(void* ptr) {
    if (!ptr) return;
    atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
#ifdef _WIN32
    _aligned_free(ptr);
#else
    free(ptr);
#endif
}

int64_t ail_alloc_count(void) { return atomic_load_explicit(&g_alloc_count, memory_order_relaxed); }
void ail_alloc_count_reset(void) { atomic_store_explicit(&g_alloc_count, 0, memory_order_relaxed); }
int64_t ail_alloc_live_count(void) { return atomic_load_explicit(&g_live_allocs, memory_order_relaxed); }
void ail_alloc_live_reset(void) { atomic_store_explicit(&g_live_allocs, 0, memory_order_relaxed); }

/* ── CLI Args ──────────────────────────────────────────────────────── */
static int g_argc = 0;
static char** g_argv = NULL;
void ail_init_args(int argc, char** argv) { g_argc = argc; g_argv = argv; }
int64_t ail_argc(void) { return (int64_t)g_argc; }
const char* ail_argv(int64_t idx) {
    if (idx < 0 || idx >= (int64_t)g_argc || g_argv == NULL) return "";
    return g_argv[idx];
}

/* ── Printing & Assertions ─────────────────────────────────────────── */
void ail_print_str(const char* s) { fputs(s ? s : "", stdout); }
void ail_println_str(const char* s) { puts(s ? s : ""); fflush(stdout); }
void ail_print_i64(int64_t v) { printf("%lld", (long long)v); }
void ail_println_i64(int64_t v) { printf("%lld\n", (long long)v); fflush(stdout); }
void ail_print_f64(double v) { printf("%.6f", v); }
void ail_println_f64(double v) { printf("%.6f\n", v); fflush(stdout); }
void ail_print_bool(bool v) { fputs(v ? "true" : "false", stdout); }
void ail_println_bool(bool v) { puts(v ? "true" : "false"); fflush(stdout); }

void ail_panic(const char* msg) {
    fprintf(stderr, "AIL PANIC: %s\n", msg ? msg : "unknown error");
    exit(1);
}
/* Bounds violations abort with a diagnostic, mirroring the existing
 * ail_ad_check_same_shape / ail_ad_mse abort style. */
#if defined(__GNUC__) || defined(__clang__)
static void __attribute__((noreturn)) ail_index_abort(const char* fn, int64_t idx, int64_t len) {
#else
static void ail_index_abort(const char* fn, int64_t idx, int64_t len) {
#endif
    fprintf(stderr, "AIL runtime error: %s index %lld out of bounds (len %lld)\n",
            fn, (long long)idx, (long long)len);
    abort();
}
void ail_assert(bool cond, const char* msg) {
    if (!cond) { fprintf(stderr, "AIL ASSERTION FAILED: %s\n", msg ? msg : ""); exit(1); }
}
void ail_assert_eq_i64(int64_t a, int64_t b, const char* msg) {
    if (a != b) { fprintf(stderr, "AIL ASSERT_EQ FAILED (%s): %lld != %lld\n", msg ? msg : "", (long long)a, (long long)b); exit(1); }
}
void ail_assert_near_f64(double a, double b, double eps, const char* msg) {
    if (fabs(a - b) > eps) { fprintf(stderr, "AIL ASSERT_NEAR FAILED (%s): %.8f vs %.8f\n", msg ? msg : "", a, b); exit(1); }
}

/* ── Timing & Memory ───────────────────────────────────────────────── */
int64_t ail_now_ns(void) {
#ifdef _WIN32
    LARGE_INTEGER freq, counter;
    if (QueryPerformanceFrequency(&freq) && QueryPerformanceCounter(&counter) && freq.QuadPart > 0) {
        return (int64_t)((double)counter.QuadPart * 1e9 / (double)freq.QuadPart);
    }
    return (int64_t)GetTickCount64() * 1000000LL;
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
#endif
}
double ail_now_ms(void) { return (double)ail_now_ns() / 1e6; }
int64_t ail_peak_rss_kb(void) {
#ifdef _WIN32
    return 0;
#else
    struct rusage ru;
    if (getrusage(RUSAGE_SELF, &ru) != 0) return 0;
#ifdef __APPLE__
    return (int64_t)(ru.ru_maxrss / 1024); /* macOS reports bytes */
#else
    return (int64_t)ru.ru_maxrss; /* Linux reports KiB */
#endif
#endif
}

/* ── Arena & Slab Custom Allocators (Zero GC) ──────────────────────── */
AilArena ail_arena_new(size_t capacity) {
    AilArena a = { (uint8_t*)ail_aligned_alloc64(capacity), capacity, 0 };
    return a;
}
void* ail_arena_alloc(AilArena* arena, size_t size) {
    if (!arena || !arena->base) ail_panic("arena_alloc on invalid arena");
    if (size > SIZE_MAX - 7U) ail_panic("arena_alloc size overflow");
    size_t aligned = (size + 7U) & ~(size_t)7U;
    if (arena->offset > arena->capacity || aligned > arena->capacity - arena->offset) {
        ail_panic("arena capacity exceeded");
    }
    void* ptr = arena->base + arena->offset;
    arena->offset += aligned;
    return ptr;
}
void ail_arena_reset(AilArena* arena) { if (arena) arena->offset = 0; }
void ail_arena_free(AilArena* arena) { if (!arena) return; ail_aligned_free(arena->base); arena->base = NULL; arena->capacity = arena->offset = 0; }

AilSlab ail_slab_new(size_t obj_size, size_t count) {
    if (obj_size > SIZE_MAX - 7U) ail_panic("slab obj_size overflow");
    size_t stride = obj_size < sizeof(void*) ? sizeof(void*) : ((obj_size + 7U) & ~(size_t)7U);
    if (count > 0 && stride > SIZE_MAX / count) ail_panic("slab size overflow");
    uint8_t* base = (uint8_t*)ail_aligned_alloc64(stride * count);
    void* head = NULL;
    for (size_t i = count; i > 0; i--) {
        void* slot = base + (i - 1) * stride;
        *(void**)slot = head;
        head = slot;
    }
    AilSlab s = { base, stride, count, 0, head };
    return s;
}
void* ail_slab_alloc(AilSlab* slab) {
    if (!slab || !slab->free_list) ail_panic("slab exhausted");
    void* obj = slab->free_list;
    slab->free_list = *(void**)obj;
    slab->used++;
    return obj;
}
void ail_slab_free_obj(AilSlab* slab, void* ptr) {
    if (!slab || !ptr) return;
    if (!slab->base || slab->obj_size == 0 || (uint8_t*)ptr < slab->base) {
        ail_panic("slab_free_obj invalid pointer");
    }
    size_t offset = (size_t)((uint8_t*)ptr - slab->base);
    if (offset % slab->obj_size != 0 || offset / slab->obj_size >= slab->capacity) {
        ail_panic("slab_free_obj invalid pointer");
    }
    *(void**)ptr = slab->free_list;
    slab->free_list = ptr;
    if (slab->used > 0) slab->used--;
}
void ail_slab_destroy(AilSlab* slab) { if (!slab) return; ail_aligned_free(slab->base); slab->base = NULL; slab->free_list = NULL; }

/* ── VecI64 / VecF64 ───────────────────────────────────────────────── */
AilVecI64 ail_vec_i64_new(void) { AilVecI64 v = { NULL, 0, 0 }; return v; }
void ail_vec_i64_push(AilVecI64* v, int64_t val) {
    if (v->len >= v->cap) {
        bool first_alloc = (v->data == NULL);
        if (v->cap < 0 || v->cap > INT64_MAX / 2 || (size_t)v->cap > (SIZE_MAX / sizeof(int64_t)) / 2) {
            ail_panic("vec_i64 capacity overflow");
        }
        int64_t ncap = v->cap == 0 ? 16 : v->cap * 2;
        v->data = (int64_t*)realloc(v->data, (size_t)ncap * sizeof(int64_t));
        if (first_alloc && v->data) {
            atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
            atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
        }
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
void ail_vec_i64_free(AilVecI64* v) { if (!v) return; if (v->data) { atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed); free(v->data); } v->data = NULL; v->len = v->cap = 0; }
AilVecI64 ail_vec_i64_clone(const AilVecI64* v) {
    AilVecI64 out = ail_vec_i64_new();
    if (!v) return out;
    for (int64_t i = 0; i < v->len; i++) ail_vec_i64_push(&out, v->data[i]);
    return out;
}

AilVecF64 ail_vec_f64_new(void) { AilVecF64 v = { NULL, 0, 0 }; return v; }
void ail_vec_f64_push(AilVecF64* v, double val) {
    if (v->len >= v->cap) {
        bool first_alloc = (v->data == NULL);
        if (v->cap < 0 || v->cap > INT64_MAX / 2 || (size_t)v->cap > (SIZE_MAX / sizeof(double)) / 2) {
            ail_panic("vec_f64 capacity overflow");
        }
        int64_t ncap = v->cap == 0 ? 16 : v->cap * 2;
        v->data = (double*)realloc(v->data, (size_t)ncap * sizeof(double));
        if (first_alloc && v->data) {
            atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
            atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
        }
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
void ail_vec_f64_free(AilVecF64* v) { if (!v) return; if (v->data) { atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed); free(v->data); } v->data = NULL; v->len = v->cap = 0; }
AilVecF64 ail_vec_f64_clone(const AilVecF64* v) {
    AilVecF64 out = ail_vec_f64_new();
    if (!v) return out;
    for (int64_t i = 0; i < v->len; i++) ail_vec_f64_push(&out, v->data[i]);
    return out;
}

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
char* ail_fs_read_to_string(const char* path) {
    if (!path || !*path) { ail_fs_set_error(EINVAL); return strdup(""); }
    FILE* f = fopen(path, "rb");
    if (!f) { ail_fs_set_errno(); return strdup(""); }
    if (fseek(f, 0, SEEK_END) != 0) { ail_fs_set_errno(); fclose(f); return strdup(""); }
    long sz = ftell(f);
    if (sz < 0 || fseek(f, 0, SEEK_SET) != 0) { ail_fs_set_errno(); fclose(f); return strdup(""); }
    char* buf = (char*)malloc((size_t)sz + 1);
    if (!buf) { ail_fs_set_error(ENOMEM); fclose(f); return strdup(""); }
    size_t n = (sz > 0) ? fread(buf, 1, (size_t)sz, f) : 0;
    if (ferror(f)) { ail_fs_set_errno(); free(buf); fclose(f); return strdup(""); }
    buf[n] = '\0';
    fclose(f);
    ail_fs_set_error(0);
    return buf;
}
bool ail_fs_try_write_string(const char* path, const char* content) {
    if (!path || !*path) { ail_fs_set_error(EINVAL); return false; }
    FILE* f = fopen(path, "wb");
    if (!f) { ail_fs_set_errno(); return false; }
    size_t len = content ? strlen(content) : 0;
    bool ok = (len == 0) ? true : (fwrite(content, 1, len, f) == len);
    if (!ok) ail_fs_set_errno();
    /* fclose flushes: a failure here (full disk, NFS) means the bytes
     * may not have landed, so it is part of the result. */
    if (fclose(f) != 0 && ok) { ail_fs_set_errno(); ok = false; }
    if (ok) ail_fs_set_error(0);
    return ok;
}
bool ail_fs_write_string(const char* path, const char* content) {
    return ail_fs_try_write_string(path, content);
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

/* ── Synchronization, Threads, Lock-Free Channels & Map-Reduce ─────── */
AilMutexI64* ail_mutex_i64_new(int64_t initial) {
    AilMutexI64* m = (AilMutexI64*)malloc(sizeof(AilMutexI64));
    if (!m) ail_panic("mutex_i64 OOM");
    atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
    if (pthread_mutex_init(&m->mu, NULL) != 0) { free(m); ail_panic("mutex_i64 init failed"); }
    m->value = initial;
    return m;
}
int64_t ail_mutex_i64_get(AilMutexI64* m) {
    pthread_mutex_lock(&m->mu);
    int64_t v = m->value;
    pthread_mutex_unlock(&m->mu);
    return v;
}
void ail_mutex_i64_add(AilMutexI64* m, int64_t delta) {
    pthread_mutex_lock(&m->mu);
    m->value += delta;
    pthread_mutex_unlock(&m->mu);
}
void ail_mutex_i64_free(AilMutexI64* m) { if (!m) return; atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed); pthread_mutex_destroy(&m->mu); free(m); }

pthread_t ail_thread_spawn(AilThreadFn fn, void* arg) {
    pthread_t tid;
    if (pthread_create(&tid, NULL, fn, arg) != 0) ail_panic("pthread_create failed");
    return tid;
}
void ail_thread_join(pthread_t tid) { pthread_join(tid, NULL); }

/* Dynamic heap-backed structured concurrency task group */
AilTaskGroup ail_task_group_new(void) {
    AilTaskGroup tg = { NULL, 0, 0 };
    return tg;
}
void ail_task_group_spawn(AilTaskGroup* tg, AilThreadFn fn, void* arg) {
    if (!tg) { pthread_t tid = ail_thread_spawn(fn, arg); ail_thread_join(tid); return; }
    if (tg->len >= tg->cap) {
        int64_t ncap = tg->cap == 0 ? 16 : tg->cap * 2;
        pthread_t* nbuf = (pthread_t*)realloc(tg->threads, (size_t)ncap * sizeof(pthread_t));
        if (!nbuf) ail_panic("task_group OOM");
        tg->threads = nbuf;
        tg->cap = ncap;
    }
    pthread_t tid;
    if (pthread_create(&tid, NULL, fn, arg) != 0) {
        /* If OS thread limit hit, join existing tasks and retry once, else run inline */
        for (int64_t i = 0; i < tg->len; i++) pthread_join(tg->threads[i], NULL);
        tg->len = 0;
        if (pthread_create(&tid, NULL, fn, arg) != 0) {
            fn(arg);
            return;
        }
    }
    tg->threads[tg->len++] = tid;
}
void ail_task_group_join_all(AilTaskGroup* tg) {
    if (!tg) return;
    for (int64_t i = 0; i < tg->len; i++) pthread_join(tg->threads[i], NULL);
    free(tg->threads);
    tg->threads = NULL;
    tg->len = 0;
    tg->cap = 0;
}

/* Thread-safe bounded MPSC Channel<i64> */
AilChannelI64* ail_channel_i64_new(int64_t capacity) {
    if (capacity <= 0) capacity = 64;
    AilChannelI64* ch = (AilChannelI64*)calloc(1, sizeof(AilChannelI64));
    if (!ch) ail_panic("channel OOM");
    ch->buf = (int64_t*)calloc((size_t)capacity, sizeof(int64_t));
    if (!ch->buf) { free(ch); ail_panic("channel buf OOM"); }
    ch->cap = capacity;
    pthread_mutex_init(&ch->mu, NULL);
    pthread_cond_init(&ch->not_empty, NULL);
    pthread_cond_init(&ch->not_full, NULL);
    atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
    return ch;
}
bool ail_channel_i64_send(AilChannelI64* ch, int64_t val) {
    if (!ch) return false;
    pthread_mutex_lock(&ch->mu);
    while (ch->count >= ch->cap && !ch->closed) {
        pthread_cond_wait(&ch->not_full, &ch->mu);
    }
    if (ch->closed) {
        pthread_mutex_unlock(&ch->mu);
        return false;
    }
    ch->buf[ch->tail] = val;
    ch->tail = (ch->tail + 1) % ch->cap;
    ch->count++;
    pthread_cond_signal(&ch->not_empty);
    pthread_mutex_unlock(&ch->mu);
    return true;
}
int64_t ail_channel_i64_recv(AilChannelI64* ch) {
    if (!ch) return 0;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == 0 && !ch->closed) {
        pthread_cond_wait(&ch->not_empty, &ch->mu);
    }
    int64_t val = 0;
    if (ch->count > 0) {
        val = ch->buf[ch->head];
        ch->head = (ch->head + 1) % ch->cap;
        ch->count--;
        pthread_cond_signal(&ch->not_full);
    }
    pthread_mutex_unlock(&ch->mu);
    return val;
}
bool ail_channel_i64_try_recv(AilChannelI64* ch, int64_t* out_val) {
    if (!ch) return false;
    pthread_mutex_lock(&ch->mu);
    bool ok = false;
    if (ch->count > 0) {
        if (out_val) *out_val = ch->buf[ch->head];
        ch->head = (ch->head + 1) % ch->cap;
        ch->count--;
        pthread_cond_signal(&ch->not_full);
        ok = true;
    }
    pthread_mutex_unlock(&ch->mu);
    return ok;
}
void ail_channel_i64_close(AilChannelI64* ch) {
    if (!ch) return;
    pthread_mutex_lock(&ch->mu);
    ch->closed = true;
    pthread_cond_broadcast(&ch->not_empty);
    pthread_cond_broadcast(&ch->not_full);
    pthread_mutex_unlock(&ch->mu);
}
void ail_channel_i64_free(AilChannelI64* ch) {
    if (!ch) return;
    atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
    pthread_mutex_destroy(&ch->mu);
    pthread_cond_destroy(&ch->not_empty);
    pthread_cond_destroy(&ch->not_full);
    free(ch->buf);
    free(ch);
}

/* Lock-free SPSC ring buffer channel (10M ops benchmark) */
#define AIL_RING_CAP 65536
typedef struct {
    int64_t buf[AIL_RING_CAP];
    _Atomic uint64_t head __attribute__((aligned(64)));
    _Atomic uint64_t tail __attribute__((aligned(64)));
    int64_t n_ops;
    int64_t sum;
} AilSpscBench;

static inline void ail_cpu_pause(void) {
#if defined(__x86_64__) || defined(_M_X64)
    _mm_pause();
#elif defined(__aarch64__) || defined(_M_ARM64)
    __asm__ __volatile__("yield");
#endif
}

static void* spsc_consumer(void* raw) {
    AilSpscBench* q = (AilSpscBench*)raw;
    int64_t acc = 0;
    for (int64_t i = 0; i < q->n_ops; i++) {
        uint64_t t = atomic_load_explicit(&q->tail, memory_order_relaxed);
        while (t == atomic_load_explicit(&q->head, memory_order_acquire)) {
            ail_cpu_pause();
        }
        acc += q->buf[t & (AIL_RING_CAP - 1)];
        atomic_store_explicit(&q->tail, t + 1, memory_order_release);
    }
    q->sum = acc;
    return NULL;
}

int64_t ail_bench_channel_ops(int64_t n_ops) {
    AilSpscBench* q = (AilSpscBench*)ail_aligned_alloc64(sizeof(AilSpscBench));
    atomic_store(&q->head, 0);
    atomic_store(&q->tail, 0);
    q->n_ops = n_ops;
    q->sum = 0;
    pthread_t cons = ail_thread_spawn(spsc_consumer, q);
    for (int64_t i = 0; i < n_ops; i++) {
        uint64_t h = atomic_load_explicit(&q->head, memory_order_relaxed);
        while ((h - atomic_load_explicit(&q->tail, memory_order_acquire)) >= AIL_RING_CAP) {
            ail_cpu_pause();
        }
        q->buf[h & (AIL_RING_CAP - 1)] = i;
        atomic_store_explicit(&q->head, h + 1, memory_order_release);
    }
    ail_thread_join(cons);
    int64_t res = q->sum;
    ail_aligned_free(q);
    return res;
}

int64_t ail_bench_actor_msgs(int64_t n_msgs) {
    return ail_bench_channel_ops(n_msgs);
}

#if defined(__GNUC__) && !defined(__clang__)
__attribute__((optimize("O3,fast-math")))
#endif
double ail_parallel_map_reduce_f64(int64_t n) {
    double sum = 0.0;
    #pragma omp parallel for simd reduction(+:sum) schedule(static)
    for (int64_t i = 0; i < n; i++) {
        double x = (double)(i & 1023) * 0.001;
        sum += x * x + 1.0;
    }
    return sum;
}

/* ── Portable poll() HTTP/1.1 Server (POSIX; -1 on Windows) ──────── */
#ifdef _WIN32
int64_t ail_http_serve(int64_t port, int64_t max_requests, AilHttpHandler handler) {
    (void)port; (void)max_requests; (void)handler;
    return -1;
}
#else
static void set_nonblocking(int fd) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) fcntl(fd, F_SETFL, flags | O_NONBLOCK);
}

/* Send the full buffer on a nonblocking socket: loop over partial sends,
 * wait for writability on EAGAIN, retry on EINTR. */
static bool ail_http_send_all(int fd, const char* buf, size_t len) {
#ifdef MSG_NOSIGNAL
    const int flags = MSG_NOSIGNAL;
#else
    const int flags = 0;
#endif
    size_t sent = 0;
    while (sent < len) {
        ssize_t n = send(fd, buf + sent, len - sent, flags);
        if (n > 0) { sent += (size_t)n; continue; }
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            struct pollfd pfd = { fd, POLLOUT, 0 };
            int pr = poll(&pfd, 1, 5000);
            if (pr > 0 && (pfd.revents & POLLOUT)) continue;
            if (pr < 0 && errno == EINTR) continue;
            return false;
        }
        return false;
    }
    return true;
}

int64_t ail_http_serve(int64_t port, int64_t max_requests, AilHttpHandler handler) {
    int srv = socket(AF_INET, SOCK_STREAM, 0);
    if (srv < 0) return -1;
    int opt = 1;
    setsockopt(srv, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));
    setsockopt(srv, IPPROTO_TCP, TCP_NODELAY, &opt, sizeof(opt));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons((uint16_t)port);
    if (bind(srv, (struct sockaddr*)&addr, sizeof(addr)) < 0) { close(srv); return -2; }
    if (listen(srv, 1024) < 0) { close(srv); return -3; }
    set_nonblocking(srv);

    /* Static pre-allocated buffers: ZERO heap allocations per HTTP request! */
    static char req_buf[4096];
    static char resp_buf[8192];
    struct pollfd fds[129];
    int nfds_tracked = 1;
    fds[0].fd = srv;
    fds[0].events = POLLIN;
    fds[0].revents = 0;
    int64_t served = 0;

    while (max_requests <= 0 || served < max_requests) {
        int ready = poll(fds, (nfds_t)nfds_tracked, 5000);
        if (ready < 0) { if (errno == EINTR) continue; break; }
        if (ready == 0) break;
        for (int i = 0; i < nfds_tracked; i++) {
            if (!(fds[i].revents & (POLLIN | POLLHUP | POLLERR))) continue;
            int fd = fds[i].fd;
            if (fd == srv) {
                while (1) {
                    int cli = accept(srv, NULL, NULL);
                    if (cli < 0) break;
                    setsockopt(cli, IPPROTO_TCP, TCP_NODELAY, &opt, sizeof(opt));
                    set_nonblocking(cli);
                    if (nfds_tracked < 129) {
                        fds[nfds_tracked].fd = cli;
                        fds[nfds_tracked].events = POLLIN;
                        fds[nfds_tracked].revents = 0;
                        nfds_tracked++;
                    } else {
                        close(cli);
                    }
                }
            } else {
                ssize_t n = recv(fd, req_buf, sizeof(req_buf) - 1, 0);
                if (n > 0) {
                    req_buf[n] = '\0';
                    char method[16] = "GET";
                    char path[256] = "/";
                    sscanf(req_buf, "%15s %255s", method, path);
                    const char* body = handler ? handler(method, path) : "OK";
                    if (!body) body = "";
                    size_t body_len = strlen(body);
                    /* Header only in resp_buf; body is sent separately in
                     * full, so bodies larger than resp_buf are neither
                     * truncated nor read out of bounds (snprintf returns
                     * the would-be length, not bytes written). */
                    int rlen = snprintf(
                        resp_buf, sizeof(resp_buf),
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n",
                        body_len);
                    if (rlen > 0 && (size_t)rlen < sizeof(resp_buf)) {
                        if (ail_http_send_all(fd, resp_buf, (size_t)rlen)) {
                            (void)ail_http_send_all(fd, body, body_len);
                        }
                    }
                    served++;
                }
                close(fd);
                fds[i] = fds[nfds_tracked - 1];
                nfds_tracked--;
                i--;
                if (max_requests > 0 && served >= max_requests) break;
            }
        }
    }
    for (int i = 1; i < nfds_tracked; i++) close(fds[i].fd);
    close(srv);
    return served;
}

#endif

/* ── Fast JSON Scanner & Cooley-Tukey Radix-2 FFT ──────────────────── */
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

double ail_fft_1d_bench(int64_t n) {
    /* Radix-2 FFT requires a positive power of two; anything else would
     * index out of bounds in the bit-reversal / butterfly loops. */
    if (n <= 0 || (n & (n - 1)) != 0 || (uint64_t)n > (uint64_t)(SIZE_MAX / sizeof(double))) return 0.0;
#ifdef AIL_USE_FFTW3
    if (n > INT_MAX) return 0.0; /* fftw_plan_dft_1d takes int */
    fftw_complex* in = (fftw_complex*)fftw_malloc(sizeof(fftw_complex) * (size_t)n);
    fftw_complex* out_c = (fftw_complex*)fftw_malloc(sizeof(fftw_complex) * (size_t)n);
    #pragma omp parallel for schedule(static)
    for (int64_t i = 0; i < n; i++) {
        ((double*)in)[2 * i] = sin((double)i * 0.01);
        ((double*)in)[2 * i + 1] = 0.0;
    }
    fftw_init_threads();
    fftw_plan_with_nthreads(2);
    fftw_plan p = fftw_plan_dft_1d((int)n, in, out_c, FFTW_FORWARD, FFTW_ESTIMATE);
    fftw_execute(p);
    double r0 = ((double*)out_c)[0] + ((double*)out_c)[2 * (n / 2)];
    fftw_destroy_plan(p);
    fftw_free(in);
    fftw_free(out_c);
    return r0;
#else
    double* re = (double*)ail_aligned_alloc64((size_t)n * sizeof(double));
    double* im = (double*)ail_aligned_alloc64((size_t)n * sizeof(double));
    for (int64_t i = 0; i < n; i++) {
        re[i] = sin((double)i * 0.01);
        im[i] = 0.0;
    }
    /* Bit-reversal permutation */
    for (int64_t i = 1, j = 0; i < n; i++) {
        int64_t bit = n >> 1;
        for (; j & bit; bit >>= 1) j ^= bit;
        j ^= bit;
        if (i < j) {
            double tr = re[i]; re[i] = re[j]; re[j] = tr;
            double ti = im[i]; im[i] = im[j]; im[j] = ti;
        }
    }
    /* Iterative Cooley-Tukey */
    for (int64_t len = 2; len <= n; len <<= 1) {
        double ang = -2.0 * 3.14159265358979323846 / (double)len;
        double wlen_r = cos(ang), wlen_i = sin(ang);
        int64_t half = len >> 1;
        #pragma omp parallel for schedule(static) if(len >= 4096)
        for (int64_t i = 0; i < n; i += len) {
            double wr = 1.0, wi = 0.0;
            for (int64_t j = 0; j < half; j++) {
                double ur = re[i + j], ui = im[i + j];
                double vr = re[i + j + half] * wr - im[i + j + half] * wi;
                double vi = re[i + j + half] * wi + im[i + j + half] * wr;
                re[i + j] = ur + vr; im[i + j] = ui + vi;
                re[i + j + half] = ur - vr; im[i + j + half] = ui - vi;
                double nwr = wr * wlen_r - wi * wlen_i;
                wi = wr * wlen_i + wi * wlen_r;
                wr = nwr;
            }
        }
    }
    double out = re[0] + re[n / 2];
    ail_aligned_free(re); ail_aligned_free(im);
    return out;
#endif
}

/* ── AVX-512F + FMA + Cache-Tiled + OpenMP Tensors (f64 & f32) ─────── */
static uint64_t splitmix64(uint64_t* state) {
    uint64_t z = (*state += 0x9e3779b97f4a7c15ULL);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;
    return z ^ (z >> 31);
}

static int64_t ail_tensor_checked_size(int64_t rows, int64_t cols) {
    if (rows < 0 || cols < 0) ail_panic("tensor negative dimension");
    if (rows > 0 && cols > 0) {
        if (rows > INT64_MAX / cols || (size_t)rows > (SIZE_MAX / sizeof(double)) / (size_t)cols) {
            ail_panic("tensor size overflow");
        }
    }
    return rows * cols;
}
AilTensor ail_tensor_zeros(int64_t rows, int64_t cols) {
    int64_t sz = ail_tensor_checked_size(rows, cols);
    AilTensor t = { NULL, rows, cols, sz };
    size_t bytes = (size_t)(t.size > 0 ? t.size : 1) * sizeof(double);
    t.data = (double*)ail_aligned_alloc64(bytes);
    memset(t.data, 0, bytes);
    return t;
}
AilTensor ail_tensor_ones(int64_t rows, int64_t cols) { return ail_tensor_fill(rows, cols, 1.0); }
AilTensor ail_tensor_fill(int64_t rows, int64_t cols, double val) {
    int64_t sz = ail_tensor_checked_size(rows, cols);
    AilTensor t = { NULL, rows, cols, sz };
    t.data = (double*)ail_aligned_alloc64((size_t)(t.size > 0 ? t.size : 1) * sizeof(double));
    for (int64_t i = 0; i < t.size; i++) t.data[i] = val;
    return t;
}
AilTensor ail_tensor_randn(int64_t rows, int64_t cols, uint64_t seed) {
    AilTensor t = ail_tensor_zeros(rows, cols);
    uint64_t st = seed ? seed : 42ULL;
    for (int64_t i = 0; i < t.size; i += 2) {
        double u1 = ((double)(splitmix64(&st) >> 11) + 1.0) / 9007199254740993.0;
        double u2 = ((double)(splitmix64(&st) >> 11) + 1.0) / 9007199254740993.0;
        double r = sqrt(-2.0 * log(u1));
        double theta = 6.28318530717958647692 * u2;
        t.data[i] = r * cos(theta) * 0.5;
        if (i + 1 < t.size) t.data[i + 1] = r * sin(theta) * 0.5;
    }
    return t;
}
AilTensor ail_tensor_from_array(int64_t rows, int64_t cols, const double* vals) {
    AilTensor t = ail_tensor_zeros(rows, cols);
    if (vals && t.size > 0) memcpy(t.data, vals, (size_t)t.size * sizeof(double));
    return t;
}
AilTensor ail_tensor_clone(const AilTensor* t) { return ail_tensor_from_array(t->rows, t->cols, t->data); }
void ail_tensor_free(AilTensor* t) { if (!t) return; ail_aligned_free(t->data); t->data = NULL; t->rows = t->cols = t->size = 0; }
static int64_t ail_tensor_checked_index(const AilTensor* t, int64_t r, int64_t c, const char* fn) {
    if (!t || !t->data || r < 0 || c < 0 || r >= t->rows || c >= t->cols ||
        r > (INT64_MAX - c) / t->cols || r * t->cols + c >= t->size) {
        fprintf(stderr, "AIL runtime error: %s index (%lld,%lld) out of bounds for tensor %lldx%lld\n",
                fn, (long long)r, (long long)c,
                (long long)(t ? t->rows : 0), (long long)(t ? t->cols : 0));
        abort();
    }
    return r * t->cols + c;
}
double ail_tensor_get(const AilTensor* t, int64_t r, int64_t c) {
    return t->data[ail_tensor_checked_index(t, r, c, "ail_tensor_get")];
}
void ail_tensor_set(AilTensor* t, int64_t r, int64_t c, double val) {
    t->data[ail_tensor_checked_index(t, r, c, "ail_tensor_set")] = val;
}

AilTensor ail_tensor_add(const AilTensor* a, const AilTensor* b) {
    if (!a || !b || a->rows != b->rows || a->cols != b->cols || a->size != b->size) ail_panic("tensor_add shape mismatch");
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    const double* restrict ad = a->data; const double* restrict bd = b->data; double* restrict od = out.data;
    int64_t n = a->size;
    #pragma omp parallel for schedule(static) if(n >= 65536)
    for (int64_t i = 0; i < n; i++) od[i] = ad[i] + bd[i];
    return out;
}
AilTensor ail_tensor_sub(const AilTensor* a, const AilTensor* b) {
    if (!a || !b || a->rows != b->rows || a->cols != b->cols || a->size != b->size) ail_panic("tensor_sub shape mismatch");
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    const double* restrict ad = a->data; const double* restrict bd = b->data; double* restrict od = out.data;
    int64_t n = a->size;
    #pragma omp parallel for schedule(static) if(n >= 65536)
    for (int64_t i = 0; i < n; i++) od[i] = ad[i] - bd[i];
    return out;
}
AilTensor ail_tensor_mul(const AilTensor* a, const AilTensor* b) {
    if (!a || !b || a->rows != b->rows || a->cols != b->cols || a->size != b->size) ail_panic("tensor_mul shape mismatch");
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    const double* restrict ad = a->data; const double* restrict bd = b->data; double* restrict od = out.data;
    int64_t n = a->size;
    #pragma omp parallel for schedule(static) if(n >= 65536)
    for (int64_t i = 0; i < n; i++) od[i] = ad[i] * bd[i];
    return out;
}

/* Fused single-pass kernel: out[i] = max(0, a[i]*b[i] + c[i]) (emitted by MIR TensorFusionPass!) */
AilTensor ail_tensor_fma(const AilTensor* a, const AilTensor* b, const AilTensor* c) {
    if (!a || !b || !c || a->size != b->size || a->size != c->size) ail_panic("tensor_fma shape mismatch");
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    const double* restrict ad = a->data; const double* restrict bd = b->data;
    const double* restrict cd = c->data; double* restrict od = out.data;
    int64_t n = a->size;
    #pragma omp parallel for schedule(static) if(n >= 65536)
    for (int64_t i = 0; i < n; i++) {
        od[i] = ad[i] * bd[i] + cd[i];
    }
    return out;
}

AilTensor ail_tensor_fma_relu(const AilTensor* a, const AilTensor* b, const AilTensor* c) {
    if (!a || !b || !c || a->size != b->size || a->size != c->size) ail_panic("tensor_fma_relu shape mismatch");
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    const double* restrict ad = a->data; const double* restrict bd = b->data;
    const double* restrict cd = c->data; double* restrict od = out.data;
    int64_t n = a->size;
    #pragma omp parallel for schedule(static) if(n >= 65536)
    for (int64_t i = 0; i < n; i++) {
        double v = ad[i] * bd[i] + cd[i];
        od[i] = v > 0.0 ? v : 0.0;
    }
    return out;
}

/* Cache-tiled AVX-512F FMA + OpenMP f64 GEMM */
AilTensor ail_tensor_matmul(const AilTensor* a, const AilTensor* b) {
    if (!a || !b || a->cols != b->rows) ail_panic("tensor_matmul shape mismatch");
    int64_t M = a->rows, K = a->cols, N = b->cols;
    AilTensor out = ail_tensor_zeros(M, N);
    const double* restrict ad = a->data;
    const double* restrict bd = b->data;
    double* restrict od = out.data;

#ifdef AIL_USE_OPENBLAS
    if (M >= 512 && N >= 512 && K >= 512) {
        cblas_dgemm(CblasRowMajor, CblasNoTrans, CblasNoTrans,
                    (int)M, (int)N, (int)K,
                    1.0, ad, (int)K, bd, (int)N,
                    0.0, od, (int)N);
        return out;
    }
#endif
    if (M * K * N < 32768) {
        for (int64_t i = 0; i < M; i++) {
            for (int64_t k = 0; k < K; k++) {
                double aik = ad[i * K + k];
                double* restrict oi = &od[i * N];
                const double* restrict bk = &bd[k * N];
                for (int64_t j = 0; j < N; j++) oi[j] += aik * bk[j];
            }
        }
        return out;
    }

    const int64_t BM = 64, BK = 64, BN = 64;
    #pragma omp parallel for collapse(2) schedule(static)
    for (int64_t ii = 0; ii < M; ii += BM) {
        for (int64_t jj = 0; jj < N; jj += BN) {
            int64_t imax = (ii + BM < M) ? (ii + BM) : M;
            int64_t jmax = (jj + BN < N) ? (jj + BN) : N;
            for (int64_t kk = 0; kk < K; kk += BK) {
                int64_t kmax = (kk + BK < K) ? (kk + BK) : K;
                for (int64_t i = ii; i < imax; i++) {
                    double* restrict oi = &od[i * N];
                    for (int64_t k = kk; k < kmax; k++) {
                        double aik = ad[i * K + k];
                        const double* restrict bk = &bd[k * N];
                        int64_t j = jj;
                        #if defined(__AVX512F__)
                        __m512d va = _mm512_set1_pd(aik);
                        for (; j + 8 <= jmax; j += 8) {
                            __m512d vc = _mm512_loadu_pd(&oi[j]);
                            __m512d vb = _mm512_loadu_pd(&bk[j]);
                            _mm512_storeu_pd(&oi[j], _mm512_fmadd_pd(va, vb, vc));
                        }
                        #endif
                        for (; j < jmax; j++) oi[j] += aik * bk[j];
                    }
                }
            }
        }
    }
    return out;
}

static int64_t ail_tensor_f32_checked_size(int64_t rows, int64_t cols) {
    if (rows < 0 || cols < 0) ail_panic("tensor_f32 negative dimension");
    if (rows > 0 && cols > 0) {
        if (rows > INT64_MAX / cols || (size_t)rows > (SIZE_MAX / sizeof(float)) / (size_t)cols) {
            ail_panic("tensor_f32 size overflow");
        }
    }
    return rows * cols;
}

AilTensorF32 ail_tensor_f32_randn(int64_t rows, int64_t cols, uint64_t seed) {
    int64_t sz = ail_tensor_f32_checked_size(rows, cols);
    AilTensorF32 t = { NULL, rows, cols, sz };
    t.data = (float*)ail_aligned_alloc64((size_t)(t.size > 0 ? t.size : 1) * sizeof(float));
    uint64_t st = seed ? seed : 42ULL;
    for (int64_t i = 0; i < t.size; i++) {
        t.data[i] = (float)((double)(splitmix64(&st) >> 11) / 9007199254740992.0 - 0.5);
    }
    return t;
}

/* Cache-tiled AVX-512F FMA + OpenMP f32 GEMM (16 floats/vector!) */
AilTensorF32 ail_tensor_f32_matmul(const AilTensorF32* a, const AilTensorF32* b) {
    if (!a || !b || a->cols != b->rows) ail_panic("tensor_f32_matmul shape mismatch");
    int64_t M = a->rows, K = a->cols, N = b->cols;
    int64_t sz = ail_tensor_f32_checked_size(M, N);
    AilTensorF32 out = { NULL, M, N, sz };
    size_t bytes = (size_t)(out.size > 0 ? out.size : 1) * sizeof(float);
    out.data = (float*)ail_aligned_alloc64(bytes);
    memset(out.data, 0, bytes);

    const float* restrict ad = a->data;
    const float* restrict bd = b->data;
    float* restrict od = out.data;
#ifdef AIL_USE_OPENBLAS
    if (M >= 512 && N >= 512 && K >= 512) {
        cblas_sgemm(CblasRowMajor, CblasNoTrans, CblasNoTrans,
                    (int)M, (int)N, (int)K,
                    1.0f, ad, (int)K, bd, (int)N,
                    0.0f, od, (int)N);
        return out;
    }
#endif

    const int64_t BM = 64, BK = 64, BN = 64;
    #pragma omp parallel for collapse(2) schedule(static)
    for (int64_t ii = 0; ii < M; ii += BM) {
        for (int64_t jj = 0; jj < N; jj += BN) {
            int64_t imax = (ii + BM < M) ? (ii + BM) : M;
            int64_t jmax = (jj + BN < N) ? (jj + BN) : N;
            for (int64_t kk = 0; kk < K; kk += BK) {
                int64_t kmax = (kk + BK < K) ? (kk + BK) : K;
                for (int64_t i = ii; i < imax; i++) {
                    float* restrict oi = &od[i * N];
                    for (int64_t k = kk; k < kmax; k++) {
                        float aik = ad[i * K + k];
                        const float* restrict bk = &bd[k * N];
                        int64_t j = jj;
                        #if defined(__AVX512F__)
                        __m512 va = _mm512_set1_ps(aik);
                        for (; j + 16 <= jmax; j += 16) {
                            __m512 vc = _mm512_loadu_ps(&oi[j]);
                            __m512 vb = _mm512_loadu_ps(&bk[j]);
                            _mm512_storeu_ps(&oi[j], _mm512_fmadd_ps(va, vb, vc));
                        }
                        #endif
                        for (; j < jmax; j++) oi[j] += aik * bk[j];
                    }
                }
            }
        }
    }
    return out;
}

double ail_tensor_f32_sum(const AilTensorF32* a) {
    double s = 0.0;
    for (int64_t i = 0; i < a->size; i++) s += (double)a->data[i];
    return s;
}
void ail_tensor_f32_free(AilTensorF32* t) { if (!t) return; ail_aligned_free(t->data); t->data = NULL; t->rows = t->cols = t->size = 0; }

/* 100M Elementwise FMA kernel with AVX-512 + OpenMP */
double ail_elementwise_fma_bench_f32(int64_t n) {
    float* a = (float*)ail_aligned_alloc64((size_t)n * sizeof(float));
    float* b = (float*)ail_aligned_alloc64((size_t)n * sizeof(float));
    float* c = (float*)ail_aligned_alloc64((size_t)n * sizeof(float));
    #pragma omp parallel for schedule(static)
    for (int64_t i = 0; i < n; i++) { a[i] = 1.5f; b[i] = 2.0f; }

    int64_t t0 = ail_now_ns();
    #pragma omp parallel for simd schedule(static)
    for (int64_t i = 0; i < n; i++) {
        c[i] = a[i] * b[i] + 0.5f;
    }
    int64_t t1 = ail_now_ns();
    volatile float sink = c[n - 1];
    (void)sink;
    ail_aligned_free(a); ail_aligned_free(b); ail_aligned_free(c);
    return (double)(t1 - t0) / 1e6;
}

AilTensor ail_tensor_transpose(const AilTensor* a) {
    AilTensor out = ail_tensor_zeros(a->cols, a->rows);
    for (int64_t r = 0; r < a->rows; r++)
        for (int64_t c = 0; c < a->cols; c++)
            out.data[c * a->rows + r] = a->data[r * a->cols + c];
    return out;
}
double ail_tensor_sum(const AilTensor* a) {
    double s = 0.0;
    for (int64_t i = 0; i < a->size; i++) s += a->data[i];
    return s;
}
double ail_tensor_mean(const AilTensor* a) { return a->size > 0 ? ail_tensor_sum(a) / (double)a->size : 0.0; }
void ail_tensor_print(const AilTensor* t) {
    printf("Tensor<%lldx%lld>[\n", (long long)t->rows, (long long)t->cols);
    for (int64_t r = 0; r < t->rows; r++) {
        printf("  [");
        for (int64_t c = 0; c < t->cols; c++)
            printf("%.4f%s", t->data[r * t->cols + c], (c + 1 < t->cols) ? ", " : "");
        printf("]\n");
    }
    printf("]\n");
    fflush(stdout);
}

/* ── Reverse-Mode Automatic Differentiation ────────────────────────── */
AilTape* ail_tape_new(void) {
    AilTape* t = (AilTape*)calloc(1, sizeof(AilTape));
    if (!t) ail_panic("tape OOM");
    atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
    return t;
}
static void ail_ad_check_id(const AilTape* tape, int64_t id, const char* fn) {
    if (!tape || !tape->nodes || id < 0 || id >= tape->len) {
        fprintf(stderr, "AIL runtime error: %s node id %lld out of bounds (tape len %lld)\n",
                fn, (long long)id, (long long)(tape ? tape->len : 0));
        abort();
    }
}
static int64_t tape_push(AilTape* tape, AilTensor val, AilAutodiffOp op, int64_t p0, int64_t p1, bool rg) {
    if (!tape) {
        fprintf(stderr, "AIL runtime error: tape_push called with NULL tape\n");
        abort();
    }
    if (tape->len < 0 || tape->cap < 0 || tape->len > tape->cap) ail_panic("tape corrupt len/cap");
    if (tape->len >= tape->cap) {
        if (tape->cap > INT64_MAX / 2 || (size_t)tape->cap > (SIZE_MAX / sizeof(AilAdNode)) / 2) {
            ail_panic("tape capacity overflow");
        }
        int64_t ncap = tape->cap == 0 ? 64 : tape->cap * 2;
        AilAdNode* nnodes = (AilAdNode*)realloc(tape->nodes, (size_t)ncap * sizeof(AilAdNode));
        if (!nnodes) ail_panic("tape OOM");
        tape->nodes = nnodes;
        tape->cap = ncap;
    }
    int64_t id = tape->len++;
    tape->nodes[id] = (AilAdNode){ val, ail_tensor_zeros(val.rows, val.cols), op, p0, p1, rg };
    return id;
}
void ail_tape_reset(AilTape* tape) {
    if (!tape) return;
    for (int64_t i = 0; i < tape->len; i++) {
        ail_tensor_free(&tape->nodes[i].val);
        ail_tensor_free(&tape->nodes[i].grad);
    }
    tape->len = 0;
}
void ail_tape_free(AilTape* tape) { if (!tape) return; atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed); ail_tape_reset(tape); free(tape->nodes); free(tape); }
int64_t ail_ad_var(AilTape* tape, AilTensor val, bool rg) {
    if (!tape) { fprintf(stderr, "AIL runtime error: ail_ad_var called with NULL tape\n"); abort(); }
    return tape_push(tape, ail_tensor_clone(&val), AIL_OP_LEAF, -1, -1, rg);
}
int64_t ail_ad_matmul(AilTape* tape, int64_t a, int64_t b) {
    ail_ad_check_id(tape, a, "ail_ad_matmul");
    ail_ad_check_id(tape, b, "ail_ad_matmul");
    return tape_push(tape, ail_tensor_matmul(&tape->nodes[a].val, &tape->nodes[b].val),
                     AIL_OP_MATMUL, a, b, tape->nodes[a].requires_grad || tape->nodes[b].requires_grad);
}
static void ail_ad_check_same_shape(const char* op_name, const AilTensor* a, const AilTensor* b) {
    if (a->rows != b->rows || a->cols != b->cols || a->size != b->size) {
        fprintf(stderr, "AIL runtime error: %s shape mismatch: (%lldx%lld) vs (%lldx%lld)\n",
                op_name, (long long)a->rows, (long long)a->cols, (long long)b->rows, (long long)b->cols);
        abort();
    }
}
int64_t ail_ad_add(AilTape* tape, int64_t a, int64_t b) {
    ail_ad_check_id(tape, a, "ail_ad_add");
    ail_ad_check_id(tape, b, "ail_ad_add");
    ail_ad_check_same_shape("ail_ad_add", &tape->nodes[a].val, &tape->nodes[b].val);
    return tape_push(tape, ail_tensor_add(&tape->nodes[a].val, &tape->nodes[b].val),
                     AIL_OP_ADD, a, b, tape->nodes[a].requires_grad || tape->nodes[b].requires_grad);
}
int64_t ail_ad_sub(AilTape* tape, int64_t a, int64_t b) {
    ail_ad_check_id(tape, a, "ail_ad_sub");
    ail_ad_check_id(tape, b, "ail_ad_sub");
    ail_ad_check_same_shape("ail_ad_sub", &tape->nodes[a].val, &tape->nodes[b].val);
    return tape_push(tape, ail_tensor_sub(&tape->nodes[a].val, &tape->nodes[b].val),
                     AIL_OP_SUB, a, b, tape->nodes[a].requires_grad || tape->nodes[b].requires_grad);
}
int64_t ail_ad_mul(AilTape* tape, int64_t a, int64_t b) {
    ail_ad_check_id(tape, a, "ail_ad_mul");
    ail_ad_check_id(tape, b, "ail_ad_mul");
    ail_ad_check_same_shape("ail_ad_mul", &tape->nodes[a].val, &tape->nodes[b].val);
    return tape_push(tape, ail_tensor_mul(&tape->nodes[a].val, &tape->nodes[b].val),
                     AIL_OP_MUL, a, b, tape->nodes[a].requires_grad || tape->nodes[b].requires_grad);
}
int64_t ail_ad_sum(AilTape* tape, int64_t a) {
    ail_ad_check_id(tape, a, "ail_ad_sum");
    return tape_push(tape, ail_tensor_fill(1, 1, ail_tensor_sum(&tape->nodes[a].val)),
                     AIL_OP_SUM, a, -1, tape->nodes[a].requires_grad);
}
int64_t ail_ad_add_bias(AilTape* tape, int64_t x, int64_t b) {
    ail_ad_check_id(tape, x, "ail_ad_add_bias");
    ail_ad_check_id(tape, b, "ail_ad_add_bias");
    const AilTensor* xt = &tape->nodes[x].val; const AilTensor* bt = &tape->nodes[b].val;
    if (!bt->data || bt->size < xt->cols) {
        fprintf(stderr, "AIL runtime error: ail_ad_add_bias bias size %lld smaller than cols %lld\n",
                (long long)bt->size, (long long)xt->cols);
        abort();
    }
    AilTensor out = ail_tensor_zeros(xt->rows, xt->cols);
    for (int64_t r = 0; r < xt->rows; r++)
        for (int64_t c = 0; c < xt->cols; c++)
            out.data[r * xt->cols + c] = xt->data[r * xt->cols + c] + bt->data[c];
    return tape_push(tape, out, AIL_OP_ADD_BIAS, x, b, tape->nodes[x].requires_grad || tape->nodes[b].requires_grad);
}
int64_t ail_ad_tanh(AilTape* tape, int64_t a) {
    ail_ad_check_id(tape, a, "ail_ad_tanh");
    const AilTensor* at = &tape->nodes[a].val;
    AilTensor out = ail_tensor_zeros(at->rows, at->cols);
    for (int64_t i = 0; i < at->size; i++) out.data[i] = tanh(at->data[i]);
    return tape_push(tape, out, AIL_OP_TANH, a, -1, tape->nodes[a].requires_grad);
}
int64_t ail_ad_relu(AilTape* tape, int64_t a) {
    ail_ad_check_id(tape, a, "ail_ad_relu");
    const AilTensor* at = &tape->nodes[a].val;
    AilTensor out = ail_tensor_zeros(at->rows, at->cols);
    for (int64_t i = 0; i < at->size; i++) out.data[i] = at->data[i] > 0.0 ? at->data[i] : 0.0;
    return tape_push(tape, out, AIL_OP_RELU, a, -1, tape->nodes[a].requires_grad);
}
int64_t ail_ad_sigmoid(AilTape* tape, int64_t a) {
    ail_ad_check_id(tape, a, "ail_ad_sigmoid");
    const AilTensor* at = &tape->nodes[a].val;
    AilTensor out = ail_tensor_zeros(at->rows, at->cols);
    for (int64_t i = 0; i < at->size; i++) out.data[i] = 1.0 / (1.0 + exp(-at->data[i]));
    return tape_push(tape, out, AIL_OP_SIGMOID, a, -1, tape->nodes[a].requires_grad);
}
int64_t ail_ad_mse(AilTape* tape, int64_t pred, int64_t target) {
    ail_ad_check_id(tape, pred, "ail_ad_mse");
    ail_ad_check_id(tape, target, "ail_ad_mse");
    const AilTensor* pt = &tape->nodes[pred].val; const AilTensor* tt = &tape->nodes[target].val;
    ail_ad_check_same_shape("ail_ad_mse", pt, tt);
    if (pt->size <= 0) {
        fprintf(stderr, "AIL runtime error: ail_ad_mse called on empty tensor (size == 0)\n");
        abort();
    }
    double sum = 0.0;
    for (int64_t i = 0; i < pt->size; i++) { double d = pt->data[i] - tt->data[i]; sum += d * d; }
    return tape_push(tape, ail_tensor_fill(1, 1, sum / (double)pt->size), AIL_OP_MSE, pred, target, tape->nodes[pred].requires_grad || tape->nodes[target].requires_grad);
}
void ail_ad_zero_grad(AilTape* tape) {
    if (!tape) return;
    for (int64_t i = 0; i < tape->len; i++) memset(tape->nodes[i].grad.data, 0, (size_t)tape->nodes[i].grad.size * sizeof(double));
}
void ail_ad_backward(AilTape* tape, int64_t loss_id) {
    ail_ad_check_id(tape, loss_id, "ail_ad_backward");
    for (int64_t i = 0; i < tape->nodes[loss_id].grad.size; i++) tape->nodes[loss_id].grad.data[i] = 1.0;
    for (int64_t i = loss_id; i >= 0; i--) {
        AilAdNode* n = &tape->nodes[i];
        if (!n->requires_grad) continue;
        /* Parent ids are validated before any dereference below. */
        if (n->op == AIL_OP_ADD || n->op == AIL_OP_SUB || n->op == AIL_OP_MUL ||
            n->op == AIL_OP_MATMUL || n->op == AIL_OP_ADD_BIAS || n->op == AIL_OP_MSE) {
            ail_ad_check_id(tape, n->p0, "ail_ad_backward");
            ail_ad_check_id(tape, n->p1, "ail_ad_backward");
        } else if (n->op == AIL_OP_SUM || n->op == AIL_OP_TANH ||
                   n->op == AIL_OP_RELU || n->op == AIL_OP_SIGMOID) {
            ail_ad_check_id(tape, n->p0, "ail_ad_backward");
        }
        switch (n->op) {
            case AIL_OP_ADD: {
                AilAdNode *a = &tape->nodes[n->p0], *b = &tape->nodes[n->p1];
                for (int64_t k = 0; k < n->grad.size; k++) {
                    if (a->requires_grad) a->grad.data[k] += n->grad.data[k];
                    if (b->requires_grad) b->grad.data[k] += n->grad.data[k];
                }
                break;
            }
            case AIL_OP_SUB: {
                AilAdNode *a = &tape->nodes[n->p0], *b = &tape->nodes[n->p1];
                for (int64_t k = 0; k < n->grad.size; k++) {
                    if (a->requires_grad) a->grad.data[k] += n->grad.data[k];
                    if (b->requires_grad) b->grad.data[k] -= n->grad.data[k];
                }
                break;
            }
            case AIL_OP_MUL: {
                AilAdNode *a = &tape->nodes[n->p0], *b = &tape->nodes[n->p1];
                for (int64_t k = 0; k < n->grad.size; k++) {
                    if (a->requires_grad) a->grad.data[k] += n->grad.data[k] * b->val.data[k];
                    if (b->requires_grad) b->grad.data[k] += n->grad.data[k] * a->val.data[k];
                }
                break;
            }
            case AIL_OP_SUM: {
                AilAdNode *a = &tape->nodes[n->p0];
                if (a->requires_grad) {
                    double g = n->grad.data[0];
                    for (int64_t k = 0; k < a->grad.size; k++) a->grad.data[k] += g;
                }
                break;
            }
            case AIL_OP_ADD_BIAS: {
                AilAdNode *x = &tape->nodes[n->p0], *b = &tape->nodes[n->p1];
                for (int64_t r = 0; r < n->grad.rows; r++)
                    for (int64_t c = 0; c < n->grad.cols; c++) {
                        double g = n->grad.data[r * n->grad.cols + c];
                        if (x->requires_grad) x->grad.data[r * n->grad.cols + c] += g;
                        if (b->requires_grad) b->grad.data[c] += g;
                    }
                break;
            }
            case AIL_OP_MATMUL: {
                AilAdNode *a = &tape->nodes[n->p0], *b = &tape->nodes[n->p1];
                if (a->requires_grad) {
                    AilTensor bt = ail_tensor_transpose(&b->val);
                    AilTensor da = ail_tensor_matmul(&n->grad, &bt);
                    for (int64_t k = 0; k < a->grad.size; k++) a->grad.data[k] += da.data[k];
                    ail_tensor_free(&bt); ail_tensor_free(&da);
                }
                if (b->requires_grad) {
                    AilTensor at = ail_tensor_transpose(&a->val);
                    AilTensor db = ail_tensor_matmul(&at, &n->grad);
                    for (int64_t k = 0; k < b->grad.size; k++) b->grad.data[k] += db.data[k];
                    ail_tensor_free(&at); ail_tensor_free(&db);
                }
                break;
            }
            case AIL_OP_TANH: {
                AilAdNode* a = &tape->nodes[n->p0];
                for (int64_t k = 0; k < n->grad.size; k++) { double y = n->val.data[k]; a->grad.data[k] += n->grad.data[k] * (1.0 - y * y); }
                break;
            }
            case AIL_OP_RELU: {
                AilAdNode* a = &tape->nodes[n->p0];
                for (int64_t k = 0; k < n->grad.size; k++) a->grad.data[k] += (a->val.data[k] > 0.0) ? n->grad.data[k] : 0.0;
                break;
            }
            case AIL_OP_SIGMOID: {
                AilAdNode* a = &tape->nodes[n->p0];
                for (int64_t k = 0; k < n->grad.size; k++) { double y = n->val.data[k]; a->grad.data[k] += n->grad.data[k] * y * (1.0 - y); }
                break;
            }
            case AIL_OP_MSE: {
                AilAdNode *pred = &tape->nodes[n->p0], *tgt = &tape->nodes[n->p1];
                if (pred->val.size <= 0) {
                    fprintf(stderr, "AIL runtime error: AIL_OP_MSE backward on empty tensor (size == 0)\n");
                    abort();
                }
                double scale = 2.0 / (double)pred->val.size * n->grad.data[0];
                for (int64_t k = 0; k < pred->val.size; k++) {
                    double d = scale * (pred->val.data[k] - tgt->val.data[k]);
                    if (pred->requires_grad) pred->grad.data[k] += d;
                    if (tgt->requires_grad) tgt->grad.data[k] -= d;
                }
                break;
            }
            default: break;
        }
    }
}
double ail_ad_scalar(AilTape* tape, int64_t id) {
    ail_ad_check_id(tape, id, "ail_ad_scalar");
    if (!tape->nodes[id].val.data || tape->nodes[id].val.size <= 0) {
        fprintf(stderr, "AIL runtime error: ail_ad_scalar called on empty tensor (size == 0)\n");
        abort();
    }
    return tape->nodes[id].val.data[0];
}
AilTensor ail_ad_value(AilTape* tape, int64_t id) {
    ail_ad_check_id(tape, id, "ail_ad_value");
    return ail_tensor_clone(&tape->nodes[id].val);
}
AilTensor ail_ad_grad(AilTape* tape, int64_t id) {
    ail_ad_check_id(tape, id, "ail_ad_grad");
    return ail_tensor_clone(&tape->nodes[id].grad);
}
void ail_ad_sgd_step(AilTape* tape, int64_t param_id, double lr) {
    ail_ad_check_id(tape, param_id, "ail_ad_sgd_step");
    AilAdNode* p = &tape->nodes[param_id];
    for (int64_t i = 0; i < p->val.size; i++) p->val.data[i] -= lr * p->grad.data[i];
}

/* ── CPU-SIMT & Python Interop ─────────────────────────────────────── */
AIL_THREAD_LOCAL int64_t ail_simt_block_idx_x = 0;
AIL_THREAD_LOCAL int64_t ail_simt_block_dim_x = 1;
AIL_THREAD_LOCAL int64_t ail_simt_thread_idx_x = 0;
void ail_launch_kernel_1d(int64_t grid_dim, int64_t block_dim, AilKernel1DFn fn, void* args) {
    ail_simt_block_dim_x = block_dim;
    for (int64_t bx = 0; bx < grid_dim; bx++) {
        ail_simt_block_idx_x = bx;
        for (int64_t tx = 0; tx < block_dim; tx++) { ail_simt_thread_idx_x = tx; fn(args); }
    }
}
double ail_py_eval_f64(const char* py_expr) {
    if (!py_expr) return 0.0;
    char cmd[2048];
    snprintf(cmd, sizeof(cmd), "python3 -c \"import numpy as np; print(float(%s))\"", py_expr);
#ifdef _WIN32
    FILE* fp = _popen(cmd, "r");
#else
    FILE* fp = popen(cmd, "r");
#endif
    if (!fp) return 0.0;
    double val = 0.0;
    if (fscanf(fp, "%lf", &val) != 1) val = 0.0;
#ifdef _WIN32
    _pclose(fp);
#else
    pclose(fp);
#endif
    return val;
}
int64_t ail_py_exec(const char* py_code) {
    char cmd[4096];
    snprintf(cmd, sizeof(cmd), "python3 -c \"%s\"", py_code);
    return (int64_t)system(cmd);
}


AilTensor ail_tensor_relu(const AilTensor* a) {
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    int64_t n = a->rows * a->cols;
    for (int64_t i = 0; i < n; i++) out.data[i] = a->data[i] > 0.0 ? a->data[i] : 0.0;
    return out;
}

AilTensor ail_tensor_tanh(const AilTensor* a) {
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    int64_t n = a->rows * a->cols;
    for (int64_t i = 0; i < n; i++) out.data[i] = tanh(a->data[i]);
    return out;
}

AilTensor ail_tensor_sigmoid(const AilTensor* a) {
    AilTensor out = ail_tensor_zeros(a->rows, a->cols);
    int64_t n = a->rows * a->cols;
    for (int64_t i = 0; i < n; i++) out.data[i] = 1.0 / (1.0 + exp(-a->data[i]));
    return out;
}


/* ── v4.0.0 Contracts, Property Testing & Zero-Leak String Formatting ─ */
#include <stdarg.h>

static void ail_fprint_json_str(FILE* f, const char* s) {
    fputc('"', f);
    if (s) {
        for (const unsigned char* p = (const unsigned char*)s; *p; ++p) {
            if (*p == '"') fputs("\\\"", f);
            else if (*p == '\\') fputs("\\\\", f);
            else if (*p == '\n') fputs("\\n", f);
            else if (*p == '\r') fputs("\\r", f);
            else if (*p == '\t') fputs("\\t", f);
            else if (*p < 0x20) fprintf(f, "\\u%04x", *p);
            else fputc(*p, f);
        }
    }
    fputc('"', f);
}

void ail_contract_fail(const char* kind, const char* fn, const char* cond, const char* file, int64_t line) {
    fputs("{\"contract_failure\":{\"kind\":", stderr);
    ail_fprint_json_str(stderr, kind ? kind : "pre");
    fputs(",\"fn\":", stderr);
    ail_fprint_json_str(stderr, fn ? fn : "");
    fputs(",\"cond\":", stderr);
    ail_fprint_json_str(stderr, cond ? cond : "");
    fputs(",\"file\":", stderr);
    ail_fprint_json_str(stderr, file ? file : "");
    fprintf(stderr, ",\"line\":%lld}}\n", (long long)line);
    fflush(stderr);
    exit(1);
}

void ail_prop_fail_i64(const char* fn, int64_t seed, int64_t iter, const int64_t* args, int64_t arity) {
    fputs("{\"prop_failure\":{\"fn\":", stderr);
    ail_fprint_json_str(stderr, fn ? fn : "");
    fprintf(stderr, ",\"seed\":%lld,\"iter\":%lld,\"args\":[", (long long)seed, (long long)iter);
    for (int64_t i = 0; i < arity; ++i) {
        if (i > 0) fputc(',', stderr);
        fprintf(stderr, "%lld", (long long)(args ? args[i] : 0));
    }
    fputs("]}}\n", stderr);
    fflush(stderr);
    exit(1);
}

static __thread char ail_fmt_ring[32][4096];
static __thread unsigned int ail_fmt_ring_idx = 0;

static char* ail_fmt_next_slot(void) {
    unsigned int idx = ail_fmt_ring_idx++ & 31u;
    ail_fmt_ring[idx][0] = '\0';
    return ail_fmt_ring[idx];
}

const char* ail_fmt_i64(int64_t v) {
    char* slot = ail_fmt_next_slot();
    snprintf(slot, 4096, "%lld", (long long)v);
    return slot;
}

const char* ail_fmt_f64(double v) {
    char* slot = ail_fmt_next_slot();
    snprintf(slot, 4096, "%.6g", v);
    return slot;
}

const char* ail_fmt_bool(bool v) {
    return v ? "true" : "false";
}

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
    if (!s || !*s || isspace((unsigned char)s[0])) return false;
    errno = 0;
    char* endp = NULL;
    (void)strtoll(s, &endp, 10);
    return errno != ERANGE && endp != s && *endp == '\0';
}
int64_t ail_str_parse_i64(const char* s) {
    if (!s || !*s || isspace((unsigned char)s[0])) return 0;
    errno = 0;
    char* endp = NULL;
    long long v = strtoll(s, &endp, 10);
    return (errno != ERANGE && endp != s && *endp == '\0') ? (int64_t)v : 0;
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

/* ── Owned String Vector (VecStr) & HashMap (MapI64) ───────────────── */
static char* ail_heap_strdup(const char* s) {
    const char* src = s ? s : "";
    size_t n = strlen(src);
    char* copy = (char*)malloc(n + 1);
    if (!copy) ail_panic("str dup OOM");
    memcpy(copy, src, n + 1);
    atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
    return copy;
}
static void ail_heap_strfree(char* s) {
    if (!s) return;
    atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
    free(s);
}
AilVecStr ail_vec_str_new(void) { AilVecStr v = { NULL, 0, 0 }; return v; }
void ail_vec_str_push(AilVecStr* v, const char* s) {
    if (!v) return;
    char* copy = ail_heap_strdup(s);
    if (v->len >= v->cap) {
        bool first_alloc = (v->data == NULL);
        if (v->cap < 0 || v->cap > INT64_MAX / 2 || (size_t)v->cap > (SIZE_MAX / sizeof(char*)) / 2) {
            ail_heap_strfree(copy);
            ail_panic("vec_str capacity overflow");
        }
        int64_t ncap = v->cap == 0 ? 16 : v->cap * 2;
        char** nd = (char**)realloc(v->data, (size_t)ncap * sizeof(char*));
        if (!nd) { ail_heap_strfree(copy); ail_panic("vec_str OOM"); }
        v->data = nd;
        if (first_alloc) {
            atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
            atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
        }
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
        atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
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
    atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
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
        atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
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
        atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
        free(m->keys);
        free(m->vals);
        free(m->states);
    }
    m->keys = NULL;
    m->vals = NULL;
    m->states = NULL;
    m->len = m->cap = m->used = 0;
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
        atomic_fetch_add_explicit(&g_alloc_count, 1, memory_order_relaxed);
        atomic_fetch_add_explicit(&g_live_allocs, 1, memory_order_relaxed);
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
        atomic_fetch_sub_explicit(&g_live_allocs, 1, memory_order_relaxed);
        free(s->data);
    }
    s->data = NULL;
    s->len = 0;
    s->cap = 0;
}

/* ── Core Stdlib Primitives (std::fs, std::env, std::process, std::time) */
int64_t ail_fs_last_error(void) { return g_fs_last_error; }

AilString ail_fs_try_read_string(const char* path) {
    AilString out = { NULL, 0, 0 };
    if (!path || !*path) { ail_fs_set_error(EINVAL); return out; }
    FILE* f = fopen(path, "rb");
    if (!f) { ail_fs_set_errno(); return out; }
    char chunk[4096];
    for (;;) {
        size_t n = fread(chunk, 1, sizeof(chunk), f);
        if (n > 0) {
            int64_t new_len = out.len + (int64_t)n;
            if (new_len + 1 > out.cap) ail_string_reserve(&out, new_len + 1);
            memcpy(out.data + out.len, chunk, n);
            out.len = new_len;
            out.data[out.len] = '\0';
        }
        if (n < sizeof(chunk)) {
            if (ferror(f)) {
                ail_fs_set_errno();
                ail_string_free(&out);
                fclose(f);
                return out;
            }
            break;
        }
    }
    fclose(f);
    ail_fs_set_error(0);
    return out;
}

AilString ail_fs_read_string(const char* path) {
    return ail_fs_try_read_string(path);
}

bool ail_fs_exists(const char* path) {
    if (!path || !*path) { ail_fs_set_error(EINVAL); return false; }
#ifdef _WIN32
    bool ok = _access(path, 0) == 0;
#else
    bool ok = access(path, F_OK) == 0;
#endif
    if (ok) ail_fs_set_error(0); else ail_fs_set_errno();
    return ok;
}

bool ail_fs_try_remove(const char* path) {
    if (!path || !*path) { ail_fs_set_error(EINVAL); return false; }
    if (remove(path) != 0) { ail_fs_set_errno(); return false; }
    ail_fs_set_error(0);
    return true;
}

bool ail_fs_remove(const char* path) {
    return ail_fs_try_remove(path);
}

AilVecStr ail_fs_try_list_dir(const char* path) {
    AilVecStr out = ail_vec_str_new();
    if (!path || !*path) { ail_fs_set_error(EINVAL); return out; }
#ifdef _WIN32
    AilString pat = ail_string_new(path);
    ail_string_push_str(&pat, "\\*");
    WIN32_FIND_DATAA fd;
    HANDLE h = FindFirstFileA(ail_string_as_str(&pat), &fd);
    ail_string_free(&pat);
    if (h == INVALID_HANDLE_VALUE) {
        DWORD err = GetLastError();
        /* An existing but empty directory also yields
         * ERROR_FILE_NOT_FOUND; that is Ok with zero entries. */
        DWORD attrs = GetFileAttributesA(path);
        if (err == ERROR_FILE_NOT_FOUND && attrs != INVALID_FILE_ATTRIBUTES &&
            (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
            ail_fs_set_error(0);
        } else {
            ail_fs_set_error(err != 0 ? (int64_t)err : -1);
        }
        return out;
    }
    do {
        if (strcmp(fd.cFileName, ".") != 0 && strcmp(fd.cFileName, "..") != 0) {
            ail_vec_str_push(&out, fd.cFileName);
        }
    } while (FindNextFileA(h, &fd));
    FindClose(h);
#else
    DIR* d = opendir(path);
    if (!d) { ail_fs_set_errno(); return out; }
    struct dirent* ent = NULL;
    errno = 0;
    while ((ent = readdir(d)) != NULL) {
        if (strcmp(ent->d_name, ".") != 0 && strcmp(ent->d_name, "..") != 0) {
            ail_vec_str_push(&out, ent->d_name);
        }
        errno = 0;
    }
    int read_err = errno;
    closedir(d);
    if (read_err != 0) {
        ail_fs_set_error((int64_t)read_err);
        ail_vec_str_free(&out);
        return ail_vec_str_new();
    }
#endif
    ail_fs_set_error(0);
    return out;
}

AilVecStr ail_fs_list_dir(const char* path) {
    return ail_fs_try_list_dir(path);
}

AilVecStr ail_env_args(void) {
    AilVecStr out = ail_vec_str_new();
    for (int i = 0; i < g_argc; i++) {
        ail_vec_str_push(&out, (g_argv && g_argv[i]) ? g_argv[i] : "");
    }
    return out;
}

AilString ail_env_get(const char* key) {
    if (!key || !*key) return ail_string_new("");
    const char* val = getenv(key);
    return ail_string_new(val ? val : "");
}

bool ail_env_has(const char* key) {
    if (!key || !*key) return false;
    return getenv(key) != NULL;
}

AilString ail_env_cwd(void) {
    char buf[4096];
#ifdef _WIN32
    if (_getcwd(buf, (int)sizeof(buf)) != NULL) return ail_string_new(buf);
#else
    if (getcwd(buf, sizeof(buf)) != NULL) return ail_string_new(buf);
#endif
    return ail_string_new("");
}

void ail_proc_exit(int64_t code) {
    exit((int)code);
}

/* Note: invokes the system shell via C11 system(); callers must avoid untrusted shell input. */
int64_t ail_proc_run(const char* cmd) {
    if (!cmd) return -1;
    int status = system(cmd);
    if (status < 0) return -1;
#ifdef _WIN32
    return (int64_t)status;
#else
    if (WIFEXITED(status)) return (int64_t)WEXITSTATUS(status);
    return (int64_t)status;
#endif
}

#ifdef _WIN32
/* Append one argv element to a CreateProcess command line, quoted per
 * the CommandLineToArgvW rules so the child parses it back verbatim.
 * This is argument quoting for a direct exec — no cmd.exe is involved,
 * so shell metacharacters (& | %VAR% ...) stay literal. */
static void ail_proc_append_quoted(AilString* cmd, const char* arg) {
    if (!arg) arg = "";
    bool quote = *arg == '\0';
    for (const char* p = arg; *p; p++) {
        if (*p == ' ' || *p == '\t' || *p == '"') quote = true;
    }
    if (!quote) {
        ail_string_push_str(cmd, arg);
        return;
    }
    ail_string_push_str(cmd, "\"");
    size_t backslashes = 0;
    for (const char* p = arg; ; p++) {
        if (*p == '\\') {
            backslashes++;
            continue;
        }
        if (*p == '"' || *p == '\0') {
            /* Backslashes before a quote (or the closing quote) double. */
            for (size_t i = 0; i < backslashes * 2; i++) ail_string_push_str(cmd, "\\");
            backslashes = 0;
            if (*p == '\0') break;
            ail_string_push_str(cmd, "\\\"");
            continue;
        }
        for (size_t i = 0; i < backslashes; i++) ail_string_push_str(cmd, "\\");
        backslashes = 0;
        char one[2] = { *p, '\0' };
        ail_string_push_str(cmd, one);
    }
    ail_string_push_str(cmd, "\"");
}
#endif

/* Direct exec with an argv vector — no shell on any platform.
 * Returns the exit code, 128+signal on POSIX signal death, or -1 when
 * the program could not be started (not found, not executable, ...),
 * which keeps "missing program" distinct from "program exited 127". */
int64_t ail_proc_exec(const char* program, const AilVecStr* args) {
    if (!program || !*program) return -1;
    int64_t nargs = (args && args->len > 0) ? args->len : 0;
#ifdef _WIN32
    AilString cmd = { NULL, 0, 0 };
    ail_proc_append_quoted(&cmd, program);
    for (int64_t i = 0; i < nargs; i++) {
        ail_string_push_str(&cmd, " ");
        ail_proc_append_quoted(&cmd, args->data ? args->data[i] : "");
    }
    STARTUPINFOA si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof(si));
    si.cb = sizeof(si);
    memset(&pi, 0, sizeof(pi));
    /* CreateProcessA may modify the command line buffer in place. */
    BOOL started = CreateProcessA(NULL, cmd.data, NULL, NULL, FALSE, 0,
                                  NULL, NULL, &si, &pi);
    ail_string_free(&cmd);
    if (!started) return -1;
    WaitForSingleObject(pi.hProcess, INFINITE);
    DWORD code = 0;
    BOOL got = GetExitCodeProcess(pi.hProcess, &code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return got ? (int64_t)code : -1;
#else
    char** argv = (char**)malloc(((size_t)nargs + 2) * sizeof(char*));
    if (!argv) return -1;
    argv[0] = (char*)program;
    for (int64_t i = 0; i < nargs; i++) {
        argv[i + 1] = (args->data && args->data[i]) ? args->data[i] : (char*)"";
    }
    argv[nargs + 1] = NULL;
    /* Exec-error pipe: the write end is close-on-exec, so the parent
     * reads EOF once exec succeeds, or the child's errno if it fails. */
    int err_pipe[2];
    if (pipe(err_pipe) != 0) { free(argv); return -1; }
    int flags = fcntl(err_pipe[1], F_GETFD);
    if (flags >= 0) fcntl(err_pipe[1], F_SETFD, flags | FD_CLOEXEC);
    fflush(NULL); /* do not duplicate buffered stdio into the child */
    pid_t pid = fork();
    if (pid < 0) {
        close(err_pipe[0]);
        close(err_pipe[1]);
        free(argv);
        return -1;
    }
    if (pid == 0) {
        close(err_pipe[0]);
        execvp(program, argv);
        int e = errno;
        ssize_t w = write(err_pipe[1], &e, sizeof(e));
        (void)w;
        _exit(127);
    }
    close(err_pipe[1]);
    free(argv);
    int child_errno = 0;
    size_t got = 0;
    while (got < sizeof(child_errno)) {
        ssize_t r = read(err_pipe[0], (char*)&child_errno + got,
                         sizeof(child_errno) - got);
        if (r == 0) break;
        if (r < 0) {
            if (errno == EINTR) continue;
            break;
        }
        got += (size_t)r;
    }
    close(err_pipe[0]);
    int status = 0;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) return -1;
    }
    if (got == sizeof(child_errno)) return -1; /* exec itself failed */
    if (WIFEXITED(status)) return (int64_t)WEXITSTATUS(status);
    if (WIFSIGNALED(status)) return (int64_t)(128 + WTERMSIG(status));
    return -1;
#endif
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

int64_t ail_time_monotonic_ms(void) {
#ifdef _WIN32
    return (int64_t)GetTickCount64();
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (int64_t)ts.tv_sec * 1000LL + (int64_t)(ts.tv_nsec / 1000000L);
#endif
}

int64_t ail_time_unix_ms(void) {
#ifdef _WIN32
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    uint64_t t = ((uint64_t)ft.dwHighDateTime << 32) | (uint64_t)ft.dwLowDateTime;
    const uint64_t EPOCH_DIFF = 116444736000000000ULL;
    return (t >= EPOCH_DIFF) ? (int64_t)((t - EPOCH_DIFF) / 10000ULL) : 0;
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) return 0;
    return (int64_t)ts.tv_sec * 1000LL + (int64_t)(ts.tv_nsec / 1000000L);
#endif
}

void ail_time_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
#ifdef _WIN32
    Sleep((DWORD)ms);
#else
    struct timespec req;
    struct timespec rem;
    req.tv_sec = (time_t)(ms / 1000LL);
    req.tv_nsec = (long)((ms % 1000LL) * 1000000LL);
    while (nanosleep(&req, &rem) == -1 && errno == EINTR) {
        req = rem;
    }
#endif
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
    char* endp = NULL;
    errno = 0;
    long long v = strtoll(vp, &endp, 10);
    if (errno == ERANGE || endp == vp) return 0;
    if (*endp == '.' || *endp == 'e' || *endp == 'E') return 0;
    return (int64_t)v;
}

double ail_json_get_f64(const char* json, const char* key) {
    const char* vp = ail_json_find_top_level_val(json, key);
    if (!vp) return 0.0;
    if (*vp != '-' && !(*vp >= '0' && *vp <= '9')) return 0.0;
    char* endp = NULL;
    errno = 0;
    double v = strtod(vp, &endp);
    if (errno == ERANGE || endp == vp) return 0.0;
    return v;
}

bool ail_json_get_bool(const char* json, const char* key) {
    const char* vp = ail_json_find_top_level_val(json, key);
    if (!vp) return false;
    return strncmp(vp, "true", 4) == 0;
}

/* ── Cross-Platform Blocking + Timeout TCP Sockets (std::net) ──────── */
static void ail_net_init_once(void) {
#ifdef _WIN32
    static bool wsa_inited = false;
    if (!wsa_inited) {
        WSADATA wsa;
        if (WSAStartup(MAKEWORD(2, 2), &wsa) == 0) wsa_inited = true;
    }
#endif
}

static int ail_net_wait_fd(int64_t fd, int64_t timeout_ms, bool for_write) {
    if (fd < 0) return -1;
#ifdef _WIN32
    fd_set fds;
    FD_ZERO(&fds);
    FD_SET((SOCKET)fd, &fds);
    struct timeval tv;
    struct timeval* ptv = NULL;
    if (timeout_ms >= 0) {
        tv.tv_sec = (long)(timeout_ms / 1000LL);
        tv.tv_usec = (long)((timeout_ms % 1000LL) * 1000LL);
        ptv = &tv;
    }
    return select(0, for_write ? NULL : &fds, for_write ? &fds : NULL, NULL, ptv);
#else
    struct pollfd pfd;
    pfd.fd = (int)fd;
    pfd.events = for_write ? POLLOUT : POLLIN;
    pfd.revents = 0;
    int tmo = (timeout_ms < 0) ? -1 : (timeout_ms > 2147483647LL ? 2147483647 : (int)timeout_ms);
    int rc;
    do {
        rc = poll(&pfd, 1, tmo);
    } while (rc == -1 && errno == EINTR);
    return rc;
#endif
}

static void ail_net_set_nonblock(int64_t fd, bool nonblock) {
#ifdef _WIN32
    u_long mode = nonblock ? 1UL : 0UL;
    ioctlsocket((SOCKET)fd, FIONBIO, &mode);
#else
    int flags = fcntl((int)fd, F_GETFL, 0);
    if (flags < 0) return;
    if (nonblock) fcntl((int)fd, F_SETFL, flags | O_NONBLOCK);
    else fcntl((int)fd, F_SETFL, flags & ~O_NONBLOCK);
#endif
}

void ail_net_tcp_close(int64_t fd) {
    if (fd < 0) return;
#ifdef _WIN32
    closesocket((SOCKET)fd);
#else
    close((int)fd);
#endif
}

int64_t ail_net_tcp_local_port(int64_t fd) {
    if (fd < 0) return -1;
    struct sockaddr_in addr;
    socklen_t alen = (socklen_t)sizeof(addr);
    memset(&addr, 0, sizeof(addr));
#ifdef _WIN32
    if (getsockname((SOCKET)fd, (struct sockaddr*)&addr, &alen) != 0) return -1;
#else
    if (getsockname((int)fd, (struct sockaddr*)&addr, &alen) != 0) return -1;
#endif
    return (int64_t)ntohs(addr.sin_port);
}

int64_t ail_net_tcp_listen(const char* host, int64_t port) {
    if (port < 0 || port > 65535) return -1;
    ail_net_init_once();
#ifdef _WIN32
    SOCKET s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s == INVALID_SOCKET) return -1;
    int64_t fd = (int64_t)s;
#else
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (s < 0) return -1;
    int64_t fd = (int64_t)s;
#endif
    int opt = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, (const char*)&opt, (socklen_t)sizeof(opt));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    if (!host || !*host || strcmp(host, "0.0.0.0") == 0) {
        addr.sin_addr.s_addr = htonl(INADDR_ANY);
    } else if (inet_pton(AF_INET, host, &addr.sin_addr) != 1) {
        ail_net_tcp_close(fd);
        return -1;
    }
    if (bind(s, (struct sockaddr*)&addr, (socklen_t)sizeof(addr)) != 0) {
        ail_net_tcp_close(fd);
        return -1;
    }
    if (listen(s, 128) != 0) {
        ail_net_tcp_close(fd);
        return -1;
    }
    return fd;
}

int64_t ail_net_tcp_accept(int64_t listener_fd, int64_t timeout_ms) {
    if (listener_fd < 0) return -1;
    int ready = ail_net_wait_fd(listener_fd, timeout_ms, false);
    if (ready <= 0) return -1;
    struct sockaddr_in cli;
    socklen_t clen = (socklen_t)sizeof(cli);
#ifdef _WIN32
    SOCKET c = accept((SOCKET)listener_fd, (struct sockaddr*)&cli, &clen);
    if (c == INVALID_SOCKET) return -1;
    return (int64_t)c;
#else
    int c;
    do {
        c = accept((int)listener_fd, (struct sockaddr*)&cli, &clen);
    } while (c < 0 && errno == EINTR);
    if (c < 0) return -1;
    return (int64_t)c;
#endif
}

int64_t ail_net_tcp_connect(const char* host, int64_t port, int64_t timeout_ms) {
    if (!host || !*host || port <= 0 || port > 65535) return -1;
    ail_net_init_once();
#ifdef _WIN32
    SOCKET s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s == INVALID_SOCKET) return -1;
    int64_t fd = (int64_t)s;
#else
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (s < 0) return -1;
    int64_t fd = (int64_t)s;
#endif
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    if (inet_pton(AF_INET, host, &addr.sin_addr) != 1) {
        ail_net_tcp_close(fd);
        return -1;
    }
    if (timeout_ms >= 0) ail_net_set_nonblock(fd, true);
    int rc = connect(s, (struct sockaddr*)&addr, (socklen_t)sizeof(addr));
    if (rc != 0) {
        bool in_prog = false;
#ifdef _WIN32
        int err = WSAGetLastError();
        in_prog = (err == WSAEWOULDBLOCK || err == WSAEINPROGRESS);
#else
        in_prog = (errno == EINPROGRESS);
#endif
        if (!in_prog || ail_net_wait_fd(fd, timeout_ms, true) <= 0) {
            ail_net_tcp_close(fd);
            return -1;
        }
        int so_err = 0;
        socklen_t so_len = (socklen_t)sizeof(so_err);
        if (getsockopt(s, SOL_SOCKET, SO_ERROR, (char*)&so_err, &so_len) != 0 || so_err != 0) {
            ail_net_tcp_close(fd);
            return -1;
        }
    }
    if (timeout_ms >= 0) ail_net_set_nonblock(fd, false);
    return fd;
}

int64_t ail_net_tcp_send(int64_t fd, const char* data) {
    if (fd < 0 || !data) return -1;
    size_t total = strlen(data);
    size_t sent = 0;
    int flags = 0;
#ifdef MSG_NOSIGNAL
    flags = MSG_NOSIGNAL;
#endif
    while (sent < total) {
#ifdef _WIN32
        int n = send((SOCKET)fd, data + sent, (int)(total - sent), flags);
        if (n <= 0) return -1;
#else
        ssize_t n;
        do {
            n = send((int)fd, data + sent, total - sent, flags);
        } while (n < 0 && errno == EINTR);
        if (n <= 0) return -1;
#endif
        sent += (size_t)n;
    }
    return (int64_t)sent;
}

AilString ail_net_tcp_recv(int64_t fd, int64_t max_bytes, int64_t timeout_ms) {
    AilString out = ail_string_new("");
    if (fd < 0 || max_bytes <= 0) return out;
    if (max_bytes > 16 * 1024 * 1024) max_bytes = 16 * 1024 * 1024;
    if (ail_net_wait_fd(fd, timeout_ms, false) <= 0) return out;
    ail_string_reserve(&out, max_bytes + 1);
#ifdef _WIN32
    int n = recv((SOCKET)fd, out.data, (int)max_bytes, 0);
#else
    ssize_t n;
    do {
        n = recv((int)fd, out.data, (size_t)max_bytes, 0);
    } while (n < 0 && errno == EINTR);
#endif
    if (n <= 0) {
        ail_string_free(&out);
        return out;
    }
    out.len = (int64_t)n;
    out.data[out.len] = '\0';
    return out;
}

AilVecStr ail_str_split_lines(const char* s) {
    AilVecStr out = ail_vec_str_new();
    if (!s || !s[0]) return out;
    const char* p = s;
    while (*p) {
        const char* nl = strchr(p, '\n');
        size_t len = nl ? (size_t)(nl - p) : strlen(p);
        if (len > 0 && p[len - 1] == '\r') len--;
        char* buf = (char*)malloc(len + 1);
        if (!buf) {
            fprintf(stderr, "AIL OOM in ail_str_split_lines\n");
            abort();
        }
        if (len > 0) memcpy(buf, p, len);
        buf[len] = '\0';
        ail_vec_str_push(&out, buf);
        free(buf);
        if (!nl) break;
        p = nl + 1;
    }
    return out;
}
