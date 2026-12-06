/* Minimal C99 decoder example built solely against lighttracker.h and the C99 standard library. */
#include "lighttracker.h"

#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int read_entire_file(const char *path, uint8_t **out_data, size_t *out_len) {
    FILE *fp = fopen(path, "rb");
    uint8_t *buf = NULL;
    size_t cap = 0, len = 0;
    if (fp == NULL) {
        fprintf(stderr, "standin: cannot open '%s': %s\n", path, strerror(errno));
        return -1;
    }
    for (;;) {
        uint8_t chunk[16384];
        size_t n = fread(chunk, 1, sizeof(chunk), fp);
        if (n > 0) {
            if (len + n > cap) {
                size_t next_cap = cap == 0 ? 16384 : cap * 2;
                uint8_t *grown;
                while (next_cap < len + n) next_cap *= 2;
                grown = (uint8_t *)realloc(buf, next_cap);
                if (grown == NULL) {
                    free(buf);
                    fclose(fp);
                    return -1;
                }
                buf = grown;
                cap = next_cap;
            }
            memcpy(buf + len, chunk, n);
            len += n;
        }
        if (n < sizeof(chunk)) {
            int err = ferror(fp);
            fclose(fp);
            if (err) {
                free(buf);
                return -1;
            }
            *out_data = buf;
            *out_len = len;
            return 0;
        }
    }
}

static int parse_u64(const char *s, uint64_t *out) {
    char *end = NULL;
    unsigned long long v;
    if (s == NULL || s[0] == '\0' || s[0] == '-') return -1;
    errno = 0;
    v = strtoull(s, &end, 10);
    if (errno != 0 || end == s || *end != '\0') return -1;
    *out = (uint64_t)v;
    return 0;
}

static int parse_u32(const char *s, uint32_t *out) {
    uint64_t v = 0;
    if (parse_u64(s, &v) != 0 || v > UINT32_MAX) return -1;
    *out = (uint32_t)v;
    return 0;
}

static int parse_f64(const char *s, double *out) {
    char *end = NULL;
    double v;
    if (s == NULL || s[0] == '\0') return -1;
    errno = 0;
    v = strtod(s, &end);
    if (errno != 0 || end == s || *end != '\0') return -1;
    *out = v;
    return 0;
}

static char *copy_fmt_field(uint32_t fmt, uint32_t field) {
    size_t n = 0;
    char *s;
    if (lt_format_info(fmt, field, NULL, 0, &n) != LT_OK) return NULL;
    s = (char *)malloc(n + 1);
    if (s == NULL || lt_format_info(fmt, field, s, n + 1, &n) != LT_OK) {
        free(s);
        return NULL;
    }
    return s;
}

static char *copy_indexed(int32_t (*fn)(uint32_t, char *, size_t, size_t *), uint32_t idx) {
    size_t n = 0;
    char *s;
    if (fn(idx, NULL, 0, &n) != LT_OK) return NULL;
    s = (char *)malloc(n + 1);
    if (s == NULL || fn(idx, s, n + 1, &n) != LT_OK) {
        free(s);
        return NULL;
    }
    return s;
}

static char *copy_mod_str(int32_t (*fn)(lt_module *, char *, size_t, size_t *), lt_module *mod) {
    size_t n = 0;
    char *s;
    if (fn(mod, NULL, 0, &n) != LT_OK) return NULL;
    s = (char *)malloc(n + 1);
    if (s == NULL || fn(mod, s, n + 1, &n) != LT_OK) {
        free(s);
        return NULL;
    }
    return s;
}

static char *copy_mod_indexed(
    int32_t (*fn)(lt_module *, uint32_t, char *, size_t, size_t *),
    lt_module *mod,
    uint32_t idx
) {
    size_t n = 0;
    char *s;
    if (fn(mod, idx, NULL, 0, &n) != LT_OK) return NULL;
    s = (char *)malloc(n + 1);
    if (s == NULL || fn(mod, idx, s, n + 1, &n) != LT_OK) {
        free(s);
        return NULL;
    }
    return s;
}

