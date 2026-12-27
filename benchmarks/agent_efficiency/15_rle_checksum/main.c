#include <stdio.h>
#include <stdint.h>
static int64_t fnv1a_seq(int64_t n) {
    int64_t h = 2166136261LL;
    for (int64_t i = 0; i < n; ++i) h = ((h ^ i) * 16777619LL) & 0x7fffffffLL;
    return h;
}
int main(void) { printf("%lld\n", (long long)fnv1a_seq(64)); return 0; }
