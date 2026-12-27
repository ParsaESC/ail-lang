#include <stdio.h>
#include <assert.h>
#include <stdint.h>
static int64_t inc_clamped(int64_t val, int64_t delta, int64_t cap) {
    assert(val >= 0 && val <= cap);
    int64_t nxt = val + delta;
    if (nxt > cap) nxt = cap;
    if (nxt < 0) nxt = 0;
    assert(nxt >= 0 && nxt <= cap);
    return nxt;
}
int main(void) { printf("%lld\n", (long long)inc_clamped(4, 3, 10)); return 0; }
