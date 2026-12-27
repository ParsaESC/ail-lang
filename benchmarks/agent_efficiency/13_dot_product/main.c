#include <stdio.h>
#include <stdint.h>
int main(void) {
    int64_t acc = 0;
    for (int64_t i = 0; i < 1000; ++i) acc += i * i;
    printf("%lld\n", (long long)acc);
    return 0;
}
