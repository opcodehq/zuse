// H.264 for updates that are too large or too complex for exact patches.
// Only damaged macroblocks are converted and analysed.
#include "video.h"
#include <libyuv/convert.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <x264.h>

// H.264 stops at 51. x264 denoises its input for the values above that, which
// keeps full-screen motion on budget without dropping frames.
enum { MB = 16, QP_BEST = 18, QP_MOTION = 20, QP_KEY = 28, QP_WORST = 69 };
// Panning copies pixels out of earlier pictures. A periodic sharper picture
// gives later ones a clean source, without the cost of a keyframe.
enum { REFERENCE_PERIOD = 30, REFERENCE_GAIN = 5 };
static const double BYTES_PER_NS = 4e6 / 8 / 1e9; // 4 Mbit/s
static const double FRAME_NS = 1e9 / 60;

struct video_encoder {
  x264_t *x264;
  x264_picture_t input;
  int width, height, columns, rows;
  // X264_MBINFO_CONSTANT for each macroblock unchanged since the last picture.
  uint8_t *constant;
  double backlog;    // bytes sent beyond the target rate
  double complexity; // bytes * quantizer step per damaged macroblock
  uint64_t updated;
  int motion_qp, shown_qp;
  unsigned motion_frames;
};

static double quantizer(int qp) { return exp2((qp - 12) / 6.0); }

static int clamp(int n, int low, int high) {
  return n < low ? low : n > high ? high : n;
}

struct video_encoder *video_create(int width, int height) {
  struct video_encoder *v = calloc(1, sizeof(*v));
  if (!v)
    return NULL;
  v->width = width;
  v->height = height;
  v->columns = (width + MB - 1) / MB;
  v->rows = (height + MB - 1) / MB;
  v->constant = calloc(v->columns, v->rows);
  v->motion_qp = QP_KEY;
  v->shown_qp = QP_BEST;
  x264_param_t config;
  if (!v->constant ||
      x264_param_default_preset(&config, "ultrafast", "zerolatency") < 0)
    return NULL;
  config.i_width = width;
  config.i_height = height;
  config.i_csp = X264_CSP_I420;
  config.i_fps_num = 60;
  config.i_fps_den = 1;
  config.i_threads = 2;
  config.i_keyint_max = X264_KEYINT_MAX_INFINITE; // The caller asks for these.
  config.b_repeat_headers = 1;
  config.b_annexb = 1;
  config.i_log_level = X264_LOG_ERROR;
  // libyuv converts sRGB with the BT.601 matrix. Browsers assume BT.709 for
  // unlabelled HD video, which visibly shifts colors.
  config.vui.i_colorprim = 1;
  config.vui.i_transfer = 13;
  config.vui.i_colmatrix = 6;
  config.vui.b_fullrange = 0;
  config.analyse.b_mb_info = 1;
  // Each picture gets an explicit quantizer below. Bitrate modes make x264
  // analyse a downscaled copy of the entire desktop first. Constant-quantizer
  // mode clamps overrides to its I..B range, so open that range fully.
  config.rc.i_rc_method = X264_RC_CQP;
  config.rc.i_qp_constant = 34;
  config.rc.f_ip_factor = quantizer(34) / quantizer(QP_BEST);
  config.rc.f_pb_factor = quantizer(QP_WORST) / quantizer(34);
  // Bitrate modes also seed motion search from that lookahead. A wider search
  // of the damaged blocks alone finds better matches for less work.
  config.analyse.i_me_method = X264_ME_UMH;
  if (x264_param_apply_profile(&config, "baseline") < 0 ||
      x264_picture_alloc(&v->input, X264_CSP_I420, width, height) < 0)
    return NULL;
  v->input.prop.mb_info = v->constant;
  v->x264 = x264_encoder_open(&config);
  return v->x264 ? v : NULL;
}

void video_damage(struct video_encoder *v, int x, int y, int width,
                  int height) {
  int left = clamp(x, 0, v->width), right = clamp(x + width, 0, v->width);
  int top = clamp(y, 0, v->height), bottom = clamp(y + height, 0, v->height);
  if (left >= right || top >= bottom)
    return;
  int first = left / MB, count = (right - 1) / MB - first + 1;
  for (int row = top / MB; row <= (bottom - 1) / MB; row++)
    memset(v->constant + row * v->columns + first, 0, count);
}

