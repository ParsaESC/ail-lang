#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(void) {
    const char *p = "/tmp/c_bench16.txt";
    const char *s = "hello owned ail_string!!";
    FILE *f = fopen(p, "wb");
    if (!f) return 1;
    fwrite(s, 1, strlen(s), f);
    fclose(f);
    f = fopen(p, "rb");
    if (!f) return 1;
    char buf[64] = {0};
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    remove(p);
    printf("len=%zu eq=%d\n", n, strcmp(buf, s) == 0 ? 1 : 0);
    return 0;
}
