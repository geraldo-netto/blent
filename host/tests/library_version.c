/* T2926: startup reports a libevdi that differs from the vendored header once,
 * and always continues to a connected display. */
static void t2926_start(int major, int minor, int patch)
{
    char root[] = "/tmp/blent-t2926-XXXXXX", edid[4096], path[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 17);
    snprintf(edid, sizeof(edid), "%s/edid", root);
    FILE *file = fopen(edid, "wb");
    assert(file);
    assert(fwrite(fixture_edid, 1, sizeof(fixture_edid), file) == sizeof(fixture_edid));
    assert(fclose(file) == 0);
    t497_capture_events = 1;
    mock_monotonic_ms = 0;
    g_running = 1;
    mock_library = (struct evdi_lib_version){major, minor, patch};
    char *args[] = {"helper", "--edid", edid, "--conversion-threads", "1"};
    assert(evdi_helper_main(5, args) == 0);
    assert(mock_library_calls == 1 && mock_disconnect_calls == 1);
    assert(unlink(edid) == 0);
    snprintf(path, sizeof(path), "%s/card17", root); assert(unlink(path) == 0);
    snprintf(path, sizeof(path), "%s/evdi.17/drm/card17", root); assert(rmdir(path) == 0);
    snprintf(path, sizeof(path), "%s/evdi.17/drm", root); assert(rmdir(path) == 0);
    snprintf(path, sizeof(path), "%s/evdi.17", root); assert(rmdir(path) == 0);
    assert(rmdir(root) == 0);
}

static void test_t2926_equal(void)
{
    t2926_start(LIBEVDI_VERSION_MAJOR, LIBEVDI_VERSION_MINOR, LIBEVDI_VERSION_PATCH);
}
static void test_t2926_older_minor(void) { t2926_start(1, 14, 15); }
static void test_t2926_older_major(void) { t2926_start(0, 15, 0); }
static void test_t2926_newer_patch(void) { t2926_start(1, 15, 1); }
static void test_t2926_newer_minor(void) { t2926_start(1, 16, 0); }
static void test_t2926_newer_major(void) { t2926_start(INT_MAX, 0, 0); }
