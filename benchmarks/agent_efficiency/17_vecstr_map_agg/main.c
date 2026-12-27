#include <stdio.h>
#include <string.h>
int main(void) {
    const char *raw = "INFO\nERROR\nINFO\nERROR\nINFO\n";
    int lines = 0, info = 0, err = 0;
    const char *p = raw;
    while (*p) {
        const char *nl = strchr(p, '\n');
        size_t len = nl ? (size_t)(nl - p) : strlen(p);
        lines++;
        if (len == 4 && memcmp(p, "INFO", 4) == 0) info++;
        else if (len == 5 && memcmp(p, "ERROR", 5) == 0) err++;
        if (!nl) break;
        p = nl + 1;
    }
    printf("lines=%d info=%d err=%d\n", lines, info, err);
    return 0;
}
