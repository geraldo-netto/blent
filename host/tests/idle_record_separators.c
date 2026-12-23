/* T2921: one space between the five fields and one final newline, the layout
 * host/src/capture/idle.rs `write_request` publishes; nothing else is admitted. */
static size_t t2921_record(char text[160], int source, const char separators[5][3])
{
    struct stat identity;
    assert(fstat(source, &identity) == 0);
    int count = snprintf(text, 160, "%ju%s%ju%s1%s2500%s500%s", (uintmax_t)identity.st_dev, separators[0],
                         (uintmax_t)identity.st_ino, separators[1], separators[2], separators[3],
                         separators[4]);
    assert(count > 0 && count < 160);
    return (size_t)count;
}

static void test_t2921_separator_layouts(void)
{
    char path[] = "/tmp/blent-t2921-record-XXXXXX";
    idle_control_reader_t reader = IDLE_CONTROL_READER_INITIALIZER;
    assert(idle_control_begin(&reader, NULL));
    int file = mkstemp(path);
    assert(file >= 0);
    assert(close(file) == 0);
    int ends[2];
    assert(pipe(ends) == 0);
    static const char layouts[][3] = {
        " ", "\n", "", "  ", "\n\n", " \n", "\n ", "\t", "\v", "\f", "\r", "\r\n", ",", "-", "+",
    };
    char text[160];
    for (size_t position = 0; position < 5; position++)
    {
        for (size_t layout = 0; layout < sizeof(layouts) / sizeof(layouts[0]); layout++)
        {
            char separators[5][3] = {" ", " ", " ", " ", "\n"};
            int admitted = !strcmp(separators[position], layouts[layout]);
            strcpy(separators[position], layouts[layout]);
            t1121_write(path, text, t2921_record(text, ends[1], separators));
            assert(idle_control_reader_interval(&reader, path, ends[1], 1000) == (admitted ? 500 : 0) &&
                   "T2921: unexpected separator layout");
        }
    }
    const char newlines[5][3] = {"\n", "\n", "\n", "\n", "\n"};
    t1121_write(path, text, t2921_record(text, ends[1], newlines));
    assert(idle_control_reader_interval(&reader, path, ends[1], 1000) == 0);
    const char spaces[5][3] = {" ", " ", " ", " ", " "};
    t1121_write(path, text, t2921_record(text, ends[1], spaces));
    assert(idle_control_reader_interval(&reader, path, ends[1], 1000) == 0);
    /* Leading separators and a sixth field. */
    const char exact[5][3] = {" ", " ", " ", " ", "\n"};
    size_t count = t2921_record(text + 1, ends[1], exact);
    text[0] = ' ';
    t1121_write(path, text, count + 1);
    assert(idle_control_reader_interval(&reader, path, ends[1], 1000) == 0);
    memcpy(text + 1 + count, "1\n", 2);
    t1121_write(path, text + 1, count + 2);
    assert(idle_control_reader_interval(&reader, path, ends[1], 1000) == 0);
    idle_control_end(&reader);
    assert(unlink(path) == 0);
    assert(close(ends[0]) == 0);
    assert(close(ends[1]) == 0);
}
