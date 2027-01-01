#include "ail_runtime.h"
void ail_init_args(int argc, char** argv) { (void)argc; (void)argv; }
void ail_println_str(const char* s) { (void)s; /* no host I/O in spike */ }
static char buf[32];
const char* ail_fmt_i64(int64_t v) {
    int i = 31; buf[i] = 0;
    int neg = v < 0; uint64_t u = neg ? (uint64_t)(-(v + 1)) + 1 : (uint64_t)v;
    if (u == 0) buf[--i] = '0';
    while (u) { buf[--i] = (char)('0' + (u % 10)); u /= 10; }
    if (neg) buf[--i] = '-';
    return buf + i;
}