/* Finds `name` among the `count` names `name_of` copies, writing its code to `out`. */
static int parse_named(int32_t (*name_of)(uint32_t, char *, size_t, size_t *), uint32_t count, const char *name,
                       uint32_t *out) {
    uint32_t i;
    for (i = 0; i < count; i++) {
        char *candidate = copy_indexed(name_of, i);
        int matched;
        if (candidate == NULL) return -1;
        matched = strcmp(candidate, name) == 0;
        free(candidate);
        if (matched) {
            *out = i;
            return 0;
        }
    }
    return -1;
}

/* Prints `label=` and the `count` names `name_of` copies, then ` default=` and the name of `def`, on one line. */
static int print_named(const char *label, int32_t (*name_of)(uint32_t, char *, size_t, size_t *), uint32_t count,
                       uint32_t def) {
    uint32_t i;
    char *def_name;
    printf("%s=", label);
    for (i = 0; i < count; i++) {
        char *nm = copy_indexed(name_of, i);
        if (nm == NULL) return 1;
        printf("%s%s", i > 0 ? "," : "", nm);
        free(nm);
    }
    def_name = copy_indexed(name_of, def);
    if (def_name == NULL) return 1;
    printf(" default=%s\n", def_name);
    free(def_name);
    return 0;
}

static int cmd_formats(void) {
    uint32_t i, j, fmts = lt_format_count(), exts = lt_extension_count(), mts = lt_media_type_count();
    double sep_min = 0.0, sep_def = 0.0, sep_max = 0.0;
    double gain_min = 0.0, gain_def = 0.0, gain_max = 0.0;
    if (lt_stereo_separation_bounds(&sep_min, &sep_def, &sep_max) != LT_OK ||
        lt_gain_db_bounds(&gain_min, &gain_def, &gain_max) != LT_OK) {
        return 1;
    }
    printf("interface_version=%lu\nsettling_bytes=%lu\nstereo_separation=%.1f,%.1f,%.1f\n",
           (unsigned long)lt_interface_version(), (unsigned long)lt_probe_settling_bytes(),
           sep_min, sep_def, sep_max);
    printf("gain_db=%.1f,%.1f,%.1f\n", gain_min, gain_def, gain_max);
    if (print_named("interpolation", lt_interpolation_name, lt_interpolation_count(), lt_interpolation_default()) != 0 ||
        print_named("mod_filter", lt_mod_filter_name, lt_mod_filter_count(), lt_mod_filter_default()) != 0 ||
        print_named("play_as", lt_play_as_name, lt_play_as_count(), lt_play_as_default()) != 0) {
        return 1;
    }

    for (i = 0; i < fmts; i++) {
        char *sn = copy_fmt_field(i, LT_FMT_SHORT_NAME);
        char *tr = copy_fmt_field(i, LT_FMT_TRACKER_NAME);
        char *ex = copy_fmt_field(i, LT_FMT_EXTENSION);
        uint32_t mt_n = 0;
        if (sn == NULL || tr == NULL || ex == NULL || lt_format_media_type_count(i, &mt_n) != LT_OK) {
            free(sn);
            free(tr);
            free(ex);
            return 1;
        }
        printf("format[%lu]=%s|%s|%s|", (unsigned long)i, sn, tr, ex);
        for (j = 0; j < mt_n; j++) {
            size_t n = 0;
            char *mt = NULL;
            if (lt_format_media_type(i, j, NULL, 0, &n) != LT_OK ||
                (mt = (char *)malloc(n + 1)) == NULL ||
                lt_format_media_type(i, j, mt, n + 1, &n) != LT_OK) {
                free(mt);
                free(sn);
                free(tr);
                free(ex);
                return 1;
            }
            printf("%s%s", j > 0 ? "," : "", mt);
            free(mt);
        }
        printf("\n");
        free(sn);
        free(tr);
        free(ex);
    }

    printf("extensions=");
    for (i = 0; i < exts; i++) {
        char *ex = copy_indexed(lt_extension, i);
        if (ex == NULL) return 1;
        printf("%s%s", i > 0 ? "," : "", ex);
        free(ex);
    }
    printf("\nmedia_types=");
    for (i = 0; i < mts; i++) {
        char *mt = copy_indexed(lt_media_type, i);
        if (mt == NULL) return 1;
        printf("%s%s", i > 0 ? "," : "", mt);
        free(mt);
    }
    printf("\n");
    return 0;
}

