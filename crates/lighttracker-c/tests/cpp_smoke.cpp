/* C++17 smoke program calling every exported function declared in lighttracker.h (49/49). */
#include "lighttracker.h"

#include <cstdint>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

namespace {

bool check(bool cond, const char *label) {
    if (!cond) {
        std::cerr << "cpp_smoke failed: " << label << '\n';
        return false;
    }
    return true;
}

std::string copy_fmt_info(uint32_t fmt, uint32_t field, bool &ok) {
    size_t needed = 0;
    if (lt_format_info(fmt, field, nullptr, 0, &needed) != LT_OK) {
        ok = false;
        return {};
    }
    std::string out(needed + 1, '\0');
    if (lt_format_info(fmt, field, out.data(), out.size(), &needed) != LT_OK) {
        ok = false;
        return {};
    }
    out.resize(needed);
    return out;
}

}  // namespace

int main(int argc, char **argv) {
    if (argc != 2) {
        std::cerr << "usage: cpp_smoke <module_file>\n";
        return 2;
    }

    std::ifstream in(argv[1], std::ios::binary);
    if (!in) {
        std::cerr << "cpp_smoke: cannot open " << argv[1] << '\n';
        return 1;
    }
    std::vector<uint8_t> bytes((std::istreambuf_iterator<char>(in)),
                               std::istreambuf_iterator<char>());

    // 1-2: lt_interface_version, lt_format_count
    if (!check(lt_interface_version() == LT_INTERFACE_VERSION, "lt_interface_version")) return 1;
    const uint32_t fmt_count = lt_format_count();
    if (!check(fmt_count > 0, "lt_format_count")) return 1;

    // 3-5: lt_format_info, lt_format_media_type_count, lt_format_media_type
    bool ok = true;
    const std::string short_name = copy_fmt_info(0, LT_FMT_SHORT_NAME, ok);
    if (!check(ok && !short_name.empty(), "lt_format_info")) return 1;
    uint32_t fmt_mt_count = 0;
    if (!check(lt_format_media_type_count(0, &fmt_mt_count) == LT_OK && fmt_mt_count > 0,
               "lt_format_media_type_count")) {
        return 1;
    }
    size_t len = 0;
    if (!check(lt_format_media_type(0, 0, nullptr, 0, &len) == LT_OK && len > 0,
               "lt_format_media_type size")) {
        return 1;
    }
    std::string fmt_mt(len + 1, '\0');
    if (!check(lt_format_media_type(0, 0, fmt_mt.data(), fmt_mt.size(), &len) == LT_OK,
               "lt_format_media_type copy")) {
        return 1;
    }

    // 6-9: lt_extension_count, lt_extension, lt_media_type_count, lt_media_type
    if (!check(lt_extension_count() > 0, "lt_extension_count")) return 1;
    if (!check(lt_extension(0, nullptr, 0, &len) == LT_OK && len > 0, "lt_extension size")) return 1;
    std::string ext(len + 1, '\0');
    if (!check(lt_extension(0, ext.data(), ext.size(), &len) == LT_OK, "lt_extension copy")) return 1;

    if (!check(lt_media_type_count() > 0, "lt_media_type_count")) return 1;
    if (!check(lt_media_type(0, nullptr, 0, &len) == LT_OK && len > 0, "lt_media_type size")) return 1;
    std::string mt(len + 1, '\0');
    if (!check(lt_media_type(0, mt.data(), mt.size(), &len) == LT_OK, "lt_media_type copy")) return 1;

    // 10-19: probe, stereo/gain bounds, interpolation and Amiga output discovery
    if (!check(lt_probe_settling_bytes() > 0, "lt_probe_settling_bytes")) return 1;
    int32_t probe_res = LT_PROBE_NO;
    uint32_t probe_fmt = 0;
    if (!check(lt_probe(bytes.data(), bytes.size(), static_cast<uint64_t>(bytes.size()), 1u,
                        &probe_res, &probe_fmt) == LT_OK &&
                   probe_res == LT_PROBE_YES,
               "lt_probe")) {
        return 1;
    }
    double sep_min = -1.0, sep_def = -1.0, sep_max = -1.0;
    if (!check(lt_stereo_separation_bounds(&sep_min, &sep_def, &sep_max) == LT_OK &&
                   sep_min <= sep_def && sep_def <= sep_max,
               "lt_stereo_separation_bounds")) {
        return 1;
    }
    double gain_min = 0.0, gain_def = 0.0, gain_max = 0.0;
    if (!check(lt_gain_db_bounds(&gain_min, &gain_def, &gain_max) == LT_OK &&
                   gain_min < gain_def && gain_def < gain_max,
               "lt_gain_db_bounds")) {
        return 1;
    }
    const uint32_t interp_count = lt_interpolation_count();
    const uint32_t interp_def = lt_interpolation_default();
    if (!check(interp_count == 3u && interp_def == LT_INTERP_LINEAR, "lt_interpolation_count/default")) {
        return 1;
    }
    if (!check(lt_interpolation_name(interp_def, nullptr, 0, &len) == LT_OK && len > 0,
               "lt_interpolation_name size")) {
        return 1;
    }
    std::string interp_name(len + 1, '\0');
    if (!check(lt_interpolation_name(interp_def, interp_name.data(), interp_name.size(), &len) == LT_OK,
               "lt_interpolation_name copy")) {
        return 1;
    }
    const uint32_t mod_filter_count = lt_mod_filter_count();
    const uint32_t mod_filter_def = lt_mod_filter_default();
    if (!check(mod_filter_count == 3u && mod_filter_def == LT_MOD_FILTER_OFF, "lt_mod_filter_count/default")) {
        return 1;
    }
    if (!check(lt_mod_filter_name(LT_MOD_FILTER_A1200, nullptr, 0, &len) == LT_OK && len == 5u,
               "lt_mod_filter_name size")) {
        return 1;
    }
    std::string mod_filter_name(len + 1, '\0');
    if (!check(lt_mod_filter_name(LT_MOD_FILTER_A1200, mod_filter_name.data(), mod_filter_name.size(), &len) == LT_OK &&
                   mod_filter_name.compare(0, len, "a1200") == 0,
               "lt_mod_filter_name copy")) {
        return 1;
    }
    const uint32_t play_as_count = lt_play_as_count();
    const uint32_t play_as_def = lt_play_as_default();
    if (!check(play_as_count == 2u && play_as_def == LT_PLAY_AS_TRACKER, "lt_play_as_count/default")) {
        return 1;
    }
    if (!check(lt_play_as_name(LT_PLAY_AS_OPENMPT, nullptr, 0, &len) == LT_OK && len == 7u,
               "lt_play_as_name size")) {
        return 1;
    }
    std::string play_as_name(len + 1, '\0');
    if (!check(lt_play_as_name(LT_PLAY_AS_OPENMPT, play_as_name.data(), play_as_name.size(), &len) == LT_OK &&
                   play_as_name.compare(0, len, "openmpt") == 0,
               "lt_play_as_name copy")) {
        return 1;
    }

    // 23-24: lt_open, lt_open_with
    int32_t open_status = LT_OK;
    uint32_t open_fmt = 0;
    lt_module *mod_openmpt =
        lt_open_with(bytes.data(), bytes.size(), LT_PLAY_AS_OPENMPT, &open_status, &open_fmt);
    if (!check(mod_openmpt != nullptr && open_status == LT_OK && open_fmt == probe_fmt, "lt_open_with") ||
        !check(lt_close(mod_openmpt) == LT_OK, "lt_close openmpt")) {
        return 1;
    }
    lt_module *mod = lt_open(bytes.data(), bytes.size(), &open_status, &open_fmt);
    if (!check(mod != nullptr && open_status == LT_OK && open_fmt == probe_fmt, "lt_open")) return 1;

    // 21-31: module inspection, sub-songs, messages, pass measurement
    uint32_t mod_fmt = 0;
    if (!check(lt_module_format(mod, &mod_fmt) == LT_OK && mod_fmt == open_fmt, "lt_module_format")) {
        lt_close(mod);
        return 1;
    }
    uint32_t ch = 0, orders = 0, patterns = 0, instruments = 0, warnings = 0;
    if (!check(lt_module_counts(mod, &ch, &orders, &patterns, &instruments, &warnings) == LT_OK &&
                   ch > 0 && orders > 0 && patterns > 0,
               "lt_module_counts")) {
        lt_close(mod);
        return 1;
    }
    uint32_t rows = 0;
    if (!check(lt_module_order_rows(mod, 0, &rows) == LT_OK && rows > 0, "lt_module_order_rows")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_module_title(mod, nullptr, 0, &len) == LT_OK, "lt_module_title")) {
        lt_close(mod);
        return 1;
    }
    std::string title(len + 1, '\0');
    if (!check(lt_module_title(mod, title.data(), title.size(), &len) == LT_OK, "lt_module_title copy")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_module_tracker(mod, nullptr, 0, &len) == LT_OK, "lt_module_tracker")) {
        lt_close(mod);
        return 1;
    }
    std::string tracker(len + 1, '\0');
    if (!check(lt_module_tracker(mod, tracker.data(), tracker.size(), &len) == LT_OK,
               "lt_module_tracker copy")) {
        lt_close(mod);
        return 1;
    }
    if (instruments > 0) {
        if (!check(lt_module_instrument_name(mod, 0, nullptr, 0, &len) == LT_OK,
                   "lt_module_instrument_name")) {
            lt_close(mod);
            return 1;
        }
        std::string iname(len + 1, '\0');
        if (!check(lt_module_instrument_name(mod, 0, iname.data(), iname.size(), &len) == LT_OK,
                   "lt_module_instrument_name copy")) {
            lt_close(mod);
            return 1;
        }
    } else {
        if (!check(lt_module_instrument_name(mod, 0, nullptr, 0, &len) == LT_ERR_OUT_OF_RANGE,
                   "lt_module_instrument_name empty")) {
            lt_close(mod);
            return 1;
        }
    }
    uint32_t songs = 0;
    if (!check(lt_module_song_count(mod, &songs) == LT_OK && songs >= 1u, "lt_module_song_count")) {
        lt_close(mod);
        return 1;
    }
    uint32_t msg_lines = 0;
    if (!check(lt_module_message_line_count(mod, &msg_lines) == LT_OK, "lt_module_message_line_count")) {
        lt_close(mod);
        return 1;
    }
    if (msg_lines > 0) {
        if (!check(lt_module_message_line(mod, 0, nullptr, 0, &len) == LT_OK, "lt_module_message_line")) {
            lt_close(mod);
            return 1;
        }
        std::string mline(len + 1, '\0');
        if (!check(lt_module_message_line(mod, 0, mline.data(), mline.size(), &len) == LT_OK,
                   "lt_module_message_line copy")) {
            lt_close(mod);
            return 1;
        }
    } else {
        if (!check(lt_module_message_line(mod, 0, nullptr, 0, &len) == LT_ERR_OUT_OF_RANGE,
                   "lt_module_message_line empty")) {
            lt_close(mod);
            return 1;
        }
    }
    uint64_t pass_frames = 0, song_pass_frames = 0;
    if (!check(lt_measure_pass_frames(mod, 48000u, &pass_frames) == LT_OK && pass_frames > 0,
               "lt_measure_pass_frames") ||
        !check(lt_measure_song_pass_frames(mod, 0u, 48000u, &song_pass_frames) == LT_OK &&
                   song_pass_frames == pass_frames,
               "lt_measure_song_pass_frames")) {
        lt_close(mod);
        return 1;
    }

    // 32-44: playback lifecycle, controls, reads, seeks, position
    if (!check(lt_start(mod, 48000u, LT_MODE_ONCE, sep_def) == LT_OK, "lt_start") ||
        !check(lt_start_song(mod, 0u, 48000u, LT_MODE_ONCE, sep_def, interp_def, gain_def) == LT_OK,
               "lt_start_song")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_set_mode(mod, LT_MODE_LOOP) == LT_OK, "lt_set_mode loop") ||
        !check(lt_set_mode(mod, LT_MODE_ONCE) == LT_OK, "lt_set_mode once")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_set_muted(mod, 0, 1u) == LT_OK, "lt_set_muted on") ||
        !check(lt_set_muted(mod, 0, 0u) == LT_OK, "lt_set_muted off")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_set_stereo_separation(mod, 50.0) == LT_OK, "lt_set_stereo_separation") ||
        !check(lt_set_interpolation(mod, LT_INTERP_CUBIC) == LT_OK, "lt_set_interpolation") ||
        !check(lt_set_mod_filter(mod, LT_MOD_FILTER_A500) == LT_OK, "lt_set_mod_filter") ||
        !check(lt_set_gain_db(mod, -3.0) == LT_OK, "lt_set_gain_db")) {
        lt_close(mod);
        return 1;
    }
    std::vector<float> f32_out(128 * 2);
    size_t got_f = 0;
    if (!check(lt_read_f32(mod, f32_out.data(), 128, &got_f) == LT_OK && got_f > 0, "lt_read_f32")) {
        lt_close(mod);
        return 1;
    }
    std::vector<int16_t> i16_out(128 * 2);
    size_t got_i = 0;
    if (!check(lt_read_i16(mod, i16_out.data(), 128, &got_i) == LT_OK && got_i > 0, "lt_read_i16")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_seek_frame(mod, 0u) == LT_OK, "lt_seek_frame")) {
        lt_close(mod);
        return 1;
    }
    if (!check(lt_seek_order_row(mod, 0u, 0u) == LT_OK, "lt_seek_order_row")) {
        lt_close(mod);
        return 1;
    }
    uint64_t frame = 999, loops = 999;
    uint32_t ended = 999, order = 999, pattern = 999, row = 999, speed = 0;
    double tempo = 0.0;
    if (!check(lt_position(mod, &frame, &ended, &order, &pattern, &row, &speed, &tempo, &loops) == LT_OK &&
                   frame == 0 && ended == 0 && speed > 0 && tempo > 0.0 && loops == 0,
               "lt_position")) {
        lt_close(mod);
        return 1;
    }

    // 49: lt_close
    if (!check(lt_close(mod) == LT_OK, "lt_close")) return 1;

    std::cout << "CPP_SMOKE_PASS called=49\n";
    return 0;
}
