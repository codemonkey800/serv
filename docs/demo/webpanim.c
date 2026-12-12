// Raw RGBA frames on stdin -> animated WebP, through libwebp's WebPAnimEncoder.
//
//   webpanim W H FPS QUALITY KMIN KMAX OUT.webp < frames.rgba
//
// ffmpeg's libwebp_anim can't set the keyframe interval or mixed mode, and its sub-frames leave faint copies
// of moved and faded UI on the dark ground. Here every KMIN..KMAX frames is a keyframe, and each frame may be
// lossy or lossless (allow_mixed), which clears that residue at about the same size.
// Build: cc -O2 -o webpanim docs/demo/webpanim.c -lwebpmux -lwebp   (docs/demo/encode.sh does this)
#include <stdio.h>
#include <stdlib.h>
#include <webp/encode.h>
#include <webp/mux.h>

int main(int argc, char **argv) {
  if (argc != 8) {
    fprintf(stderr, "usage: webpanim W H FPS QUALITY KMIN KMAX OUT.webp < frames.rgba\n");
    return 2;
  }
  int w = atoi(argv[1]), h = atoi(argv[2]), fps = atoi(argv[3]);
  WebPAnimEncoderOptions ao;
  WebPAnimEncoderOptionsInit(&ao);
  ao.allow_mixed = 1;
  ao.kmin = atoi(argv[5]);
  ao.kmax = atoi(argv[6]);
  ao.anim_params.loop_count = 0;
  WebPAnimEncoder *enc = WebPAnimEncoderNew(w, h, &ao);
  WebPConfig cfg;
  WebPConfigInit(&cfg);
  cfg.quality = atof(argv[4]);
  cfg.method = 6;
  if (!enc || !WebPValidateConfig(&cfg)) { fprintf(stderr, "bad options\n"); return 1; }

  size_t n = (size_t)w * h * 4;
  unsigned char *buf = malloc(n);
  int i = 0;
  while (fread(buf, 1, n, stdin) == n) {
    WebPPicture pic;
    WebPPictureInit(&pic);
    pic.width = w;
    pic.height = h;
    pic.use_argb = 1;
    if (!WebPPictureImportRGBA(&pic, buf, w * 4) ||
        !WebPAnimEncoderAdd(enc, &pic, (int)((long)i * 1000 / fps), &cfg)) {
      fprintf(stderr, "frame %d failed\n", i);
      return 1;
    }
    WebPPictureFree(&pic);
    i++;
  }
  WebPAnimEncoderAdd(enc, NULL, (int)((long)i * 1000 / fps), &cfg);
  WebPData out;
  WebPDataInit(&out);
  if (!WebPAnimEncoderAssemble(enc, &out)) { fprintf(stderr, "assemble failed\n"); return 1; }
  FILE *f = fopen(argv[7], "wb");
  if (!f || fwrite(out.bytes, 1, out.size, f) != out.size) { perror(argv[7]); return 1; }
  fclose(f);
  fprintf(stderr, "%d frames, %zu bytes -> %s\n", i, out.size, argv[7]);
  WebPDataClear(&out);
  WebPAnimEncoderDelete(enc);
  free(buf);
  return 0;
}