static int cmd_probe(int argc, char **argv) {
    uint8_t *data = NULL;
    size_t len = 0, prefix_len;
    int32_t res = LT_PROBE_NO, rc;
    uint32_t fmt = 0;
    if (argc < 3 || argc > 4) {
        fprintf(stderr, "usage: standin probe <file> [prefix_bytes]\n");
        return 2;
    }
    if (read_entire_file(argv[2], &data, &len) != 0) return 1;
    prefix_len = len;
    if (argc == 4) {
        uint64_t req = 0;
        if (parse_u64(argv[3], &req) != 0) {
            free(data);
            return 2;
        }
        if (req < (uint64_t)len) prefix_len = (size_t)req;
    }
    rc = lt_probe(prefix_len == 0 ? NULL : data, prefix_len, (uint64_t)len, 1u, &res, &fmt);
    free(data);
    if (rc != LT_OK) return 1;
    if (res == LT_PROBE_YES) {
        char *sn = copy_fmt_field(fmt, LT_FMT_SHORT_NAME);
        if (sn == NULL) return 1;
        printf("result=yes format=%lu short=%s\n", (unsigned long)fmt, sn);
        free(sn);
    } else {
        printf("result=%s\n", res == LT_PROBE_MORE ? "more" : "no");
    }
    return 0;
}

