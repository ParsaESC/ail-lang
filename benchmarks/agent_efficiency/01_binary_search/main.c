#include <stdio.h>
#include <stdint.h>
static int64_t bin_search(const int64_t* arr, int64_t n, int64_t target) {
    int64_t lo = 0, hi = n - 1;
    while (lo <= hi) {
        int64_t mid = lo + (hi - lo) / 2;
        if (arr[mid] == target) return mid;
        if (arr[mid] < target) lo = mid + 1; else hi = mid - 1;
    }
    return -1;
}
int main(void) {
    int64_t v[32];
    for (int64_t i = 0; i < 32; ++i) v[i] = i * 3;
    printf("%lld\n", (long long)bin_search(v, 32, 51));
    return 0;
}
