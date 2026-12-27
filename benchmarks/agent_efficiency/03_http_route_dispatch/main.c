#include <stdio.h>
#include <string.h>
static int dispatch(const char* m, const char* p) {
    if (strcmp(m, "GET") == 0 && (strcmp(p, "/health") == 0 || strcmp(p, "/metrics") == 0)) return 200;
    if (strcmp(m, "POST") == 0 && strcmp(p, "/users") == 0) return 201;
    return 404;
}
int main(void) { printf("%d\n", dispatch("GET", "/health")); return 0; }
