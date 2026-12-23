/* T778: environment admission happens before opening any capture resource. */
static void test_t778_simd_options(void) {
    conv_simd_t simd;
    assert(parse_helper_simd(NULL, &simd) && simd == CONV_SIMD_AUTO);
    assert(parse_helper_simd("portable", &simd) && simd == CONV_SIMD_PORTABLE);
    assert(parse_helper_simd("auto", &simd) && simd == CONV_SIMD_AUTO);
    assert(parse_helper_simd("avx2", &simd) == !!conv_simd_available(CONV_SIMD_AVX2));
    assert(parse_helper_simd("ssse3", &simd) == !!conv_simd_available(CONV_SIMD_SSSE3)); /* T2944 */
    const char *invalid[] = {"", "junk", "AVX2", "avx2tail", "SSSE3", "sse3", "ssse3 ", "-1", "3", " portable"};
    for (unsigned i = 0; i < sizeof(invalid) / sizeof(invalid[0]); i++) {
        assert(!parse_helper_simd(invalid[i], &simd));
        assert(!setenv("BLENT_CONVERSION_SIMD", invalid[i], 1));
        char *argv[] = {"helper", "--edid", "/must-not-open", "--capture-fifo", "/must-not-open"};
        assert(evdi_helper_main(5, argv) == 2);
        assert(mock_discovery_calls == 0 && mock_add_calls == 0);
    }
    assert(!unsetenv("BLENT_CONVERSION_SIMD"));
}
