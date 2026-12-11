/* An anonymous TLS echo server set up as QEMU 10's tls-creds-anon is
 * (crypto/tlscredsanon.c: anonymous server credentials with NO DH
 * parameters of their own unless a deprecated file names some; priority
 * "NORMAL:+ANON-DH"). GnuTLS then does anonymous DH only over an RFC 7919
 * group the client offers. Usage: anon-dh-server <port>; connections one
 * after another, each echoed until it closes; the handshake's outcome on
 * stderr. Built by CI (`ORYXIS_VNC_ANON_DH_SERVER`) for
 * `an_anonymous_server_without_its_own_group_takes_a_named_one`. */
#include <arpa/inet.h>
#include <gnutls/gnutls.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    gnutls_global_init();
    gnutls_anon_server_credentials_t anon;
    gnutls_anon_allocate_server_credentials(&anon);
    int l = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    setsockopt(l, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(atoi(argv[1])), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    if (bind(l, (void *)&a, sizeof a) || listen(l, 1)) { perror("listen"); return 1; }
    for (;;) {
        int c = accept(l, NULL, NULL);
        gnutls_session_t s;
        gnutls_init(&s, GNUTLS_SERVER);
        const char *err = NULL;
        if (gnutls_priority_set_direct(s, "NORMAL:+ANON-DH", &err) < 0) { fprintf(stderr, "priority at %s\n", err); return 1; }
        gnutls_credentials_set(s, GNUTLS_CRD_ANON, anon);
        gnutls_transport_set_int(s, c);
        int r;
        do { r = gnutls_handshake(s); } while (r < 0 && !gnutls_error_is_fatal(r));
        if (r < 0) {
            fprintf(stderr, "handshake: %s\n", gnutls_strerror(r));
        } else {
            char *d = gnutls_session_get_desc(s);
            fprintf(stderr, "handshake: %s\n", d);
            gnutls_free(d);
            char buf[4096];
            ssize_t n;
            while ((n = gnutls_record_recv(s, buf, sizeof buf)) > 0) gnutls_record_send(s, buf, n);
        }
        gnutls_deinit(s);
        close(c);
    }
}
