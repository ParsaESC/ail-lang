#include <stdio.h>
static double poly_deriv(double x) { return 9.0 * x * x - 4.0 * x + 5.0; }
int main(void) { printf("%lld\n", (long long)poly_deriv(2.5)); return 0; }
