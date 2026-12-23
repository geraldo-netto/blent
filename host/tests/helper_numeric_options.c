/* T1610: independent product bounds, before any native admission. */
static void t1610_numeric_range(const char *name, unsigned field, int low, int high, int initial)
{
    for (int number = -4; number <= 260; number++)
    {
        char value[32];
        snprintf(value, sizeof(value), "%d", number);
        char *args[] = {"helper", (char *)name, value};
        helper_options_t options = parse_helper_options(3, args);
        int valid = number >= low && number <= high;
        assert(options.invalid == !valid);
        const int fields[] = {
            options.fps, options.scale, options.conversion_threads,
            options.pinned_card, options.preferred_card,
        };
        assert(fields[field] == (valid ? number : initial));
    }
}

static void test_t1610_numeric_options(void)
{
    t1610_numeric_range("--fps", 0, 10, 90, 60);
    t1610_numeric_range("--scale", 1, 1, 4, 1);
    t1610_numeric_range("--conversion-threads", 2, 0, 128, 0);
    t1610_numeric_range("--card", 3, -1, INT_MAX, -1);
    t1610_numeric_range("--preferred-card", 4, -1, INT_MAX, -1);
}

static void test_t1610_descriptor_options(void)
{
    const char *names[] = {"--capture-socket-fd", "--capture-activity-fd"};
    const char *invalid[] = {"-1", "0", "1", "2", "2147483648", "bad", "3tail", ""};
    for (size_t name = 0; name < sizeof(names) / sizeof(names[0]); name++)
    {
        for (size_t value = 0; value < sizeof(invalid) / sizeof(invalid[0]); value++)
        {
            char *args[] = {"helper", (char *)names[name], (char *)invalid[value]};
            assert(parse_helper_options(3, args).invalid);
            assert(evdi_helper_main(3, args) == 2);
        }
    }
    for (size_t name = 0; name < sizeof(names) / sizeof(names[0]); name++)
    {
        char *args[] = {"helper", "--edid", "/unused", (char *)names[name], "2147483647"};
        assert(!parse_helper_options(5, args).invalid);
        assert(evdi_helper_main(5, args) == 1);
    }
    assert(!mock_open_calls && !mock_add_calls);
    assert(g_capture.raw_ring == NULL);
    assert(g_capture.control == NULL);
}

static void test_t1610_usage(void)
{
    char *args[] = {"helper"};
    assert(evdi_helper_main(1, args) == 1);
}

/* T2925: the numeric grammar is decimal digits, preceded by one minus sign only
 * where negative values are admitted. */
static void test_t2925_numeric_grammar(void)
{
    static const struct { const char *name; const char *digits; int negative; } options[] = {
        {"--fps", "60", 0}, {"--scale", "2", 0}, {"--conversion-threads", "5", 0},
        {"--card", "5", 1}, {"--preferred-card", "5", 1},
        {"--capture-socket-fd", "5", 0}, {"--capture-activity-fd", "5", 0},
    };
    static const char *const layouts[] = {
        " %s", "\t%s", "\n%s", "\v%s", "\f%s", "\r%s", "+%s", " +%s", " -%s", "+-%s", "--%s", "- %s",
        "%s ", "%s\n", "%s-", "0x%s",
    };
    for (size_t option = 0; option < sizeof(options) / sizeof(options[0]); option++)
    {
        char value[32];
        char *args[] = {"helper", (char *)options[option].name, value};
        for (size_t layout = 0; layout < sizeof(layouts) / sizeof(layouts[0]); layout++)
        {
            snprintf(value, sizeof(value), layouts[layout], options[option].digits);
            assert(parse_helper_options(3, args).invalid && "T2925: padded or signed number admitted");
        }
        static const char *const incomplete[] = {"", "-", "+", " "};
        for (size_t text = 0; text < sizeof(incomplete) / sizeof(incomplete[0]); text++)
        {
            snprintf(value, sizeof(value), "%s", incomplete[text]);
            assert(parse_helper_options(3, args).invalid && "T2925: number without digits admitted");
        }
        snprintf(value, sizeof(value), "-0");
        assert(parse_helper_options(3, args).invalid == !options[option].negative &&
               "T2925: minus sign admitted for a nonnegative option");
        snprintf(value, sizeof(value), "%s", options[option].digits);
        assert(!parse_helper_options(3, args).invalid);
    }
}

static void test_t2925_repeated_options(void)
{
    static const struct { const char *name; const char *value; } options[] = {
        {"--edid", "/unused"}, {"--capture-fifo", "/unused"}, {"--pipe-size-file", "/unused"},
        {"--idle-control-file", "/unused"}, {"--fps", "60"}, {"--scale", "2"},
        {"--conversion-threads", "5"}, {"--card", "5"}, {"--preferred-card", "5"},
        {"--capture-socket-fd", "5"}, {"--capture-activity-fd", "5"},
    };
    const size_t count = sizeof(options) / sizeof(options[0]);
    for (size_t option = 0; option < count; option++)
    {
        char *name = (char *)options[option].name, *value = (char *)options[option].value;
        const char *other = options[(option + 1) % count].name;
        const char *other_value = options[(option + 1) % count].value;
        char *adjacent[] = {"helper", name, value, name, value};
        char *separated[] = {"helper", name, value, (char *)other, (char *)other_value, name, value};
        assert(!parse_helper_options(3, adjacent).invalid);
        assert(!parse_helper_options(5, separated).invalid);
        assert(parse_helper_options(5, adjacent).invalid && "T2925: repeated option admitted");
        assert(parse_helper_options(7, separated).invalid && "T2925: repeated option admitted");
        assert(evdi_helper_main(5, adjacent) == 2);
    }
    /* The first value stays and an option name used as a path is not a repeat. */
    char *first[] = {"helper", "--fps", "30", "--fps", "90"};
    assert(parse_helper_options(5, first).fps == 30);
    char *path[] = {"helper", "--edid", "--fps", "--fps", "30"};
    helper_options_t named = parse_helper_options(5, path);
    assert(!named.invalid && named.fps == 30 && !strcmp(named.edid_path, "--fps"));
    assert(!mock_open_calls && !mock_add_calls);
}
