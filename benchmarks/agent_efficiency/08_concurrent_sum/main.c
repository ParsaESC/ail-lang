#include <stdio.h>
#include <stdint.h>
static int64_t sum_range(int64_t lo, int64_t hi) {
    int64_t acc = 0;
    for (int64_t i = lo; i < hi; ++i) acc += i;
    return acc;
}
int main(void) { printf("%lld\n", (long long)(sum_range(0, 500) + sum_range(500, 1000))); return 0; }
