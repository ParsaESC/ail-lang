#include <stdio.h>
int main(void) {
    double a[16][16], b[16][16], sum = 0.0;
    for (int i = 0; i < 16; ++i) for (int j = 0; j < 16; ++j) { a[i][j] = 1.0; b[i][j] = 1.0; }
    for (int i = 0; i < 16; ++i) for (int j = 0; j < 16; ++j) { double s = 0.0; for (int k = 0; k < 16; ++k) s += a[i][k] * b[k][j]; sum += s; }
    printf("%lld\n", (long long)sum);
    return 0;
}
