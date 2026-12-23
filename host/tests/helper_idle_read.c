/* T2917: the helper side of the maximum idle dirty-read interval. */
static helper_options_t t2917_parse(const char *value)
{
    char *args[] = {"helper", "--idle-read-max-ms", (char *)value};
    return parse_helper_options(3, args);
}

static void test_t2917_option(void)
{
    char *absent[] = {"helper"};
    assert(parse_helper_options(1, absent).idle_read_max_ms == 1000);
    for (int number = -2; number <= 1100; number++)
    {
        char value[16];
        snprintf(value, sizeof(value), "%d", number);
        helper_options_t options = t2917_parse(value);
        int valid = number >= 100 && number <= 1000;
        assert(options.invalid == !valid && "T2917: wrong interval admission");
        assert(options.idle_read_max_ms == (valid ? number : 1000));
    }
    static const char *const invalid[] = {
        "", " ", "-", "-100", "+100", " 100", "100 ", "100ms", "ten", "1e2", "0x64", "100.0",
        "2147483648", "99999999999999999999",
    };
    for (size_t i = 0; i < sizeof(invalid) / sizeof(invalid[0]); i++)
    {
        char *args[] = {"helper", "--edid", "/unused", "--idle-read-max-ms", (char *)invalid[i]};
        assert(parse_helper_options(5, args).invalid);
        assert(evdi_helper_main(5, args) == 2);
    }
    char *repeated[] = {"helper", "--idle-read-max-ms", "100", "--idle-read-max-ms", "200"};
    assert(parse_helper_options(5, repeated).invalid);
    assert(!mock_open_calls && !mock_add_calls);
}

/* The admitted value reaches the capture loop's cadence and survives activity. */
static void test_t2917_applied(void)
{
    helper_options_t options = t2917_parse("300");
    assert(!options.invalid);
    apply_helper_options(&options);
    for (int phase = 0; phase < 2; phase++)
    {
        capture_cadence_wake(&g_capture.cadence);
        capture_cadence_empty(&g_capture.cadence, 1000000000);
        capture_cadence_empty(&g_capture.cadence, 1250000000);
        assert(capture_request_wait_ns(&g_capture.cadence, 1250000000) == 250000000LL);
        capture_cadence_empty(&g_capture.cadence, 1500000000);
        assert(capture_request_wait_ns(&g_capture.cadence, 1500000000) == 300000000LL &&
               "T2917: idle reads exceeded the configured interval");
    }
}
