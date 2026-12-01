// A textured desktop alternates horizontal repaints with vertical scrolls.
// A pixel marker lets a browser measure distinct frames rather than packets.
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdlib.h>
#include <time.h>

int main(void) {
  Display *d = XOpenDisplay(NULL);
  if (!d)
    return 1;
  int screen = DefaultScreen(d);
  const int width = 1920, height = 1080;
  XSetWindowAttributes attributes = {.override_redirect = True};
  Window window = XCreateWindow(
      d, RootWindow(d, screen), 0, 0, width, height, 0, CopyFromParent,
      InputOutput, CopyFromParent, CWOverrideRedirect, &attributes);
  XMapRaised(d, window);
  GC gc = XCreateGC(d, window, 0, NULL);
  Pixmap texture = XCreatePixmap(d, window, width + 200, height + 200, 24);
  XImage *image = XCreateImage(
      d, DefaultVisual(d, screen), 24, ZPixmap, 0,
      calloc((width + 200) * (height + 200), 4), width + 200, height + 200, 32, 0);
  for (int y = 0; y < height + 200; y++) {
    for (int x = 0; x < width + 200; x++) {
      unsigned noise = x * 1103515245u + y * 12345u;
      unsigned green = (200 + (noise >> 26)) % 256;
      XPutPixel(image, x, y,
                ((x / 8 % 256) << 16) | (green << 8) | (y / 6 % 256));
    }
  }
  XPutImage(d, texture, gc, image, 0, 0, 0, 0, width + 200, height + 200);
  XDestroyImage(image);
  struct timespec deadline;
  clock_gettime(CLOCK_MONOTONIC, &deadline);
  for (unsigned frame = 0;; frame++) {
    XCopyArea(d, texture, window, gc, (frame / 2) % 100, (frame * 6) % 200,
              width, height, 0, 0);
    for (int bit = 0; bit < 16; bit++) {
      XSetForeground(d, gc, (frame >> bit) & 1 ? 0xffffff : 0);
      XFillRectangle(d, window, gc, bit * 16, 0, 16, 16);
    }
    XSync(d, False);
    deadline.tv_nsec += 16666667;
    if (deadline.tv_nsec >= 1000000000) {
      deadline.tv_nsec -= 1000000000;
      deadline.tv_sec++;
    }
    clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &deadline, NULL);
  }
}