static int cmd_info(int argc, char **argv) {
    uint32_t i, rate = 48000u, song = 0, play_as = LT_PLAY_AS_TRACKER, fmt = 0, ch = 0, ord = 0, pat = 0, inst = 0, warn = 0;
    uint32_t songs = 0, msg_lines = 0;
    int has_song = 0, has_play_as = 0;
    uint64_t pass_frames = 0;
    uint8_t *data = NULL;
    size_t len = 0;
    int32_t st = LT_OK;
    lt_module *mod;
    char *sn, *title, *tracker;

    if (argc < 3) {
        fprintf(stderr, "usage: standin info <file> [--rate R] [--song N] [--play-as M]\n");
        return 2;
    }
    for (i = 3; i < (uint32_t)argc; i++) {
        if (strcmp(argv[i], "--rate") == 0 && i + 1 < (uint32_t)argc && parse_u32(argv[++i], &rate) == 0) {
            continue;
        }
        if (strcmp(argv[i], "--song") == 0 && i + 1 < (uint32_t)argc && parse_u32(argv[++i], &song) == 0) {
            has_song = 1;
            continue;
        }
        if (strcmp(argv[i], "--play-as") == 0 && i + 1 < (uint32_t)argc &&
            parse_named(lt_play_as_name, lt_play_as_count(), argv[++i], &play_as) == 0) {
            has_play_as = 1;
            continue;
        }
        return 2;
    }
    if (read_entire_file(argv[2], &data, &len) != 0) return 1;
    mod = has_play_as ? lt_open_with(data, len, play_as, &st, &fmt) : lt_open(data, len, &st, &fmt);
    free(data);
    if (mod == NULL) {
        fprintf(stderr, "standin: lt_open failed (code %ld)\n", (long)st);
        return 1;
    }
    if (lt_module_format(mod, &fmt) != LT_OK ||
        lt_module_counts(mod, &ch, &ord, &pat, &inst, &warn) != LT_OK ||
        lt_module_song_count(mod, &songs) != LT_OK ||
        lt_module_message_line_count(mod, &msg_lines) != LT_OK ||
        (has_song ? lt_measure_song_pass_frames(mod, song, rate, &pass_frames)
                  : lt_measure_pass_frames(mod, rate, &pass_frames)) != LT_OK) {
        lt_close(mod);
        return 1;
    }
    sn = copy_fmt_field(fmt, LT_FMT_SHORT_NAME);
    title = copy_mod_str(lt_module_title, mod);
    tracker = copy_mod_str(lt_module_tracker, mod);
    if (sn == NULL || title == NULL || tracker == NULL) {
        free(sn);
        free(title);
        free(tracker);
        lt_close(mod);
        return 1;
    }
    printf("format=%lu (%s)\ntitle=%s\ntracker=%s\n",
           (unsigned long)fmt, sn, title, tracker);
    free(sn);
    free(title);
    free(tracker);
    printf("channels=%lu orders=%lu patterns=%lu instruments=%lu warnings=%lu songs=%lu\n",
           (unsigned long)ch, (unsigned long)ord, (unsigned long)pat,
           (unsigned long)inst, (unsigned long)warn, (unsigned long)songs);
    printf("pass_frames=%llu rate=%lu song=%lu\norder_rows=",
           (unsigned long long)pass_frames, (unsigned long)rate, (unsigned long)song);
    for (i = 0; i < ord; i++) {
        uint32_t rows = 0;
        if (lt_module_order_rows(mod, i, &rows) != LT_OK) {
            lt_close(mod);
            return 1;
        }
        printf("%s%lu", i > 0 ? "," : "", (unsigned long)rows);
    }
    printf("\nmessage_lines=%lu\n", (unsigned long)msg_lines);
    for (i = 0; i < msg_lines; i++) {
        char *line = copy_mod_indexed(lt_module_message_line, mod, i);
        if (line == NULL) {
            lt_close(mod);
            return 1;
        }
        printf("message[%lu]=%s\n", (unsigned long)i, line);
        free(line);
    }
    for (i = 0; i < inst; i++) {
        char *name = copy_mod_indexed(lt_module_instrument_name, mod, i);
        if (name == NULL) {
            lt_close(mod);
            return 1;
        }
        printf("instrument[%lu]=%s\n", (unsigned long)i, name);
        free(name);
    }
    return lt_close(mod) == LT_OK ? 0 : 1;
}

