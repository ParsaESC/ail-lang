#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
int main(void) {
    int srv = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in a = {0};
    a.sin_family = AF_INET;
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    a.sin_port = 0;
    bind(srv, (struct sockaddr *)&a, sizeof(a));
    listen(srv, 1);
    socklen_t al = sizeof(a);
    getsockname(srv, (struct sockaddr *)&a, &al);
    int cli = socket(AF_INET, SOCK_STREAM, 0);
    connect(cli, (struct sockaddr *)&a, sizeof(a));
    int peer = accept(srv, NULL, NULL);
    send(cli, "ping_ail", 8, 0);
    char b1[16] = {0}, b2[16] = {0};
    ssize_t n = recv(peer, b1, 8, 0);
    send(peer, b1, (size_t)n, 0);
    recv(cli, b2, 8, 0);
    close(peer); close(cli); close(srv);
    printf("echo=%s\n", b2);
    return 0;
}
