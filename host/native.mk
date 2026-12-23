# T2829. Each helper owns one cache. The inner Make shares the caller's
# jobserver while an independent invocation waits for this directory lock.
quote = '$(subst ','"'"',$(1))'
flags = -std=c11 $(CFLAGS) -Wall -Wextra -Werror $(THREAD_FLAGS)
preprocess = $(flags) $(CPPFLAGS) $(INCLUDES)
# Code generation one object requires after every caller flag. Each value is a
# private target-specific setting of the including Makefile.
object_flags =
objects = $(SOURCES:%.c=.native/%.o)

.PHONY: all publish clean FORCE
# Do not execute a recursive make under inspection flags (T291).
mode = $(firstword -$(MAKEFLAGS))
recursive = $(if $(or $(findstring n,$(mode)),$(findstring q,$(mode)),$(findstring t,$(mode))),,+)
submake = $(MAKE)
all:
	$(recursive)@flock . $(submake) --no-print-directory publish OUTPUT=$(call quote,$(value OUTPUT)) EVDI_LIBRARY_DIR=$(call quote,$(value EVDI_LIBRARY_DIR))

# Hash effective inputs, including headers resolved by this compiler, even
# when timestamps went backwards. Make sees only fixed relative object names.
.native/context: FORCE
	@set -eu; mkdir -p .native; \
	set -- $(CC); compiler=$$(command -v "$$1"); \
	{ printf '%s\0' "$$PWD" $(CC) $(preprocess); sha256sum -- "$$compiler" Makefile ../native.mk; } > $@

.native/%.o: %.c .native/context FORCE
	@set -eu; \
	rm -f -- "$@.i" "$@.new"; $(CC) $(preprocess) -E "$<" -o "$@.i"; \
	if test -f "$@"; then \
		sha256sum .native/context "$@.i" "$@" > "$@.sha.new"; \
		if cmp -s "$@.sha.new" "$@.sha"; then exit 0; fi; \
	fi; \
	$(CC) $(flags) $(object_flags) -c "$@.i" -o "$@.new"; \
	mv -fT "$@.new" "$@"; \
	sha256sum .native/context "$@.i" "$@" > "$@.sha.new"; \
	mv -fT "$@.sha.new" "$@.sha"

# Resolve external libraries on every link, including changed symlinks,
# search paths and linker flags. Only replace a changed binary after success.
publish: $(objects)
	@set -eu; output=$(call quote,$(value OUTPUT)); \
	dir=$$(dirname -- "$$output"); mkdir -p -- "$$dir"; \
	stage=$$(mktemp -d -- "$$dir/.blent-XXXXXXXX"); \
	trap 'rm -rf -- "$$stage"' EXIT; \
	binary="$$stage/$$(basename -- "$$output")"; \
	$(CC) $(CFLAGS) $(LDFLAGS) $(objects) $(LIBRARIES) -o "$$binary"; \
	test -s "$$binary"; \
	if ! test -x "$$output" || test -L "$$output" || ! cmp -s -- "$$binary" "$$output"; then \
		mv -fT -- "$$binary" "$$output"; \
	fi

clean:
	rm -f -- $(call quote,$(value OUTPUT))
	rm -rf .native
