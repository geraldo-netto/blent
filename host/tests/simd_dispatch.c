/* T2944: dispatch with an injected capability set. An x86-64 CPU without AVX2
 * must use the SSSE3 reducer at scale 2 and the portable kernel elsewhere. */
static conv_kernel_t t2944_kernel(int scale, pixel_order_t order, int split, conv_simd_t policy,
                                  unsigned capabilities)
{
    conv_job_t job = {.stride = 4096, .ow = 512, .oh = 2, .scale = scale, .cy1 = 1, .order = order};
    return choose_kernel(&job, (conv_work_t){.rows = 1, .width = 512, .split = split}, policy, capabilities);
}

static conv_kernel_t t2944_portable(int scale, pixel_order_t order, int split)
{
    return t2944_kernel(scale, order, split, CONV_SIMD_PORTABLE, SIMD_SSSE3 | SIMD_AVX2);
}

static void t2944_layout(pixel_order_t order, int split)
{
    for (int scale = 1; scale <= 4; scale++)
    {
        conv_kernel_t portable = t2944_portable(scale, order, split);
        conv_kernel_t reduced = t2944_kernel(scale, order, split, CONV_SIMD_AUTO, SIMD_SSSE3);
        assert((reduced != portable) == (scale == 2) && "T2944: SSSE3 without AVX2 accelerates scale 2 only");
        assert(t2944_kernel(scale, order, split, CONV_SIMD_AUTO, 0) == portable);
        conv_kernel_t wide = t2944_kernel(scale, order, split, CONV_SIMD_AUTO, SIMD_SSSE3 | SIMD_AVX2);
        assert(wide != portable && wide != reduced && "T2944: AVX2 stays preferred when available");
        assert(t2944_kernel(scale, order, split, CONV_SIMD_SSSE3, SIMD_SSSE3 | SIMD_AVX2) == reduced);
    }
}

/* Each layout and byte order has its own SSSE3 kernel. */
static void t2944_variants(void)
{
    conv_kernel_t seen[4];
    for (int i = 0; i < 4; i++)
    {
        seen[i] = t2944_kernel(2, i & 1 ? PIXEL_RGBA : PIXEL_BGRA, i >> 1, CONV_SIMD_AUTO, SIMD_SSSE3);
        for (int j = 0; j < i; j++) assert(seen[i] != seen[j]);
    }
}

static void t2944_policies(void)
{
    assert(simd_supported(CONV_SIMD_SSSE3, SIMD_SSSE3) && !simd_supported(CONV_SIMD_AVX2, SIMD_SSSE3));
    assert(!simd_supported(CONV_SIMD_SSSE3, 0) && !simd_supported(CONV_SIMD_SSSE3, SIMD_AVX2));
    for (int i = -8; i < 64; i++)
    {
        int known = i >= CONV_SIMD_AUTO && i <= CONV_SIMD_SSSE3;
        assert(simd_supported((conv_simd_t)i, SIMD_SSSE3 | SIMD_AVX2) == known);
        assert(simd_supported((conv_simd_t)i, 0) == (i == CONV_SIMD_AUTO || i == CONV_SIMD_PORTABLE));
    }
    assert(!strcmp(simd_tier(CONV_SIMD_AUTO, SIMD_SSSE3 | SIMD_AVX2), "avx2"));
    assert(!strcmp(simd_tier(CONV_SIMD_AUTO, SIMD_SSSE3), "ssse3"));
    assert(!strcmp(simd_tier(CONV_SIMD_SSSE3, SIMD_SSSE3 | SIMD_AVX2), "ssse3"));
    assert(!strcmp(simd_tier(CONV_SIMD_AUTO, 0), "portable"));
    assert(!strcmp(simd_tier(CONV_SIMD_PORTABLE, SIMD_SSSE3 | SIMD_AVX2), "portable"));
}

static void test_t2944_simd_dispatch(void)
{
    t2944_policies();
#ifdef BLENT_X86_SIMD
    for (int split = 0; split < 2; split++)
    {
        t2944_layout(PIXEL_BGRA, split);
        t2944_layout(PIXEL_RGBA, split);
    }
    t2944_variants();
#endif
}