static int cmd_render(int argc, char **argv) {
    int is_i16 = 0, fmt_set = 0, has_mode = 0, has_max = 0, has_stereo = 0;
    int has_song = 0, has_interp = 0, has_gain = 0, has_mod_filter = 0, has_play_as = 0;
    int has_sf = 0, has_so = 0, has_sr = 0, print_pos = 0, i;
    size_t block = 0, mute_count = 0, data_len = 0;
    uint32_t rate = 48000u, song = 0, mode = LT_MODE_ONCE, interp = LT_INTERP_LINEAR, mod_filter = LT_MOD_FILTER_OFF;
    uint32_t play_as = LT_PLAY_AS_TRACKER;
    uint32_t seek_order = 0, seek_row = 0, mutes[64];
    uint64_t max_frames = 0, seek_frame = 0, total_written = 0;
    double stereo = 100.0, default_sep = 100.0, gain_db = 0.0, default_gain = 0.0;
    uint8_t *data = NULL;
    int32_t st = LT_OK;
    lt_module *mod;
    float *fbuf = NULL;
    int16_t *ibuf = NULL;

    if (argc < 3) return 2;
    for (i = 3; i < argc; i++) {
        if (strcmp(argv[i], "--format") == 0 && i + 1 < argc) {
            const char *f = argv[++i];
            if (strcmp(f, "f32") == 0) { is_i16 = 0; fmt_set = 1; }
            else if (strcmp(f, "i16") == 0) { is_i16 = 1; fmt_set = 1; }
            else return 2;
        } else if (strcmp(argv[i], "--block") == 0 && i + 1 < argc) {
            uint64_t v = 0;
            if (parse_u64(argv[++i], &v) != 0 || v == 0) return 2;
            block = (size_t)v;
        } else if (strcmp(argv[i], "--rate") == 0 && i + 1 < argc) {
            if (parse_u32(argv[++i], &rate) != 0) return 2;
        } else if (strcmp(argv[i], "--song") == 0 && i + 1 < argc) {
            if (parse_u32(argv[++i], &song) != 0) return 2;
            has_song = 1;
        } else if (strcmp(argv[i], "--mode") == 0 && i + 1 < argc) {
            const char *m = argv[++i];
            if (strcmp(m, "once") == 0) mode = LT_MODE_ONCE;
            else if (strcmp(m, "loop") == 0) mode = LT_MODE_LOOP;
            else return 2;
            has_mode = 1;
        } else if (strcmp(argv[i], "--max-frames") == 0 && i + 1 < argc) {
            if (parse_u64(argv[++i], &max_frames) != 0) return 2;
            has_max = 1;
        } else if (strcmp(argv[i], "--stereo") == 0 && i + 1 < argc) {
            if (parse_f64(argv[++i], &stereo) != 0) return 2;
            has_stereo = 1;
        } else if (strcmp(argv[i], "--interp") == 0 && i + 1 < argc) {
            if (parse_named(lt_interpolation_name, lt_interpolation_count(), argv[++i], &interp) != 0) return 2;
            has_interp = 1;
        } else if (strcmp(argv[i], "--mod-filter") == 0 && i + 1 < argc) {
            if (parse_named(lt_mod_filter_name, lt_mod_filter_count(), argv[++i], &mod_filter) != 0) return 2;
            has_mod_filter = 1;
        } else if (strcmp(argv[i], "--play-as") == 0 && i + 1 < argc) {
            if (parse_named(lt_play_as_name, lt_play_as_count(), argv[++i], &play_as) != 0) return 2;
            has_play_as = 1;
        } else if (strcmp(argv[i], "--gain-db") == 0 && i + 1 < argc) {
            if (parse_f64(argv[++i], &gain_db) != 0) return 2;
            has_gain = 1;
        } else if (strcmp(argv[i], "--mute") == 0 && i + 1 < argc) {
            uint32_t ch = 0;
            if (mute_count >= 64 || parse_u32(argv[++i], &ch) != 0) return 2;
            mutes[mute_count++] = ch;
        } else if (strcmp(argv[i], "--seek-frame") == 0 && i + 1 < argc) {
            if (parse_u64(argv[++i], &seek_frame) != 0) return 2;
            has_sf = 1;
        } else if (strcmp(argv[i], "--seek-order") == 0 && i + 1 < argc) {
            if (parse_u32(argv[++i], &seek_order) != 0) return 2;
            has_so = 1;
        } else if (strcmp(argv[i], "--seek-row") == 0 && i + 1 < argc) {
            if (parse_u32(argv[++i], &seek_row) != 0) return 2;
            has_sr = 1;
        } else if (strcmp(argv[i], "--position") == 0) {
            print_pos = 1;
        } else {
            return 2;
        }
    }

    if (!fmt_set || block == 0 || has_so != has_sr || (mode == LT_MODE_LOOP && !has_max)) return 2;
    if (lt_stereo_separation_bounds(NULL, &default_sep, NULL) != LT_OK ||
        lt_gain_db_bounds(NULL, &default_gain, NULL) != LT_OK) {
        return 1;
    }
    if (read_entire_file(argv[2], &data, &data_len) != 0) return 1;
    mod = has_play_as ? lt_open_with(data, data_len, play_as, &st, NULL) : lt_open(data, data_len, &st, NULL);
    free(data);
    if (mod == NULL) return 1;
    if ((has_song
             ? lt_start_song(mod, song, rate, LT_MODE_ONCE, default_sep, lt_interpolation_default(), default_gain)
             : lt_start(mod, rate, LT_MODE_ONCE, default_sep)) != LT_OK ||
        (has_mode && lt_set_mode(mod, mode) != LT_OK) ||
        (has_stereo && lt_set_stereo_separation(mod, stereo) != LT_OK) ||
        (has_interp && lt_set_interpolation(mod, interp) != LT_OK) ||
        (has_mod_filter && lt_set_mod_filter(mod, mod_filter) != LT_OK) ||
        (has_gain && lt_set_gain_db(mod, gain_db) != LT_OK)) {
        lt_close(mod);
        return 1;
    }
    for (i = 0; i < (int)mute_count; i++) {
        if (lt_set_muted(mod, mutes[i], 1u) != LT_OK) {
            lt_close(mod);
            return 1;
        }
    }
    if ((has_so && lt_seek_order_row(mod, seek_order, seek_row) != LT_OK) ||
        (has_sf && lt_seek_frame(mod, seek_frame) != LT_OK)) {
        lt_close(mod);
        return 1;
    }

    if (is_i16) ibuf = (int16_t *)malloc(block * 2 * sizeof(int16_t));
    else fbuf = (float *)malloc(block * 2 * sizeof(float));
    if ((is_i16 && ibuf == NULL) || (!is_i16 && fbuf == NULL)) {
        free(fbuf);
        free(ibuf);
        lt_close(mod);
        return 1;
    }

    for (;;) {
        size_t req = block, got = 0;
        int32_t rc;
        if (has_max) {
            if (total_written >= max_frames) break;
            if ((uint64_t)req > max_frames - total_written) req = (size_t)(max_frames - total_written);
        }
        rc = is_i16 ? lt_read_i16(mod, ibuf, req, &got) : lt_read_f32(mod, fbuf, req, &got);
        if (rc != LT_OK) {
            free(fbuf);
            free(ibuf);
            lt_close(mod);
            return 1;
        }
        if (got == 0) break;
        if ((is_i16 ? fwrite(ibuf, sizeof(int16_t) * 2, got, stdout)
                    : fwrite(fbuf, sizeof(float) * 2, got, stdout)) != got) {
            free(fbuf);
            free(ibuf);
            lt_close(mod);
            return 1;
        }
        total_written += (uint64_t)got;
    }

    if (print_pos) {
        uint64_t frame = 0, loops = 0;
        uint32_t ended = 0, order = 0, pattern = 0, row = 0, speed = 0;
        double tempo = 0.0;
        if (lt_position(mod, &frame, &ended, &order, &pattern, &row, &speed, &tempo, &loops) != LT_OK) {
            free(fbuf);
            free(ibuf);
            lt_close(mod);
            return 1;
        }
        fprintf(stderr,
                "position frame=%llu ended=%lu order=%lu pattern=%lu row=%lu speed=%lu tempo=%.6f loops=%llu\n",
                (unsigned long long)frame, (unsigned long)ended, (unsigned long)order,
                (unsigned long)pattern, (unsigned long)row, (unsigned long)speed, tempo,
                (unsigned long long)loops);
    }

    free(fbuf);
    free(ibuf);
    return lt_close(mod) == LT_OK ? 0 : 1;
}

int main(int argc, char **argv) {
    if (lt_interface_version() != LT_INTERFACE_VERSION) {
        fprintf(stderr, "standin: ABI mismatch (header=%u, library=%lu)\n",
                (unsigned)LT_INTERFACE_VERSION, (unsigned long)lt_interface_version());
        return 1;
    }
    if (argc < 2) {
        fprintf(stderr, "usage: standin <formats|probe|info|render> ...\n");
        return 2;
    }
    if (strcmp(argv[1], "formats") == 0) return cmd_formats();
    if (strcmp(argv[1], "probe") == 0) return cmd_probe(argc, argv);
    if (strcmp(argv[1], "info") == 0) return cmd_info(argc, argv);
    if (strcmp(argv[1], "render") == 0) return cmd_render(argc, argv);
    fprintf(stderr, "standin: unknown command '%s'\n", argv[1]);
    return 2;
}
