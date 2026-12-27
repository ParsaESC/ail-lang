#include <stdio.h>
#include <stdint.h>
static int64_t backoff_ms(int64_t base_ms, int attempt, int64_t max_ms) {
    int64_t d = base_ms;
    for (int i = 0; i < attempt; ++i) { d *= 2; if (d >= max_ms) return max_ms; }
    return d;
}
int main(void) { printf("%lld\n", (long long)backoff_ms(100, 4, 5000)); return 0; }
