/* Test-only C99 harness verifying PROT_NONE guarded buffers, concurrent pthreads, and caught boundary faults. */
#define _POSIX_C_SOURCE 200809L

#include "lighttracker.h"

#include <dirent.h>
#include <errno.h>
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

typedef struct {
    void *base;
    size_t map_len;
    void *ptr;
    size_t byte_len;
} guarded_buf;

static int alloc_guarded(size_t byte_len, size_t align, guarded_buf *out) {
    long page_l = sysconf(_SC_PAGESIZE);
    size_t page;
    size_t data_pages;
    size_t data_bytes;
    size_t total;
    void *base;
    uint8_t *guard;
    uint8_t *ptr;

    if (page_l <= 0 || align == 0) {
        return -1;
    }
    page = (size_t)page_l;
    data_pages = byte_len == 0 ? 1 : (byte_len + page - 1) / page;
    data_bytes = data_pages * page;
    total = data_bytes + page;
    base = mmap(NULL, total, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (base == MAP_FAILED) {
        return -1;
    }
    guard = (uint8_t *)base + data_bytes;
    if (mprotect(guard, page, PROT_NONE) != 0) {
        munmap(base, total);
        return -1;
    }
    ptr = guard - byte_len;
    if (((uintptr_t)ptr % align) != 0) {
        munmap(base, total);
        return -1;
    }
    out->base = base;
    out->map_len = total;
    out->ptr = ptr;
    out->byte_len = byte_len;
    return 0;
}

static void free_guarded(guarded_buf *g) {
    if (g->base != NULL) {
        munmap(g->base, g->map_len);
        g->base = NULL;
        g->map_len = 0;
        g->ptr = NULL;
        g->byte_len = 0;
    }
}

static int read_file_guarded(const char *path, guarded_buf *out) {
    struct stat st;
    FILE *fp;
    size_t len;

    if (stat(path, &st) != 0 || st.st_size < 0) {
        return -1;
    }
    len = (size_t)st.st_size;
    if (alloc_guarded(len, 1, out) != 0) {
        return -1;
    }
    fp = fopen(path, "rb");
    if (fp == NULL) {
        free_guarded(out);
        return -1;
    }
    if (len > 0 && fread(out->ptr, 1, len, fp) != len) {
        fclose(fp);
        free_guarded(out);
        return -1;
    }
    fclose(fp);
    return 0;
}

static int cmp_str_ptr(const void *a, const void *b) {
    const char *const *sa = (const char *const *)a;
    const char *const *sb = (const char *const *)b;
    return strcmp(*sa, *sb);
}

static int cmd_guarded(const char *corpus_dir) {
    static const size_t BLOCKS[5] = {1, 7, 128, 4096, 8192};
    guarded_buf f32_bufs[5];
    guarded_buf i16_bufs[5];
    DIR *dir;
    struct dirent *ent;
    char **paths = NULL;
    size_t count = 0;
    size_t cap = 0;
    size_t idx;
    size_t b;
    int rc = 1;

    memset(f32_bufs, 0, sizeof(f32_bufs));
    memset(i16_bufs, 0, sizeof(i16_bufs));
    for (b = 0; b < 5; b++) {
        if (alloc_guarded(BLOCKS[b] * 2 * sizeof(float), sizeof(float), &f32_bufs[b]) != 0 ||
            alloc_guarded(BLOCKS[b] * 2 * sizeof(int16_t), sizeof(int16_t), &i16_bufs[b]) != 0) {
            fprintf(stderr, "c_harness: failed to allocate guarded output buffers\n");
            goto cleanup;
        }
    }

    dir = opendir(corpus_dir);
    if (dir == NULL) {
        fprintf(stderr, "c_harness: opendir '%s' failed: %s\n", corpus_dir, strerror(errno));
        goto cleanup;
    }
    while ((ent = readdir(dir)) != NULL) {
        size_t plen;
        char *full;
        struct stat st;
        if (ent->d_name[0] == '.') {
            continue;
        }
        plen = strlen(corpus_dir) + 1 + strlen(ent->d_name) + 1;
        full = (char *)malloc(plen);
        if (full == NULL) {
            closedir(dir);
            goto cleanup;
        }
        snprintf(full, plen, "%s/%s", corpus_dir, ent->d_name);
        if (stat(full, &st) != 0 || !S_ISREG(st.st_mode)) {
            free(full);
            continue;
        }
        if (count == cap) {
            size_t next_cap = cap == 0 ? 64 : cap * 2;
            char **grown = (char **)realloc(paths, next_cap * sizeof(char *));
            if (grown == NULL) {
                free(full);
                closedir(dir);
                goto cleanup;
            }
            paths = grown;
            cap = next_cap;
        }
        paths[count++] = full;
    }
    closedir(dir);
    if (count == 0) {
        fprintf(stderr, "c_harness: no files in '%s'\n", corpus_dir);
        goto cleanup;
    }
    qsort(paths, count, sizeof(char *), cmp_str_ptr);

    for (idx = 0; idx < count; idx++) {
        guarded_buf input;
        int32_t probe_res = LT_PROBE_NO;
        uint32_t probe_fmt = 0;
        int32_t open_st = LT_OK;
        uint32_t open_fmt = 0;
        uint64_t expected_frames = 0;
        uint64_t f32_frames = 0;
        uint64_t i16_frames = 0;
        lt_module *mod;
        size_t step;

        if (read_file_guarded(paths[idx], &input) != 0) {
            fprintf(stderr, "c_harness: read_file_guarded failed on '%s'\n", paths[idx]);
            goto cleanup;
        }
        if (lt_probe((const uint8_t *)input.ptr, input.byte_len, (uint64_t)input.byte_len, 1u,
                     &probe_res, &probe_fmt) != LT_OK ||
            probe_res != LT_PROBE_YES) {
            fprintf(stderr, "c_harness: lt_probe failed on '%s'\n", paths[idx]);
            free_guarded(&input);
            goto cleanup;
        }
        mod = lt_open((const uint8_t *)input.ptr, input.byte_len, &open_st, &open_fmt);
        free_guarded(&input);
        if (mod == NULL || open_st != LT_OK || open_fmt != probe_fmt) {
            fprintf(stderr, "c_harness: lt_open failed on '%s' (st=%ld)\n", paths[idx], (long)open_st);
            goto cleanup;
        }
        if (lt_measure_pass_frames(mod, 48000u, &expected_frames) != LT_OK ||
            lt_start(mod, 48000u, LT_MODE_ONCE, 100.0) != LT_OK) {
            lt_close(mod);
            goto cleanup;
        }
        step = idx % 5;
        for (;;) {
            size_t slot = step % 5;
            size_t got = 0;
            if (lt_read_f32(mod, (float *)f32_bufs[slot].ptr, BLOCKS[slot], &got) != LT_OK) {
                lt_close(mod);
                goto cleanup;
            }
            if (got == 0) {
                break;
            }
            f32_frames += (uint64_t)got;
            step++;
        }
        if (lt_start(mod, 48000u, LT_MODE_ONCE, 100.0) != LT_OK) {
            lt_close(mod);
            goto cleanup;
        }
        step = (idx + 2) % 5;
        for (;;) {
            size_t slot = step % 5;
            size_t got = 0;
            if (lt_read_i16(mod, (int16_t *)i16_bufs[slot].ptr, BLOCKS[slot], &got) != LT_OK) {
                lt_close(mod);
                goto cleanup;
            }
            if (got == 0) {
                break;
            }
            i16_frames += (uint64_t)got;
            step++;
        }
        if (f32_frames != expected_frames || i16_frames != expected_frames) {
            fprintf(stderr, "c_harness: frame mismatch on '%s' (f32=%llu i16=%llu exp=%llu)\n",
                    paths[idx], (unsigned long long)f32_frames,
                    (unsigned long long)i16_frames, (unsigned long long)expected_frames);
            lt_close(mod);
            goto cleanup;
        }
        if (lt_close(mod) != LT_OK) {
            goto cleanup;
        }
    }

    printf("GUARDED_PASS files=%zu\n", count);
    rc = 0;

cleanup:
    for (idx = 0; idx < count; idx++) {
        free(paths[idx]);
    }
    free(paths);
    for (b = 0; b < 5; b++) {
        free_guarded(&f32_bufs[b]);
        free_guarded(&i16_bufs[b]);
    }
    return rc;
}

static int cmd_guarded_overflow(const char *path, const char *fmt) {
    const size_t frames = 64;
    int is_i16;
    guarded_buf input;
    guarded_buf output;
    int32_t st = LT_OK;
    lt_module *mod;
    size_t got = 0;

    if (strcmp(fmt, "f32") == 0) {
        is_i16 = 0;
    } else if (strcmp(fmt, "i16") == 0) {
        is_i16 = 1;
    } else {
        fprintf(stderr, "c_harness: guarded-overflow expects f32 or i16\n");
        return 2;
    }
    if (read_file_guarded(path, &input) != 0) {
        return 1;
    }
    mod = lt_open((const uint8_t *)input.ptr, input.byte_len, &st, NULL);
    free_guarded(&input);
    if (mod == NULL || lt_start(mod, 48000u, LT_MODE_ONCE, 100.0) != LT_OK) {
        lt_close(mod);
        return 1;
    }
    if (lt_set_mode(mod, 0x4C540F10u) != LT_OK) {
        fprintf(stderr, "c_harness: overflow sentinel not enabled in this build\n");
        lt_close(mod);
        return 1;
    }
    if (alloc_guarded(frames * 2 * (is_i16 ? sizeof(int16_t) : sizeof(float)),
                      is_i16 ? sizeof(int16_t) : sizeof(float), &output) != 0) {
        lt_close(mod);
        return 1;
    }
    if (is_i16) {
        (void)lt_read_i16(mod, (int16_t *)output.ptr, frames, &got);
    } else {
        (void)lt_read_f32(mod, (float *)output.ptr, frames, &got);
    }
    /* Reaching this point means the guard page failed to trap the one-frame overrun. */
    fprintf(stderr, "c_harness: guarded-overflow did not trap SIGSEGV (got=%zu)\n", got);
    free_guarded(&output);
    lt_close(mod);
    return 42;
}

typedef struct {
    const uint8_t *data;
    size_t len;
    uint8_t *f32_bytes;
    size_t f32_len;
    uint8_t *i16_bytes;
    size_t i16_len;
    int ok;
} decode_job;

static int decode_full_bytes(
    const uint8_t *data,
    size_t len,
    uint8_t **out_f32,
    size_t *out_f32_len,
    uint8_t **out_i16,
    size_t *out_i16_len
) {
    int32_t st = LT_OK;
    lt_module *mod = lt_open(data, len, &st, NULL);
    uint64_t pass_frames = 0;
    size_t total_f = 0;
    size_t total_i = 0;
    float *fbuf = NULL;
    int16_t *ibuf = NULL;

    if (mod == NULL) {
        return -1;
    }
    if (lt_measure_pass_frames(mod, 48000u, &pass_frames) != LT_OK ||
        lt_start(mod, 48000u, LT_MODE_ONCE, 100.0) != LT_OK) {
        lt_close(mod);
        return -1;
    }
    fbuf = (float *)malloc((size_t)(pass_frames + 1) * 2 * sizeof(float));
    ibuf = (int16_t *)malloc((size_t)(pass_frames + 1) * 2 * sizeof(int16_t));
    if (fbuf == NULL || ibuf == NULL) {
        free(fbuf);
        free(ibuf);
        lt_close(mod);
        return -1;
    }
    for (;;) {
        size_t got = 0;
        size_t req = (size_t)pass_frames - total_f;
        if (req == 0) {
            req = 64;
        } else if (req > 1024) {
            req = 1024;
        }
        if (lt_read_f32(mod, fbuf + total_f * 2, req, &got) != LT_OK) {
            free(fbuf);
            free(ibuf);
            lt_close(mod);
            return -1;
        }
        if (got == 0) {
            break;
        }
        total_f += got;
    }
    if (lt_start(mod, 48000u, LT_MODE_ONCE, 100.0) != LT_OK) {
        free(fbuf);
        free(ibuf);
        lt_close(mod);
        return -1;
    }
    for (;;) {
        size_t got = 0;
        size_t req = (size_t)pass_frames - total_i;
        if (req == 0) {
            req = 64;
        } else if (req > 777) {
            req = 777;
        }
        if (lt_read_i16(mod, ibuf + total_i * 2, req, &got) != LT_OK) {
            free(fbuf);
            free(ibuf);
            lt_close(mod);
            return -1;
        }
        if (got == 0) {
            break;
        }
        total_i += got;
    }
    if (lt_close(mod) != LT_OK || total_f != (size_t)pass_frames || total_i != (size_t)pass_frames) {
        free(fbuf);
        free(ibuf);
        return -1;
    }
    *out_f32 = (uint8_t *)fbuf;
    *out_f32_len = total_f * 2 * sizeof(float);
    *out_i16 = (uint8_t *)ibuf;
    *out_i16_len = total_i * 2 * sizeof(int16_t);
    return 0;
}

static void *worker_decode(void *arg) {
    decode_job *job = (decode_job *)arg;
    job->ok = decode_full_bytes(job->data, job->len,
                                &job->f32_bytes, &job->f32_len,
                                &job->i16_bytes, &job->i16_len) == 0;
    return NULL;
}

typedef struct {
    lt_module *mod;
    uint8_t *f32_bytes;
    size_t f32_len;
    int ok;
} migrate_read_job;

static void *worker_migrate_read(void *arg) {
    migrate_read_job *job = (migrate_read_job *)arg;
    uint64_t pass_frames = 0;
    size_t total = 0;
    float *buf;

    job->ok = 0;
    if (lt_measure_pass_frames(job->mod, 48000u, &pass_frames) != LT_OK ||
        lt_start(job->mod, 48000u, LT_MODE_ONCE, 100.0) != LT_OK) {
        return NULL;
    }
    buf = (float *)malloc((size_t)(pass_frames + 1) * 2 * sizeof(float));
    if (buf == NULL) {
        return NULL;
    }
    for (;;) {
        size_t got = 0;
        size_t req = (size_t)pass_frames - total;
        if (req == 0) {
            req = 64;
        } else if (req > 512) {
            req = 512;
        }
        if (lt_read_f32(job->mod, buf + total * 2, req, &got) != LT_OK) {
            free(buf);
            return NULL;
        }
        if (got == 0) {
            break;
        }
        total += got;
    }
    if (total != (size_t)pass_frames) {
        free(buf);
        return NULL;
    }
    job->f32_bytes = (uint8_t *)buf;
    job->f32_len = total * 2 * sizeof(float);
    job->ok = 1;
    return NULL;
}

typedef struct {
    lt_module *mod;
    int ok;
} migrate_close_job;

static void *worker_migrate_close(void *arg) {
    migrate_close_job *job = (migrate_close_job *)arg;
    job->ok = lt_close(job->mod) == LT_OK;
    return NULL;
}

static int read_plain_file(const char *path, uint8_t **out_data, size_t *out_len) {
    struct stat st;
    FILE *fp;
    uint8_t *buf;
    size_t len;

    if (stat(path, &st) != 0 || st.st_size < 0) {
        return -1;
    }
    len = (size_t)st.st_size;
    buf = (uint8_t *)malloc(len > 0 ? len : 1);
    if (buf == NULL) {
        return -1;
    }
    fp = fopen(path, "rb");
    if (fp == NULL || (len > 0 && fread(buf, 1, len, fp) != len)) {
        if (fp != NULL) {
            fclose(fp);
        }
        free(buf);
        return -1;
    }
    fclose(fp);
    *out_data = buf;
    *out_len = len;
    return 0;
}

static int cmd_threads(const char *file_a, const char *file_b) {
    uint8_t *bytes_a = NULL, *bytes_b = NULL;
    size_t len_a = 0, len_b = 0;
    uint8_t *ref_af = NULL, *ref_ai = NULL, *ref_bf = NULL, *ref_bi = NULL;
    size_t ref_af_len = 0, ref_ai_len = 0, ref_bf_len = 0, ref_bi_len = 0;
    decode_job job_a, job_b;
    pthread_t ta, tb, tm_read, tm_close;
    migrate_read_job mread;
    migrate_close_job mclose;
    int32_t open_st = LT_OK;
    int rc = 1;

    memset(&job_a, 0, sizeof(job_a));
    memset(&job_b, 0, sizeof(job_b));
    memset(&mread, 0, sizeof(mread));
    memset(&mclose, 0, sizeof(mclose));

    if (read_plain_file(file_a, &bytes_a, &len_a) != 0 ||
        read_plain_file(file_b, &bytes_b, &len_b) != 0) {
        goto done;
    }
    if (decode_full_bytes(bytes_a, len_a, &ref_af, &ref_af_len, &ref_ai, &ref_ai_len) != 0 ||
        decode_full_bytes(bytes_b, len_b, &ref_bf, &ref_bf_len, &ref_bi, &ref_bi_len) != 0) {
        goto done;
    }

    job_a.data = bytes_a;
    job_a.len = len_a;
    job_b.data = bytes_b;
    job_b.len = len_b;
    if (pthread_create(&ta, NULL, worker_decode, &job_a) != 0 ||
        pthread_create(&tb, NULL, worker_decode, &job_b) != 0) {
        goto done;
    }
    pthread_join(ta, NULL);
    pthread_join(tb, NULL);
    if (!job_a.ok || !job_b.ok ||
        job_a.f32_len != ref_af_len || memcmp(job_a.f32_bytes, ref_af, ref_af_len) != 0 ||
        job_a.i16_len != ref_ai_len || memcmp(job_a.i16_bytes, ref_ai, ref_ai_len) != 0 ||
        job_b.f32_len != ref_bf_len || memcmp(job_b.f32_bytes, ref_bf, ref_bf_len) != 0 ||
        job_b.i16_len != ref_bi_len || memcmp(job_b.i16_bytes, ref_bi, ref_bi_len) != 0) {
        fprintf(stderr, "c_harness: concurrent pthread decode mismatch\n");
        goto done;
    }

    /* Cross-thread handle migration: open on main thread, start+read on thread B, close on thread C. */
    mread.mod = lt_open(bytes_a, len_a, &open_st, NULL);
    if (mread.mod == NULL || open_st != LT_OK) {
        goto done;
    }
    if (pthread_create(&tm_read, NULL, worker_migrate_read, &mread) != 0) {
        lt_close(mread.mod);
        goto done;
    }
    pthread_join(tm_read, NULL);
    mclose.mod = mread.mod;
    if (pthread_create(&tm_close, NULL, worker_migrate_close, &mclose) != 0) {
        lt_close(mclose.mod);
        goto done;
    }
    pthread_join(tm_close, NULL);
    if (!mread.ok || !mclose.ok ||
        mread.f32_len != ref_af_len || memcmp(mread.f32_bytes, ref_af, ref_af_len) != 0) {
        fprintf(stderr, "c_harness: cross-thread handle migration mismatch\n");
        goto done;
    }

    printf("THREADS_PASS\n");
    rc = 0;

done:
    free(bytes_a);
    free(bytes_b);
    free(ref_af);
    free(ref_ai);
    free(ref_bf);
    free(ref_bi);
    free(job_a.f32_bytes);
    free(job_a.i16_bytes);
    free(job_b.f32_bytes);
    free(job_b.i16_bytes);
    free(mread.f32_bytes);
    return rc;
}

static int cmd_fault(const char *path) {
    uint8_t *data = NULL;
    size_t len = 0;
    int32_t st = LT_OK;
    lt_module *a = NULL, *b = NULL, *c = NULL;
    uint32_t u32_tmp = 0;
    uint64_t u64_tmp = 0;
    size_t sz_tmp = 0;
    double f64_tmp = 0.0;
    char text_buf[64];
    float f32_buf[256];
    int16_t i16_buf[256];
    uint64_t pass_frames = 0;
    uint64_t b_total = 0;

    if (read_plain_file(path, &data, &len) != 0) {
        return 1;
    }
    a = lt_open(data, len, &st, NULL);
    b = lt_open(data, len, &st, NULL);
    c = lt_open(data, len, &st, NULL);
    free(data);
    if (a == NULL || b == NULL || c == NULL) {
        lt_close(a);
        lt_close(b);
        lt_close(c);
        return 1;
    }
    if (lt_start(a, 48000u, LT_MODE_ONCE, 100.0) != LT_OK ||
        lt_start(b, 48000u, LT_MODE_ONCE, 100.0) != LT_OK ||
        lt_measure_pass_frames(b, 48000u, &pass_frames) != LT_OK) {
        lt_close(a);
        lt_close(b);
        lt_close(c);
        return 1;
    }

    if (lt_set_mode(a, 0x4C54FA17u) != LT_ERR_PANIC) {
        fprintf(stderr, "c_harness: expected LT_ERR_PANIC from fault sentinel\n");
        lt_close(a);
        lt_close(b);
        lt_close(c);
        return 1;
    }

    /* All 24 non-close handle calls must return LT_ERR_FAULTED. */
    if (lt_module_format(a, &u32_tmp) != LT_ERR_FAULTED ||
        lt_module_counts(a, &u32_tmp, NULL, NULL, NULL, NULL) != LT_ERR_FAULTED ||
        lt_module_order_rows(a, 0u, &u32_tmp) != LT_ERR_FAULTED ||
        lt_module_title(a, text_buf, sizeof(text_buf), &sz_tmp) != LT_ERR_FAULTED ||
        lt_module_tracker(a, text_buf, sizeof(text_buf), &sz_tmp) != LT_ERR_FAULTED ||
        lt_module_instrument_name(a, 0u, text_buf, sizeof(text_buf), &sz_tmp) != LT_ERR_FAULTED ||
        lt_module_song_count(a, &u32_tmp) != LT_ERR_FAULTED ||
        lt_module_message_line_count(a, &u32_tmp) != LT_ERR_FAULTED ||
        lt_module_message_line(a, 0u, text_buf, sizeof(text_buf), &sz_tmp) != LT_ERR_FAULTED ||
        lt_measure_pass_frames(a, 48000u, &u64_tmp) != LT_ERR_FAULTED ||
        lt_measure_song_pass_frames(a, 0u, 48000u, &u64_tmp) != LT_ERR_FAULTED ||
        lt_start(a, 48000u, LT_MODE_ONCE, 100.0) != LT_ERR_FAULTED ||
        lt_start_song(a, 0u, 48000u, LT_MODE_ONCE, 100.0, LT_INTERP_LINEAR, 0.0) != LT_ERR_FAULTED ||
        lt_set_mode(a, LT_MODE_LOOP) != LT_ERR_FAULTED ||
        lt_set_muted(a, 0u, 1u) != LT_ERR_FAULTED ||
        lt_set_stereo_separation(a, 50.0) != LT_ERR_FAULTED ||
        lt_set_interpolation(a, LT_INTERP_CUBIC) != LT_ERR_FAULTED ||
        lt_set_mod_filter(a, LT_MOD_FILTER_A500) != LT_ERR_FAULTED ||
        lt_set_gain_db(a, -3.0) != LT_ERR_FAULTED ||
        lt_read_f32(a, f32_buf, 128u, &sz_tmp) != LT_ERR_FAULTED ||
        lt_read_i16(a, i16_buf, 128u, &sz_tmp) != LT_ERR_FAULTED ||
        lt_seek_frame(a, 0u) != LT_ERR_FAULTED ||
        lt_seek_order_row(a, 0u, 0u) != LT_ERR_FAULTED ||
        lt_position(a, &u64_tmp, &u32_tmp, NULL, NULL, NULL, NULL, &f64_tmp, &u64_tmp) != LT_ERR_FAULTED) {
        fprintf(stderr, "c_harness: handle did not return LT_ERR_FAULTED across all 24 calls\n");
        lt_close(a);
        lt_close(b);
        lt_close(c);
        return 1;
    }
    if (lt_close(a) != LT_OK) {
        lt_close(b);
        lt_close(c);
        return 1;
    }

    /* Fault in Opened state as well. */
    if (lt_module_order_rows(c, 0x4C54FA17u, &u32_tmp) != LT_ERR_PANIC ||
        lt_module_format(c, &u32_tmp) != LT_ERR_FAULTED ||
        lt_close(c) != LT_OK) {
        lt_close(b);
        return 1;
    }

    /* Unrelated handle b continues decoding cleanly to the end. */
    for (;;) {
        size_t got = 0;
        if (lt_read_f32(b, f32_buf, 128u, &got) != LT_OK) {
            lt_close(b);
            return 1;
        }
        if (got == 0) {
            break;
        }
        b_total += (uint64_t)got;
    }
    if (b_total != pass_frames || lt_close(b) != LT_OK) {
        return 1;
    }
    printf("FAULT_PASS\n");
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: c_harness <guarded|guarded-overflow|threads|fault> ...\n");
        return 2;
    }
    if (strcmp(argv[1], "guarded") == 0 && argc == 3) {
        return cmd_guarded(argv[2]);
    }
    if (strcmp(argv[1], "guarded-overflow") == 0 && argc == 4) {
        return cmd_guarded_overflow(argv[2], argv[3]);
    }
    if (strcmp(argv[1], "threads") == 0 && argc == 4) {
        return cmd_threads(argv[2], argv[3]);
    }
    if (strcmp(argv[1], "fault") == 0 && argc == 3) {
        return cmd_fault(argv[2]);
    }
    fprintf(stderr, "c_harness: invalid arguments\n");
    return 2;
}
