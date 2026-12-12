// Decoded-frame check for animated WebPs: decodes the clip with libwebp and diffs it against the frames it was
// encoded from, on flat dark areas, where faint copies of earlier frames (ghosting) show up.
//
//   webpcheck W H FPS CLIP.webp [DECODED.rgba] < frames.rgba     (docs/demo/check-webp.sh does this)
//
// stdin is the encoder's exact input: raw RGBA frames, W*H*4 bytes each. The clip is decoded with
// WebPAnimDecoder, which is what browsers use. It stores fewer frames than the source, because held frames
// are merged. Source frame i (at i * 1000 / FPS ms, the same integer maths as webpanim.c) is compared with
// the first decoded frame whose end timestamp is later than that time.
//
// Mask: a 16x16 block counts when its brightest pixel has luma under 64 and its luma range is 4 or less, and
// all eight neighbouring blocks pass the same test. That keeps lossy ringing around text and edges out of the
// numbers. Per source frame it prints the largest per-channel error on the mask and the pixels over 3. A frame
// is a hold when its source is identical to the previous source frame. The loop seam compares the decoded
// last frame with decoded frame 0 on mask pixels where the two source frames are equal.
//
// stdout: one TSV row per source frame, then a "seam" row. Columns: frame, ms, decoded frame, hold (0/1),
// mask pixels, max error, pixels over 3. stderr: a summary. Exit 1 when the structure is wrong (canvas size,
// loop count, total duration). Optional DECODED.rgba gets libwebp's decoded frames, one per source frame.
// Build: cc -O2 -o webpcheck docs/demo/webpcheck.c -lwebpdemux -lwebp   (check-webp.sh does this)
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <webp/decode.h>
#include <webp/demux.h>

#define BLOCK 16
#define DARK 64
#define FLAT 4

static int luma(const uint8_t *p) { return (299 * p[0] + 587 * p[1] + 114 * p[2]) / 1000; }

// Fills ok[by * bw + bx] with 1 for blocks that are dark, flat and surrounded by dark flat blocks.
static void mask_blocks(const uint8_t *f, int w, int h, int bw, int bh, uint8_t *ok, uint8_t *tmp) {
  (void)h;
  for (int by = 0; by < bh; by++)
    for (int bx = 0; bx < bw; bx++) {
      int lo = 255, hi = 0;
      for (int y = 0; y < BLOCK; y++) {
        const uint8_t *row = f + ((size_t)(by * BLOCK + y) * w + bx * BLOCK) * 4;
        for (int x = 0; x < BLOCK; x++) {
          int l = luma(row + x * 4);
          if (l < lo) lo = l;
          if (l > hi) hi = l;
        }
      }
      tmp[by * bw + bx] = hi < DARK && hi - lo <= FLAT;
    }
  for (int by = 0; by < bh; by++)
    for (int bx = 0; bx < bw; bx++) {
      int all = 1;
      for (int dy = -1; dy <= 1 && all; dy++)
        for (int dx = -1; dx <= 1; dx++) {
          int y = by + dy, x = bx + dx;
          if (y < 0 || y >= bh || x < 0 || x >= bw || !tmp[y * bw + x]) { all = 0; break; }
        }
      ok[by * bw + bx] = all;
    }
}

typedef struct { long px; int max; long over3; } Diff;

// Compares a and b on the pixels of blocks marked in ok (and, when eq is set, where eq's two frames match).
static Diff diff_masked(const uint8_t *a, const uint8_t *b, const uint8_t *ok, const uint8_t *ok2,
                        const uint8_t *eqa, const uint8_t *eqb, int w, int bw, int bh) {
  Diff d = {0, 0, 0};
  for (int by = 0; by < bh; by++)
    for (int bx = 0; bx < bw; bx++) {
      if (!ok[by * bw + bx] || (ok2 && !ok2[by * bw + bx])) continue;
      for (int y = 0; y < BLOCK; y++) {
        size_t o = ((size_t)(by * BLOCK + y) * w + bx * BLOCK) * 4;
        for (int x = 0; x < BLOCK; x++, o += 4) {
          if (eqa && memcmp(eqa + o, eqb + o, 4)) continue;
          int worst = 0;
          for (int c = 0; c < 3; c++) {
            int e = abs((int)a[o + c] - (int)b[o + c]);
            if (e > worst) worst = e;
          }
          d.px++;
          if (worst > d.max) d.max = worst;
          if (worst > 3) d.over3++;
        }
      }
    }
  return d;
}

