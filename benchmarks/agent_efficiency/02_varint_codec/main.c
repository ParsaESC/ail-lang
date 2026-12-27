#include <stdio.h>
#include <stdint.h>
static int64_t varint_roundtrip(int64_t val) {
    int64_t b0 = (val & 127) | 128;
    int64_t b1 = (val >> 7) & 127;
    return (b0 & 127) | (b1 << 7);
}
int main(void) { printf("%lld\n", (long long)varint_roundtrip(300)); return 0; }
