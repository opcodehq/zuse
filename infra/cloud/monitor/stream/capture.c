// Capture the 24-bit Xvfb root into a private shared-memory image. Convert
// damaged areas into exact patches or video and emit each packet as it becomes
// ready.
#include "raster.h"
#include "video.h"
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XShm.h>
#include <X11/extensions/Xdamage.h>
#include <X11/extensions/Xfixes.h>
#include <endian.h>
#include <errno.h>
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/shm.h>
#include <time.h>
#include <unistd.h>

extern size_t zuse_patch(const uint32_t *, const uint32_t *, size_t, size_t,
                         size_t, int16_t *, uint8_t *, size_t, bool,
                         size_t, size_t);

static bool emit(uint32_t flags, uint64_t timestamp, const uint8_t *data,
                 size_t bytes) {
  uint32_t header = htole32((uint32_t)bytes | flags);
  return fwrite(&header, sizeof(header), 1, stdout) == 1 &&
         fwrite(&timestamp, sizeof(timestamp), 1, stdout) == 1 &&
         fwrite(data, 1, bytes, stdout) == bytes && fflush(stdout) == 0;
}

static uint64_t monotonic_ns(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static XImage *capture_buffer(Display *display, int screen, int width,
                              int height, XShmSegmentInfo *segment) {

  XImage *image = XShmCreateImage(display, DefaultVisual(display, screen),
                                  DefaultDepth(display, screen), ZPixmap, NULL,
                                  segment, width, height);
  if (!image || image->bits_per_pixel != 32 || image->byte_order != LSBFirst ||
      image->red_mask != 0xff0000 || image->green_mask != 0xff00 ||
      image->blue_mask != 0xff)
    return NULL;
  segment->shmid = shmget(IPC_PRIVATE, (size_t)image->bytes_per_line * height,
                          IPC_CREAT | 0600);
  if (segment->shmid == -1)
    return NULL;
  image->data = segment->shmaddr = shmat(segment->shmid, NULL, 0);
  // Linux allows Xvfb to attach by id while this process holds the segment.
  shmctl(segment->shmid, IPC_RMID, NULL);
  if (image->data == (void *)-1 || !XShmAttach(display, segment))
    return NULL;
  XSync(display, False);
  return image;
}

struct rows {
  int top, bottom;
};

static void include_rows(struct rows *r, int top, int bottom) {
  if (top < r->top)
    r->top = top;
  if (bottom > r->bottom)
    r->bottom = bottom;
}

static bool emit_raster_picture(struct raster_encoder *raster,
                                struct video_encoder *video,
                                const XImage *image, uint64_t timestamp) {
  const uint8_t *payload;
  size_t bytes = raster_recovery(raster, image, &payload);
  if (!bytes || !emit(UINT32_C(0xc0000000), timestamp, payload, bytes))
    return false;
  video_settled(video);
  return true;
}

static bool emit_video(struct video_encoder *video, const XImage *image,
                       enum video_kind kind, uint64_t now, uint64_t timestamp) {
  struct video_packet packet;
  return video_encode(video, image, kind, now, &packet) &&
         emit(packet.keyframe ? UINT32_C(0x80000000) : 0, timestamp,
              packet.data, (size_t)packet.bytes);
}

int main(void) {
  Display *display = XOpenDisplay(NULL);
  if (!display)
    return 1;
  int screen = DefaultScreen(display);
  Window root = RootWindow(display, screen);
  int width = DisplayWidth(display, screen),
      height = DisplayHeight(display, screen);
  if (!((width == 1920 && height == 1080) ||
        (width == 2560 && height == 1600)) ||
      !XShmQueryExtension(display))
    return 1;
  XShmSegmentInfo segments[2] = {0};
  XImage *buffers[2];
  for (int i = 0; i < 2; i++) {
    buffers[i] = capture_buffer(display, screen, width, height, &segments[i]);
    if (!buffers[i])
      return 1;
  }
  int index = 0;

  struct video_encoder *video = video_create(width, height);
  if (!video)
    return 1;

  uint8_t *patch = malloc(PATCH_LIMIT);
  int16_t last_shift = 0;
  bool regional = getenv("POOF_REGION_PATCHES") != NULL;
  struct raster_encoder *raster = raster_create(width, height, regional);
  if (!patch || !raster)
    return 1;
  int sent_patch = 0;
  // Regional viewers keep their H.264 decoder across patches and lossless
  // recovery images. Video only needs a keyframe if a viewer joined or lagged
  // since the previous one.
  bool video_ready = false;
  int damage_event, damage_error;
  if (!XDamageQueryExtension(display, &damage_event, &damage_error))
    return 1;
  Damage damage = XDamageCreate(display, root, XDamageReportNonEmpty);
  XserverRegion parts = XFixesCreateRegion(display, NULL, 0);
  struct rows stale = {0, height};
  XSync(display, False);
  struct pollfd inputs[] = {{ConnectionNumber(display), POLLIN, 0},
                            {STDIN_FILENO, POLLIN, 0}};
  uint64_t start = monotonic_ns(), last_key = 0, last_capture = 0,
           last_emit = 0, video_until = 0, next_probe = 0, last_change = 0;
  const uint64_t interval = UINT64_C(1000000000) / 60;
  int last_x = -1, last_y = -1;
  for (;;) {
    // Wake on a painted frame; the short timeout also tracks cursor-only
    // motion.
    if (!XPending(display) && last_capture) {
      // Include encode time in the cursor polling period. Poll normally
      // again after an idle tick so a static desktop never spins.
      uint64_t elapsed = monotonic_ns() - last_capture;
      int timeout = elapsed < interval ? (int)((interval - elapsed) / 1000000) : 16;
      if (poll(inputs, 2, timeout) < 0 && errno != EINTR)
        return 1;
    }
    int requested = 0;
    if (inputs[1].revents & POLLIN) {
      char buffer[64];
      requested = read(STDIN_FILENO, buffer, sizeof(buffer)) > 0;
      inputs[1].revents = 0;
    }
    int dirty = 0;
    while (XPending(display)) {
      XEvent event;
      XNextEvent(display, &event);
      if (event.type == damage_event + XDamageNotify)
        dirty = 1;
    }
    Window child, returned_root;
    int x = -1, y = -1, wx, wy;
    unsigned int mask;
    int pointer = XQueryPointer(display, root, &returned_root, &child, &x, &y,
                                &wx, &wy, &mask);
    uint64_t now = monotonic_ns();
    int key_due = requested || !last_key ||
                  (!regional && now - last_key >= UINT64_C(1000000000));
    int heartbeat = now - last_emit >= UINT64_C(5000000000);
    int moved = x != last_x || y != last_y;
    if (dirty || moved)
      last_change = now;
    // Motion leaves compression loss behind. Sharpen the last captured picture
    // once the desktop pauses, as fast as the video budget allows.
    else if (regional && video_ready && !key_due &&
             now - last_change >= UINT64_C(150000000) &&
             video_can_refine(video, now)) {
      const XImage *shown = buffers[index ^ 1];
      uint64_t timestamp = htole64((now - start) / 1000);
      if (!emit_raster_picture(raster, video, shown, timestamp) &&
          !emit_video(video, shown, VIDEO_REFINE, now, timestamp))
        return 1;
      last_emit = now;
      continue;
    }
    if (!key_due && !heartbeat && !dirty && !moved)
      continue;
    // Coalesce very rapid updates without repeatedly encoding a partial
    // repaint.
    uint64_t deadline = last_capture + interval;
    if (now < video_until && video_overloaded(video, now))
      deadline += interval;
    if (now < deadline) {
      struct timespec t = {deadline / 1000000000, deadline % 1000000000};
      clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &t, NULL);
    }
    // Consume the accumulated damage atomically. Notifications alone only
    // describe the first repaint since the previous subtraction.
    struct rows changed = {height, 0};
    if (dirty) {
      XDamageSubtract(display, damage, None, parts);
      XRectangle bounds = {0};
      int count = 0;
      XRectangle *rects =
          XFixesFetchRegionAndBounds(display, parts, &count, &bounds);
      if (rects && count > 0 && bounds.height && bounds.y >= 0 &&
          bounds.y + bounds.height <= height) {
        include_rows(&changed, bounds.y, bounds.y + bounds.height);
        for (int i = 0; i < count; i++)
          video_damage(video, rects[i].x, rects[i].y, rects[i].width,
                       rects[i].height);
      } else {
        include_rows(&changed, 0, height);
        video_damage(video, 0, 0, width, height);
      }
      XFree(rects);
    }
    if (moved) {
      // The cursor is painted locally and doesn't generate XDamage.
      video_damage(video, last_x, last_y, 8, 16);
      video_damage(video, x, y, 8, 16);
    }
    if (key_due || heartbeat || !pointer || y < 0 || y >= height ||
        last_y < 0 || last_y >= height)
      include_rows(&changed, 0, height);
    else if (moved) {
      include_rows(&changed, last_y, last_y + 16);
      include_rows(&changed, y, y + 16);
      if (changed.bottom > height)
        changed.bottom = height;
    }
    // The destination buffer is two frames old. Refresh both generations
    // of damage, retaining full scanline stride for XShm and the encoder.
    struct rows refresh = changed;
    include_rows(&refresh, stale.top, stale.bottom);
    stale = changed;
    last_capture = monotonic_ns();
    last_x = x;
    last_y = y;
    XImage *image = buffers[index];
    const uint8_t *previous = (const uint8_t *)buffers[index ^ 1]->data;
    XImage band = *image;
    band.data += refresh.top * image->bytes_per_line;
    band.height = refresh.bottom - refresh.top;
    if (!XShmGetImage(display, root, &band, 0, refresh.top, AllPlanes))
      return 1;
    if (pointer) {
      for (int dy = 0; dy < 16 && y + dy < height && y + dy >= 0; dy++) {
        for (int dx = 0; dx <= dy / 2 && x + dx < width && x + dx >= 0; dx++) {
          uint32_t *row =
              (uint32_t *)(image->data + (y + dy) * image->bytes_per_line);
          row[x + dx] =
              dx == 0 || dx == dy / 2 || dy == 15 ? 0x101010 : 0xffffff;
        }
      }
    }
    uint64_t timestamp = htole64((monotonic_ns() - start) / 1000);
    // Searching a video-like change for scrolling costs more than it saves.
    // Look for the end of it a few times per hold period.
    bool probe = !regional || last_capture >= video_until ||
                 last_capture >= next_probe;
    size_t patch_size =
        !key_due && probe
            ? zuse_patch((const uint32_t *)image->data,
                         (const uint32_t *)previous, image->bytes_per_line,
                         width, height, &last_shift, patch, PATCH_LIMIT,
                         regional, refresh.top, refresh.bottom)
            : 0;
    // Stay on video across mixed scrolling and repaint bursts. Each switch to
    // patches makes viewers read their canvas back from the decoder.
    if (regional && !key_due) {
      if (probe && !patch_size) {
        video_until = last_capture + UINT64_C(500000000);
        next_probe = last_capture + UINT64_C(100000000);
      }
      if (last_capture < video_until)
        patch_size = 0;
    }
    if (patch_size) {
      // Suppress unchanged updates between heartbeats.
      if (patch_size > 2 || patch[0] || patch[1] || heartbeat) {
        const uint8_t *payload;
        size_t bytes = raster_compress(raster, patch, patch_size, &payload);
        if (!bytes || !emit(UINT32_C(0x40000000), timestamp, payload, bytes))
          return 1;
        last_emit = last_capture;
        sent_patch = 1;
      }
    } else {
      bool keyframe = key_due || (regional ? !video_ready : sent_patch);
      if (regional && key_due &&
          emit_raster_picture(raster, video, image, timestamp)) {
        video_ready = false;
        sent_patch = 1;
      } else {
        if (!emit_video(video, image, keyframe ? VIDEO_KEYFRAME : VIDEO_MOTION,
                        last_capture, timestamp))
          return 1;
        video_ready = true;
        sent_patch = 0;
      }
      last_emit = last_capture;
      if (keyframe)
        last_key = last_capture;
    }
    index ^= 1;
  }
}
