#include <stdio.h>
#include <stdint.h>
typedef struct { int tag; int64_t val; } State;
static int64_t step(State s) {
    if (s.tag == 0) return 0;
    if (s.tag == 1) return s.val * 2;
    return s.val;
}
int main(void) { State s = {1, 21}; printf("%lld\n", (long long)step(s)); return 0; }
