#include <stdio.h>
#include <stdint.h>
static int is_pal_num(int64_t n) {
    int64_t x = n, rev = 0;
    while (x > 0) { rev = rev * 10 + x % 10; x /= 10; }
    return rev == n ? 1 : 0;
}
int main(void) { printf("%d\n", is_pal_num(12321)); return 0; }
