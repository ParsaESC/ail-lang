#include <math.h>
#include <stdio.h>
int main(void) {
    double x[2] = {2.0, -1.0}, w[2] = {0.5, 0.25}, y = 1.0;
    double pred = x[0] * w[0] + x[1] * w[1];
    double dpred = 2.0 * (pred - y);
    double gw0 = dpred * x[0], gw1 = dpred * x[1];
    int ok = (fabs(gw0 - (-1.0)) < 1e-4 && fabs(gw1 - 0.5) < 1e-4) ? 1 : 0;
    printf("grad_ok=%d\n", ok);
    return 0;
}