static double backlog_at(const struct video_encoder *v, uint64_t now) {
  double left = v->backlog - (double)(now - v->updated) * BYTES_PER_NS;
  return left > 0 ? left : 0;
}

bool video_can_refine(const struct video_encoder *v, uint64_t now) {
  return v->shown_qp > QP_BEST && backlog_at(v, now) == 0;
}

bool video_overloaded(const struct video_encoder *v, uint64_t now) {
  return v->motion_qp == QP_WORST && backlog_at(v, now) > 1e8 * BYTES_PER_NS;
}

void video_settled(struct video_encoder *v) { v->shown_qp = QP_BEST; }

// Convert each run of damaged macroblocks. Returns the damaged count.
static int convert(struct video_encoder *v, const XImage *image) {
  x264_image_t *out = &v->input.img;
  int damaged = 0;
  for (int row = 0; row < v->rows; row++) {
    const uint8_t *flags = v->constant + row * v->columns;
    int y = row * MB, lines = v->height - y < MB ? v->height - y : MB;
    for (int column = 0; column < v->columns; column++) {
      if (flags[column])
        continue;
      int first = column;
      while (column < v->columns && !flags[column])
        column++;
      damaged += column - first;
      int x = first * MB;
      int end = column * MB < v->width ? column * MB : v->width;
      if (ARGBToI420(
              (const uint8_t *)image->data + y * image->bytes_per_line + x * 4,
              image->bytes_per_line, out->plane[0] + y * out->i_stride[0] + x,
              out->i_stride[0], out->plane[1] + y / 2 * out->i_stride[1] + x / 2,
              out->i_stride[1], out->plane[2] + y / 2 * out->i_stride[2] + x / 2,
              out->i_stride[2], end - x, lines))
        return -1;
    }
  }
  return damaged;
}

// Predict the size of this picture from the damaged area and the bytes recent
// pictures spent per macroblock. A slower source may use up to two frame slots.
static int choose_motion_qp(const struct video_encoder *v, int damaged,
                            double elapsed_ns) {
  if (!damaged || v->complexity <= 0)
    return v->motion_qp;
  double slot = fmin(fmax(elapsed_ns, FRAME_NS), 2 * FRAME_NS) * BYTES_PER_NS;
  double share = fmax(0.5, 1.2 - v->backlog / (FRAME_NS * BYTES_PER_NS) / 10);
  int qp = (int)lround(
      12 + 6 * log2(v->complexity * damaged / (slot * share)));
  return clamp(clamp(qp, v->motion_qp - 2, v->motion_qp + 10), QP_MOTION,
               QP_WORST);
}

bool video_encode(struct video_encoder *v, const XImage *image,
                  enum video_kind kind, uint64_t now,
                  struct video_packet *packet) {
  int damaged = convert(v, image);
  if (damaged < 0)
    return false;
  double elapsed = (double)(now - v->updated);
  v->backlog = backlog_at(v, now);
  v->updated = now;
  bool motion = kind == VIDEO_MOTION && damaged;
  int planned = choose_motion_qp(v, damaged, elapsed);
  bool reference = motion && v->motion_frames++ % REFERENCE_PERIOD == 0;
  int qp = kind == VIDEO_KEYFRAME ? QP_KEY
           : kind == VIDEO_REFINE ? clamp(v->shown_qp - 5, QP_BEST, QP_WORST)
           : reference ? clamp(planned - REFERENCE_GAIN, QP_BEST, QP_WORST)
                       : planned;
  v->input.i_type = kind == VIDEO_KEYFRAME ? X264_TYPE_IDR : X264_TYPE_P;
  v->input.i_qpplus1 = qp + 1;
  x264_picture_t output;
  x264_nal_t *nals;
  int count;
  int bytes = x264_encoder_encode(v->x264, &nals, &count, &v->input, &output);
  if (bytes <= 0) // Zero-latency encoding returns every picture immediately.
    return false;
  v->input.i_pts++;
  memset(v->constant, X264_MBINFO_CONSTANT, (size_t)v->columns * v->rows);
  v->backlog += bytes;
  v->shown_qp = qp;
  if (motion)
    v->motion_qp = planned;
  if (motion && !reference) {
    double sample = bytes * quantizer(qp) / damaged;
    v->complexity =
        v->complexity > 0 ? v->complexity * 0.6 + sample * 0.4 : sample;
  }
  *packet = (struct video_packet){nals[0].p_payload, bytes, output.b_keyframe};
  return true;
}
