#include <stdio.h>
#include <string.h>
static int parse_port(const char* f, int v) {
    return (strcmp(f, "--port") == 0 && v > 0 && v < 65536) ? v : 3000;
}
int main(void) { printf("%d\n", parse_port("--port", 8080)); return 0; }
