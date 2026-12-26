#pragma once

#include <X11/Xlib.h>
#include <stdbool.h>
#include <stdint.h>

struct video_encoder;
struct video_packet {
  const uint8_t *data;
  int bytes;
  bool keyframe;
};
enum video_kind { VIDEO_MOTION, VIDEO_KEYFRAME, VIDEO_REFINE };

// Lives for the life of the per-display capture process.
struct video_encoder *video_create(int width, int height);
// Record pixels that changed since the last encoded picture. Marks accumulate
// while patches are being sent, so the next picture can still be predicted.
void video_damage(struct video_encoder *, int x, int y, int width, int height);
// True when the budget allows another refinement of a picture that still shows
// compression loss.
bool video_can_refine(const struct video_encoder *, uint64_t now);
// True when even the coarsest pictures outrun the target bitrate. Capture less
// often instead of queueing stale frames on the viewer's link.
bool video_overloaded(const struct video_encoder *, uint64_t now);
// The picture shown to viewers was replaced by a lossless one.
void video_settled(struct video_encoder *);
bool video_encode(struct video_encoder *, const XImage *, enum video_kind,
                  uint64_t now, struct video_packet *);
