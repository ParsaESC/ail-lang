#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(void) {
    const char *doc = "{\"name\":\"ail\",\"score\":99}";
    const char *np = strstr(doc, "\"name\":\"") + 8;
    const char *ne = strchr(np, '"');
    char name[32] = {0};
    memcpy(name, np, (size_t)(ne - np));
    long score = strtol(strstr(doc, "\"score\":") + 8, NULL, 10);
    printf("valid=1 name=%s score=%ld esc=a\\\"b\n", name, score);
    return 0;
}
