#ifndef BLENT_EVDI_PACKET_SOCKET_H
#define BLENT_EVDI_PACKET_SOCKET_H

#include <fcntl.h>
#include <sys/socket.h>
#include <sys/un.h>

/* Borrow a connected local endpoint. The caller retains the descriptor on
 * success and rejection. Only a verified endpoint is made nonblocking. */
static inline int admit_packet_socket(int fd)
{
    int kind = 0;
    socklen_t size = sizeof(kind);
    if (getsockopt(fd, SOL_SOCKET, SO_TYPE, &kind, &size) != 0 || kind != SOCK_SEQPACKET)
        return 0;
    struct sockaddr_un peer = {0};
    size = sizeof(peer);
    if (getpeername(fd, (struct sockaddr *)&peer, &size) != 0 || peer.sun_family != AF_UNIX)
        return 0;
    int flags = fcntl(fd, F_GETFL);
    return flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0;
}

#endif
