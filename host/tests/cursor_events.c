/* T2918: cursor events are enabled exactly once for a helper run, before the
 * display connects. The capture loop does not issue the request again. */
static void t2918_remove_card(const char *root, const char *edid)
{
    char path[4096];
    unlink(edid);
    snprintf(path, sizeof(path), "%s/card17", root);
    unlink(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm/card17", root);
    rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm", root);
    rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17", root);
    rmdir(path);
    rmdir(root);
}

static void test_t2918_cursor_events_once(void)
{
    char root[] = "/tmp/blent-t2918-XXXXXX", edid[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 17);
    snprintf(edid, sizeof(edid), "%s/edid", root);
    FILE *file = fopen(edid, "wb");
    assert(file);
    assert(fwrite(fixture_edid, 1, sizeof(fixture_edid), file) == sizeof(fixture_edid));
    assert(fclose(file) == 0);
    t497_capture_events = 1;
    t497_rectangles = 0;
    mock_monotonic_ms = 0;
    g_running = 1;
    char *args[] = {"helper", "--edid", edid};
    assert(evdi_helper_main(3, args) == 0);
    /* The capture loop ran and dispatched the injected events. */
    assert(t497_event_count == 6 && mock_disconnect_calls == 1);
    assert(mock_connect_enables == 1 && "T2918: cursor events must be enabled before the connect");
    assert(mock_cursor_enables == 1 && "T2918: cursor events were enabled more than once");
    /* The loop alone issues no enable request. */
    mock_monotonic_ms = -1;
    g_capture.have_mode = 0;
    assert(t2912_iteration() == 100000000 && mock_cursor_enables == 1);
    t2918_remove_card(root, edid);
}