int main(int argc, char **argv) {
  if (argc != 5 && argc != 6) {
    fprintf(stderr, "usage: webpcheck W H FPS CLIP.webp [DECODED.rgba] < frames.rgba\n");
    return 2;
  }
  int w = atoi(argv[1]), h = atoi(argv[2]), fps = atoi(argv[3]);
  if (w <= 0 || h <= 0 || fps <= 0) {
    fprintf(stderr, "webpcheck: W, H and FPS must be positive integers (got %s %s %s)\n", argv[1], argv[2], argv[3]);
    return 2;
  }
  int bw = w / BLOCK, bh = h / BLOCK;
  size_t n = (size_t)w * h * 4;

  FILE *cf = fopen(argv[4], "rb");
  if (!cf) { perror(argv[4]); return 2; }
  fseek(cf, 0, SEEK_END);
  long csize = ftell(cf);
  fseek(cf, 0, SEEK_SET);
  uint8_t *cbytes = malloc(csize);
  if (fread(cbytes, 1, csize, cf) != (size_t)csize) { perror(argv[4]); return 2; }
  fclose(cf);

  WebPAnimDecoderOptions dopt;
  WebPAnimDecoderOptionsInit(&dopt);
  dopt.color_mode = MODE_RGBA;
  dopt.use_threads = 1;
  WebPData data = {cbytes, (size_t)csize};
  WebPAnimDecoder *dec = WebPAnimDecoderNew(&data, &dopt);
  if (!dec) { fprintf(stderr, "webpcheck: %s is not a decodable animated WebP\n", argv[4]); return 2; }
  WebPAnimInfo info;
  WebPAnimDecoderGetInfo(dec, &info);
  // Every buffer below is w*h*4 and the decoder's frames are canvas-sized, so a mismatch ends the run here.
  if ((int)info.canvas_width != w || (int)info.canvas_height != h) {
    fprintf(stderr, "webpcheck: structure: canvas %ux%u (want %dx%d): FAIL\n", info.canvas_width, info.canvas_height, w, h);
    return 1;
  }
  FILE *outf = argc == 6 ? fopen(argv[5], "wb") : NULL;
  if (argc == 6 && !outf) { perror(argv[5]); return 2; }

  uint8_t *src = malloc(n), *prev = malloc(n), *src0 = malloc(n), *dec0 = malloc(n), *cur = malloc(n);
  uint8_t *ok = malloc((size_t)bw * bh), *ok0 = malloc((size_t)bw * bh), *tmp = malloc((size_t)bw * bh);
  uint8_t *dcur = NULL;  // libwebp's buffer for the current decoded frame; valid until the next GetNext
  int dts = 0, didx = -1, dend = 0;
  int i = 0, ended = 0;
  long ms = 0;
  int worst_hold = 0, worst_move = 0;
  long hold_frames = 0, move_frames = 0;
  size_t got;
  while ((got = fread(src, 1, n, stdin)) == n) {
    ms = (long)i * 1000 / fps;
    while (!ended && (didx < 0 || dts <= ms)) {
      if (!WebPAnimDecoderHasMoreFrames(dec)) { ended = 1; break; }
      if (!WebPAnimDecoderGetNext(dec, &dcur, &dts)) { fprintf(stderr, "webpcheck: decode failed\n"); return 2; }
      didx++;
    }
    if (didx < 0) { fprintf(stderr, "webpcheck: no decoded frames\n"); return 2; }
    dend = dts;
    memcpy(cur, dcur, n);
    int hold = i > 0 && !memcmp(src, prev, n);
    mask_blocks(src, w, h, bw, bh, ok, tmp);
    Diff d = diff_masked(cur, src, ok, NULL, NULL, NULL, w, bw, bh);
    printf("%d\t%ld\t%d\t%d\t%ld\t%d\t%ld\n", i, ms, didx, hold, d.px, d.max, d.over3);
    if (hold) { hold_frames++; if (d.max > worst_hold) worst_hold = d.max; }
    else { move_frames++; if (d.max > worst_move) worst_move = d.max; }
    if (outf) fwrite(cur, 1, n, outf);
    if (i == 0) {
      memcpy(src0, src, n);
      memcpy(dec0, cur, n);
      memcpy(ok0, ok, (size_t)bw * bh);
    }
    memcpy(prev, src, n);
    i++;
  }
  if (got != 0) { fprintf(stderr, "webpcheck: stdin ends in a partial frame (%zu of %zu bytes)\n", got, n); return 2; }
  if (i == 0) { fprintf(stderr, "webpcheck: no source frames on stdin\n"); return 2; }

  // The loop seam: what the viewer sees when the last frame is followed by frame 0.
  Diff s = diff_masked(cur, dec0, ok, ok0, prev, src0, w, bw, bh);
  printf("seam\t-\t-\t-\t%ld\t%d\t%ld\n", s.px, s.max, s.over3);

  long want = (long)i * 1000 / fps;
  int bad = 0;
  if (info.loop_count != 0) bad = 1;
  if (dend != want || ended != 0 || WebPAnimDecoderHasMoreFrames(dec)) bad = 1;
  fprintf(stderr, "structure: canvas %ux%u (want %dx%d), loop count %u (want 0), duration %d ms (want %ld), "
          "%u stored frames for %d source frames: %s\n", info.canvas_width, info.canvas_height, w, h,
          info.loop_count, dend, want, info.frame_count, i, bad ? "FAIL" : "ok");
  fprintf(stderr, "holds: %ld frames, mask max %d | moving: %ld frames, mask max %d | seam: max %d, "
          "%ld of %ld mask pixels over 3\n", hold_frames, worst_hold, move_frames, worst_move, s.max, s.over3,
          s.px);
  if (outf) fclose(outf);
  WebPAnimDecoderDelete(dec);
  return bad;
}
