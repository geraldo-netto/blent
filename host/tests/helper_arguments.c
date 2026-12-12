/* T762: malformed explicit card selection must never select card zero. */
static void test_t762_arguments(void) {
    const char *invalid[] = {"", "junk", "1tail", "2147483648", "-2147483649",
        "99999999999999999999999999999", "-2"};
    helper_options_t options = {0};
    for (unsigned i = 0; i < sizeof(invalid) / sizeof(invalid[0]); i++) {
        options.pinned_card = 7;
        assert(set_numeric_option(&options, "--card", invalid[i]) == -1);
        assert(options.pinned_card == 7);
        assert(set_numeric_option(&options, "--preferred-card", invalid[i]) == -1);
    }
    assert(set_numeric_option(&options, "--card", "-1") == 1 && options.pinned_card == -1);
    assert(set_numeric_option(&options, "--card", "2147483647") == 1 && options.pinned_card == INT_MAX);
    assert(set_numeric_option(&options, "--fps", "60junk") == -1);
    assert(set_numeric_option(&options, "--scale", "junk") == -1);
    assert(set_numeric_option(&options, "--unknown", "junk") == 0);
    char *unknown[] = {"helper", "--unknown", "x"};
    char *missing[] = {"helper", "--card"};
    assert(evdi_helper_main(3, unknown) == 2);
    assert(evdi_helper_main(2, missing) == 2);
}
