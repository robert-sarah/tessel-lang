// Naive C reference: blur 1024x1024x3 (clamp), identical LCG fill.
// Build: gcc/clang -O3 -o naive_blur naive_blur.c -lm
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <time.h>

static int64_t lcg_next(int64_t x) {
    return x * 6364136223846793005LL + 1442695040888963407LL;
}
static uint8_t fill_val(int i) { return (uint8_t)(lcg_next(i) % 1024); }

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000.0 + ts.tv_nsec * 1e-6;
}

#define H 1024
#define W 1024
#define CH 3

static inline uint8_t at(const uint8_t *img, int i, int j, int c) {
    if (i < 0) i = 0;
    if (i >= H) i = H - 1;
    if (j < 0) j = 0;
    if (j >= W) j = W - 1;
    return img[(i*W + j)*CH + c];
}

int main(void) {
    uint8_t *img = malloc(H*W*CH), *out = malloc(H*W*CH);
    for (int i = 0; i < H*W*CH; i++) img[i] = fill_val(i);
    for (int i = 0; i < H*W*CH; i++) out[i] = fill_val(i);

    double best = 1e18;
    for (int rep = 0; rep < 3; rep++) {
        double t0 = now_ms();
        for (int i = 0; i < H; i++)
            for (int j = 0; j < W; j++)
                for (int c = 0; c < CH; c++) {
                    int s = at(img,i-1,j,c) + at(img,i+1,j,c)
                          + at(img,i,j-1,c) + at(img,i,j+1,c);
                    out[(i*W+j)*CH+c] = (uint8_t)(s / 4);
                }
        double dt = now_ms() - t0;
        if (dt < best) best = dt;
    }
    printf("naive C blur %dx%dx%d : %.2f ms\n", H, W, CH, best);
    printf("  (out[0] = %d)\n", out[0]);
    free(img); free(out);
    return 0;
}
