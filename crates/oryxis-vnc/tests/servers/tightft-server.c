/* A libvncserver server with TightVNC 1.x file transfer on, for the
 * oryxis-vnc tests (`ORYXIS_VNC_TIGHTFT`): distributions build x11vnc
 * without it. `tightft-server -rfbport N -ftproot DIR [-passwd X]`.
 * Built with: cc tightft-server.c -o tightft-server $(pkg-config --cflags --libs libvncserver) */
#include <rfb/rfb.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    rfbRegisterTightVNCFileTransferExtension();
    char *password = NULL;
    for (int i = 1; i + 1 < argc; i++)
        if (!strcmp(argv[i], "-passwd")) { password = strdup(argv[i + 1]); argv[i][0] = 0; argv[i + 1][0] = 0; }
    rfbScreenInfoPtr screen = rfbGetScreen(&argc, argv, 64, 48, 8, 3, 4);
    if (!screen) return 1;
    screen->frameBuffer = calloc(64 * 48, 4);
    for (int i = 0; i < 64 * 48; i++) ((unsigned *)screen->frameBuffer)[i] = 0x00ffa000;
    screen->alwaysShared = TRUE;
    screen->permitFileTransfer = TRUE;
    if (password) {
        static char *list[2];
        list[0] = password;
        screen->authPasswdData = list;
        screen->passwordCheck = rfbCheckPasswordByList;
    }
    rfbInitServer(screen);
    rfbRunEventLoop(screen, -1, FALSE);
    return 0;
}
