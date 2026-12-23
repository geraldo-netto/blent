/* T2941: a process that exits between the open and the read of its comm entry is
 * gone, not a display server. The entry is a real child's, reaped at that point. */
static pid_t t2941_child;

static void t2941_reap_child(void)
{
    if (!t2941_child) return;
    assert(kill(t2941_child, SIGKILL) == 0);
    assert(waitpid(t2941_child, NULL, 0) == t2941_child);
    t2941_child = 0;
}

static void t2941_path(char path[160], const char *root, const char *pid, const char *leaf)
{
    int count = snprintf(path, 160, "%s/%s%s", root, pid, leaf);
    assert(count > 0 && count < 160);
}

static void t2941_process(const char *root, const char *pid, const char *name)
{
    char path[160];
    t2941_path(path, root, pid, "");
    assert(mkdir(path, 0700) == 0);
    t2941_path(path, root, pid, "/comm");
    FILE *file = fopen(path, "w");
    assert(file && fputs(name, file) >= 0);
    assert(fclose(file) == 0);
}

static void t2941_remove(const char *root, const char *pid)
{
    char path[160];
    t2941_path(path, root, pid, "/comm");
    assert(remove(path) == 0);
    t2941_path(path, root, pid, "");
    assert(rmdir(path) == 0);
}

static void t2941_exiting_process(const char *root)
{
    char path[160], target[64];
    t2941_child = fork();
    assert(t2941_child >= 0);
    if (!t2941_child)
    {
        for (;;) pause();
    }
    t2941_path(path, root, "123", "");
    assert(mkdir(path, 0700) == 0);
    snprintf(target, sizeof(target), "/proc/%d/comm", (int)t2941_child);
    t2941_path(path, root, "123", "/comm");
    assert(symlink(target, path) == 0);
    before_comm_read = t2941_reap_child;
}

static void test_t2941(void)
{
    char root[] = "/tmp/blent-t2941-XXXXXX", path[160];
    assert(mkdtemp(root));

    t2941_exiting_process(root);
    assert(!hot_add_blocked(root) && "T2941: exited process refused the hot-add");
    assert(t2941_child == 0);
    /* The scan continues past the exited process to a live server. */
    t2941_process(root, "124", "Xorg\n");
    t2941_remove(root, "123");
    t2941_exiting_process(root);
    assert(hot_add_blocked(root));
    t2941_reap_child();
    before_comm_read = NULL;
    t2941_remove(root, "123");
    t2941_remove(root, "124");

    /* Every other read failure stays closed: a stale ESRCH, no name, a directory. */
    t2941_process(root, "123", "");
    errno = ESRCH;
    assert(process_blocks_add(root, "123"));
    assert(hot_add_blocked(root));
    t2941_remove(root, "123");
    t2941_path(path, root, "123", "");
    assert(mkdir(path, 0700) == 0);
    t2941_path(path, root, "123", "/comm");
    assert(mkdir(path, 0700) == 0);
    assert(hot_add_blocked(root));
    t2941_remove(root, "123");
    t2941_process(root, "123", "unrelated\n");
    assert(!hot_add_blocked(root));
    t2941_remove(root, "123");
    assert(rmdir(root) == 0);
}
