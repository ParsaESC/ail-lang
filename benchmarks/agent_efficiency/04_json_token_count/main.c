#include <stdio.h>
int main(void) {
    const char* s = "[{\"a\":1},{\"b\":2},{\"c\":3}]";
    int n = 0;
    for (const char* p = s; *p; ++p) if (*p == '{') n++;
    printf("%d\n", n);
    return 0;
}
