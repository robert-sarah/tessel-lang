// Naive C reference: matmul 1024x1024 f32, identical LCG fill.
// Build: gcc/clang -O3 -o naive_matmul naive_matmul.c -lm
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <time.h>

static uint64_t lcg_next(uint64_t x) {
    return x * 6364136223846793005ULL + 1442695040888963407ULL;
}
static float fill_val(int i) { return (float)(lcg_next(i) % 1024); }

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000.0 + ts.tv_nsec * 1e-6;
}

#define N 1024

int main(void) {
    float *A = malloc(N*N*sizeof(float));
    float *B = malloc(N*N*sizeof(float));
    float *C = malloc(N*N*sizeof(float));
    for (int i = 0; i < N*N; i++) A[i] = fill_val(i);
    for (int i = 0; i < N*N; i++) B[i] = fill_val(i + 1);
    for (int i = 0; i < N*N; i++) C[i] = 0.0f;

    for (int rep = 0; rep < 2; rep++) {
        double t0 = now_ms();
        for (int i = 0; i < N; i++)
            for (int j = 0; j < N; j++) {
                float s = 0.0f;
                for (int k = 0; k < N; k++)
                    s += A[i*N + k] * B[k*N + j];
                C[i*N + j] = s;
            }
        printf("naive C matmul %dx%d : %.2f ms\n", N, N, now_ms() - t0);
    }
    printf("  (C[0] = %f)\n", C[0]);
    free(A); free(B); free(C);
    return 0;
}
